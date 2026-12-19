use super::*;

#[test]
fn exact_rule_quote_is_pinned_and_does_not_change_the_old_plan() {
    let old = "ebbd0bdb0efad9b9dcd7be2ac1a1a5c6c72983252246a6f95d5aa8eaeb8af0d3";
    let new = assurance::quote_version();
    assert_ne!(new, old);
    for gate in 1..=4 {
        let mut input = json!({"gate":gate,"phase":"R2","source":{"workflow":"v2","product_version":old,"entries":{"row1":"need"}},
            "prior":vec![json!({"files":{"scope.md":"prior"},"rules":[]});gate-1],"approved":vec![true;gate-1]});
        let (earlier, _) = project(&input).unwrap();
        assert_eq!(earlier["assured"], true);
        let body = earlier["contract"].as_str().unwrap();
        let legacy = "quote 逐字引用含编号的完整规则，不附列表符或表格符。引用 acceptance.md 时使用带编号的 test 原文。";
        assert_eq!(body.matches(legacy).count(), 1);
        input["source"]["product_version"] = json!(new);
        let (current, _) = project(&input).unwrap();
        let expected = body.replace(legacy,"quote 严格等于“[规则id] ”加 candidate.rules 中对应的 behavior 原值（acceptance.md 改用 test）。只引这一条，勿附相邻正文、列表符或表格符。");
        let expected = if gate == 1 {
            expected
        } else {
            expected.replace("quote 只填独立证据原文。其余新增前提在 claim 逐字引用候选稿。", "设计机制的推演和反例写入 observations.actual，不能用需求证明实现已存在。additional_checks 只补查外部事实前提及 qualifications。verified 的 source 用原始 ID（如 row1，勿加 entry/），quote 只填支持该事实的独立原文。claim 逐字引候选。")
        };
        let expected = if gate == 2 {
            expected
                + "\n逐项区分目标、已写明的产品机制和推测。必要前提不等于已实现的设计。若必验结果要靠你替工作稿补出关键步骤才能成立，按有依据的缺口退回；等价方案能证明结果即可。"
        } else {
            expected
        };
        assert_eq!(current["contract"], expected);
        assert!(current.get("bind_checks").is_none());
        input["source"]["product_version"] = json!(assurance::linked_version());
        let (linked, _) = project(&input).unwrap();
        if gate > 1 {
            assert_eq!(linked["bind_checks"], true);
            assert_eq!(linked["contract"], expected + assurance::PLAN_LINK);
        } else {
            assert_eq!(linked["contract"], expected);
            assert!(linked.get("bind_checks").is_none());
        }
        assert!(linked.get("bind_scenarios").is_none());
        input["source"]["product_version"] = json!(assurance::scenario_version());
        let (latest, _) = project(&input).unwrap();
        if gate == 4 {
            assert_eq!(latest["bind_checks"], true);
            assert_eq!(latest["bind_scenarios"], true);
            assert_eq!(
                latest["contract"],
                format!(
                    "{}\n{}",
                    linked["contract"].as_str().unwrap(),
                    assurance::SCENARIO_LINK
                )
            );
        } else {
            assert_eq!(latest["contract"], linked["contract"]);
            assert!(latest.get("bind_scenarios").is_none());
        }
        input["source"]["product_version"] = json!("stale");
        assert_eq!(project(&input).unwrap_err(), "STALE_BINDING");
    }
}

#[test]
fn review_outcomes_are_scoped_and_keep_frozen_tasks_intact() {
    let rule = json!({"id":"B1","source":"row1","behavior":"first only","test":"overlap"});
    let mut prior = vec![];
    for gate in 1..=4 {
        for phase in ["R1", "R2", "W"] {
            let mut input = json!({"gate":gate,"phase":phase,"source":{"workflow":"v2","product_version":assurance::scenario_version(),"entries":{"row1":"booking"}},"prior":prior,"approved":vec![true;gate-1]});
            let (old, _) = project(&input).unwrap();
            input["source"]["product_version"] = json!(review_version());
            let (new, _) = project(&input).unwrap();
            if phase == "R2" && gate == 3 {
                assert_eq!(new["qualifications"], json!([]));
                assert!(old.get("qualifications").is_none());
            }
            let body = text(&new["contract"]).unwrap();
            assert_eq!(
                body.contains(assurance::OUTCOMES),
                phase != "W" && gate <= 3
            );
            assert_eq!(
                body.contains(assurance::PROTOTYPE),
                phase != "W" && gate == 3
            );
            let original = body
                .replace(assurance::OUTCOMES, "")
                .replace(assurance::PROTOTYPE, "");
            assert_eq!(old["contract"], original);
            if phase == "R1" {
                assert!(new.get("candidate").is_none());
            }
        }
        prior.push(json!({"files":{"scope.md":"goal"},"rules":[rule]}));
    }
}
