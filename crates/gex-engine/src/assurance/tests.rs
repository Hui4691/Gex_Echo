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
