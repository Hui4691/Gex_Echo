//! A quotation from a candidate identifies the claim, never its authority.
//! Only the current lease's independently disclosed originals can support it.
use super::*;
use gex_core::checks::{exact, ident};
use std::collections::BTreeSet;

pub(super) mod revision;

pub const ROUTE: &str = include_str!("../../../gex_echo/skills/review-route.txt");
pub const PLAN: &str = include_str!("../../../gex_echo/skills/review-plan.txt");
pub const ANALYSIS: &str = include_str!("../../../gex_echo/skills/review-analysis.txt");
pub const BOUNDARY: &str = include_str!("../../../gex_echo/skills/review-boundary.txt");
pub const REVIEW: &str = include_str!("../../../gex_echo/skills/review-review.txt");
pub const WORK: &str = include_str!("../../../gex_echo/skills/review-work.txt");
pub const MEASURE: &str = include_str!("../../../gex_echo/skills/review-measure.txt");
pub const VISIBLE: &str = include_str!("../../../gex_echo/skills/review-visible.txt");
pub const RESULT: &str = include_str!("../../../gex_echo/skills/review-result.txt");
pub const HANDOFF: &str = include_str!("../../../gex_echo/skills/review-handoff.txt");
pub const CHOICE: &str = include_str!("../../../gex_echo/skills/review-choice.txt");
pub fn review_note(gate: u8) -> String {
    REVIEW.replace("{scope_note}", if gate == 1 { ANALYSIS } else { BOUNDARY })
}

const QUOTE_BEFORE: &str = "quote 逐字引用含编号的完整规则，不附列表符或表格符。引用 acceptance.md 时使用带编号的 test 原文。";
const QUOTE_NOW: &str = include_str!("../../../gex_echo/skills/review-quote.txt");

pub(super) fn exact_quote(contract: &str) -> Result<String> {
    if contract.matches(QUOTE_BEFORE).count() != 1 {
        return Err("STALE_BINDING");
    }
    Ok(contract.replacen(QUOTE_BEFORE, QUOTE_NOW, 1))
}

const BASIS_BEFORE: &str = "quote 只填独立证据原文。其余新增前提在 claim 逐字引用候选稿。";
const BASIS_NOW: &str = include_str!("../../../gex_echo/skills/review-basis.txt");

const DESIGN_CHECK: &str = include_str!("../../../gex_echo/skills/review-design.txt");

pub(super) fn evidence_note(gate: u8) -> Result<String> {
    let note = review_note(gate);
    if gate == 1 {
        return Ok(note);
    }
    if note.matches(BASIS_BEFORE).count() != 1 {
        return Err("STALE_BINDING");
    }
    let mut note = note.replacen(BASIS_BEFORE, BASIS_NOW, 1);
    if gate == 2 {
        note.push('\n');
        note.push_str(DESIGN_CHECK);
    }
    Ok(note)
}

pub(super) const PLAN_LINK: &str = concat!(
    "\n",
    include_str!("../../../gex_echo/skills/review-links.txt")
);

pub(super) const SCENARIO_LINK: &str =
    include_str!("../../../gex_echo/skills/review-scenarios.txt");

pub(super) const OUTCOMES: &str = include_str!("../../../gex_echo/skills/review-outcomes.txt");
pub(super) const PROTOTYPE: &str = include_str!("../../../gex_echo/skills/review-prototype.txt");

pub fn version() -> String {
    sha256(format!("{}\n{OUTCOMES}\n{PROTOTYPE}", scenario_version()).as_bytes())
}

pub(super) fn scenario_version() -> String {
    sha256(format!("{}\n{}", linked_version(), SCENARIO_LINK).as_bytes())
}

pub(super) fn linked_version() -> String {
    sha256(format!("{}\n{}", quote_version(), PLAN_LINK).as_bytes())
}

pub(super) fn quote_version() -> String {
    sha256(
        format!(
            "{}\n{}\n{}\n{}",
            previous_version(),
            QUOTE_NOW,
            BASIS_NOW,
            DESIGN_CHECK
        )
        .as_bytes(),
    )
}

// Previously frozen tasks keep their original R2 evidence instructions.
pub(super) fn previous_version() -> String {
    sha256(
        [
            product_version(),
            PLAN.into(),
            REVIEW.into(),
            revision::CONTRACT.into(),
            ANALYSIS.into(),
            BOUNDARY.into(),
            WORK.into(),
            MEASURE.into(),
            RESULT.into(),
            VISIBLE.into(),
            HANDOFF.into(),
            CHOICE.into(),
            ROUTE.into(),
        ]
        .concat()
        .as_bytes(),
    )
}

/// A projection-local reference is only meaningful in this invocation.
/// Keep the full canonical gate keys on the sealed plan and verify all of them.
pub fn expand_refs(ctx: &Value, items: &mut Value) -> Result<()> {
    let groups = gex_knowledge::disclosure::review_groups(ctx)?;
    let groups = groups.as_array().ok_or("BAD_CHAIN")?;
    for row in items
        .as_array_mut()
        .filter(|v| v.len() <= 100)
        .ok_or("PLAN")?
    {
        if let Some(alias) = row["covers"].as_str() {
            let resolved = groups
                .iter()
                .find(|g| g["ref"] == alias)
                .ok_or("BAD_UPSTREAM")?;
            if row["source"] != resolved["rule"]["source"] {
                return Err("PLAN");
            }
            row["covers"] = resolved["covers"].clone();
        }
    }
    Ok(())
}

pub use gex_core::checks::upstream_plan as plan;

fn bind(ctx: &Value, sources: &[Value], check: &Value) -> Result<Value> {
    let id = text(&check["source"])?;
    let quote = text(&check["quote"])?.trim();
    let mut rows = vec![];
    if let Some(body) = ctx["entries"].get(id).and_then(Value::as_str) {
        rows.push(json!({"kind":"need","id":id,"text":body,"sha256":sha256(body.as_bytes())}));
    }
    for (n, c) in ctx["clarifications"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        if id == format!("answer{}", n + 1)
            && let Some(body) = c["answer"].as_str()
        {
            rows.push(
                json!({"kind":"answer","id":id,"text":body,"sha256":sha256(body.as_bytes())}),
            );
        }
    }
    rows.extend(sources.iter().filter(|s| s["id"] == id).cloned());
    for s in rows {
        if s.get("excerpt").is_some()
            || !matches!(
                s["kind"].as_str(),
                Some(
                    "wiki" | "code" | "need" | "answer" | "fact" | "implementation" | "constraint"
                )
            )
        {
            continue;
        }
        let body = text(&s["text"])?;
        if let Some(n) = body.find(quote) {
            let first = s["start"].as_u64().unwrap_or(1) + body[..n].matches('\n').count() as u64;
            return Ok(
                json!({"id":id,"kind":s["kind"],"start":first,"end":first+quote.matches('\n').count() as u64,
                "version":text(&s["sha256"])?,"quote_hash":sha256(quote.as_bytes()),"receipt":s["receipt"]}),
            );
        }
    }
    Err("UNBOUND_SOURCE")
}

fn audit(ctx: &Value, answer: &Value, sources: &[Value]) -> Result<Value> {
    let base = ctx["plan"].as_array().ok_or("PLAN")?;
    let mut missing = BTreeSet::new();
    if ctx["gate"] == 1 {
        for field in ["current", "feasibility"] {
            missing.insert(text(&answer["analysis"][field])?.trim());
        }
    }
    let mut pending = BTreeSet::new();
    for item in ctx["qualifications"].as_array().into_iter().flatten() {
        pending.insert((text(&item["claim"])?, text(&item["kind"])?));
    }
    let mut ids = BTreeSet::new();
    let mut bound = json!({});
    let items = answer["additional_checks"]
        .as_array()
        .filter(|a| a.len() <= 100)
        .ok_or("MISSING_BASIS")?;
    for c in items {
        let id = ident(&c["id"])?;
        if !ids.insert(id)
            || base.iter().any(|b| b["id"] == id)
            || !base.iter().any(|b| b["id"] == c["base"])
        {
            return Err("UNKNOWN_CHECK");
        }
        let claim = match text(&c["claim"])?.trim() {
            "analysis.current" if ctx["gate"] == 1 => text(&answer["analysis"]["current"])?.trim(),
            "analysis.feasibility" if ctx["gate"] == 1 => {
                text(&answer["analysis"]["feasibility"])?.trim()
            }
            raw => raw,
        };
        if !ctx["candidate"]["files"]
            .as_object()
            .ok_or("BAD_FORMAT")?
            .values()
            .any(|s| s.as_str().is_some_and(|s| s.contains(claim)))
        {
            return Err("EVIDENCE_MISMATCH");
        }
        let mut keys = vec!["id", "base", "claim", "step", "expected", "actual", "kind"];
        for k in ["step", "expected", "actual"] {
            text(&c[k])?;
        }
        match text(&c["kind"])? {
            "verified" => {
                keys.extend(["source", "quote"]);
                bound[id] = bind(ctx, sources, c)?;
            }
            "conditional" | "proposed" | "gap" => {
                if !pending.remove(&(claim, text(&c["kind"])?)) {
                    return Err("UNDECLARED_GAP");
                }
                keys.extend(["impact", "verify"]);
                text(&c["impact"])?;
                text(&c["verify"])?;
                bound[id] = json!({"unverified":c["kind"]});
            }
            "unsupported" | "conflict" => return Err("UNSUPPORTED_CLAIM"),
            _ => return Err("BAD_FORMAT"),
        }
        exact(c, &keys)?;
        missing.remove(claim);
    }
    if !pending.is_empty() {
        return Err("UNCHECKED_QUALIFICATION");
    }
    if !missing.is_empty() {
        return Err("MISSING_BASIS");
    }
    Ok(bound)
}

// A blind handoff mismatch is a host finding, never a privileged model field.
pub(super) fn complete(
    ctx: &Value,
    scope: &mut Scope,
    mut answer: Value,
) -> Result<(Value, Vec<Value>)> {
    let pass = answer["verdict"] == "PASS";
    scope.finish(&mut answer)?;
    if pass && answer["verdict"] == "REVISE" {
        return output::check(ctx, answer);
    }
    finish(ctx, answer, &scope.originals())
}

pub fn finish(ctx: &Value, answer: Value, sources: &[Value]) -> Result<(Value, Vec<Value>)> {
    if ctx["assured"] == true && ctx["phase"] == "R2" && answer["verdict"] == "REVISE" {
        return Ok((revision::check(ctx, &answer, sources)?, vec![]));
    }
    if answer["verdict"] == "ARBITRATION"
        && ctx["assured"] == true
        && ctx["phase"] == "R2"
        && matches!(ctx["gate"].as_u64(), Some(1 | 2))
    {
        let mut choice = answer;
        let fields = [
            "verdict",
            "claim",
            "alternative",
            "source",
            "quote",
            "tradeoff",
            "counterexample",
            "switch_when",
        ];
        exact(&choice, &fields)?;
        for k in fields {
            if text(&choice[k])?.chars().count() > 500 {
                return Err("BAD_FORMAT");
            }
        }
        let claim = text(&choice["claim"])?;
        if claim.trim() == text(&choice["alternative"])?.trim()
            || !ctx["candidate"]["files"]
                .as_object()
                .ok_or("BAD_FORMAT")?
                .values()
                .any(|f| f.as_str().is_some_and(|s| s.contains(claim)))
        {
            return Err("EVIDENCE_MISMATCH");
        }
        choice["basis"] = bind(ctx, sources, &choice)?;
        choice["reason"] = json!(format!(
            "当前方案　{}\n另一方向　{}\n依据　{}「{}」\n取舍　{}\n反例　{}\n改选条件　{}",
            text(&choice["claim"])?,
            text(&choice["alternative"])?,
            text(&choice["source"])?,
            text(&choice["quote"])?,
            text(&choice["tradeoff"])?,
            text(&choice["counterexample"])?,
            text(&choice["switch_when"])?
        ));
        return Ok((choice, vec![]));
    }
    let (mut result, objects) = output::check(ctx, answer)?;
    if ctx["assured"] == true && ctx["phase"] == "R2" && result["verdict"] == "PASS" {
        match audit(ctx, &result, sources) {
            Ok(bound) => result["check_evidence"]["independent"] = bound,
            Err("MISSING_BASIS") if ctx["gate"] == 1 => {
                return Ok((
                    json!({"verdict":"NEEDS_INPUT","question":format!("现状或可行性缺少独立依据。请核实「{}」「{}」或提供出处。若不成立需调整方案。",text(&result["analysis"]["current"])?,text(&result["analysis"]["feasibility"])?) }),
                    vec![],
                ));
            }
            // Contradictory PASS fields cannot inject free-form rework. The
            // reviewer must give a scoped REVISE or explicitly request facts.
            Err(e) => return Err(e),
        }
    }
    Ok((result, objects))
}

#[cfg(test)]
mod tests;
