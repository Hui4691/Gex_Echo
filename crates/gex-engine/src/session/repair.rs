use serde_json::{Value, json};

// Give a structural correction only on failure. Never choose a verdict or
// amend a submitted plan on the reviewer's behalf.
pub(super) fn submission_error(ctx: &Value, payload: &Value, code: &str) -> Value {
    let mut out = json!({"error":code,"field":"payload"});
    if ctx["phase"] == "R1"
        && ctx["gate"] == 1
        && ctx["workflow"] == "v2"
        && (code == "BAD_VERDICT"
            || payload["verdict"] == "PASS"
                && payload.as_object().is_some_and(|fields| {
                    fields
                        .keys()
                        .any(|k| !matches!(k.as_str(), "verdict" | "plan" | "risk"))
                }))
    {
        out["repair"] = json!(
            "核对 payload.verdict。计划完成时仅提交 verdict=PASS、plan 数组和可选 risk，分流字段使用 risk.track，依据回执放在外层 evidence_refs。需澄清时按合同提交 NEEDS_INPUT 和 question。仅剩一次修正。"
        );
    }
    if ctx["phase"] == "R2"
        && ctx["workflow"] == "v2"
        && matches!(code, "OBSERVATIONS" | "OPEN_BLOCKER")
        && let Some(plan) = ctx["plan"].as_array().filter(|p| !p.is_empty())
    {
        // Only quote identifiers from the frozen plan already visible to R2.
        // Bound the failure message even for 100 checks with long identifiers.
        let rows = payload["observations"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let seen: std::collections::BTreeSet<_> = rows
            .iter()
            .filter_map(|row| gex_core::checks::ident(&row["id"]).ok())
            .collect();
        let missing: Vec<_> = plan
            .iter()
            .filter_map(|item| gex_core::checks::ident(&item["id"]).ok())
            .filter(|id| !seen.contains(id))
            .collect();
        out["expected"] = json!(plan.len());
        out["received"] = json!(rows.len());
        out["missing_count"] = json!(missing.len());
        out["missing_ids"] = json!(missing.iter().take(6).collect::<Vec<_>>());
        out["repair"] = json!(
            "按冻结 plan 逐项独立核验，payload.observations 须完整提交，每个计划 ID 恰好一次。核对漏项（最多列前六项）、重复和计划外编号。依据不足按合同处理，不得编造观察。仅剩一次修正。"
        );
    }
    out
}

#[test]
fn plan_repair_preserves_the_error_and_never_supplies_a_verdict() {
    let mut ctx = json!({"phase":"R1","gate":1,"workflow":"v2"});
    let invalid = json!({"plan":[],"verified_facts":[]});
    let err = submission_error(&ctx, &invalid, "BAD_VERDICT");
    assert_eq!(err["error"], "BAD_VERDICT");
    assert!(err["repair"].as_str().unwrap().contains("NEEDS_INPUT"));
    assert!(err.get("verdict").is_none());
    assert!(
        submission_error(
            &ctx,
            &json!({"verdict":"PASS","plan":[],"extra":true}),
            "FIELDS"
        )["repair"]
            .is_string()
    );
    assert!(
        submission_error(&ctx, &json!({"verdict":"PASS","plan":[]}), "PLAN")
            .get("repair")
            .is_none()
    );
    ctx["phase"] = json!("R2");
    assert_eq!(
        submission_error(&ctx, &invalid, "BAD_VERDICT"),
        json!({"error":"BAD_VERDICT","field":"payload"})
    );
}

#[test]
fn repair_limits_large_plans_and_only_returns_frozen_ids() {
    let plan: Vec<_> = (1..=100)
        .map(|n| json!({"id":format!("P{n}"),"source":"PRIVATE"}))
        .collect();
    let ctx = json!({"phase":"R2","workflow":"v2","gate":1,"plan":plan});
    let err = submission_error(&ctx, &json!({"observations":"PRIVATE"}), "OBSERVATIONS");
    assert_eq!(err["received"], 0);
    assert_eq!(err["expected"], 100);
    assert_eq!(err["missing_count"], 100);
    assert_eq!(
        err["missing_ids"],
        json!(["P1", "P2", "P3", "P4", "P5", "P6"])
    );
    assert!(!err.to_string().contains("PRIVATE"));
}
#[test]
fn repeated_or_foreign_results_never_echo_payload_or_grant_a_receipt() {
    let ctx = json!({"phase":"R2","workflow":"v2","gate":1,"plan":[{"id":"T1"},{"id":"T2"}]});
    for id in ["T2", "FOREIGN_ID"] {
        let payload = json!({"observations":[{"id":"T2","actual":"PRIVATE","evidence":[]},{"id":id,"actual":"PRIVATE","evidence":[]}]});
        for code in ["OBSERVATIONS", "OPEN_BLOCKER"] {
            let out = submission_error(&ctx, &payload, code);
            assert_eq!(out["error"], code);
            assert_eq!(out["missing_ids"], json!(["T1"]));
            assert_eq!(out["received"], 2);
            assert!(out.get("receipt").is_none() && out.get("verdict").is_none());
            assert!(!out.to_string().contains("PRIVATE"));
            assert!(!out.to_string().contains("FOREIGN_ID"));
        }
        for (phase, workflow, code) in [
            ("W", "v2", "OBSERVATIONS"),
            ("R1", "v2", "OBSERVATIONS"),
            ("R2", "v1", "OBSERVATIONS"),
            ("R2", "v2", "OTHER_ERROR"),
        ] {
            let mut other = ctx.clone();
            other["phase"] = json!(phase);
            other["workflow"] = json!(workflow);
            assert_eq!(
                submission_error(&other, &payload, code),
                json!({"error":code,"field":"payload"})
            );
        }
    }
}
