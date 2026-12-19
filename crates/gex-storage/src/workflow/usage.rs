//! Read the existing content-addressed receipts without changing the ledger.
//! Summing a partial column would make incomplete reports look artificially cheap.
use super::*;
pub(super) mod unsettled;

fn digests(v: &Value) -> Option<&[Value]> {
    let ids = v.as_array()?;
    (!ids.is_empty()
        && ids.iter().all(|id| {
            id.as_str().is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        }))
    .then_some(ids)
}

pub(super) fn register_pi_response(db: &Connection, run: &Value, route: &Value) -> Checked<()> {
    ensure(
        run["transport"] == "paired-v1"
            && run["harness"] == "pi"
            && run["requested_model"] == route["model"]
            && run["meter"]["model"] == route["model"]
            && run["declared_family"] == route["family"],
        "PI_RECEIPT",
    )?;
    let [id] = digests(&run["meter"]["requests"]).ok_or(Failure("PI_RECEIPT"))? else {
        return Err(Failure("PI_RECEIPT"));
    };
    // In the same immediate transaction as call_record. Never count an
    // auxiliary identity as another client execution.
    prepare_index(db)?;
    let inserted = db.execute(
        "INSERT INTO pi_response(digest,run) VALUES(?,?) ON CONFLICT(digest) DO NOTHING",
        params![text(id)?, hash(&run["run_id"])?],
    )?;
    ensure(inserted == 1, "PI_RESPONSE_REUSED")
}

fn prepare_index(db: &Connection) -> Checked<()> {
    if db.table_exists(None, "pi_response")? {
        return Ok(());
    }
    db.execute_batch("CREATE TABLE pi_response(digest TEXT PRIMARY KEY NOT NULL,run TEXT NOT NULL REFERENCES call_record(response_id))")?;
    // Older paired ledgers may predate the index. Seed only from accepted
    // reviewer evidence, never from arbitrary objects supplied by the worker.
    let mut stmt = db.prepare("SELECT body FROM attempt ORDER BY rowid")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let body = parse(&row.get::<_, String>(0)?)?;
        for phase in ["R1", "R2"] {
            let Some(key) = body[phase]["evidence"].as_str() else {
                continue;
            };
            let proof = object(db, key)?;
            for run in proof["previous"]
                .as_array()
                .into_iter()
                .flatten()
                .chain([&proof])
            {
                if run["transport"] != "paired-v1" || run["harness"] != "pi" {
                    continue;
                }
                for id in digests(&run["meter"]["requests"]).ok_or(Failure("PI_RECEIPT"))? {
                    db.execute(
                        "INSERT INTO pi_response VALUES(?,?) ON CONFLICT(digest) DO NOTHING",
                        params![text(id)?, hash(&run["run_id"])?],
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn totals(rows: &[&Value]) -> Value {
    let conflict = rows.iter().any(|r| r["request_conflict"] == true);
    let identified = rows
        .iter()
        .filter_map(|r| r["requests"].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>()
        .len();
    let complete = !conflict && rows.iter().all(|r| r["requests"].is_array());
    let mut out = json!({"calls":rows.len(), "identified_requests":identified,
        "request_conflict":conflict,"model_requests":complete.then_some(identified)});
    for name in [
        "tools",
        "uncached_input_tokens",
        "input_tokens",
        "output_tokens",
        "cache_read_tokens",
        "cache_write_tokens",
        "reasoning_tokens",
        "images",
        "image_bytes",
        "prompt_bytes",
        "elapsed_ms",
    ] {
        if conflict && (name.ends_with("_tokens") || name == "tools") {
            out[name] = Value::Null;
            continue;
        }
        out[name] = json!(
            rows.iter()
                .try_fold(0u64, |sum, r| sum.checked_add(r[name].as_u64()?))
        );
    }
    out["cost_usd"] = json!(if conflict {
        None
    } else {
        rows.iter().try_fold(0., |sum, r| {
            let cost = r["cost_usd"].as_f64()?;
            (cost >= 0. && (sum + cost).is_finite()).then_some(sum + cost)
        })
    });
    out
}

fn mark_conflicts(rows: &mut [Value]) {
    // Mark both sides of a replay, including when they belong to different gates.
    let mut seen = BTreeSet::new();
    let mut repeats = BTreeSet::new();
    for id in rows
        .iter()
        .filter_map(|r| digests(&r["requests"]))
        .flatten()
        .filter_map(Value::as_str)
    {
        if !seen.insert(id) {
            repeats.insert(id.to_owned());
        }
    }
    for row in rows {
        let ids = digests(&row["requests"]);
        let conflict = ids.map_or(!row["requests"].is_null(), |ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .any(|id| repeats.contains(id))
        });
        let count = ids.map(<[Value]>::len);
        if count.is_none() {
            row["requests"] = Value::Null;
        }
        row["model_requests"] = json!(count);
        row["request_conflict"] = json!(conflict);
    }
}
fn summarize(task: &str, mut rows: Vec<Value>) -> Value {
    mark_conflicts(&mut rows);
    let mut phases = json!({});
    for phase in ["W", "R1", "R2"] {
        let selected: Vec<_> = rows.iter().filter(|row| row["phase"] == phase).collect();
        if !selected.is_empty() {
            phases[phase] = totals(&selected);
        }
    }
    let mut gates = json!({});
    for gate in 1..=4 {
        let selected: Vec<_> = rows.iter().filter(|r| r["gate"] == gate).collect();
        if !selected.is_empty() {
            let mut gate_totals = totals(&selected);
            if selected.iter().all(|r| r["action"].is_string()) {
                let reads: Vec<_> = selected
                    .iter()
                    .copied()
                    .filter(|r| matches!(r["action"].as_str(), Some("READ" | "SEARCH" | "OPEN")))
                    .collect();
                gate_totals["read_requests"] = totals(&reads);
            } else {
                gate_totals["read_requests"] = Value::Null;
            }
            gates[format!("G{gate}")] = gate_totals;
        }
    }
    let all = rows.iter().collect::<Vec<_>>();
    json!({"task":task,"totals":totals(&all),"gates":gates,"phases":phases,"calls":rows})
}

pub(super) fn report(db: &Connection, task: &str) -> Checked<Value> {
    let mut stmt =
        db.prepare("SELECT gen,gate,retries,body FROM attempt WHERE task=? ORDER BY gen")?;
    let mut rows = stmt.query([task])?;
    let mut calls = vec![];
    let mut seen = BTreeSet::new();
    let mut settled = BTreeSet::new();
    let mut inputs = BTreeSet::new();
    let mut found = false;
    while let Some(row) = rows.next()? {
        found = true;
        let body = parse(&row.get::<_, String>(3)?)?;
        for phase in ["W", "R1", "R2"] {
            let Some(key) = body[phase]["evidence"].as_str() else {
                continue;
            };
            // A retained W draft can appear again when an amendment reopens a gate.
            if !seen.insert(key.to_owned()) {
                continue;
            }
            let receipt = object(db, key)?;
            if let Some(id) = receipt["invocation"].as_str() {
                settled.insert(id.to_owned());
            }
            let previous = receipt["previous"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            for (idx, run) in previous.iter().chain([&receipt]).enumerate() {
                let mut call = json!({"gate":row.get::<_,u8>(1)?,"gen":row.get::<_,i64>(0)?,
                    "retry":row.get::<_,i64>(2)?,"phase":phase,"round":idx+1,
                    "client":run["harness"],"elapsed_ms":run["elapsed_ms"],
                    "outcome":body[phase]["verdict"]});
                for field in ["requested_model", "declared_family", "provider_verified"] {
                    call[field] = run[field].clone();
                }
                for field in [
                    "requests",
                    "tools",
                    "model",
                    "reasoning_effort",
                    "action",
                    "input_tokens",
                    "uncached_input_tokens",
                    "cache_read_tokens",
                    "cache_write_tokens",
                    "output_tokens",
                    "reasoning_tokens",
                    "cost_usd",
                    "images",
                    "image_bytes",
                    "prompt_bytes",
                ] {
                    call[field] = run["meter"][field].clone();
                }
                // Compare the host payload and ordered attachments, never infer
                // identical reasoning, billing or outcomes from the fingerprint.
                call["repeated_input"] = match (
                    run["prompt_sha256"].as_str(),
                    run["image_sha256"].as_array(),
                ) {
                    (Some(hash), Some(images)) => json!(!inputs.insert((
                        row.get::<_, u8>(1)?,
                        phase,
                        hash.to_owned(),
                        json!(images).to_string()
                    ))),
                    _ => Value::Null,
                };
                call["prefetched_items"] =
                    json!(receipt["usage"]["reads"].as_array().map(|reads| {
                        reads
                            .iter()
                            .filter(|v| v["turn"] == idx + 1 && v["origin"] == "host")
                            .count()
                    }));
                calls.push(call);
            }
        }
    }
    ensure(found, "UNKNOWN_TASK")?;
    let billing = unsettled::audit(db, task, &settled, &calls)?;
    let mut report = summarize(task, calls);
    report["billing"] = billing;
    Ok(report)
}

impl Workflow {
    /// Reject a shadow response that has already paid for a formal review.
    pub fn check_shadow_response(&self, id: &str) -> Checked<()> {
        let seen: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pi_response WHERE digest=?)",
            [id],
            |r| r.get(0),
        )?;
        ensure(!seen, "PI_RESPONSE_REUSED")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_each_turn_once_even_when_reused() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE attempt(task,gen,gate,retries,body);CREATE TABLE object(hash PRIMARY KEY,content);").unwrap();
        let key=store(&db,&json!({"previous":[{"meter":{"action":"READ","input_tokens":5,"cost_usd":0.01}}],"meter":{"action":"PASS","input_tokens":10}})).unwrap();
        let body = json!({"W":{"evidence":key,"verdict":"PASS"}}).to_string();
        for i in 1..=2 {
            db.execute("INSERT INTO attempt VALUES('t',?,1,0,?)", params![i, body])
                .unwrap();
        }
        let out = report(&db, "t").unwrap();
        assert_eq!(out["totals"]["calls"], 2);
        assert_eq!(out["gates"]["G1"]["input_tokens"], 15);
        assert!(out["totals"]["cost_usd"].is_null());
        assert_eq!(out["calls"][0]["action"], "READ");
        assert_eq!(out["gates"]["G1"]["read_requests"]["input_tokens"], 5);
        assert!(out["calls"][0]["repeated_input"].is_null());
        assert!(report(&db, "unknown").is_err());
    }

    #[test]
    fn repeated_input_requires_same_role_gate_and_images() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE attempt(task,gen,gate,retries,body);CREATE TABLE object(hash PRIMARY KEY,content);").unwrap();
        for (i, (phase, gate, image)) in [
            ("W", 1, "a"),
            ("W", 1, "b"),
            ("W", 1, "a"),
            ("R1", 1, "a"),
            ("W", 2, "a"),
        ]
        .into_iter()
        .enumerate()
        {
            let key=store(&db,&json!({"run":i,"prompt_sha256":"same","image_sha256":[image],"usage":{"reads":[{"turn":1,"origin":"host"}]}})).unwrap();
            let body = json!({(phase):{"evidence":key}}).to_string();
            db.execute(
                "INSERT INTO attempt VALUES('t',?,?,0,?)",
                params![i, gate, body],
            )
            .unwrap();
        }
        let out = report(&db, "t").unwrap();
        assert!(out["gates"]["G1"]["read_requests"].is_null());
        for (idx, call) in out["calls"].as_array().unwrap().iter().enumerate() {
            assert_eq!(call["repeated_input"], idx == 2);
            assert_eq!(call["prefetched_items"], 1);
        }
    }

    fn row(id: &str) -> Value {
        json!({"gate":1,"phase":"R1","client":"pi","requests":[id],"input_tokens":12,"output_tokens":2})
    }
    #[test]
    fn duplicate_response_across_gates() {
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let mut a1 = row(&a);
        a1["gate"] = json!(1);
        let mut a2 = row(&a);
        a2["gate"] = json!(2);
        let out = summarize("t", vec![a1, a2]);
        assert_eq!(out["totals"]["calls"], 2);
        assert!(out["totals"]["model_requests"].is_null());
        assert_eq!(out["totals"]["request_conflict"], true);
        assert!(out["totals"]["input_tokens"].is_null());
        let out = summarize("t", vec![row(&a), row(&b)]);
        assert_eq!(out["totals"]["model_requests"], 2);
        assert_eq!(out["totals"]["input_tokens"], 24);
        assert_eq!(out["totals"]["request_conflict"], false);
        let mut missing = row(&b);
        let _ = missing.as_object_mut().unwrap().remove("requests");
        let out = summarize("t", vec![row(&a), missing]);
        assert!(out["totals"]["model_requests"].is_null());
        assert_eq!(out["totals"]["input_tokens"], 24);
    }

    #[test]
    fn malformed_identifiers_are_not_exported() {
        let mut bad = row("not-a-public-hash");
        bad["cost_usd"] = json!(1);
        let out = summarize("t", vec![bad]);
        assert!(!out.to_string().contains("not-a-public-hash"));
        assert_eq!(out["phases"]["R1"]["request_conflict"], true);
        assert!(out["totals"]["cost_usd"].is_null());
    }

    #[test]
    fn response_identity_is_independent_of_host_run() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE call_record(response_id TEXT PRIMARY KEY);CREATE TABLE attempt(body);CREATE TABLE object(hash PRIMARY KEY,content);").unwrap();
        let route = json!({"model":"model","family":"fam"});
        let mut run = json!({"harness":"pi","transport":"paired-v1","requested_model":"model","declared_family":"fam","run_id":"a","meter":{"model":"model","requests":["a".repeat(64)]}});
        for id in ["a", "b"] {
            db.execute(
                "INSERT INTO call_record VALUES(?)",
                [hash(&json!(id)).unwrap()],
            )
            .unwrap();
        }
        register_pi_response(&db, &run, &route).unwrap();
        let key = store(&db, &run).unwrap();
        db.execute(
            "INSERT INTO attempt VALUES(?)",
            [json!({"R1":{"evidence":key}}).to_string()],
        )
        .unwrap();
        db.execute_batch("DROP TABLE pi_response").unwrap();
        run["run_id"] = json!("b");
        assert_eq!(
            register_pi_response(&db, &run, &route).unwrap_err().code(),
            "PI_RESPONSE_REUSED"
        );
        run["meter"]["model"] = json!("different");
        assert_eq!(
            register_pi_response(&db, &run, &route).unwrap_err().code(),
            "PI_RECEIPT"
        );
    }
}
