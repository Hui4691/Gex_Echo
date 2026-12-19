//! Rehearse a separately confirmed split on a verified database copy. These
//! reservations are never jobs, bindings, challenges or approval packets.
use super::*;
use gex_core::{
    checks::{ident, text},
    workflow::portfolio,
};

impl Shadow {
    /// The caller supplies the authenticated actor and an independently
    /// confirmed selection. Refuse late work even for an idempotent replay.
    pub fn reserve_split(
        &mut self,
        actor: &str,
        parent: &Value,
        children: &Value,
        confirmation: &Value,
    ) -> Checked<Value> {
        ident(&json!(actor)).map_err(Failure)?;
        let root = ident(&parent["task"]).map_err(Failure)?;
        let generation = parent["generation"].as_i64().ok_or(INVALID)?;
        let source = text(&parent["version"]).map_err(Failure)?;
        let packet = text(&parent["packet"]).map_err(Failure)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !tx
            .prepare("SELECT 1 FROM binding b JOIN task t ON t.id=b.task
                WHERE b.actor=? AND b.task=? AND json_type(t.config,'$.actors')='array'
                AND EXISTS(SELECT 1 FROM json_each(t.config,'$.actors') a WHERE a.type='text' AND a.value=b.actor)")?
            .exists(params![actor, root])?
        {
            return Err(Failure("NOT_AVAILABLE"));
        }
        let allowed=tx.prepare("SELECT 1 FROM task t
          JOIN attempt a ON a.task=t.id AND a.gate=1 AND a.valid=1 AND a.state='APPROVED'
          JOIN challenge c ON c.task=t.id AND c.gen=a.gen AND c.packet=a.packet AND c.action='APPROVE'
          JOIN decision d ON d.nonce=c.nonce AND d.packet=c.packet
          JOIN attempt b ON b.task=t.id AND b.gate=2 AND b.head=1 AND b.state='WORK' AND b.retries=0
          JOIN job j ON j.task=b.task AND j.gen=b.gen AND j.status='OPEN' AND j.phase='W' AND j.fence=0
          WHERE t.id=? AND a.gen=? AND t.version=? AND a.packet=? AND t.paused IS NULL
            AND json_extract(a.body,'$.workflow')='v2' AND json_extract(a.body,'$.W.candidate')=?
            AND NOT EXISTS(SELECT 1 FROM invocation i WHERE i.task=b.task AND i.gen=b.gen)")?
            .exists(params![root,generation,source,packet,text(&parent["candidate"]).map_err(Failure)?])?;
        if !allowed {
            return Err(Failure("STALE_PARENT"));
        }
        if confirmation["actor"] != actor {
            return Err(Failure("SPLIT_NOT_CONFIRMED"));
        }
        let request = ident(&confirmation["request"]).map_err(Failure)?;
        let scope = portfolio::split(parent, children, confirmation).map_err(Failure)?;
        let seal = text(&scope["selection"]).map_err(Failure)?;
        let prior: Option<String> = tx
            .query_row(
                "SELECT selection FROM split_reservation
            WHERE (root=? AND gen=?) OR (actor=? AND request=?)",
                params![root, generation, actor, request],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(previous) = prior {
            if previous != seal {
                return Err(Failure("SPLIT_CONFLICT"));
            }
        } else {
            tx.execute(
                "INSERT INTO split_reservation VALUES(?,?,?,?,?,?)",
                params![root, generation, actor, request, seal, scope.to_string()],
            )?;
            for (id, child) in scope["children"].as_object().ok_or(INVALID)? {
                if tx.prepare("SELECT 1 FROM task WHERE id=?1 UNION ALL SELECT 1 FROM split_child WHERE id=?1")?.exists([id])?{
                    return Err(Failure("DUPLICATE_CHILD"))
                }
                tx.execute(
                    "INSERT INTO split_child VALUES(?,?,?)",
                    params![id, seal, child["start"].as_i64().ok_or(INVALID)?],
                )?;
            }
        }
        tx.commit()?;
        Ok(scope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> (Shadow, Value, Value) {
        let db = super::super::tests::fixture();
        db.db
            .execute_batch(
                r#"INSERT INTO binding VALUES('local','card','book');
    UPDATE task SET config='{"actors":["local"]}';
    UPDATE attempt SET body='{"workflow":"v2","W":{"candidate":"g1"}}' WHERE gen=1;
    UPDATE attempt SET state='WORK',packet=NULL WHERE gen=2;
    DELETE FROM decision WHERE packet='pb';
    DELETE FROM challenge WHERE packet='pb';
    INSERT INTO job(task,gen,phase) VALUES('book',2,'W');"#,
            )
            .unwrap();
        let rule =
            json!({"id":"R1","version":"1","status":"active","applies_to":["alpha","omega"]});
        let goal = json!({"goal":"1","scope":"2","direction":"3","evidence":"4","acceptance":"5"});
        let parent = json!({"gate":1,"state":"APPROVED","task":"book","generation":1,"packet":"pa",
     "candidate":"g1","version":"v","decisions":[rule],"coverage":{"alpha":goal}});
        let mut children = json!([]);
        for (id, requires) in [("alpha", json!([])), ("omega", json!(["alpha"]))] {
            let mut c = goal.clone();
            c.as_object_mut().unwrap().extend(json!({"id":id,"result":id,"owner":"team","success":"ok","track":"standard","independent":true,
       "requires":requires,"inherits":[{"id":"R1","version":"1","digest":digest(&rule).unwrap()}]}).as_object().unwrap().clone());
            children.as_array_mut().unwrap().push(c);
        }
        (db, parent, children)
    }
    fn confirm(p: &Value, c: &Value) -> Value {
        json!({"actor":"local","request":"request1","action":"SPLIT","parent":digest(p).unwrap(),"children":digest(c).unwrap()})
    }
    fn count(db: &Shadow, table: &str) -> i64 {
        db.db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
    #[test]
    fn binding_alone_cannot_authorize_a_removed_actor() {
        let (mut db, p, c) = setup();
        db.db.execute("UPDATE task SET config='{}'", []).unwrap();
        assert_eq!(
            db.reserve_split("local", &p, &c, &confirm(&p, &c)),
            Err(Failure("NOT_AVAILABLE"))
        );
        assert_eq!(count(&db, "split_child"), 0);
    }

    #[test]
    fn owner_split_is_idempotent_and_checks_liveness_before_replay() {
        let (mut db, p, c) = setup();
        let a = confirm(&p, &c);
        let mut wrong = a.clone();
        wrong["actor"] = json!("other");
        assert_eq!(
            db.reserve_split("local", &p, &c, &wrong),
            Err(Failure("SPLIT_NOT_CONFIRMED"))
        );
        assert_eq!(
            db.reserve_split("unknown", &p, &c, &a),
            Err(Failure("NOT_AVAILABLE"))
        );
        let v = db.reserve_split("local", &p, &c, &a).unwrap();
        assert_eq!(v["children"]["alpha"]["start"], 2);
        assert_eq!(v["children"]["omega"]["start"], 1);
        assert_eq!(db.reserve_split("local", &p, &c, &a).unwrap(), v);
        let mut changed = c.clone();
        changed[1]["owner"] = json!("other");
        assert_eq!(
            db.reserve_split("local", &p, &changed, &a),
            Err(Failure("SPLIT_NOT_CONFIRMED"))
        );
        assert_eq!(
            db.reserve_split("local", &p, &changed, &confirm(&p, &changed)),
            Err(Failure("SPLIT_CONFLICT"))
        );
        assert_eq!(count(&db, "split_child"), 2);
        for table in ["task", "decision", "job", "split_reservation"] {
            assert_eq!(count(&db, table), 1)
        }
        assert!(db.db.execute("DELETE FROM split_child", []).is_err());
        db.db.execute("DELETE FROM binding", []).unwrap();
        assert_eq!(
            db.reserve_split("local", &p, &c, &a),
            Err(Failure("NOT_AVAILABLE"))
        );
    }
    #[test]
    fn late_or_invalid_parent_cannot_reserve_children() {
        for mutation in [
            "UPDATE job SET fence=1",
            "UPDATE attempt SET valid=0 WHERE gen=1",
            "UPDATE attempt SET retries=1 WHERE gen=2",
            "UPDATE task SET version='changed'",
            "UPDATE task SET paused='BLOCKED_RUNTIME'",
            "UPDATE challenge SET action='RETURN'",
            "UPDATE attempt SET packet='old' WHERE gen=1",
            "UPDATE attempt SET body='{}' WHERE gen=1",
            "INSERT INTO invocation VALUES('x','book',2,'W',1,'ctx','manifest',NULL)",
        ] {
            let (mut db, p, c) = setup();
            db.db.execute_batch(mutation).unwrap();
            assert_eq!(
                db.reserve_split("local", &p, &c, &confirm(&p, &c)),
                Err(Failure("STALE_PARENT")),
                "{mutation}"
            );
            assert_eq!(count(&db, "split_reservation"), 0);
        }
    }
    #[test]
    fn second_child_collision_rolls_back_the_entire_request() {
        let (mut db, p, c) = setup();
        db.db
            .execute_batch("INSERT INTO task VALUES('omega','local','v','p',NULL,'{}',0)")
            .unwrap();
        assert_eq!(
            db.reserve_split("local", &p, &c, &confirm(&p, &c)),
            Err(Failure("DUPLICATE_CHILD"))
        );
        assert_eq!(count(&db, "split_reservation"), 0);
        assert_eq!(count(&db, "split_child"), 0);
    }
}
