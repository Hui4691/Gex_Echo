//! The source work of a reviewer restart has never been approved. Require
//! the exact retired generation as well as the mapping from the old head.
use super::*;

impl Workflow {
    pub(in crate::workflow) fn verify_reuse(
        &self,
        task: &str,
        current: &Attempt,
        prior: i64,
    ) -> Checked<bool> {
        let signed: Option<String> = self
            .db
            .query_row(
                "SELECT body FROM attempt WHERE task=? AND gen=? AND gate=? AND packet IS NOT NULL",
                params![task, prior, current.gate],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = signed {
            ensure(parse(&raw)?["W"] == current.body["W"], "CHANGED")?;
            return Ok(true);
        }
        if self.db.table_exists(Some("temp"), "pinned_restart")? {
            ensure(self.db.prepare("SELECT 1 FROM temp.pinned_restart p JOIN main.reviewer_restart r USING(task,old_gen,old_seal,new_gen) WHERE p.task=? AND p.new_gen=?")?.exists(params![task,current.generation])?, "CHANGED")?;
            check_restart(&self.db, task, current, prior)?;
            return Ok(false);
        }
        ensure(
            self.scope == "offline/review"
                && self.db.path() == Some("")
                && self.routes["reviewer"]["fixture"] == true
                && self.routes["reviewer"]["harness"] == "pi"
                && self.db.table_exists(Some("main"), "reviewer_restart")?,
            "CHANGED",
        )?;
        check_restart(&self.db, task, current, prior)?;
        Ok(false)
    }
}

fn check_restart(db: &Connection, task: &str, current: &Attempt, prior: i64) -> Checked<()> {
    let row: Option<(String, String, String, i64)> = db
        .query_row(
            "SELECT w.body,w.seal,h.body,h.gen FROM main.reviewer_restart r
         JOIN main.attempt h ON h.task=r.task AND h.gen=r.old_gen AND h.seal=r.old_seal
         JOIN main.attempt w ON w.task=r.task AND w.gen=? AND w.gate=?
         WHERE r.task=? AND r.new_gen=? AND w.gen<=h.gen AND h.gen<r.new_gen
           AND h.head=0 AND h.valid=0 AND h.packet IS NULL
           AND h.state IN ('PLAN','REVIEW','HUMAN')
           AND w.head=0 AND w.valid=0 AND w.packet IS NULL",
            params![prior, current.gate, task, current.generation],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (work, seal, head, former) = row.ok_or(CHANGED)?;
    let original = parse(&work)?;
    if former != prior {
        let parent = parse(&head)?;
        ensure(
            parent["parents"][usize::from(current.gate) - 1] == seal,
            "CHANGED",
        )?;
    }
    for k in ["W", "proof_W", "base", "input", "parents"] {
        ensure(
            original.get(k).is_some() && original[k] == current.body[k],
            "CHANGED",
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_needs_exact_retired_work_and_mapping() -> Checked<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch("CREATE TABLE reviewer_restart(task,old_gen,old_seal,new_gen);
            CREATE TABLE attempt(task,gen,gate,body,seal,head,valid,packet,state);
            INSERT INTO reviewer_restart VALUES('t',3,'h',4);
            INSERT INTO attempt VALUES('t',3,3,'{\"parents\":[\"g1\",\"w\"]}','h',0,0,NULL,'HUMAN');")?;
        let body = json!({"W":{"candidate":"draft"},"proof_W":"trace","base":{},"input":"need","parents":["g1"]});
        db.execute(
            "INSERT INTO attempt VALUES('t',2,2,?,'w',0,0,NULL,'BUNDLED')",
            [wire(&body)?],
        )?;
        let mut a = Attempt {
            gate: 2,
            generation: 4,
            state: "HUMAN".into(),
            retries: 0,
            body: body.clone(),
            seal: "current".into(),
            rev: 1,
            packet: None,
        };
        check_restart(&db, "t", &a, 2)?;
        for k in ["W", "proof_W", "base", "input", "parents"] {
            a.body[k] = json!("other");
            assert_eq!(check_restart(&db, "t", &a, 2), Err(CHANGED));
            a.body = body.clone();
        }
        for sql in [
            "DELETE FROM reviewer_restart",
            "UPDATE reviewer_restart SET new_gen=5",
            "UPDATE reviewer_restart SET old_seal='stale'",
            "UPDATE attempt SET seal='unrelated' WHERE gen=2",
            "UPDATE attempt SET valid=1 WHERE gen=2",
            "UPDATE attempt SET gate=1 WHERE gen=2",
        ] {
            let tx = db.unchecked_transaction()?;
            assert_eq!(tx.execute(sql, [])?, 1);
            assert_eq!(check_restart(&tx, "t", &a, 2), Err(CHANGED));
            tx.rollback()?;
        }
        Ok(())
    }
}
