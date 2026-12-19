use super::*;
fn scope(phase: &str) -> Scope {
    let catalog = Catalog::new(1, phase, "v2").unwrap();
    let list = catalog.list();
    let methods = list
        .iter()
        .map(|row| {
            catalog
                .read(
                    row["id"].as_str().unwrap(),
                    row["version"].as_str().unwrap(),
                )
                .unwrap()
        })
        .collect::<Vec<_>>();
    let mut lib = json!({"project":"trial","entries":{},"frame_trial":false,"pack":{"methods":{},"version":hash(&json!({})).unwrap()},
        "research":{"format":1,"project":"trial","sha256":"unused","wiki":1,"code":3,
        "skills":{"verify":{"description":"适用：验证。例外：已取消","references":["rules.md"],"roles":"R"}}}});
    lib["version"] = json!(crate::library::version(&lib).unwrap());
    let mut ctx = json!({"gate":1,"workflow":"v2","phase":phase,"scope":"trial","required":"check","contract":"check","entries":{"row1":"goal"},"clarifications":[],"effective_decisions":[],"prior_rules":[],"media":[],"methods":methods,"skill_directory":list,"references":{},"library":lib});
    if phase == "R2" {
        ctx["plan"] = json!([{"id":"T1","source":"row1","step":"重复预约","expected":"拒绝","counterexample":"产生冲突"}]);
        ctx["candidate"] = json!({"summary":"预约","files":{"scope.md":"访客请求预约，管理员需要防止重复占用。\n目前各处独立登记，存在冲突风险。\n在提交前检查时段，已有预约时提示冲突。\n[B1] 时段只能预约一次"},"rules":[{"id":"B1","source":"row1","behavior":"时段只能预约一次","test":"同一时段重复预约被拒绝"}]});
    }
    Scope::new(&ctx).unwrap()
}
fn doc(kind: &str, body: &str) -> Value {
    json!({"kind":kind,"body":body,"sha256":sha256(body.as_bytes()),"path":"app/sample.ts"})
}
fn fixture() -> Archive {
    let mut a = Archive::new();
    for i in 1..=3 {
        a.insert(format!("C{i}"), doc("code", "/booking\na\nb\nc"));
    }
    a.insert("verify".into(), doc("skill", "[规则](references/rules.md)"));
    a.insert(
        "verify/rules.md".into(),
        doc("skill", "删除前核引用，草稿例外"),
    );
    a
}
#[test]
fn scoped_pages_overlap_budget_and_revocation() {
    let mut a = scope("R1");
    let mut b = scope("W");
    for s in [&mut a, &mut b] {
        s.research.as_mut().unwrap().test_docs(fixture());
    }
    let mut r = Inquiry::new(&mut a, "review").unwrap();
    let mut w = Inquiry::new(&mut b, "work").unwrap();
    let mut q = json!({"purpose":"route","queries":["/booking"]});
    let first = r.read("search_code", &q).unwrap();
    assert_eq!(first["hits"].as_array().unwrap().len(), 2);
    q["cursor"] = first["cursor"].clone();
    assert_eq!(w.read("search_code", &q), Err(STALE));
    q["purpose"] = json!("backend");
    let second = r.read("search_code", &q).unwrap();
    assert_eq!(second["hits"][0]["id"], "C3");
    assert_eq!(second["outcome"], "END");
    q["queries"] = json!(["changed"]);
    assert_eq!(r.read("search_code", &q), Err(STALE));
    let read = |n| json!({"purpose":"context","items":[{"id":"C1","start":1,"end":n}]});
    r.read("read_source", &read(2)).unwrap();
    assert_eq!(
        r.read("read_source", &read(4)).unwrap()["hits"][0]["start"],
        3
    );
    assert_eq!(
        r.read("read_source", &read(4)).unwrap()["outcome"],
        "NO_NEW"
    );
    r.spent = lookup::BYTES;
    assert_eq!(
        r.read(
            "search_code",
            &json!({"purpose":"duplicate","queries":["C2"]})
        )
        .unwrap()["outcome"],
        "NO_NEW"
    );
    let limited = r
        .read(
            "read_source",
            &json!({"purpose":"budget","items":[{"id":"C2","start":2,"end":3}]}),
        )
        .unwrap();
    assert_eq!(limited["outcome"], "LIMIT");
    r.revoke();
    assert_eq!(r.read("read_source", &read(2)), Err(STALE));
}
#[test]
fn skill_version_closure_and_scope() {
    let mut s = scope("R1");
    let ask = |l| json!({"purpose":"check","items":[{"id":"installed:verify","level":l}]});
    let mut docs = fixture();
    s.research.as_mut().unwrap().test_docs(docs.clone());
    assert!(s.compact(true).unwrap()["skills"]["verify"][0].is_string());
    let mut r = Inquiry::new(&mut s, "r").unwrap();
    let meta = r.read("read_skill", &ask("L1")).unwrap();
    assert_eq!(meta["hits"][0]["text"]["references"], json!(["rules.md"]));
    let all = r.read("read_skill", &ask("L2")).unwrap();
    assert_eq!(all["hits"][1]["text"], "删除前核引用，草稿例外");
    for (change, err) in [
        ("cycle", "SKILL_CYCLE"),
        ("changed", "STALE_SKILL"),
        ("gone", "REQUIRED_SOURCE"),
    ] {
        match change {
            "cycle" => {
                docs.insert(
                    "verify/rules.md".into(),
                    doc("skill", "[loop](references/rules.md)"),
                );
            }
            "changed" => docs.get_mut("verify").unwrap()["sha256"] = json!("old"),
            _ => {
                docs = fixture();
                docs.remove("verify/rules.md");
            }
        }
        s.research.as_mut().unwrap().test_docs(docs.clone());
        assert_eq!(
            Inquiry::new(&mut s, "r")
                .unwrap()
                .read("read_skill", &ask("L2")),
            Err(err)
        );
    }
    let mut w = scope("W");
    w.research.as_mut().unwrap().test_docs(fixture());
    assert_eq!(
        Inquiry::new(&mut w, "w")
            .unwrap()
            .read("read_skill", &ask("L2")),
        Err(DENY)
    );
}

#[test]
fn hints_are_local_optional_and_do_not_relabel_evidence() {
    let mut s = scope("R1");
    let mut docs = fixture();
    docs.insert("X".into(), doc("code", "classification management"));
    docs.insert("Y".into(), doc("wiki", "tag management"));
    s.research.as_mut().unwrap().test_docs(docs);
    let mut r = Inquiry::new(&mut s, "r").unwrap();
    assert_eq!(r.suggest("classification", "tag", "X", "Z"), Err(DENY));
    assert_eq!(r.suggest("classification", "tenant", "X", "Y"), Err(DENY));
    r.suggest("classification", "tag", "X", "Y").unwrap();
    let hits = r
        .read(
            "search_code",
            &json!({"queries":["classification"],"purpose":"find"}),
        )
        .unwrap();
    assert_eq!(hits["hits"][0]["id"], "X");
    assert_eq!(hits["suggestions"][0]["relation"], "candidate");
    assert_eq!(hits["suggestions"][0]["to"]["id"], "Y");
    assert!(r.suggest("classification", "tag", "X", "Y").is_err());
}

#[test]
fn equal_manifests_do_not_make_cursors_portable_or_permanent() {
    let mut a = scope("R1");
    let mut b = scope("R1");
    for s in [&mut a, &mut b] {
        s.research.as_mut().unwrap().test_docs(fixture());
    }
    let mut left = Inquiry::new(&mut a, "same").unwrap();
    let mut right = Inquiry::new(&mut b, "same").unwrap();
    let mut q = json!({"purpose":"route","queries":["/booking"]});
    let first = left.read("search_code", &q).unwrap();
    let second = right.read("search_code", &q).unwrap();
    assert_ne!(first["cursor"], second["cursor"]);
    q["cursor"] = first["cursor"].clone();
    assert_eq!(right.read("search_code", &q), Err(STALE));
    left.cursors.values_mut().next().unwrap().2 = Instant::now();
    assert_eq!(left.read("search_code", &q), Err(STALE));
    for invalid in ["..", ".", "a/b", r"C:\dir", "   ", r"a\b"] {
        assert_eq!(
            left.read(
                "search_code",
                &json!({"purpose":"route","queries":["/booking"],"repo_id":invalid})
            ),
            Err(BAD)
        );
    }
    assert_eq!(
        left.read(
            "search_code",
            &json!({"purpose":"route","queries":["/booking"],"role":"W"})
        ),
        Err(BAD)
    );
}

#[test]
fn compact_keeps_machine_readable_requests_and_distinguishes_skills() {
    let mut s = scope("R1");
    s.payload["skills"]["first"] =
        json!({"description":"检查同一对象的操作范围。删除要检查引用","references":["delete.md"]});
    s.payload["skills"]["second"] =
        json!({"description":"检查同一对象的操作范围。复制要保留来源","references":["copy.md"]});
    let compact = s.compact(false).unwrap();
    assert!(
        compact["skills"]["first"][0]
            .as_str()
            .unwrap()
            .contains("删除")
    );
    assert!(
        compact["skills"]["second"][0]
            .as_str()
            .unwrap()
            .contains("复制")
    );
    let prompt = compact["read_contract"].as_str().unwrap();
    for op in ["READ", "SEARCH", "OPEN"] {
        assert!(prompt.contains(&format!(r#""verdict":"{op}""#)));
    }
    assert!(prompt.contains(r#""items":[{"id":"#));
    assert!(prompt.contains("1–5"));
    assert_eq!(compact["skills"]["first"][1], json!(["delete.md"]));
    assert_eq!(compact["skills"]["second"][1], json!(["copy.md"]));
    assert_ne!(
        compact["skills"]["first"][0],
        compact["skills"]["second"][0]
    );
}

#[test]
fn invalid_line_span_can_be_repaired_without_disclosing_existence() {
    let mut s = scope("R1");
    s.research.as_mut().unwrap().test_docs(fixture());
    let mut reader = Inquiry::new(&mut s, "reader").unwrap();
    let read = |id: &str, end| json!({"purpose":"verify","items":[{"id":id,"start":1,"end":end}]});
    for id in ["C1", "missing"] {
        assert_eq!(
            reader.read("read_source", &read(id, 200)),
            Err("LINE_RANGE")
        );
    }
    assert_eq!(reader.spent, 0);
    assert!(reader.receipts.is_empty());
    assert_eq!(
        reader.read("read_source", &read("C1", 80)).unwrap()["hits"][0]["end"],
        4
    );
    assert_eq!(reader.read("read_source", &read("missing", 80)), Err(DENY));
}

#[test]
fn short_contract_rejects_alias_and_overflow_but_accepts_valid_shape() {
    let mut s = scope("R1");
    s.research.as_mut().unwrap().test_docs(fixture());
    let mut bad = json!({"action":"SEARCH","queries":["aa","bb","cc","dd","ee","ff"],"kind":"code","items":["verify"],"purpose":"audit"});
    assert!(s.expand(&bad).is_err());
    bad.as_object_mut().unwrap().remove("action");
    bad["verdict"] = json!("SEARCH");
    bad.as_object_mut().unwrap().remove("items");
    assert!(s.expand(&bad).is_err());
    bad["queries"] = json!(["booking"]);
    s.expand(&bad).unwrap();
    assert!(s.render()["investigation"].to_string().contains("booking"));
}

#[test]
fn index_verifies_but_does_not_consume_or_prove_required_sources() {
    let mut s = scope("R1");
    let mut archive = fixture();
    let trigger = "有持久化状态才必读[规则](references/rules.md)，临时筛选除外。";
    let body = format!("引言\n{trigger}\n正文");
    archive.insert("verify".into(), doc("skill", &body));
    let ask = |l| json!({"purpose":"条件","items":[{"id":"installed:verify","level":l}]});
    s.research.as_mut().unwrap().test_docs(archive.clone());
    let mut r = Inquiry::new(&mut s, "r").unwrap();
    let index = r.read("read_skill", &ask("L1")).unwrap();
    let info = &index["hits"][0]["text"]["routing"][0];
    assert_eq!(info["lines"], json!([[2, trigger]]));
    assert_eq!(info["version"], sha256(body.as_bytes()));
    assert!(!index.to_string().contains("删除前核引用"));
    assert!(r.scope.originals().is_empty());
    let full = r.read("read_skill", &ask("L2")).unwrap();
    assert_eq!(full["hits"][0]["text"], body);
    assert_eq!(full["hits"][1]["text"], "删除前核引用，草稿例外");
    archive.get_mut("verify/rules.md").unwrap()["sha256"] = json!("wrong");
    s.research.as_mut().unwrap().test_docs(archive);
    assert_eq!(
        Inquiry::new(&mut s, "r")
            .unwrap()
            .read("read_skill", &ask("L1")),
        Err("STALE_SKILL")
    );
}

#[test]
fn terms_advance_independently_and_skip_only_disclosed_hits() {
    let mut s = scope("R1");
    let mut docs = Archive::new();
    for (i, body) in [
        "alpha bravo",
        "alpha bravo",
        "alpha",
        "bravo",
        "bravo",
        "alpha",
        "bravo",
    ]
    .iter()
    .enumerate()
    {
        docs.insert(format!("C{i}"), doc("code", body));
    }
    s.research.as_mut().unwrap().test_docs(docs);
    let mut r = Inquiry::new(&mut s, "run").unwrap();
    let mut q = json!({"purpose":"two filters","queries":["alpha","bravo"]});
    let ids = |v: &Value| {
        v["hits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| hit["id"].clone())
            .collect::<Vec<_>>()
    };
    let a = r.read("search_code", &q).unwrap();
    assert_eq!(ids(&a), vec!["C0", "C1", "C3", "C4"]);
    let cursor = a["cursor"].as_str().unwrap();
    assert_eq!(r.cursors[cursor].1, [2, 4, 0, 0, 0]);
    q["cursor"] = json!(cursor);
    q["queries"] = json!(["bravo", "alpha"]);
    assert_eq!(r.read("search_code", &q), Err(STALE));
    q["queries"] = json!([" ALPHA ", "bravo"]);
    let b = r.read("search_code", &q).unwrap();
    assert_eq!(ids(&b), vec!["C2", "C5", "C6"]);
    assert_eq!(b["outcome"], "END");
    let spent = r.spent;
    q.as_object_mut().unwrap().remove("cursor");
    assert_eq!(r.read("search_code", &q).unwrap()["outcome"], "NO_NEW");
    assert_eq!(r.spent, spent);
}

#[test]
fn no_progress_on_rejected_page_and_no_cross_query_loss() {
    let mut s = scope("R1");
    s.research.as_mut().unwrap().test_docs(fixture());
    let mut r = Inquiry::new(&mut s, "run").unwrap();
    let mut q = json!({"purpose":"page","queries":["/booking"]});
    r.spent = lookup::BYTES;
    let blocked = r.read("search_code", &q).unwrap();
    assert_eq!(blocked["outcome"], LIMIT);
    assert_eq!(r.cursors[blocked["cursor"].as_str().unwrap()].1, [0; 5]);
    assert!(r.seen.is_empty());
    r.spent = 0;
    let first = r.read("search_code", &q).unwrap();
    assert_eq!(first["hits"].as_array().unwrap().len(), 2);
    q["purpose"] = json!("retry without handle");
    let another = r.read("search_code", &q).unwrap();
    assert_eq!(another["hits"][0]["id"], "C3");
    assert_eq!(another["outcome"], "END");
}

#[test]
fn skill_budget_reports_atomic_cost_and_blocks_incomplete_evidence() {
    let mut s = scope("R1");
    s.research.as_mut().unwrap().test_docs(fixture());
    let mut r = Inquiry::new(&mut s, "budget").unwrap();
    let read =
        |level| json!({"purpose":"verify","items":[{"id":"installed:verify","level":level}]});
    let index = r.read("read_skill", &read("L1")).unwrap();
    let n = index["hits"][0]["text"]["l2_bytes"].as_u64().unwrap() as usize;
    assert!(n > 1);
    r.spent = lookup::BYTES - n + 1;
    let missing = r.read("read_skill", &read("L2")).unwrap();
    assert_eq!(missing["outcome"], LIMIT);
    assert_eq!(missing["required_bytes"], n);
    assert_eq!(missing["unread"], json!(["verify", "verify/rules.md"]));
    assert!(missing["hits"].as_array().unwrap().is_empty());
    assert_eq!(r.missing.len(), 2);
    assert_eq!(r.receipts.last().unwrap()["bytes"], 0);
    assert_eq!(missing["remaining"], n - 1);
    let mut s = scope("R1");
    s.research.as_mut().unwrap().test_docs(fixture());
    let mut r = Inquiry::new(&mut s, "exact").unwrap();
    r.spent = lookup::BYTES - n;
    let all = r.read("read_skill", &read("L2")).unwrap();
    assert_eq!(all["hits"].as_array().unwrap().len(), 2);
    assert_eq!(all["remaining"], 0);
    assert!(r.missing.is_empty());
    assert_eq!(
        r.read("read_skill", &read("L2")).unwrap()["outcome"],
        "NO_NEW"
    );
}

mod leads;
mod short;

mod scoped_terms;

#[path = "contained.rs"]
mod contained;
