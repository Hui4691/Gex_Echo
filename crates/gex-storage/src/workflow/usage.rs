//! Read the existing content-addressed receipts without changing the ledger.
//! Summing a partial column would make incomplete reports look artificially cheap.
use super::*;

fn totals(rows: &[&Value]) -> Value {
    let mut out = json!({"calls":rows.len()});
    for name in [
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
        out[name] = json!(
            rows.iter()
                .try_fold(0u64, |sum, r| sum.checked_add(r[name].as_u64()?))
        );
    }
    out["cost_usd"] = json!(
        rows.iter()
            .try_fold(0., |sum, r| Some(sum + r["cost_usd"].as_f64()?))
    );
    out
}

fn summarize(task: &str, rows: Vec<Value>) -> Value {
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
    json!({"task":task,"totals":totals(&all),"gates":gates,"calls":rows})
}

pub(super) fn report(db: &Connection, task: &str) -> Checked<Value> {
    let mut stmt =
        db.prepare("SELECT gen,gate,retries,body FROM attempt WHERE task=? ORDER BY gen")?;
    let mut rows = stmt.query([task])?;
    let mut calls = vec![];
    let mut seen = BTreeSet::new();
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
            let previous = receipt["previous"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            for (idx, run) in previous.iter().chain([&receipt]).enumerate() {
                let mut call = json!({"gate":row.get::<_,u8>(1)?,"gen":row.get::<_,i64>(0)?,
                    "retry":row.get::<_,i64>(2)?,"phase":phase,"round":idx+1,
                    "client":run["harness"],"elapsed_ms":run["elapsed_ms"],
                    "outcome":body[phase]["verdict"]});
                for field in [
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
    Ok(summarize(task, calls))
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
}
