//! Dispatch a coordinated revision one signed family at a time. The next
//! entry is pinned in the predecessor's immutable revision, not inferred
//! from whichever open card is visible after a restart.
use super::*;

impl Workflow {
    pub(super) fn related_order(&self, groups: &Value) -> Checked<Value> {
        let groups = groups.as_object().ok_or(CHANGED)?;
        if groups.is_empty() {
            return Ok(json!([]));
        }
        let mut query = self.db.prepare(
            "SELECT card FROM board_link WHERE pane=card AND card GLOB 'local_*' ORDER BY rowid",
        )?;
        let mut order = vec![];
        for card in query.query_map([], |r| r.get::<_, String>(0))? {
            let card = card?;
            if groups.contains_key(&card) {
                order.push(card);
            }
        }
        ensure(order.len() == groups.len(), "WRONG_CARD")?;
        Ok(json!(order))
    }

    // Called in the same transaction as the new terminal owner signature,
    // after seal readback. Replay of an old signature never dispatches work.
    pub(super) fn release_successor(&self, root: &str, now: i64) -> Checked<()> {
        let source = object(&self.db, &self.version(root)?)?;
        let Some(key) = source.get("family_revision") else {
            return Ok(());
        };
        let record = object(&self.db, text(key)?)?;
        let next = &record["next_group"];
        if next.is_null() {
            return Ok(());
        }
        self.active(root)?;
        let task = text(&next["root"])?;
        self.split_owner("local", task)?;
        let version = self.version(task)?;
        let head = self.head(task)?;
        ensure(
            record["before"]["parent"]["task"] == root
                && record["scope"] == self.scope
                && next["version"] == version
                && next["generation"] == head.generation
                && head.gate == 1
                && head.state == "WORK"
                && object(&self.db, &version)?["family_revision"] == next["revision"],
            "STALE_PARENT",
        )?;
        let waiting = object(&self.db, text(&next["revision"])?)?;
        let card = text(&waiting["target"])?;
        ensure(
            waiting["before"]["parent"]["task"] == task
                && waiting["scope"] == self.scope
                && waiting["request"] == record["request"]
                && waiting["root"] == record["root"]
                && waiting["binding"] == record["binding"]
                && waiting["impact"]["binding"].is_string()
                && waiting["impact"]["binding"] == record["related"][1][card]
                && self
                    .db
                    .prepare("SELECT 1 FROM board_link WHERE task=? AND card=? AND pane=card")?
                    .exists(params![task, card])?,
            "STALE_PARENT",
        )?;
        let n = self.db.execute(
            "UPDATE task SET paused=NULL WHERE id=? AND paused='WAIT_RELATED' AND version=?",
            params![task, version],
        )?;
        ensure(n == 1, "STALE_PARENT")?;
        self.event(task, now, "RELATED_REVIEW_READY")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn open(db: Connection) -> Checked<Workflow> {
        Workflow::open(
            db,
            json!({"scope":"offline/g1","actors":["local"]}),
            json!({"transport":"paired-v1","worker":{"binary":"","harness":"codex"},
                "reviewer":{"binary":"","harness":"pi"}}),
            "fixture",
        )
    }

    fn restart(flow: Workflow) -> Checked<Workflow> {
        let mut target = Connection::open("")?;
        rusqlite::backup::Backup::new(&flow.db, &mut target)?.run_to_completion(
            32,
            std::time::Duration::from_millis(1),
            None,
        )?;
        drop(flow);
        open(target)
    }

    // This tests the queue transition in isolation. The paired CLI journey
    // exercises the owner signature that invokes it, including both reviews.
    #[test]
    fn held_reviews_survive_restore_and_reject_early_claims() -> Checked<()> {
        let flow = open(Connection::open_in_memory()?)?;
        flow.bind_board("test")?;
        let mut ids = vec![];
        for name in ["local_source", "local_later", "local_last"] {
            let v = flow.create(
                "local",
                name,
                "sample",
                name,
                &json!({"entries":{"A":"example"}}),
                0,
            )?;
            let id = text(&v["task_id"])?;
            flow.db.execute(
                "INSERT INTO board_link(card,pane,task,original) VALUES(?,?,?,'sample')",
                params![name, name, id],
            )?;
            ids.push(id.to_owned());
        }
        let (first, second, third) = (&ids[0], &ids[1], &ids[2]);
        let mut next = Value::Null;
        flow.write(||{
            for (task,card) in [(third,"local_last"),(second,"local_later"),(first,"local_source")]{
                let key=store(&flow.db,&json!({"scope":flow.scope,"request":"test","root":first,
                    "target":card,"before":{"parent":{"task":task}},"binding":"batch",
                    "related":["local_source",{"local_later":"two","local_last":"three"}],
                    "impact":{"binding":if task==third {"three"}else{"two"}},"next_group":next}))?;
                let input=json!({"entries":{"A":"example"},"family_revision":key});
                flow.replace_input(task,1,&input,1,task!=first)?;
                next=json!({"root":task,"revision":key,"generation":flow.head(task)?.generation,"version":flow.version(task)?});
            }
            Ok(())
        })?;
        let flow = restart(flow)?;
        for task in [second, third] {
            let st = flow.status("local", task)?;
            assert_eq!(st["action"], "WAIT_FOR_FAMILY_APPROVAL");
            assert_eq!(flow.issue(task, 3, 10), Err(Failure("PAUSED")));
            assert_eq!(
                crate::lease::claim_in(&flow.db, &flow.fingerprint, task, 3, 13),
                Err(Failure("NO_ACTION"))
            );
            assert_eq!(
                flow.retry(
                    task,
                    st["generation"].as_i64().unwrap(),
                    st["rev"].as_i64().unwrap(),
                    3
                ),
                Err(Failure("NOT_BLOCKED"))
            );
        }
        assert_eq!(
            flow.write(|| flow.release_successor(second, 4)),
            Err(Failure("PAUSED"))
        );
        let fault: Checked<()> = flow.write(|| {
            flow.release_successor(first, 5)?;
            Err(Failure("INJECTED"))
        });
        assert_eq!(fault, Err(Failure("INJECTED")));
        assert_eq!(flow.issue(second, 6, 10), Err(Failure("PAUSED")));
        flow.write(|| flow.release_successor(first, 7))?;
        assert_eq!(
            flow.write(|| flow.release_successor(first, 8)),
            Err(Failure("STALE_PARENT"))
        );
        let flow = restart(flow)?;
        assert_eq!(flow.status("local", second)?["state"], "WORK");
        assert_eq!(flow.issue(third, 9, 10), Err(Failure("PAUSED")));
        flow.write(|| flow.release_successor(second, 10))?;
        let flow = restart(flow)?;
        assert_eq!(flow.issue(third, 11, 10)?["lease"]["fence"], 1);
        let count: i64 = flow.db.query_row(
            "SELECT count(*) FROM event e JOIN outbox o ON o.event=e.seq
          WHERE e.detail='RELATED_REVIEW_READY'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(count, 2);
        Ok(())
    }
}
