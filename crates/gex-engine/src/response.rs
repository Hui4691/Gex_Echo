//! Only the final Pi text response may have a single, complete JSON fence.
//! Verify the original wire digest first. No recovery from partial JSON.
use super::*;
pub(super) fn parse(raw: &str, proof: &mut Value) -> Result<Value> {
    if proof["harness"] == "pi" {
        let s = raw.trim();
        if let Some(rest) = s
            .strip_prefix("```json\n")
            .or_else(|| s.strip_prefix("```json\r\n"))
        {
            let body = rest.strip_suffix("\n```").ok_or("INVALID_JSON")?;
            let parsed = decode(body.as_bytes())?;
            if !parsed.is_object() {
                return Err("INVALID_JSON");
            }
            proof["envelope"] = json!("json-fence");
            proof["content_sha256"] = json!(sha256(body.as_bytes()));
            return Ok(parsed);
        }
    }
    decode(raw.as_bytes())
}

pub(super) fn can_correct(ctx: &Value, proof: &Value) -> bool {
    proof["harness"] == "pi" && ctx["workflow"] == "v2" && ctx["assured"] == true
}

/// Never infer the missing verdict,
/// change the candidate or pass the previous response to another role.
pub(super) fn correction(
    ctx: &Value,
    proof: &Value,
    answer: &Value,
) -> Option<(&'static str, &'static str)> {
    if !can_correct(ctx, proof) {
        return None;
    }
    match ctx["phase"].as_str()? {
        "R1" if answer.get("verdict").is_none()
            && answer["plan"].as_array().is_some_and(|p| !p.is_empty())
            && answer
                .as_object()?
                .keys()
                .all(|k| matches!(k.as_str(), "plan" | "risk")) =>
        {
            Some((
                "BAD_VERDICT",
                "上一份计划漏填 verdict。重新独立判断并提交完整 JSON，先写顶层 verdict。计划完成时用 PASS 和 plan，确需澄清用 NEEDS_INPUT 和 question。只锁业务结果，允许等效实现。仅一次修正。",
            ))
        }
        "R2" if answer["verdict"] == "PASS"
            && ctx["qualifications"]
                .as_array()
                .is_some_and(|q| !q.is_empty())
            && answer["additional_checks"]
                .as_array()
                .is_some_and(|checks| {
                    ctx["qualifications"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|q| {
                            !checks
                                .iter()
                                .any(|c| c["kind"] == q["kind"] && c["claim"] == q["claim"])
                        })
                }) =>
        {
            Some((
                "UNCHECKED_QUALIFICATION",
                "上次漏核工作稿中的限定条件。请独立复核并重交完整 JSON。若通过，有 counterexample 的计划首项需在对应 observation 中附 decision_quote，逐字引用 scope.md 的一整句决策正文（含标点，排除规则行）。analysis 也逐字引整句。对 qualifications 每条另写一项 additional_checks，逐字沿用 claim 和 kind，含 id、base、step、expected、actual、impact、verify。不成立则指出缺陷，不可直接通过。",
            ))
        }
        "R2" if answer["verdict"] == "PASS"
            && answer["additional_checks"]
                .as_array()
                .is_some_and(|checks| {
                    checks.iter().any(|c| {
                        c.get("base").is_some()
                            && ["step", "expected", "actual"]
                                .iter()
                                .any(|k| text(&c[k]).is_err())
                    })
                }) =>
        {
            Some((
                "MISSING_CONTENT",
                "上次 additional_checks 缺少观察。按原计划独立核实每项，逐项给出 step、expected、actual，保留原有依据和其余必填字段，重交完整 JSON。actual 只写实际观察，不能用计划代替。证据不足时不得通过。",
            ))
        }
        "R2" if ctx["gate"] == 1
            && answer["verdict"] == "PASS"
            && answer["analysis"].is_object() =>
        {
            Some((
                "G1_ANALYSIS_EVIDENCE",
                "上一份 analysis 引文未通过原文校验。请独立复核并按合同重交完整结果。每项只引正文的一整句或一整行，逐字保留标点，禁止拼接相邻行。没有依据不能通过。仅一次修正。",
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
#[test]
fn only_known_format_failures_can_be_corrected() {
    let ctx = json!({"phase":"R1","workflow":"v2","assured":true,"gate":3});
    let pi = json!({"harness":"pi"});
    let plan = json!({"plan":[{"id":"T1"}]});
    assert_eq!(correction(&ctx, &pi, &plan).unwrap().0, "BAD_VERDICT");
    for wrong in [
        json!({"plan":[]}),
        json!({"plan":[1],"verdict":"UNKNOWN"}),
        json!({"plan":[1],"claim":"other"}),
    ] {
        assert!(correction(&ctx, &pi, &wrong).is_none());
    }
    assert!(correction(&ctx, &json!({"harness":"codex"}), &plan).is_none());
    let pass = json!({"verdict":"PASS","analysis":{}});
    let mut r = json!({"phase":"R2","workflow":"v2","assured":true,"gate":1});
    assert_eq!(
        correction(&r, &pi, &pass).unwrap().0,
        "G1_ANALYSIS_EVIDENCE"
    );
    let mut qualified = r.clone();
    qualified["qualifications"] = json!([{"kind":"gap","claim":"pending"}]);
    let mut incomplete = pass.clone();
    incomplete["additional_checks"] = json!([]);
    assert_eq!(
        correction(&qualified, &pi, &incomplete).unwrap().0,
        "UNCHECKED_QUALIFICATION"
    );
    incomplete["additional_checks"] = qualified["qualifications"].clone();
    assert_eq!(
        correction(&qualified, &pi, &incomplete).unwrap().0,
        "G1_ANALYSIS_EVIDENCE"
    );
    qualified["gate"] = json!(3);
    incomplete["additional_checks"][0]["base"] = json!("T2");
    assert_eq!(
        correction(&qualified, &pi, &incomplete).unwrap().0,
        "MISSING_CONTENT"
    );
    for key in ["step", "expected", "actual"] {
        incomplete["additional_checks"][0][key] = json!("observed");
    }
    assert!(correction(&qualified, &pi, &incomplete).is_none());
    r["gate"] = json!(2);
    assert!(correction(&r, &pi, &pass).is_none());
}

#[cfg(test)]
#[test]
fn only_one_whole_object_is_eligible() {
    let wrap = |v: &str| format!("```json\n{v}\n```");
    let ok = wrap(r#"{"verdict":"PASS"}"#);
    let mut p = json!({"harness":"pi","text_sha256":sha256(ok.as_bytes())});
    assert_eq!(parse(&ok, &mut p).unwrap()["verdict"], "PASS");
    assert_eq!(p["text_sha256"], sha256(ok.as_bytes()));
    assert_eq!(p["envelope"], "json-fence");
    for bad in [
        wrap("[]"),
        wrap("{} {}"),
        wrap(r#"{"a":1,"a":2}"#),
        format!("ok{ok}"),
        format!("{ok} ok"),
        format!("{ok}\n{ok}"),
        wrap("{"),
    ] {
        assert!(parse(&bad, &mut p).is_err());
    }
    assert!(parse(&ok, &mut json!({"harness":"codex"})).is_err());
}
