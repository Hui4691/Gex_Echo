use super::*;

#[test]
fn contained_original_batch_preserves_spanning_quotes() {
    let cases: Value = serde_json::from_str(
        r#"
    [
    {"reads":[["C1",2,5],["W1",2,5],["C1",2,5]],"keep":[0,1]},
    {"reads":[["C1",1,2],["C1",3,4],["C1",7,7],["W1",7,7]],"keep":[0,1,2,3]},
    {"reads":[["C1",1,8],["C1",3,5],["C1",2,7]],"keep":[0]},
    {"reads":[["C1",2,5],["C1",4,7],["C1",1,8]],"keep":[0,1,2]},
    {"reads":[["C1",1,3],["C1",4,6],["C1",2,5]],"keep":[0,1,2]},
    {"reads":[["W1",4,4],["W1",4,4],["C1",4,4],["W1",5,5]],"keep":[0,2,3]},
    {"reads":[["C1",1,3],["C1",3,5],["C1",2,4],["C1",1,5],["C1",2,4]],"keep":[0,1,2,3]},
    {"reads":[["C1",5,5],["C1",4,6],["C1",5,5],["W1",4,6]],"keep":[0,1,3]}
    ]
    "#,
    )
    .unwrap();
    for case in cases.as_array().unwrap() {
        let mut s = scope("W");
        let mut docs = Archive::new();
        for (id, kind) in [("C1", "code"), ("W1", "wiki")] {
            docs.insert(
                id.into(),
                doc(kind, "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight"),
            );
        }
        s.research.as_mut().unwrap().test_docs(docs);
        let reads = &case["reads"];
        let items: Vec<_> = reads
            .as_array()
            .unwrap()
            .iter()
            .map(|v| json!({"id":v[0],"start":v[1],"end":v[2]}))
            .collect();
        s.expand(&json!({"verdict":"OPEN","purpose":"check","items":items}))
            .unwrap();
        let actual: Vec<_> = s
            .originals()
            .iter()
            .map(|v| json!([v["id"], v["start"], v["end"]]))
            .collect();
        let expected: Vec<_> = case["keep"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| &reads[i.as_u64().unwrap() as usize])
            .collect();
        assert_eq!(json!(actual), json!(expected), "{case}");
    }
}

#[test]
fn contained_original_search_excerpt_cannot_hide_original() {
    let mut s = scope("R1");
    s.research.as_mut().unwrap().test_docs(fixture());
    s.expand(&json!({"verdict":"SEARCH","kind":"code","queries":["booking"],"purpose":"find"}))
        .unwrap();
    assert!(s.originals().is_empty());
    s.expand(&json!({"verdict":"OPEN","items":[{"id":"C1","start":1,"end":1}],"purpose":"verify"}))
        .unwrap();
    assert_eq!(s.originals()[0]["text"], "/booking");
}

#[test]
fn contained_original_is_not_rebroadcast_across_turns() {
    let mut s = scope("W");
    s.research.as_mut().unwrap().test_docs(fixture());
    let ask = |first, last| json!({"verdict":"OPEN","purpose":"confirm","items":[{"id":"C1","start":first,"end":last}]});
    s.expand(&ask(1, 3)).unwrap();
    let before = s.render()["investigation"].clone();
    assert_eq!(before[0]["text"], "/booking\na\nb");
    let reads = s.trace.len();
    s.expand(&ask(2, 2)).unwrap();
    assert_eq!(s.render()["investigation"], before);
    assert_eq!(s.trace.len(), reads);
    assert_eq!(s.originals().len(), 1);
    assert_eq!(
        s.render()["lookup_status"],
        "所查行段已在本次 investigation 原文中，按同一 ID 和行号核对"
    );
}

#[test]
fn contained_original_reuse_checks_pin_before_skipping_a_smaller_window() {
    let mut s = scope("R1");
    let docs = fixture();
    let previous = |first, last| {
        let item = json!({"id":"C1","start":first,"end":last});
        let hits = lookup::open(
            &docs,
            &json!({"verdict":"OPEN","purpose":"pin","items":[item]}),
        )
        .unwrap();
        let mut row = item;
        row["gate"] = json!(1);
        row["hash"] = json!(hash(&hits[0]).unwrap());
        row
    };
    s.research.as_mut().unwrap().test_docs(docs.clone());
    s.reuse(&[previous(2, 2), previous(1, 3)]).unwrap();
    assert_eq!(s.originals().len(), 1);
    let mut stale = previous(2, 2);
    stale["hash"] = json!("changed");
    assert_eq!(s.reuse(&[stale]), Err("STALE_BINDING"));
    assert!(s.drop_reuse());
    s.expand(
        &json!({"verdict":"OPEN","purpose":"read again","items":[{"id":"C1","start":2,"end":2}]}),
    )
    .unwrap();
    assert_eq!(s.originals()[0]["text"], "a");
}
