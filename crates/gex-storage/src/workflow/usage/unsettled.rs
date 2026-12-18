//! Preserve only counters and response digests on suspension. A missing turn
//! can mean either preflight failure or a lost upstream reply, never assume free.
use super::*;

impl Invocation {
    pub fn start_turn(&self) {
        self.turns.borrow_mut().push(Value::Null);
    }

    pub fn measured(&self, proof: &Value) {
        let mut row = json!({"client":proof["harness"],"elapsed_ms":proof["elapsed_ms"],
            "requested_model":proof["requested_model"],"declared_family":proof["declared_family"],
            "provider_verified":proof["provider_verified"]});
        let meter = &proof["meter"];
        for key in [
            "input_tokens",
            "output_tokens",
            "uncached_input_tokens",
            "cache_read_tokens",
            "cache_write_tokens",
            "reasoning_tokens",
            "images",
            "image_bytes",
            "prompt_bytes",
            "tools",
        ] {
            row[key] = json!(meter[key].as_u64());
        }
        row["cost_usd"] = json!(meter["cost_usd"].as_f64().filter(|c| *c >= 0.));
        row["model"] = meter["model"].clone();
        row["requests"] = json!(digests(&meter["requests"]));
        if let Some(slot) = self.turns.borrow_mut().last_mut() {
            *slot = row;
        }
    }
}

pub(crate) fn persist(db: &Connection, call: &Invocation) -> Checked<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS suspended_meter(execution TEXT PRIMARY KEY REFERENCES invocation(id),receipt TEXT NOT NULL REFERENCES object(hash))")?;
    let key = store(db, &json!(*call.turns.borrow()))?;
    db.execute(
        "INSERT INTO suspended_meter VALUES(?,?)",
        params![text(&call.manifest["invocation"])?, key],
    )?;
    Ok(())
}

pub(super) fn audit(
    db: &Connection,
    task: &str,
    settled: &BTreeSet<String>,
    calls: &[Value],
) -> Checked<Value> {
    if !db.table_exists(None, "invocation")? {
        return Ok(Value::Null);
    }
    let linked = db.table_exists(None, "suspended_meter")?;
    let mut stmt = db.prepare(if linked {
        "SELECT i.gen,a.gate,i.phase,i.context,i.feedback,m.receipt FROM invocation i
         JOIN attempt a USING(task,gen) LEFT JOIN suspended_meter m ON i.id=m.execution
         WHERE i.task=? ORDER BY i.rowid"
    } else {
        "SELECT i.gen,a.gate,i.phase,i.context,i.feedback,NULL FROM invocation i
         JOIN attempt a USING(task,gen) WHERE i.task=? ORDER BY i.rowid"
    })?;
    let mut rows = stmt.query([task])?;
    let mut observed = calls.to_vec();
    let mut gaps = Vec::new();
    let mut incomplete = false;
    while let Some(row) = rows.next()? {
        let context: String = row.get(3)?;
        if settled.contains(&context) {
            continue;
        }
        let feedback: Option<String> = row.get(4)?;
        let key: Option<String> = row.get(5)?;
        let turns = key.as_deref().map(|k| object(db, k)).transpose()?;
        let phase: String = row.get(2)?;
        let gen_id: i64 = row.get(0)?;
        let gate: u8 = row.get(1)?;
        let mut receipts = vec![];
        let count = turns.as_ref().and_then(Value::as_array).map(|v| v.len());
        if let Some(turns) = turns {
            for (idx, t) in turns.as_array().ok_or(CHANGED)?.iter().enumerate() {
                if t.is_null() {
                    continue;
                }
                let mut item = t.clone();
                ensure(item.is_object(), "CHANGED")?;
                item["gate"] = json!(gate);
                item["phase"] = json!(phase);
                item["gen"] = json!(gen_id);
                item["round"] = json!(idx + 1);
                receipts.push(item.clone());
                observed.push(item);
            }
        }
        let missing = count != Some(receipts.len()) || feedback.is_none();
        incomplete |= missing;
        let reason = match feedback.as_deref() {
            None => "UNSETTLED",
            Some(
                code @ ("PI_RESPONSE_REUSED" | "PI_ENDPOINT" | "WORKER_ENDPOINT" | "INTERRUPTED"
                | "RUNTIME_TIMEOUT" | "PI_RECEIPT" | "INVALID_JSON" | "BAD_JSON"),
            ) => code,
            Some(_) => "OTHER",
        };
        gaps.push(
            json!({"gen":gen_id,"gate":gate,"phase":phase,"reason":reason,
            "client_attempts":count,"receipts":receipts,"incomplete":missing}),
        );
    }
    mark_conflicts(&mut observed);
    let summary = totals(&observed.iter().collect::<Vec<_>>());
    incomplete |= summary["request_conflict"] == true;
    let cost = if incomplete || observed.is_empty() {
        Value::Null
    } else {
        summary["cost_usd"].clone()
    };
    Ok(json!({"unsettled":gaps,"observed":summary,"incomplete":incomplete,"cost_usd":cost}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn audit_fixture(feedback: Option<&str>, attempted: u64, measured: u64) -> Value {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE attempt(task,gen,gate);INSERT INTO attempt VALUES('t',1,1);
        CREATE TABLE invocation(id,task,gen,phase,context,feedback);
        CREATE TABLE object(hash PRIMARY KEY,content);CREATE TABLE suspended_meter(execution,receipt)").unwrap();
        db.execute(
            "INSERT INTO invocation VALUES(1,'t',1,'R1','ctx',?)",
            [feedback],
        )
        .unwrap();
        let turns = (0..attempted)
            .map(|i| {
                if i < measured {
                    json!({"input_tokens":7,"cost_usd":0.125})
                } else {
                    Value::Null
                }
            })
            .collect::<Vec<_>>();
        let key = store(&db, &json!(turns)).unwrap();
        db.execute("INSERT INTO suspended_meter VALUES(1,?)", [key])
            .unwrap();
        audit(&db, "t", &BTreeSet::new(), &[]).unwrap()
    }
    #[test]
    fn interrupted_round_is_not_free() {
        let output = audit_fixture(Some("BAD_JSON"), 2, 2);
        assert_eq!(output["observed"]["calls"], 2);
        assert_eq!(output["observed"]["input_tokens"], 14);
        assert_eq!(output["observed"]["cost_usd"], 0.25);
        assert_eq!(output["cost_usd"], 0.25);
        assert_eq!(output["incomplete"], false);

        let output = audit_fixture(Some("INTERRUPTED"), 2, 1);
        assert_eq!(output["incomplete"], true);
        assert_eq!(output["observed"]["calls"], 1);
        assert_eq!(output["observed"]["input_tokens"], 7);
        assert!(output["cost_usd"].is_null());

        let output = audit_fixture(None, 0, 0);
        assert_eq!(output["incomplete"], true);
    }

    #[test]
    fn old_failures_cannot_make_a_partial_total_look_complete() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE attempt(task,gen,gate);
            INSERT INTO attempt VALUES('t',1,1);
            CREATE TABLE invocation(task,gen,phase,context,feedback);
            INSERT INTO invocation VALUES('t',1,'W','ok',NULL);
            INSERT INTO invocation VALUES('t',1,'R1','bad','private-details');",
        )
        .unwrap();
        let calls = [json!({"phase":"W","gate":1,"cost_usd":0.25})];
        let output = audit(&db, "t", &BTreeSet::from(["ok".into()]), &calls).unwrap();
        assert_eq!(output["observed"]["cost_usd"], 0.25);
        assert!(output["cost_usd"].is_null());
        assert_eq!(output["unsettled"].as_array().unwrap().len(), 1);
        assert_eq!(output["unsettled"][0]["reason"], "OTHER");
        assert!(!output.to_string().contains("private-details"));
        assert!(!db.table_exists(None, "suspended_meter").unwrap());
    }
}
