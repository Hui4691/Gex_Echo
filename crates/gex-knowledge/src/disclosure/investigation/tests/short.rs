use super::*;
#[test]
fn short_code_lookup_uses_original_lines_and_preserves_limits() {
    let read = |term: &str| json!({"purpose":"核实入口","items":[{"code":term}]});
    for role in ["W", "R1", "R2"] {
        let mut session = scope(role);
        let mut docs = fixture();
        docs.insert("C4".into(), doc("code", "first\nunique_route\nlast"));
        docs.insert(
            "C5".into(),
            doc("code", &format!("long_route{}", "z".repeat(1024))),
        );
        docs.insert(
            "C6".into(),
            doc("code", &format!("many_lines\n{}", "test\n".repeat(80))),
        );
        docs.insert("K1".into(), doc("wiki", "wiki_only"));
        session.research.as_mut().unwrap().test_docs(docs);
        let mut q = Inquiry::new(&mut session, "q").unwrap();
        for term in [
            "/booking",
            "long_route",
            "many_lines",
            "wiki_only",
            "missing",
            "删除前核引用",
        ] {
            assert_eq!(q.read("read_source", &read(term)), Err(DENY));
        }
        assert!(q.originals().is_empty());
        let body = q.read("read_source", &read("unique_route")).unwrap();
        let hit = &body["hits"][0];
        assert_eq!(hit["text"], "first\nunique_route\nlast");
        assert_eq!(
            (&hit["id"], &hit["start"], &hit["end"]),
            (&json!("C4"), &json!(1), &json!(3))
        );
        assert!(hit.get("excerpt").is_none());
        assert_eq!(q.originals()[0]["receipt"], body["evidence_ref"]);
        assert_eq!(q.receipts[0]["sources"][0]["hash"], hash(hit).unwrap());
        let lines = json!({"purpose":"核对","items":[{"id":"C4","start":1,"end":2}]});
        assert_eq!(q.read("read_source", &lines).unwrap()["outcome"], "NO_NEW");
        assert_eq!(q.read("read_skill", &read("unique_route")), Err(BAD));
        q.revoke();
        assert_eq!(q.read("read_source", &read("unique_route")), Err(STALE));
    }
}

#[test]
fn short_code_cannot_bypass_seen_scope_or_budget() {
    let mut s = scope("W");
    let mut docs = fixture();
    docs.insert("C4".into(), doc("code", "find_me"));
    s.research.as_mut().unwrap().test_docs(docs);
    let mut q = Inquiry::new(&mut s, "budget").unwrap();
    let query = json!({"purpose":"核对","queries":["booking"]});
    let first = q.read("search_code", &query).unwrap();
    assert!(first["cursor"].is_string());
    let read = |items: Value| json!({"purpose":"核对","items":items});
    assert_eq!(
        q.read("read_source", &read(json!([{"code":"booking"}]))),
        Err(DENY)
    );
    for items in [
        json!([{"code":"find_me","id":"C1"}]),
        json!([{"code":"find_me","start":1}]),
        json!([{"code":"find_me"},{"id":"C1"}]),
    ] {
        assert_eq!(q.read("read_source", &read(items)), Err(BAD));
    }
    let direct = read(json!([{"code":"find_me"}]));
    q.spent = lookup::BYTES;
    let blocked = q.read("read_source", &direct).unwrap();
    assert_eq!(blocked["outcome"], "LIMIT");
    assert_eq!(blocked["hits"], json!([]));
    assert!(q.originals().is_empty());
    assert_eq!(q.receipts.last().unwrap()["bytes"], 0);
}

#[test]
fn short_code_id_requires_this_sessions_delivered_search_hit() -> Result<()> {
    let mut first = scope("R1");
    let mut second = scope("R2");
    let mut docs = fixture();
    docs.insert(
        "C4".into(),
        doc("code", &format!("long_source{}", "x".repeat(1024))),
    );
    docs.insert(
        "C5".into(),
        doc("code", &format!("many_lines{}", "\nx".repeat(80))),
    );
    docs.insert("K1".into(), doc("wiki", "wiki_only"));
    for s in [&mut first, &mut second] {
        s.research.as_mut().unwrap().test_docs(docs.clone());
    }
    let mut r = Inquiry::new(&mut first, "first")?;
    let mut other = Inquiry::new(&mut second, "second")?;
    let read = |id: &str| json!({"purpose":"核对","items":[{"id":id}]});
    let search = json!({"purpose":"查找","queries":["/booking","long_source","many_lines"]});
    assert_eq!(r.read("read_source", &read("C1")), Err(DENY));
    r.spent = lookup::BYTES;
    assert_eq!(r.read("search_code", &search)?["outcome"], "LIMIT");
    r.spent = 0;
    assert_eq!(r.read("read_source", &read("C1")), Err(DENY));
    let result = r.read("search_code", &search)?;
    assert_eq!(result["hits"].as_array().unwrap().len(), 4);
    assert_eq!(other.read("read_source", &read("C1")), Err(DENY));
    for id in ["C3", "C4", "C5", "K1", "missing"] {
        assert_eq!(r.read("read_source", &read(id)), Err(DENY));
    }
    let full = r.read("read_source", &read("C1"))?;
    let hit = &full["hits"][0];
    assert_eq!(hit["text"], "/booking\na\nb\nc");
    assert_eq!(hit["start"], 1);
    assert_eq!(hit["end"], 4);
    assert_eq!(r.originals()[0]["receipt"], full["evidence_ref"]);
    assert_eq!(r.read("read_source", &read("C1"))?["outcome"], "NO_NEW");
    r.revoke();
    assert_eq!(r.read("read_source", &read("C2")), Err(STALE));
    Ok(())
}
