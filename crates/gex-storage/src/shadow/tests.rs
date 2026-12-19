use super::*;
use Effective::*;
pub(super) fn fixture() -> Shadow {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    db.execute_batch(include_str!("../../../../gex_echo/schema.sql"))
        .unwrap();
    db.execute_batch(include_str!("../../../../gex_echo/flow.sql"))
        .unwrap();
    db.execute_batch("INSERT INTO task VALUES('book','local','v','p',NULL,'{}',0);
    INSERT INTO attempt VALUES('book',1,1,'APPROVED',0,0,1,'{}','s','pa',1),('book',2,2,'APPROVED',0,1,1,'{}','s','pb',2);
    INSERT INTO challenge VALUES('na','book',1,1,99,'pa','APPROVE','[]',''),('nb','book',2,2,99,'pb','APPROVE','[]','');
    INSERT INTO decision VALUES('a','na','pa'),('b','nb','pb');
    INSERT INTO memory VALUES(1,'book',1,'D1','A'),(2,'book',2,'D1','B');
    INSERT INTO memory_identity VALUES(1,'slot',NULL),(2,'slot',1);").unwrap();
    Shadow::init(db).unwrap()
}
fn schedule<'a>(
    request: &'a str,
    expected: Option<i64>,
    starts: &'a [(i64, Option<i64>)],
) -> Schedule<'a> {
    Schedule {
        request,
        expected,
        starts,
        key: "slot",
        owner_packet: "pb",
        reason: "approved",
        at: 10,
    }
}

#[test]
fn historical_order_correction_revocation_and_restore() {
    let mut db = fixture();
    let permit = BTreeSet::from(["slot".to_string()]);
    assert_eq!(db.select("slot", 0, 10, &permit), Ok(Unknown));
    let a = db.simulate(&schedule("a", None, &[(1, Some(1))])).unwrap();
    let b = db
        .simulate(&schedule("b", Some(a), &[(1, Some(1)), (20, Some(2))]))
        .unwrap();
    assert_eq!(db.latest("slot"), Ok(Some(2)));
    assert_eq!(db.select("slot", b, 0, &permit), Ok(BeforeCoverage));
    assert_eq!(db.select("slot", b, 15, &permit), Ok(Active(1)));
    assert_eq!(db.select("slot", b, 20, &permit), Ok(Active(2)));
    db.freeze("book", 1, 19, "UTC:seconds", &permit).unwrap();
    assert!(
        db.db
            .execute("UPDATE basis_pin SET zone='changed'", [])
            .is_err()
    );
    let c = db
        .simulate(&schedule("c", Some(b), &[(1, Some(1)), (18, Some(2))]))
        .unwrap();
    assert_eq!(db.select("slot", b, 19, &permit), Ok(Active(1)));
    assert_eq!(db.select("slot", c, 19, &permit), Ok(Active(2)));
    let d = db
        .simulate(&schedule(
            "d",
            Some(c),
            &[(1, Some(1)), (18, Some(2)), (25, None)],
        ))
        .unwrap();
    assert_eq!(db.select("slot", d, 25, &permit), Ok(Disabled));
    assert_eq!(db.select("slot", d, 34, &permit), Ok(Disabled));
    let mut target = Connection::open_in_memory().unwrap();
    Backup::new(&db.db, &mut target).unwrap().step(-1).unwrap();
    let restored = Shadow { db: target };
    assert_eq!(restored.replay("book", 1, &permit), Ok(json!({"slot":1})));
    assert_eq!(
        restored.replay("book", 1, &BTreeSet::new()),
        Err(Failure("ACCESS_REVOKED"))
    );
    restored
        .db
        .execute("INSERT INTO memory_revocation VALUES(1,'revoked')", [])
        .unwrap();
    assert_eq!(
        restored.replay("book", 1, &permit),
        Err(Failure("SOURCE_INVALID"))
    );
    assert_eq!(
        restored.select("slot", a, 3, &permit),
        Err(Failure("SOURCE_INVALID"))
    );
}

#[test]
fn concurrent_schedules_cannot_overwrite_a_sealed_period() {
    let mut db = fixture();
    let a = schedule("a", None, &[(1, Some(1))]);
    let first = db.simulate(&a).unwrap();
    assert_eq!(db.simulate(&a), Ok(first));
    assert_eq!(
        db.simulate(&schedule("a", None, &[(2, None)])),
        Err(Failure("REPLAY_CONFLICT"))
    );
    assert_eq!(
        db.simulate(&schedule("race", None, &[(1, Some(2))])),
        Err(Failure("MEMORY_CONFLICT"))
    );
    assert_eq!(
        db.simulate(&schedule("bad", Some(first), &[(4, Some(1)), (4, None)])),
        Err(Failure("INVALID_PERIOD"))
    );
    assert!(
        db.db
            .execute("INSERT INTO rule_period VALUES('slot',1,0,1,1)", [])
            .is_err()
    );
    assert!(db.db.execute("DELETE FROM rule_period", []).is_err());
    assert!(
        db.db
            .execute("UPDATE rule_set SET reason='overwrite'", [])
            .is_err()
    );
    let mut invalid = schedule("bad", Some(first), &[(1, Some(1)), (3, Some(99))]);
    assert_eq!(db.simulate(&invalid), Err(Failure("SOURCE_INVALID")));
    invalid.owner_packet = "not approved";
    assert_eq!(db.simulate(&invalid), Err(Failure("MISSING_APPROVAL")));
    assert_eq!(
        db.db
            .query_row("SELECT count(*) FROM event", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    db.db
        .execute(
            "INSERT INTO amendment(task,source,prior_gen,detail) VALUES('book','v',1,'{}')",
            [],
        )
        .unwrap();
    assert_eq!(
        db.simulate(&schedule("candidate", Some(first), &[(1, Some(2))])),
        Err(Failure("SOURCE_INVALID"))
    );
}

#[test]
fn dependency_history_cycles_and_conservative_fallback() {
    let mut db = fixture();
    db.db
        .execute(
            "INSERT INTO deployment VALUES(1,1,'offline/test','test','routes')",
            [],
        )
        .unwrap();
    let first = db
        .simulate(&schedule("first", None, &[(1, Some(1))]))
        .unwrap();
    let a = db.node("book", 1, "decision", "B1", "v1").unwrap();
    let b = db.node("book", 2, "case", "S1", "v1").unwrap();
    let c = db.node("book", 2, "handoff", "H1", "v1").unwrap();
    let old = db.node("book", 1, "decision", "B1", "v0").unwrap();
    assert!(db.link(&a, "absent", "requires", first).is_err());
    assert!(db.link(&a, &b, "directory", first).is_err());
    db.link(&a, &b, "inherits", first).unwrap();
    db.link(&b, &c, "handoff", first).unwrap();
    assert_eq!(db.link(&c, &a, "references", first), Err(Failure("CYCLE")));
    assert!(db.affected(&old, first).unwrap().is_empty());
    assert_eq!(db.affected(&a, first).unwrap()["book"], 2);
    let legacy = std::collections::BTreeMap::from([("book".to_string(), 1)]);
    assert_eq!(db.notify_shadow(&a, first, &legacy), Ok(1));
    assert_eq!(db.notify_shadow(&a, first, &legacy), Ok(0));
    assert_eq!(
        db.db
            .query_row("SELECT earliest FROM impact_notice", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    let second = db
        .simulate(&schedule("second", Some(first), &[(1, None)]))
        .unwrap();
    db.end(&a, &b, first, second).unwrap();
    assert!(db.affected(&a, second).unwrap().is_empty());
    assert_eq!(db.affected(&a, first).unwrap()["book"], 2);
    assert!(db.link(&c, &a, "handoff", first).is_err());
}

#[test]
fn competing_connections_use_the_same_expected_head() {
    let db = fixture();
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).unwrap();
    let uri = format!("file:{}?mode=memory&cache=shared", sha256(&bytes));
    let open = || {
        let db = Connection::open(&uri).unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        Shadow { db }
    };
    let mut one = open();
    Backup::new(&db.db, &mut one.db).unwrap().step(-1).unwrap();
    let mut two = open();
    let proposal = schedule("second", None, &[(1, Some(2))]);
    assert_eq!(
        two.select("slot", 0, 1, &BTreeSet::from(["slot".into()])),
        Ok(Unknown)
    );
    one.simulate(&schedule("first", None, &[(1, Some(1))]))
        .unwrap();
    assert_eq!(two.simulate(&proposal), Err(Failure("MEMORY_CONFLICT")));
    assert_eq!(
        two.db
            .query_row("SELECT count(*) FROM rule_set", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn parent_change_reaches_only_dependent_children_and_joint_checks() {
    let mut db = fixture();
    let first = db
        .simulate(&schedule("root", None, &[(1, Some(1))]))
        .unwrap();
    db.db.execute_batch("INSERT INTO deployment VALUES(1,1,'test','fixture','routes');
        INSERT INTO task SELECT 'production',origin,version,policy,paused,config,created FROM task WHERE id='book';
        INSERT INTO task SELECT 'lesson',origin,version,policy,paused,config,created FROM task WHERE id='book';
        INSERT INTO task SELECT 'unrelated',origin,version,policy,paused,config,created FROM task WHERE id='book';
        INSERT INTO attempt SELECT id,1,2,'APPROVED',0,1,1,'{}','seal',id,1 FROM task WHERE id!='book';").unwrap();
    let root = db.node("book", 1, "decision", "D1", "v1").unwrap();
    let prod = db
        .node("production", 1, "decision", "version", "v1")
        .unwrap();
    let lesson = db.node("lesson", 1, "case", "new", "v1").unwrap();
    let joint = db.node("book", 2, "handoff", "consume", "v1").unwrap();
    let other = db.node("unrelated", 1, "case", "export", "v1").unwrap();
    db.link(&root, &prod, "inherits", first).unwrap();
    db.link(&prod, &lesson, "requires", first).unwrap();
    db.link(&lesson, &joint, "handoff", first).unwrap();
    assert_eq!(
        db.link(&joint, &root, "requires", first),
        Err(Failure("CYCLE"))
    );
    let affected = db.affected(&root, first).unwrap();
    assert_eq!(affected.len(), 3);
    for task in ["production", "lesson", "book"] {
        assert_eq!(affected[task], 2);
    }
    assert!(!affected.contains_key("unrelated"));
    assert!(db.affected(&other, first).unwrap().is_empty());
    let legacy = std::collections::BTreeMap::from([("lesson".into(), 1)]);
    assert_eq!(db.notify_shadow(&root, first, &legacy), Ok(3));
    assert_eq!(db.notify_shadow(&root, first, &legacy), Ok(0));
    let later = db
        .simulate(&schedule("revision", Some(first), &[(1, Some(2))]))
        .unwrap();
    db.end(&prod, &lesson, first, later).unwrap();
    assert_eq!(db.affected(&root, later).unwrap().len(), 1);
    assert_eq!(db.affected(&root, first).unwrap(), affected);
    assert_eq!(
        db.db
            .query_row(
                "SELECT count(*) FROM attempt WHERE valid=1 AND packet='unrelated'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

#[test]
fn grouped_dependency_writes_are_all_or_nothing() {
    let mut db = fixture();
    db.db
        .execute(
            "INSERT INTO deployment VALUES(1,1,'offline/test','test','routes')",
            [],
        )
        .unwrap();
    let seq = db
        .simulate(&schedule("first", None, &[(1, Some(1))]))
        .unwrap();
    let parent = db.node("book", 1, "decision", "B1", "v1").unwrap();
    let case = db.node("book", 2, "case", "S1", "v1").unwrap();
    let joint = db.node("book", 2, "handoff", "J1", "v1").unwrap();
    let edges = [
        (parent.as_str(), case.as_str(), "inherits"),
        (case.as_str(), joint.as_str(), "handoff"),
        (joint.as_str(), parent.as_str(), "requires"),
    ];
    assert_eq!(db.link_all(&edges, seq), Err(Failure("CYCLE")));
    assert!(db.affected(&parent, seq).unwrap().is_empty());
    for last in [("absent", "requires"), (joint.as_str(), "directory")] {
        assert!(
            db.link_all(&[edges[0], (&case, last.0, last.1)], seq)
                .is_err()
        );
        assert!(db.affected(&parent, seq).unwrap().is_empty());
    }
    db.link_all(&edges[..2], seq).unwrap();
    db.link_all(&edges[..2], seq).unwrap();
    assert_eq!(db.affected(&parent, seq).unwrap()["book"], 2);
    let next = db
        .simulate(&schedule("revision", Some(seq), &[(1, Some(2))]))
        .unwrap();
    assert_eq!(db.link_all(&edges[..2], seq), Err(Failure("STALE_EVENT")));
    assert_eq!(
        db.notify_shadow(&parent, seq, &Default::default()),
        Err(Failure("STALE_EVENT"))
    );
    assert_eq!(db.notify_shadow(&parent, next, &Default::default()), Ok(1));
    assert_eq!(db.notify_shadow(&parent, next, &Default::default()), Ok(0));
}
