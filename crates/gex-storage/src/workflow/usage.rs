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
            gates[format!("G{gate}")] = totals(&selected);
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
        assert!(report(&db, "unknown").is_err());
    }
}
