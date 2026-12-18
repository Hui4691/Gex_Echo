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

/// On the assured path explanation and literal evidence occupy distinct fields.
/// Never extract an apparently usable substring from a model's explanation.
pub(super) fn question(
    row: &Value,
    files: &serde_json::Map<String, Value>,
    assured: bool,
) -> Result<()> {
    if assured && row["status"] == "resolved" {
        if !fields(row, &["status", "file", "quote", "reason"]) {
            return Err("BAD_FORMAT");
        }
        text(&row["reason"])?;
        let file = text(&row["file"])?;
        let quote = text(&row["quote"])?;
        return if files
            .get(file)
            .and_then(Value::as_str)
            .is_some_and(|s| s.contains(quote))
        {
            Ok(())
        } else {
            Err("RESTATE_QUOTE_MISMATCH")
        };
    }
    if !fields(row, &["status", "reason"]) {
        return Err("BAD_FORMAT");
    }
    let reason = text(&row["reason"])?.trim();
    match row["status"].as_str() {
        Some("resolved")
            if !files
                .values()
                .any(|v| v.as_str().is_some_and(|s| s.contains(reason))) =>
        {
            Err("RESTATE_QUOTE_MISMATCH")
        }
        Some("resolved" | "minor") => Ok(()),
        _ => Err("OPEN_DELIVERY_GAP"),
    }
}

#[test]
fn resolved_question_binds_literal_to_one_file() {
    let files = json!({"prd.md":"已有共享日历，可在确认前统一核对时段。","acceptance.md":"先启用日历检查。"});
    let check = |r: &Value, assured| question(r, files.as_object().unwrap(), assured);
    let old = json!({"status":"resolved","reason":"已有共享日历"});
    check(&old, false).unwrap();
    assert_eq!(check(&old, true), Err("BAD_FORMAT"));
    let mut q = json!({"status":"resolved","file":"prd.md","quote":"已有共享日历","reason":"已有日历提供录入依据"});
    check(&q, true).unwrap();
    for bad in [
        "先启用日历检查。",
        "背景中「已有共享日历」已说明来源",
        "已有共享日历。",
    ] {
        q["quote"] = json!(bad);
        assert_eq!(check(&q, true), Err("RESTATE_QUOTE_MISMATCH"));
    }
    q["file"] = json!("acceptance.md");
    q["quote"] = json!("先启用日历检查。");
    check(&q, true).unwrap();
    q["status"] = json!("minor");
    assert_eq!(check(&q, true), Err("BAD_FORMAT"));
    check(&json!({"status":"minor","reason":"仅为配色偏好"}), true).unwrap();
}
