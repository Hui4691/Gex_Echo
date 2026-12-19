use super::*;

pub(in crate::workflow) fn register_pi_response(
    db: &Connection,
    run: &Value,
    route: &Value,
) -> Checked<()> {
    ensure(
        run["transport"] == "paired-v1"
            && run["harness"] == "pi"
            && run["requested_model"] == route["model"]
            && run["meter"]["model"] == route["model"]
            && run["declared_family"] == route["family"],
        "PI_RECEIPT",
    )?;
    let ids = digests(&run["meter"]["requests"]).ok_or(Failure("PI_RECEIPT"))?;
    if run.get("tools").is_some() {
        let count = validate_journal(run, route, "PI_RECEIPT")?;
        ensure(
            matches!(run["phase"].as_str(), Some("R1" | "R2"))
                && gex_core::pi_turns_match(&run["meter"], count),
            "PI_RECEIPT",
        )?;
    } else {
        ensure(
            ids.len() == 1
                && run["meter"].get("tool_counts").is_none()
                && run["meter"].get("tools").is_none_or(|n| n == 0),
            "PI_RECEIPT",
        )?;
    }
    // In the same immediate transaction as call_record. Never count an
    // auxiliary identity as another client execution.
    prepare_index(db)?;
    let key = hash(&run["run_id"])?;
    for id in ids {
        let inserted = db.execute(
            "INSERT INTO pi_response(digest,run) VALUES(?,?) ON CONFLICT(digest) DO NOTHING",
            params![text(id)?, key],
        )?;
        ensure(inserted == 1, "PI_RESPONSE_REUSED")?;
    }
    Ok(())
}

pub(in crate::workflow) fn validate_journal(
    run: &Value,
    route: &Value,
    reason: &'static str,
) -> Checked<usize> {
    let log = &run["tools"];
    let events = log.as_array().ok_or(Failure(reason))?;
    let terminal = hash(&run["terminal"])?;
    ensure(
        route["investigation"] == "g1-mcp-v1"
            && digests(&json!([run["candidate_hash"], run["terminal"]["receipt"]])).is_some()
            && run["terminal"].as_object().is_some_and(|v| v.len() == 1)
            && (1..=14).contains(&events.len())
            && events.iter().all(|e| {
                matches!(
                    e["tool"].as_str(),
                    Some(
                        "search_code"
                            | "search_knowledge"
                            | "read_skill"
                            | "read_source"
                            | "submit_gate"
                    )
                )
            })
            && run["meter"]["tools"] == events.len()
            && events.last().is_some_and(|e| {
                e["tool"] == "submit_gate"
                    && e["result"].is_string()
                    && e["result"] == terminal
                    && e["error"].is_null()
            }),
        reason,
    )?;
    Ok(events.len())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_journal_requires_every_response_and_one_matching_terminal() -> Checked<()> {
        let mut db = Connection::open_in_memory()?;
        db.execute_batch(
            "CREATE TABLE call_record(response_id TEXT PRIMARY KEY);CREATE TABLE attempt(body);",
        )?;
        for run in ["former", "next"] {
            db.execute("INSERT INTO call_record VALUES(?)", [hash(&json!(run))?])?;
        }
        let mut route = json!({"model":"m","family":"f"});
        let terminal = json!({"receipt":"e".repeat(64)});
        let run = json!({"phase":"R1","harness":"pi","transport":"paired-v1","requested_model":"m",
            "declared_family":"f","run_id":"former","candidate_hash":"a".repeat(64),
            "meter":{"model":"m","tools":2,"requests":["a".repeat(64),"b".repeat(64),"c".repeat(64)]},
            "tools":[{"tool":"read_source"},{"tool":"submit_gate","result":hash(&terminal)?}],"terminal":terminal});
        assert_eq!(
            register_pi_response(&db, &run, &route),
            Err(Failure("PI_RECEIPT"))
        );
        route["investigation"] = json!("g1-mcp-v1");
        for (path, bad) in [
            ("/meter/tools", json!(1)),
            ("/meter/requests", json!(["a".repeat(64)])),
            ("/phase", json!("W")),
            ("/candidate_hash", json!("wrong")),
            ("/terminal/receipt", json!("f".repeat(64))),
            ("/tools/0/tool", json!("write")),
            ("/tools/1/tool", json!("read_skill")),
            ("/tools/1/result", Value::Null),
        ] {
            let mut wrong = run.clone();
            *wrong.pointer_mut(path).unwrap() = bad;
            assert_eq!(
                register_pi_response(&db, &wrong, &route),
                Err(Failure("PI_RECEIPT")),
                "{path}"
            );
        }
        register_pi_response(&db, &run, &route)?;
        let mut replay = run;
        replay["run_id"] = json!("next");
        replay["meter"]["requests"] = json!(["d".repeat(64), "e".repeat(64), "b".repeat(64)]);
        {
            let tx = db.transaction()?;
            assert_eq!(
                register_pi_response(&tx, &replay, &route),
                Err(Failure("PI_RESPONSE_REUSED"))
            );
        }
        assert_eq!(
            db.query_row("SELECT count(*) FROM pi_response", [], |r| r
                .get::<_, i64>(0))?,
            3
        );
        Ok(())
    }
}
