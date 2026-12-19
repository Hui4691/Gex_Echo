use super::*;

#[test]
fn linked_origin_recovery() {
    let owner = "11111111-1234-1234-1234-123456789abc";
    let agent = "22222222-1234-1234-1234-123456789abc";
    let project = "33333333-1234-1234-1234-123456789abc";
    let workspace = "44444444-1234-1234-1234-123456789abc";
    let issue = "55555555-1234-1234-1234-123456789abc";
    let id = "66666666-1234-1234-1234-123456789abc";
    let dir = tempfile::tempdir().unwrap();
    let spec = json!({"workspace":workspace,"agent":agent,"project":project,"owner":owner});
    let mc = Multica::new(
        &spec,
        dir.path().join("inbox"),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let good = json!({"id":issue,"creator_type":"agent","creator_id":agent,"requester_id":owner,"assignee_type":"agent",
        "assignee_id":agent,"workspace_id":workspace,"project_id":project,"title":"one","description":"one\ntwo","identifier":"A-1"});
    let verify = |card: &Value| verify_card(&mc, agent, issue, "one", "one\ntwo", card).is_ok();

    assert!(
        verify(&good),
        "expected valid object to be accepted: {good}"
    );

    let invalid: [(&str, Value); 9] = [
        ("id", Value::Null),
        ("title", Value::Null),
        ("description", Value::Null),
        ("requester_id", Value::Null),
        ("project_id", Value::Null),
        ("assignee_id", Value::Null),
        ("workspace_id", Value::Null),
        ("creator_id", Value::Null),
        ("creator_type", json!("other")),
    ];

    for (key, value) in invalid {
        let mut bad = good.clone();
        bad[key] = value;
        assert!(
            !verify(&bad),
            "expected rejection when `{key}` is mutated; object: {bad}; good: {good}"
        );
    }

    let mut archived = good.clone();
    archived["archived_at"] = json!("2024-01-01T00:00:00Z");
    assert!(
        !verify(&archived),
        "expected rejection for nonempty archived_at; object: {archived}"
    );

    let task = json!({"kind":"quick_create","id":id,"workspace_id":workspace,"agent_id":agent,"status":"running",
        "attribution":{"precise":true,"source":"direct_human","initiator":{"id":owner}}});
    assert!(verify_run(&json!([task, task]), id, agent, &mc).is_err());
    for mode in ["lost", "ok", "delayed", "wrong"] {
        let mut creates = 0;
        let mut calls = 0;
        let mut run = |body: &str, linked: bool| {
            let mut origin = task.clone();
            if linked {
                origin["issue_id"] = json!(issue);
            }
            submit(
                &mc,
                agent,
                id,
                "one",
                body,
                &["issue".into(), "create".into(), mode.into()],
                |args, input| match args {
                    ["agent", "tasks", ..] => Ok(json!([origin])),
                    ["project", "get", ..] => Ok(
                        json!({"id":project,"workspace_id":workspace,"visibility":"private","creator_id":owner}),
                    ),
                    ["issue", "create", ..] => {
                        assert_eq!(input, "one\ntwo");
                        creates += 1;
                        if mode != "delayed" {
                            origin["issue_id"] = json!(issue);
                        }
                        if mode == "ok" || mode == "wrong" {
                            Ok(json!({"id":issue}))
                        } else {
                            Err("lost".into())
                        }
                    }
                    ["issue", "get", key] => {
                        calls += 1;
                        assert_eq!(*key, issue);
                        let mut card = good.clone();
                        if mode == "wrong" {
                            card["requester_id"] = json!(agent);
                        }
                        Ok(card)
                    }
                    _ => panic!("unexpected command"),
                },
            )
        };
        assert!(run("one\ntwo", true).is_err());
        let first = run("one\ntwo", false);
        assert_eq!(first.is_ok(), matches!(mode, "ok" | "lost"), "{first:?}");
        assert_eq!(run("one\ntwo", false).is_ok(), first.is_ok());
        assert!(run("changed", true).is_err());
        let replay = run("one\ntwo", true);
        if mode == "wrong" {
            assert!(replay.is_err());
        } else {
            assert_eq!(replay.unwrap(), "Created A-1: one");
        }
        assert_eq!(creates, 1);
        assert_eq!(calls, if mode == "delayed" { 1 } else { 3 });
        let mut conflict = task.clone();
        conflict["issue_id"] = json!(workspace);
        assert!(submit(&mc,agent,id,"one","one\ntwo",&["issue".into(),"create".into(),mode.into()],|args,_|match args{
            ["agent","tasks",..]=>Ok(json!([conflict])),
            ["project","get",..]=>Ok(json!({"id":project,"workspace_id":workspace,"visibility":"private","creator_id":owner})),
            _=>panic!("conflicting receipt must stop before card access"),
        }).is_err());
        fs::remove_file(mc.inbox.join(format!("{id}.created"))).unwrap();
        fs::remove_file(mc.inbox.join(format!("{id}.create"))).unwrap();
    }
}
