use super::*;

#[test]
fn mixed_terms_are_only_leads_and_preserve_scope() -> Result<()> {
    let mut docs = Archive::new();
    for i in 1..=4 {
        let mut entry = doc(
            "code",
            "function booking(slot) {\n if (used(slot)) return '冲突';\n}",
        );
        if i == 4 {
            entry["path"] = json!("other/booking 冲突.ts");
        }
        docs.insert(format!("C{i}"), entry);
    }
    docs.insert("K1".into(), doc("wiki", "booking 冲突"));
    let mut s = scope("R1");
    s.research.as_mut().unwrap().test_docs(docs);
    let mut r = Inquiry::new(&mut s, "mixed")?;
    let mut q = json!({"purpose":"核对","queries":["booking 冲突","booking.ts booking 函数","重叠 overlap 冲突判断"],"repo_id":"app"});
    let first = r.read("search_code", &q)?;
    assert_eq!(first["hits"][0]["id"], "C1");
    assert_eq!(first["hits"][0]["match"], "all_terms");
    assert_eq!(first["hits"][0]["excerpt"], true);
    assert_eq!(first["hits"].as_array().unwrap().len(), 2);
    assert!(r.originals().is_empty());
    q["cursor"] = first["cursor"].clone();
    q["repo_id"] = json!("other");
    assert_eq!(r.read("search_code", &q), Err(STALE));
    q["repo_id"] = json!("app");
    let next = r.read("search_code", &q)?;
    assert_eq!(next["hits"][0]["id"], "C3");
    assert_eq!(next["outcome"], "END");
    assert_eq!(
        r.read(
            "search_code",
            &json!({"purpose":"再查","queries":["booking"],"repo_id":"app"})
        )?["outcome"],
        "NO_NEW"
    );
    let raw = r.read(
        "read_source",
        &json!({"purpose":"原文","items":[{"id":"C1","start":1,"end":80}]}),
    )?;
    assert!(raw["hits"][0]["text"].as_str().unwrap().contains("冲突"));
    assert_eq!(r.originals().len(), 1);
    Ok(())
}

#[test]
fn authorized_documents_match_independently() -> Result<()> {
    for (q, bodies, want) in [
        (
            "错误 Error",
            ["const 错误 = 1;\nthrow Error;", "let 错误 = 2;"],
            vec![0],
        ),
        ("alpha beta", ["alpha beta", "beta alpha"], vec![0]),
        ("foo(bar)", ["const x = foo(bar);", "foo bar"], vec![0]),
        ("AbC", ["xxabcxx", "a b c"], vec![0]),
        ("foo   bar", ["foo bar", "foo\nbar"], vec![0, 1]),
        ("red blue", ["red", "blue"], vec![]),
        ("x beta", ["xray beta", ""], vec![]),
        (
            "one two three four five six",
            ["six five four three two one", ""],
            vec![],
        ),
        ("abc abc", ["abc", ""], vec![]),
    ] {
        let mut s = scope("W");
        let mut docs = Archive::new();
        for (i, body) in bodies.iter().enumerate() {
            if body.is_empty() {
                continue;
            }
            docs.insert(format!("C{i}"), doc("code", body));
        }
        s.research.as_mut().unwrap().test_docs(docs);
        let mut r = Inquiry::new(&mut s, "probe")?;
        let result = r.read("search_code", &json!({"queries":[q],"purpose":"试查"}))?;
        let ids = result["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            want.iter().map(|i| format!("C{i}")).collect::<Vec<_>>(),
            "{q}"
        );
        assert_eq!(
            result["outcome"],
            if want.is_empty() { "NO_MATCH" } else { "END" }
        );
    }
    Ok(())
}

#[test]
fn cooccurrence_never_opens_an_original_or_bypasses_budget() -> Result<()> {
    let mut s = scope("R2");
    let mut docs = Archive::new();
    docs.insert("C1".into(), doc("code", "first\nsecond"));
    docs.insert("K1".into(), doc("wiki", "first\nsecond"));
    s.research.as_mut().unwrap().test_docs(docs);
    let mut r = Inquiry::new(&mut s, "review")?;
    let search = json!({"purpose":"范围","queries":["first second"]});
    assert_eq!(r.read("search_knowledge", &search)?["outcome"], "NO_MATCH");
    assert_eq!(
        r.read(
            "read_source",
            &json!({"purpose":"原文","items":[{"code":"first second"}]})
        ),
        Err(DENY)
    );
    r.spent = lookup::BYTES;
    let limited = r.read("search_code", &search)?;
    assert_eq!(limited["outcome"], "LIMIT");
    assert_eq!(limited["hits"], json!([]));
    r.spent = 0;
    let hit = r.read("search_code", &search)?;
    let row = r.receipts.last().unwrap();
    assert_eq!(row["sources"][0]["hash"], hash(&hit["hits"][0])?);
    assert_eq!(r.spent, hit["hits"][0].to_string().len());
    assert!(r.originals().is_empty());
    Ok(())
}
