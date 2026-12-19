use super::*;

fn example() -> (Value, Value, Value) {
    let ctx = json!({"gate":1,"phase":"R2","assured":true,"entries":{"row1":"防止重复占用"},"candidate":{"files":{"scope.md":"已启用统一日历。"}},"plan":[{"id":"T1"}]});
    let answer = json!({"analysis":{"current":"已启用统一日历。","feasibility":"已启用统一日历。"},"additional_checks":[{"id":"A1","base":"T1","claim":"已启用统一日历。","step":"查现状","expected":"维护共享记录","actual":"确认已启用","kind":"verified","source":"C1","quote":"共同日历已启用"}]});
    let original = json!({"id":"C1","kind":"wiki","start":13,"text":"部署清单\n共同日历已启用","sha256":"snapshot"});
    (ctx, answer, original)
}

#[test]
fn candidate_is_not_provenance_even_when_both_agree() {
    let (ctx, mut answer, doc) = example();
    assert_eq!(audit(&ctx, &answer, &[]), Err("UNBOUND_SOURCE"));
    for bad in [
        json!({"kind":"skill"}),
        json!({"excerpt":true}),
        json!({"text":"函数为空"}),
        json!({"id":"C2"}),
    ] {
        let mut row = doc.clone();
        row.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        assert_eq!(audit(&ctx, &answer, &[row]), Err("UNBOUND_SOURCE"));
    }
    let result = audit(&ctx, &answer, &[doc]).unwrap();
    assert_eq!(result["A1"]["start"], 14);
    assert_eq!(result["A1"]["version"], "snapshot");
    answer["additional_checks"] = json!([]);
    assert_eq!(audit(&ctx, &answer, &[]), Err("MISSING_BASIS"));
}

#[test]
fn independent_approval_cannot_relabel_missing_facts_or_edit_plan() {
    let (mut ctx, mut a, doc) = example();
    for (key, bad) in [("base", "T9"), ("id", "T1"), ("claim", "not in draft")] {
        let mut changed = a.clone();
        changed["additional_checks"][0][key] = json!(bad);
        assert!(audit(&ctx, &changed, std::slice::from_ref(&doc)).is_err());
    }
    a["additional_checks"][0]["kind"] = json!("conflict");
    assert_eq!(audit(&ctx, &a, &[]), Err("UNSUPPORTED_CLAIM"));
    for kind in ["conditional", "proposed", "gap"] {
        let sentence = format!("尚需核实，可选择新建。{kind}");
        ctx["candidate"]["files"]["scope.md"] = json!(sentence);
        ctx["qualifications"] = json!([]);
        a["analysis"] = json!({"current":sentence,"feasibility":sentence});
        a["additional_checks"][0] = json!({"id":"A1","base":"T1","claim":sentence,"kind":kind,"step":"禁用日历","expected":"可替代","actual":"可用台账","impact":"手工","verify":"查服务"});
        assert_eq!(audit(&ctx, &a, &[]), Err("UNDECLARED_GAP"));
        ctx["qualifications"] = json!([{"claim":sentence,"kind":kind}]);
        assert_eq!(audit(&ctx, &a, &[]).unwrap()["A1"]["unverified"], kind);
    }
}

#[test]
fn upstream_coverage_scoped_to_prior_gate_and_rule() {
    let ctx = json!({"prior_rules":[[{"id":"B1"}],[{"id":"B1"}]]});
    for invalid in [
        json!([{}]),
        json!([{"covers":["G2/B1"]}]),
        json!([{"covers":["G1/B1","G2/B1","G3/B1"]}]),
    ] {
        assert!(plan(&ctx, &invalid).is_err());
    }
    plan(&ctx, &json!([{"covers":["G1/B1","G2/B1"]}])).unwrap();
}

#[test]
fn arbitration_needs_a_real_choice_and_a_visible_basis() {
    let (mut ctx, _, doc) = example();
    ctx["workflow"] = json!("v2");
    let choice = json!({"verdict":"ARBITRATION","claim":"已启用统一日历。","alternative":"改在保存时自动保留",
        "source":"C1","quote":"共同日历已启用","tradeoff":"人工核对成本与自动冲突处理成本",
        "counterexample":"两人并行办理","switch_when":"中途取消率较高"});
    assert_eq!(finish(&ctx, choice.clone(), &[]), Err("UNBOUND_SOURCE"));
    let (out, objects) = finish(&ctx, choice.clone(), std::slice::from_ref(&doc)).unwrap();
    assert_eq!(out["verdict"], "ARBITRATION");
    assert!(objects.is_empty() && out["reason"].as_str().unwrap().contains("两人并行办理"));
    for (phase, gate) in [("R1", 1), ("W", 1), ("R2", 3), ("R2", 4)] {
        ctx["phase"] = json!(phase);
        ctx["gate"] = json!(gate);
        assert!(finish(&ctx, choice.clone(), std::slice::from_ref(&doc)).is_err());
    }
}

#[test]
fn analysis_pointer_resolves_only_to_an_anchored_candidate_sentence() {
    let (ctx, mut a, doc) = example();
    let cited = std::slice::from_ref(&doc);
    a["additional_checks"][0]["claim"] = json!("analysis.current");
    assert!(audit(&ctx, &a, cited).is_ok());
    a["additional_checks"][0]["claim"] = a["additional_checks"][0]["quote"].clone();
    assert_eq!(audit(&ctx, &a, cited), Err("EVIDENCE_MISMATCH"));
    a["additional_checks"][0]["claim"] = json!("analysis.feasibility");
    a["analysis"]["feasibility"] = json!("文档未提到这句话");
    assert_eq!(audit(&ctx, &a, cited), Err("EVIDENCE_MISMATCH"));
}

#[test]
fn distinct_claims_cannot_share_a_check_id() {
    let (ctx, mut a, doc) = example();
    let cited = std::slice::from_ref(&doc);
    let mut item = a["additional_checks"][0].clone();
    item["claim"] = json!("analysis.feasibility");
    a["additional_checks"].as_array_mut().unwrap().push(item);
    assert_eq!(audit(&ctx, &a, cited), Err("UNKNOWN_CHECK"));
    a["additional_checks"][1]["id"] = json!("A2");
    assert!(audit(&ctx, &a, cited).is_ok());
}

#[test]
fn scope_references_are_not_rule_ids() {
    let rule = json!({"id":"B1","source":"row1","behavior":"first only","test":"overlap"});
    let rows = json!([{"files":{"scope.md":"goal"},"rules":[rule]},{"files":{"design.md":"plan"},"rules":[rule]}]);
    let input = json!({"gate":3,"phase":"R1","source":{"workflow":"v2","product_version":version(),"entries":{"row1":"booking"}},"prior":rows,"approved":[true,true]});
    let (ctx, _) = projection::project(&input).unwrap();
    let contract = text(&ctx["contract"]).unwrap();
    assert!(!contract.contains("第一关在 risk 内"));
    assert!(contract.contains("唯一合法值为 \"U1\""));
    let demo = contract
        .split_once("第一组示例 ")
        .unwrap()
        .1
        .split_once('。')
        .unwrap()
        .0;
    let mut answer: Value = serde_json::from_str(demo).unwrap();
    output::check(&ctx, answer.clone()).unwrap();
    answer["plan"][0]["source"] = json!("B1");
    assert_eq!(output::check(&ctx, answer.clone()).unwrap_err(), "PLAN");
    answer["plan"][0]["source"] = json!("row1");
    answer["plan"][0]["covers"] = json!(["G2/B1"]);
    assert_eq!(
        output::check(&ctx, answer).unwrap_err(),
        "INCOMPLETE_UPSTREAM"
    );
}

#[test]
fn grouped_reference_is_bound_to_approved_source_and_keeps_exact_coverage() {
    let rule = json!({"id":"B1","source":"row1","behavior":"one booking","test":"overlap"});
    let mut ctx =
        json!({"gate":3,"assured":true,"prior_rules":[[rule],[rule]],"prior_approved":[true,true]});
    let original = json!([{"source":"row1","covers":"U1"}]);
    let mut p = original.clone();
    expand_refs(&ctx, &mut p).unwrap();
    assert_eq!(p[0]["covers"], json!(["G1/B1", "G2/B1"]));
    plan(&ctx, &p).unwrap();
    ctx["prior_approved"][1] = json!(false);
    let mut p = original.clone();
    expand_refs(&ctx, &mut p).unwrap();
    assert_eq!(plan(&ctx, &p), Err("INCOMPLETE_UPSTREAM"));
    p[0]["source"] = json!("row2");
    assert_eq!(plan(&ctx, &p), Err("BAD_UPSTREAM"));
    p[0]["covers"] = json!("U2");
    assert_eq!(expand_refs(&ctx, &mut p), Err("PLAN"));
    for key in ["U0", "U99", "G2/B1", "B1"] {
        let mut bad = original.clone();
        bad[0]["covers"] = json!(key);
        assert_eq!(expand_refs(&ctx, &mut bad), Err("BAD_UPSTREAM"));
    }
}

#[test]
fn independent_test_is_not_a_new_business_commitment() {
    let rule = json!({"id":"B1","source":"row1","behavior":"first only","test":"overlap"});
    let mut prior = vec![];
    for gate in 1..=4 {
        let input = json!({"gate":gate,"phase":"R2","source":{"workflow":"v2","product_version":version(),"entries":{"row1":"booking"}},"prior":prior,"approved":vec![true;gate-1]});
        let (ctx, _) = projection::project(&input).unwrap();
        let contract = text(&ctx["contract"]).unwrap();
        assert!(!contract.contains("{scope_note}"));
        assert_eq!(contract.contains(ANALYSIS), gate == 1);
        assert_eq!(contract.contains(BOUNDARY), gate > 1);
        assert!(contract.contains("additional_checks"));
        prior.push(json!({"files":{"scope.md":"goal"},"rules":[rule]}));
    }
}
