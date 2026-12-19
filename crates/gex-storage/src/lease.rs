//! The migration harness calls this transaction on isolated fixtures only.
//! A lease grants a worker time to run, never approval or workflow advancement.
use crate::{Checked, Failure, validate};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

pub fn claim(
    db: &mut Connection,
    scope: &str,
    routes: &str,
    task: &str,
    now: i64,
    ttl: i64,
) -> Result<Value, String> {
    acquire(db, scope, routes, task, now, ttl).map_err(|e| e.0.to_owned())
}

fn acquire(
    db: &mut Connection,
    scope: &str,
    routes: &str,
    task: &str,
    now: i64,
    ttl: i64,
) -> Checked<Value> {
    let deadline = now
        .checked_add(ttl)
        .filter(|&d| d > now)
        .ok_or(Failure("NO_ACTION"))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let matched: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM deployment WHERE singleton=1 AND scope=? AND routes=?)",
        params![scope, routes],
        |r| r.get(0),
    )?;
    if !matched {
        return Err(Failure("WRONG_DEPLOYMENT"));
    }
    // Validate under the writer lock so no other worker can change the snapshot.
    validate(&tx)?;
    let result = claim_in(&tx, routes, task, now, deadline)?;
    tx.commit()?;
    Ok(result)
}

pub(crate) fn claim_in(
    tx: &Connection,
    routes: &str,
    task: &str,
    now: i64,
    deadline: i64,
) -> Checked<Value> {
    let (generation, state, seal, gate): (i64, String, String, u8) = tx
        .query_row(
            "SELECT a.gen,coalesce(t.paused,a.state),a.seal,a.gate
         FROM attempt a JOIN task t ON a.task=t.id
         WHERE a.task=? AND a.head=1 AND t.paused IS NULL",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
        .ok_or(Failure("NO_ACTION"))?;
    let joint = crate::workflow::portfolio::check_dispatch(tx, task, gate)?;
    let phase = gex_core::workflow::Phase::for_state(&state)
        .ok_or(Failure("NO_ACTION"))?
        .id();
    let fence: i64 = tx
        .query_row(
            "UPDATE job SET deadline=?,fence=fence+1
         WHERE task=? AND gen=? AND phase=? AND status='OPEN' AND deadline<=?
         RETURNING fence",
            params![deadline, task, generation, phase, now],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(Failure("NO_ACTION"))?;
    let mut lease = json!({"task":task,"gen":generation,"phase":phase,"fence":fence,
        "context":seal,"routes_hash":routes});
    if !joint.is_null() {
        lease["joint"] = joint;
    }
    Ok(lease)
}
