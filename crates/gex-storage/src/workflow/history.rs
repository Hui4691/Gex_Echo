//! Local post-close evidence reads must neither recover jobs nor initialize a deployment.
use super::*;
use rusqlite::OpenFlags;
use std::path::Path;

pub enum History<'a> {
    Tasks,
    Reads(&'a str),
    Usage(&'a str),
    Closed(&'a str),
}

pub fn history(path: &Path, scope: &str, query: History<'_>) -> Checked<Value> {
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    Workflow::restore_manifest(&db, scope)?;
    db.execute_batch("PRAGMA query_only=ON")?;
    let tx = db.transaction()?;
    ensure(
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM deployment WHERE scope=?)",
            [scope],
            |r| r.get(0),
        )?,
        "WRONG_PROJECT",
    )?;
    validate(&tx)?;
    let mut items = vec![];
    match query {
        History::Tasks => {
            let mut stmt=tx.prepare("SELECT a.task,b.external_id,a.state,count(CASE WHEN c.action='RETURN' THEN 1 END) AS owner_returns
            FROM attempt a JOIN binding b ON b.task=a.task LEFT JOIN (challenge c JOIN decision d USING(nonce)) ON c.task=a.task
            WHERE a.head=1 AND b.actor='local' GROUP BY a.task ORDER BY owner_returns DESC,a.rowid DESC")?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                items.push(json!({"task":r.get::<_,String>(0)?,"card":r.get::<_,String>(1)?,"state":r.get::<_,String>(2)?,"owner_returns":r.get::<_,i64>(3)?}));
            }
        }
        History::Usage(task) => return super::usage::report(&tx, task),
        History::Reads(task) => {
            let mut stmt =
                tx.prepare("SELECT gen,gate,body FROM attempt WHERE task=? ORDER BY gen")?;
            let mut rows = stmt.query([task])?;
            while let Some(r) = rows.next()? {
                let body = parse(&r.get::<_, String>(2)?)?;
                for phase in ["W", "R1", "R2"] {
                    if let Some(key) = body[phase]["evidence"].as_str() {
                        let receipt = object(&tx, key)?;
                        items.push(json!({"gen":r.get::<_,i64>(0)?,"gate":r.get::<_,u8>(1)?,"phase":phase,"usage":receipt.get("usage").cloned().unwrap_or(json!({}))}));
                    }
                }
            }
        }
        History::Closed(task) => {
            let (version,packet,seal):(String,String,String)=tx.query_row(
                "SELECT t.version,a.packet,a.seal FROM task t JOIN attempt a ON t.id=a.task JOIN decision d ON d.packet=a.packet
                 WHERE t.id=? AND a.head=1 AND a.valid=1 AND a.state='CLOSED' AND a.gate=4 AND t.paused IS NULL",
                [task],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or(Failure("CLOSED_TASK_REQUIRED"))?;
            object(&tx, &version)?;
            return Ok(
                json!({"project":scope,"task":task,"version":version,"packet":packet,"seal":seal}),
            );
        }
    }
    Ok(Value::Array(items))
}
