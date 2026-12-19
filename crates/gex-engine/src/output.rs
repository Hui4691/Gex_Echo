use super::*;
use gex_core::{
    checks::{self, compose, exact},
    records,
};
use gex_delivery::validate_diagrams;

fn draft(ctx: &Value, raw: &Value, changes: &mut Value) -> Result<(Value, Value)> {
    let v2 = ctx["workflow"] == "v2";
    let gate = ctx["gate"].as_u64().ok_or("BAD_GATE")?;
    let content = match (v2, gate) {
        (true, 1) => checks::brief(raw)?,
        (true, 4) => compose::compose(&ctx["prior"], raw)?,
        _ => raw.clone(),
    };
    let evidence = checks::candidate(&content, ctx)?;
    if let Some(peers) = ctx.get("handoffs") {
        gex_core::workflow::portfolio::handoffs(text(&content["files"]["design.md"])?, peers)?;
    }
    let changes = changes.as_object_mut().ok_or("BAD_CHANGE")?;
    for (k, v) in changes.iter() {
        if k.trim().is_empty() || text(v).is_err() {
            return Err("BAD_CHANGE");
        }
    }
    if v2 {
        validate_diagrams(&content["files"])?;
        let detail = &ctx["amendment"];
        if let Some(previous) = detail.get("previous") {
            let old = records::index(previous, &detail["changes"])?;
            for id in detail["preserved"].as_array().ok_or("BAD_CHANGE")? {
                let key = text(id)?;
                if let Some(v) = detail["changes"].get(key) {
                    changes.entry(key).or_insert_with(|| v.clone());
                }
            }
            let updated = records::index(&content, &json!(changes))?;
            for id in detail["preserved"].as_array().ok_or("BAD_CHANGE")? {
                let key = text(id)?;
                if old.contains_key(key) && updated.get(key) != old.get(key) {
                    return Err("OUTSIDE_AMENDMENT");
                }
            }
        }
    } else if gate == 3 {
        checks::preview::actions(&content["files"])?;
    }
    Ok((content, evidence))
}
fn worker(ctx: &Value, mut answer: Value, mut keys: Vec<&str>) -> Result<(Value, Vec<Value>)> {
    let v2 = ctx["workflow"] == "v2";
    if v2 && ctx["gate"] == 1 {
        if !matches!(
            answer["disposition"].as_str(),
            Some("proceed" | "defer" | "stop")
        ) {
            return Ok((
                json!({"verdict":"REVISE","reason":"请明确本期整体建议为实施、暂缓或不做。"}),
                vec![],
            ));
        }
        keys.push("disposition");
    }
    if v2 && answer.get("business_keys").is_some() {
        keys.push("business_keys");
        if !answer["business_keys"].is_object() {
            return Err("BAD_BUSINESS_KEYS");
        }
    }
    if ctx["assured"] == true
        && let Some(rows) = answer.get("qualifications")
    {
        keys.push("qualifications");
        let mut seen = std::collections::BTreeSet::new();
        for row in rows
            .as_array()
            .filter(|a| a.len() <= 100)
            .ok_or("BAD_FORMAT")?
        {
            exact(row, &["claim", "kind"])?;
            let claim = text(&row["claim"])?.trim();
            if !seen.insert(claim)
                || !matches!(text(&row["kind"])?, "conditional" | "proposed" | "gap")
            {
                return Err("BAD_QUALIFICATION");
            }
            if !answer["candidate"]["files"]
                .as_object()
                .ok_or("BAD_FORMAT")?
                .values()
                .any(|v| v.as_str().is_some_and(|s| s.contains(claim)))
            {
                if v2
                    && ctx["gate"] == 3
                    && answer["report"].as_str().is_some_and(|s| s.contains(claim))
                {
                    return Ok((
                        json!({"verdict":"REVISE","reason":"BAD_QUALIFICATION：限定条件只出现在自检报告。请把各项条件及影响写入 controls.md，逐字引用对应原句填入 qualifications，保留原有证据和已批规则。"}),
                        vec![],
                    ));
                }
                return Err("BAD_QUALIFICATION");
            }
        }
    }
    if ctx["assured"] == true
        && ctx["gate"] == 2
        && let Some(rows) = answer.get("invariants").cloned()
    {
        keys.push("invariants");
        if let Some(reason) = invariants::attach(&mut answer["candidate"], &rows)? {
            return Ok((json!({"verdict":"REVISE","reason":reason}), vec![]));
        }
    }
    keys.extend(["candidate", "changes", "report"]);
    exact(&answer, &keys)?;
    text(&answer["report"])?;
    let mut changes = answer["changes"].clone();
    let (content, evidence) = match draft(ctx, &answer["candidate"], &mut changes) {
        Ok(result) => result,
        Err("G2_SCENARIO_REQUIRED") => {
            return Ok((
                json!({"verdict":"NEEDS_INPUT","reopen_gate":2,"question":"新增业务规则缺少第二关验收场景。请回复「更正G2：规则及预期结果」，或说明为何沿用原规则。"}),
                vec![],
            ));
        }
        Err(code) => {
            return Ok((
                json!({"verdict":"REVISE","reason":repair_reason(code)}),
                vec![],
            ));
        }
    };
    answer["changes"] = changes;
    answer["candidate"] = json!(hash(&content)?);
    answer["machine"] = json!("PASS");
    answer["check_evidence"] = evidence;
    Ok((answer, vec![content]))
}
fn reviewer(ctx: &Value, mut answer: Value, mut keys: Vec<&str>) -> Result<(Value, Vec<Value>)> {
    if let Some(findings) = ctx["findings"].as_object() {
        keys.push("rechecks");
        let results = answer["rechecks"]
            .as_object()
            .filter(|m| m.keys().eq(findings.keys()))
            .ok_or("BAD_FORMAT")?;
        for result in results.values() {
            exact(result, &["observation", "actual"])?;
            if !ctx["plan"]
                .as_array()
                .is_some_and(|plan| plan.iter().any(|item| item["id"] == result["observation"]))
            {
                return Err("UNKNOWN_CHECK");
            }
            text(&result["actual"])?;
        }
    }
    if ctx["assured"] == true && answer.get("additional_checks").is_some() {
        keys.push("additional_checks");
    }
    if let Some(rows) = ctx.get("invariants") {
        keys.push("measured");
        if let Some(reason) = invariants::compare(rows, &answer["measured"])? {
            return Ok((
                json!({"verdict":"REVISE","reason":reason,"findings":[reason]}),
                vec![],
            ));
        }
    }
    keys.extend(["observations", "decision_checks"]);
    let analysis = ctx["workflow"] == "v2" && ctx["gate"] == 1;
    if analysis {
        let decision = &answer["disposition"];
        if !matches!(decision.as_str(), Some("proceed" | "defer" | "stop"))
            || decision != &ctx["disposition"]
        {
            return Ok((
                json!({"verdict":"REVISE","reason":"本期整体建议未通过独立核对。请核实范围、判断依据和实施、暂缓或不做的结论。"}),
                vec![],
            ));
        }
        keys.extend(["analysis", "disposition"]);
        checks::analysis_evidence(&ctx["candidate"]["files"], &answer["analysis"])?;
    }
    if !analysis || answer.get("report").is_some() {
        keys.push("report");
        text(&answer["report"])?;
    }
    exact(&answer, &keys)?;
    let proposals = ctx["proposed_changes"].as_object().ok_or("BAD_CHANGE")?;
    let conclusions = answer["decision_checks"]
        .as_object()
        .filter(|m| m.keys().eq(proposals.keys()))
        .ok_or("UNCHECKED_DECISION")?;
    for (key, conclusion) in conclusions {
        if text(conclusion)?.trim() == text(&proposals[key])?.trim() {
            return Err("UNCHECKED_DECISION");
        }
    }
    let evidence = checks::review(&answer["observations"], ctx)?;
    if answer.get("report").is_none() {
        answer["report"] = json!(format!("独立核验通过，共 {} 项", evidence["observed"]));
    }
    answer["machine"] = json!("PASS");
    answer["blockers"] = json!([]);
    if let Some(excluded) = evidence["excluded"].as_array() {
        let mut report = text(&answer["report"])?.to_owned();
        for entry in excluded {
            report.push_str(&format!(
                "\n未计入通过项的范围外假设 {}　{}",
                text(&entry["id"])?,
                text(&entry["reason"])?
            ));
        }
        answer["report"] = json!(report);
    }
    answer["check_evidence"] = evidence;
    Ok((answer, vec![]))
}

pub(super) fn check(ctx: &Value, mut answer: Value) -> Result<(Value, Vec<Value>)> {
    let phase = text(&ctx["phase"])?;
    let v2 = ctx["workflow"] == "v2";
    let mut keys = vec!["verdict"];
    match answer["verdict"].as_str() {
        Some("NEEDS_INPUT") => {
            keys.push("question");
            if v2 && let Some(g) = answer.get("reopen_gate") {
                if !g
                    .as_u64()
                    .is_some_and(|n| n > 0 && n < ctx["gate"].as_u64().unwrap_or(0))
                {
                    return Err("BAD_GATE");
                }
                keys.push("reopen_gate");
            }
            exact(&answer, &keys)?;
            text(&answer["question"])?;
        }
        Some("REVISE") if phase == "R2" => {
            keys.push("reason");
            if v2 && let Some(issues) = answer.get("findings") {
                keys.push("findings");
                for issue in issues
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or("MISSING_FINDINGS")?
                {
                    text(issue)?;
                }
            }
            exact(&answer, &keys)?;
            text(&answer["reason"])?;
        }
        Some("PASS") => {
            if v2 && answer.get("risk").is_some() {
                keys.push("risk");
            }
            match phase {
                "W" => return worker(ctx, answer, keys),
                "R1" => {
                    keys.push("plan");
                    exact(&answer, &keys)?;
                    if ctx["assured"] == true && ctx["gate"] != 1 {
                        assurance::expand_refs(ctx, &mut answer["plan"])?;
                    }
                    checks::plan(&answer["plan"], ctx)?;
                    if ctx["assured"] == true {
                        assurance::plan(ctx, &answer["plan"])?;
                    }
                }
                "R2" => return reviewer(ctx, answer, keys),
                _ => return Err("INVALID_SCOPE"),
            }
        }
        _ => return Err("BAD_VERDICT"),
    }
    Ok((answer, vec![]))
}

fn repair_reason(code: &str) -> String {
    let hint = match code {
        "MAP_NEEDS_ONE_PATH_PER_SCENARIO" => {
            "。map.md 每个场景一行，如 S1: fill@name submit。动作间用空格，点击直接写标记，样本放控件属性。"
        }
        "CHECK_CONTROLS" => {
            "。每条路径 1–16 步，操作目标须在初始 HTML 声明唯一 data-pm，不能只由脚本动态生成。"
        }
        "PAGE_ORDER" => {
            "。controls.md 按 map.md 的编号顺序逐页写二级标题，如 ## P1 访客入口。核对缺页、重号和顺序。"
        }
        _ => "",
    };
    format!("程序预检失败 {code}{hint}")
}

#[test]
fn report_only_conditions_are_returned_without_approving_the_draft() {
    let ctx = json!({"workflow":"v2","assured":true,"gate":3});
    let mut draft = json!({"report":"条件尚待核对","candidate":{"files":{"controls.md":"操作说明"}},"qualifications":[{"claim":"条件尚待核对","kind":"gap"}]});
    let (reply, objects) = worker(&ctx, draft.clone(), vec![]).unwrap();
    assert!(objects.is_empty());
    assert_eq!(reply["verdict"], "REVISE");
    assert!(reply["reason"].as_str().unwrap().contains("controls.md"));
    draft["report"] = json!("其他说明");
    assert_eq!(
        worker(&ctx, draft, vec![]).unwrap_err(),
        "BAD_QUALIFICATION"
    );
    assert!(repair_reason("CHECK_CONTROLS").contains("data-pm"));
    assert_eq!(repair_reason("UNRELATED"), "程序预检失败 UNRELATED");
}
