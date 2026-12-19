//! Isolated handoff only. A simulation is never a signed four-gate release.
use super::*;
use gex_core::{
    checks::{ident, text},
    digest,
    workflow::routing::{FastLab, State},
};
use serde_json::json;
use std::collections::BTreeMap;

const BAD: &str = "INVALID_FAST_HANDOFF";

// Keep arbitrary model text (including HTML, headings, links) inside literal blocks.
fn section(md: &mut String, label: &str, body: &Value) -> Result<()> {
    md.push_str(&format!("\n## {label}\n\n"));
    for line in text(body)?
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
    {
        md.push_str("    ");
        md.push_str(line);
        md.push('\n');
    }
    Ok(())
}

fn files(lab: &FastLab, source: &str) -> Result<(Value, Value)> {
    if lab.state() != State::Delivered {
        return Err("FAST_NOT_DELIVERED");
    }
    let history = lab.history();
    let [first, _, middle @ .., plan, draft, review, confirmation] = history else {
        return Err(BAD);
    };
    if digest(&history[1]).map_err(|_| BAD)? != source
        || middle.len() > 1
        || confirmation["from"] != "F2Confirmation"
        || plan["from"] != "F2Plan"
        || draft["from"] != "F2"
        || review["from"] != "F2Review"
        || first["body"]["inherited"].as_str().is_none()
        || review["body"]["draft"] != draft["body"]
    {
        return Err(BAD);
    }
    let scope = &first["body"];
    let delta = &draft["body"];
    let checked = &review["body"]["review"];
    let mut change = String::from("# 局部改动交接（隔离试跑）\n");
    for (label, key) in [
        ("目标", "goal"),
        ("现状", "current"),
        ("范围", "boundary"),
        ("风险", "risk"),
        ("改动方向", "change"),
    ] {
        section(&mut change, label, &scope[key])?;
    }
    for (label, key) in [
        ("改动前", "before"),
        ("改动后", "after"),
        ("局部设计", "design"),
        ("增量 PRD", "prd"),
        ("复现与验证", "verification"),
        ("相邻路径回归", "adjacent"),
        ("交付清单", "delivery"),
    ] {
        section(&mut change, label, &delta[key])?;
    }
    section(&mut change, "回退方法", &scope["rollback"])?;
    let mut checks = String::from("# 独立验收记录（隔离试跑）\n");
    for rule in lab.delivery_rules()? {
        let id = ident(&rule["id"])?;
        section(&mut checks, &format!("G1/{id} 适用规则"), &rule["behavior"])?;
        section(&mut checks, "规则判据", &rule["test"])?;
    }
    let mut actual = BTreeMap::new();
    for row in checked["observations"].as_array().ok_or(BAD)? {
        if actual.insert(ident(&row["id"])?, &row["actual"]).is_some() {
            return Err(BAD);
        }
    }
    for item in plan["body"].as_array().ok_or(BAD)? {
        let id = ident(&item["id"])?;
        section(&mut checks, &format!("{id} 验证步骤"), &item["step"])?;
        section(&mut checks, "来源", &item["source"])?;
        if let Some(covers) = item.get("covers") {
            section(&mut checks, "对应规则", &json!(covers.to_string()))?;
        }
        section(&mut checks, "预期结果", &item["expected"])?;
        section(&mut checks, "实际观察", actual.remove(id).ok_or(BAD)?)?;
    }
    if !actual.is_empty() {
        return Err(BAD);
    }
    section(&mut checks, "验收依据", &checked["reason"])?;
    let manifest = json!({"format":"fast-shadow-v1","head":lab.pin(),"source":source,
        "confirmations":1+middle.len(),"evidence":delta["evidence"],
        "files":{"change.md":sha256(change.as_bytes()),"checks.md":sha256(checks.as_bytes())}});
    Ok((manifest, json!({"change.md":change,"checks.md":checks})))
}

pub fn package(lab: &FastLab, source: &str) -> Result<Vec<u8>> {
    let (manifest, body) = files(lab, source)?;
    archive::write(&manifest, &body)
}

/// Reconstruct against trusted host state, even for a self-consistent replacement ZIP.
pub fn verify(lab: &FastLab, source: &str, data: &[u8]) -> Result<()> {
    if archive::read(data)? != files(lab, source)? {
        return Err(BAD);
    }
    Ok(())
}
