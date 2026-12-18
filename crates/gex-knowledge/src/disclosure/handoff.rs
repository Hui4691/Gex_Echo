//! Compare the blind restatement only after it has been frozen. The initial
//! prompt still contains just the deliverables, never the checklist or plan.
use super::*;
pub(super) fn verify(base: &Value, answer: &mut Value, metrics: &mut Value) -> Result<()> {
    let behavior = text(&base["restatement"]["behavior"])?;
    let rules = base["candidate"]["rules"].as_array().ok_or("RULES")?;
    let checks = answer["handoff_checks"]
        .as_object()
        .filter(|m| m.len() == rules.len())
        .ok_or("UNCHECKED_RESTATEMENT")?;
    let mut issues = vec![];
    for rule in rules {
        let id = text(&rule["id"])?;
        let check = checks.get(id).ok_or("UNCHECKED_RESTATEMENT")?;
        if !fields(check, &["quote", "reason", "status"]) {
            return Err("BAD_FORMAT");
        }
        let quote = text(&check["quote"])?;
        if !behavior.contains(quote) {
            return Err("RESTATE_QUOTE_MISMATCH");
        }
        let reason = text(&check["reason"])?;
        match text(&check["status"])? {
            "match" => {}
            "conflict" | "unknown" => {
                issues.push(format!("{id} 与复述「{quote}」待核对。{reason}"))
            }
            _ => return Err("BAD_FORMAT"),
        }
    }
    metrics["handoff_checks"] = answer
        .as_object_mut()
        .and_then(|m| m.remove("handoff_checks"))
        .ok_or("UNCHECKED_RESTATEMENT")?;
    if !issues.is_empty() {
        *answer = json!({"verdict":"REVISE","reason":"交付文件不足以独立复现已确认规则。","findings":issues})
    }
    Ok(())
}

#[test]
fn empty_question_list_does_not_waive_rule_comparison() {
    let mut base = json!({"candidate":{"rules":[{"id":"B1"}]},"restatement":{"behavior":"允许两单生效","open_questions":[]}});
    let mut metrics = json!({});
    assert_eq!(
        verify(&base, &mut json!({"verdict":"PASS"}), &mut metrics),
        Err("UNCHECKED_RESTATEMENT")
    );
    let mut review = json!({"verdict":"PASS","handoff_checks":{"B1":{"quote":"只接受首单","status":"match","reason":"核对终态"}}});
    assert_eq!(
        verify(&base, &mut review, &mut metrics),
        Err("RESTATE_QUOTE_MISMATCH")
    );
    base["restatement"]["behavior"] = json!("首次生效，只接受首单");
    verify(&base, &mut review, &mut metrics).unwrap();
    assert_eq!(review, json!({"verdict":"PASS"}));
    base["restatement"]["behavior"] = json!("允许两单生效");
    review = json!({"verdict":"PASS","handoff_checks":{"B1":{"quote":"允许两单生效","status":"conflict","reason":"只能首单有效"}}});
    verify(&base, &mut review, &mut metrics).unwrap();
    assert_eq!(review["verdict"], "REVISE");
}
