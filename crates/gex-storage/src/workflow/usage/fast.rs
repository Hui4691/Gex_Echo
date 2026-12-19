//! Commit the F2 receipts with the outcome, including scope stops and vetoes.
use super::*;

fn identity(task: &str, generation: i64, phase: &str, key: &str) -> Checked<String> {
    hash(&json!(["fast-meter-v1", task, generation, phase, key]))
}

pub(in crate::workflow) fn record(
    flow: &Workflow,
    task: &str,
    a: &mut Attempt,
    runs: &[Value],
) -> Checked<()> {
    if runs.is_empty() {
        return Ok(());
    }
    ensure(
        a.body.get("fast_meter").is_none() && runs.len() <= 3,
        "BAD_CHAIN",
    )?;
    let mut keys = Vec::new();
    for run in runs {
        let phase = text(&run["phase"])?;
        let key = store(&flow.db, run)?;
        let id = identity(task, a.generation, phase, &key)?;
        flow.db.execute("INSERT INTO invocation(id,task,gen,phase,fence,context,manifest) VALUES(?,?,?,?,1,?,?)",params![id,task,a.generation,format!("fast-{phase}"),id,key])?;
        let n=flow.db.execute("INSERT OR IGNORE INTO call_record(response_id,constraint_hash,execution) VALUES(?,?,?)",params![hash(&run["run_id"])?,key,id])?;
        ensure(n == 1, "RESPONSE_REUSED")?;
        if phase != "W" {
            register_pi_response(&flow.db, run, &flow.routes["reviewer"])?;
        }
        keys.push(key);
    }
    a.body["fast_meter"] = json!(keys);
    Ok(())
}

pub(in crate::workflow) fn read(
    db: &Connection,
    task: &str,
    generation: i64,
    keys: &Value,
    settled: &mut BTreeSet<String>,
    calls: &mut Vec<Value>,
) -> Checked<()> {
    let keys = digests(keys).ok_or(Failure("BAD_CHAIN"))?;
    ensure(keys.len() <= 3, "BAD_CHAIN")?;
    for (phase, k) in ["R1", "W", "R2"].into_iter().zip(keys) {
        let key = text(k)?;
        let run = object(db, key)?;
        let id = identity(task, generation, phase, key)?;
        let linked:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM invocation i JOIN call_record c ON i.id=c.execution WHERE i.id=? AND i.task=? AND i.gen=? AND i.phase=? AND i.context=i.id AND i.manifest=? AND c.response_id=? AND c.constraint_hash=?)",params![id,task,generation,format!("fast-{phase}"),key,hash(&run["run_id"])?,key],|r|r.get(0))?;
        ensure(
            linked && run["phase"] == phase && settled.insert(id),
            "BAD_CHAIN",
        )?;
        let mut call = json!({"gate":"F2","gen":generation,"phase":phase,"round":1,"client":run["harness"],"elapsed_ms":run["elapsed_ms"]});
        project_meter(&mut call, &run);
        calls.push(call);
    }
    Ok(())
}
