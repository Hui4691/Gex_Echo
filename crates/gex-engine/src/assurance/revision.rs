//! R1 proposes tests. Authority for a forced rewrite must come from elsewhere.
use super::*;

const UNBOUND: &str = "UNBOUND_REVISION";
const MISSING: &str = "MISSING_REVISION_BASIS";
pub(super) const CONTRACT: &str = include_str!("../../../../gex_echo/skills/review-revision.txt");

pub(crate) fn instructions(mut old: String) -> String {
    // Legacy tasks retain their original version and string-only findings.
    for obsolete in [
        "退回时 reason 概括原因，findings 字符串数组每项仅写一个可复验的失败后果。",
        r#"发现问题时返回 {"verdict":"REVISE","reason":"问题、证据与改法"}。"#,
    ] {
        old = old.replace(obsolete, "");
    }
    old.replace("在 reason 中指出", "在 failure 中指出")
        .replace("及修正方向", "及影响")
        + CONTRACT
}

fn origin(ctx: &Value, sources: &[Value], source: &str, quote: &str) -> Result<String> {
    let (area, key) = source.split_once('/').ok_or(UNBOUND)?;
    let body = match area {
        "entry" => &ctx["entries"][key],
        "answer" => {
            let i = index(key)?;
            &ctx["clarifications"][i]["answer"]
        }
        "task" | "project" => &ctx["effective_decisions"][area][key],
        "constraint" => {
            let mut matches = sources.iter().filter(|s| {
                s["kind"] == "constraint" && s["id"] == key && s.get("excerpt").is_none()
            });
            let first = matches.next().ok_or(UNBOUND)?;
            if matches.any(|s| s["sha256"] != first["sha256"] || s["text"] != first["text"]) {
                return Err(UNBOUND);
            }
            &first["text"]
        }
        _ => {
            let i = index(area.strip_prefix('G').ok_or(UNBOUND)?)?;
            if ctx["prior_approved"][i] != true
                || i + 1 >= ctx["gate"].as_u64().ok_or(UNBOUND)? as usize
            {
                return Err(UNBOUND);
            }
            let mut rules = ctx["prior_rules"][i]
                .as_array()
                .ok_or(UNBOUND)?
                .iter()
                .filter(|r| r["id"] == key);
            let rule = rules.next().ok_or(UNBOUND)?;
            if rules.next().is_some() {
                return Err(UNBOUND);
            }
            &rule["behavior"]
        }
    };
    let body = text(body).map_err(|_| UNBOUND)?;
    if !body.contains(quote) {
        return Err(UNBOUND);
    }
    Ok(sha256(body.as_bytes()))
}

fn index(n: &str) -> Result<usize> {
    let i = n.parse::<usize>().map_err(|_| UNBOUND)?;
    if i.to_string() != n {
        return Err(UNBOUND);
    }
    i.checked_sub(1).ok_or(UNBOUND)
}

pub(super) fn check(ctx: &Value, answer: &Value, sources: &[Value]) -> Result<Value> {
    exact(answer, &["verdict", "findings"]).map_err(|_| MISSING)?;
    let rows = answer["findings"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 100)
        .ok_or(MISSING)?;
    let plan = ctx["plan"].as_array().ok_or("PLAN")?;
    let mut lines = Vec::new();
    let mut proof = Vec::new();
    let mut seen = BTreeSet::new();
    for row in rows {
        exact(row, &["base", "source", "quote", "failure"]).map_err(|_| MISSING)?;
        let base = ident(&row["base"])?;
        if base != "additional" && !plan.iter().any(|p| p["id"] == base) {
            return Err("UNKNOWN_CHECK");
        }
        let source = text(&row["source"])?;
        let quote = text(&row["quote"])?;
        let failure = text(&row["failure"])?.trim();
        if failure == quote.trim() || !seen.insert(failure) {
            return Err("BAD_FINDING");
        }
        let version = origin(ctx, sources, source, quote)?;
        proof.push(json!({"base":base,"source":source,"source_hash":version,"quote_hash":sha256(quote.as_bytes())}));
        lines.push(format!("{base} 据 {source}「{quote}」：{failure}"));
    }
    // W sees exactly the same mandatory failures that the next R2 must recheck.
    Ok(
        json!({"verdict":"REVISE","reason":lines.join("\n"),"findings":lines,"revision_basis":proof}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context() -> Value {
        json!({"phase":"R2","gate":2,"assured":true,"workflow":"v2",
          "entries":{"row1":"访客提交预约，值班员需要避免重复占用。"},
          "clarifications":[{"answer":"允许改期"}],
          "prior_rules":[[{"id":"B1","behavior":"只允许首单生效","source":"row1"}]],
          "prior_approved":[true],"effective_decisions":{"task":{"D1":"按确认时间排序"},"project":{"D1":"保留操作记录"}},
          "candidate":{"files":{"proposal.md":"允许取消"}},
          "plan":[{"id":"T1","source":"row1","expected":"取消后归还名额","covers":["G1/B1"]}]})
    }

    fn issue(source: &str, quote: &str) -> Value {
        json!({"base":"T1","source":source,"quote":quote,"failure":"同时确认后两单都生效"})
    }

    #[test]
    fn only_admitted_sources_can_require_rework() {
        let ctx = context();
        let sources = [json!({"id":"C1","kind":"constraint","text":"保持唯一"})];
        for (source, quote) in [
            ("entry/row1", "避免重复占用"),
            ("answer/1", "允许改期"),
            ("task/D1", "按确认时间排序"),
            ("project/D1", "保留操作记录"),
            ("G1/B1", "只允许首单生效"),
            ("constraint/C1", "保持唯一"),
        ] {
            let result = finish(
                &ctx,
                json!({"verdict":"REVISE","findings":[issue(source,quote)]}),
                &sources,
            )
            .unwrap()
            .0;
            assert_eq!(result["verdict"], "REVISE");
            assert_eq!(
                result["revision_basis"][0]["quote_hash"],
                sha256(quote.as_bytes())
            );
            assert_eq!(result["findings"][0], result["reason"]);
            assert!(text(&result["reason"]).unwrap().contains(source));
        }
        for (source, quote) in [
            ("plan/T1", "取消后归还名额"),
            ("candidate/proposal.md", "允许取消"),
            ("entry/row1", "取消后归还名额"),
            ("answer/0", "允许改期"),
            ("answer/01", "允许改期"),
            ("project/D1", "按确认时间排序"),
            ("task/D1", "保留操作记录"),
            ("G2/B1", "只允许首单生效"),
            ("G1/B1", "取消后归还名额"),
            ("constraint/C1", "保持唯一"),
        ] {
            let response = json!({"verdict":"REVISE","findings":[issue(source,quote)]});
            assert_eq!(finish(&ctx, response, &[]), Err(UNBOUND));
        }
    }

    #[test]
    fn mixed_findings_never_leak_to_worker_and_equivalent_solutions_stay_open() {
        let mut ctx = context();
        let mut ok = issue("G1/B1", "只允许首单生效");
        ok["base"] = json!("additional");
        let mut extra = issue("entry/row1", "取消后归还名额");
        extra["failure"] = json!("取消后没有归还名额");
        let mixed = json!({"verdict":"REVISE","findings":[ok,extra]});
        assert_eq!(finish(&ctx, mixed, &[]), Err(UNBOUND));
        let mut single = json!({"verdict":"REVISE","findings":[ok]});
        assert!(finish(&ctx, single.clone(), &[]).is_ok());
        ctx["prior_approved"][0] = json!(false);
        assert_eq!(finish(&ctx, single.clone(), &[]), Err(UNBOUND));
        ctx["prior_approved"][0] = json!(true);
        single["findings"][0]["base"] = json!("T9");
        assert_eq!(finish(&ctx, single.clone(), &[]), Err("UNKNOWN_CHECK"));
        single["reason"] = json!("请加取消功能");
        assert_eq!(finish(&ctx, single, &[]), Err(MISSING));
        let old = json!({"verdict":"REVISE","reason":"请加取消功能"});
        assert_eq!(finish(&ctx, old.clone(), &[]), Err(MISSING));
        ctx["assured"] = json!(false);
        assert!(finish(&ctx, old, &[]).is_ok());
    }

    #[test]
    fn prompts_do_not_offer_conflicting_formats() {
        for gate in 1..=4 {
            let input = json!({"gate":gate,"phase":"R2","prior":vec![json!({"rules":[]});gate-1],
              "source":{"workflow":"v2","product_version":version(),"entries":{"row1":"预约"}}});
            let (ctx, _) = projection::project(&input).unwrap();
            let contract = text(&ctx["contract"]).unwrap();
            assert!(contract.contains(CONTRACT));
            assert!(!contract.contains("findings 字符串"));
            assert!(!contract.contains(r#""verdict":"REVISE","reason""#));
            assert!(!contract.contains("在 reason 中指出"));
        }
    }
}
