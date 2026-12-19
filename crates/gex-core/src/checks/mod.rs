//! Evidence is checked against immutable input, signed rules and exact file text.
mod artifacts;
pub use artifacts::package;
pub mod compose;
pub mod preview;
mod review;
use crate::{digest, records, sha256};
use regex::Regex;
pub use review::{analysis_evidence, review};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};
type Result<T> = std::result::Result<T, &'static str>;
type Set = BTreeSet<String>;

fn ensure(ok: bool, code: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(code) }
}
pub fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("MISSING_CONTENT")
}
pub fn exact(v: &Value, names: &[&str]) -> Result<()> {
    ensure(
        v.as_object()
            .is_some_and(|m| m.len() == names.len() && names.iter().all(|k| m.contains_key(*k))),
        "BAD_FORMAT",
    )
}
pub fn ident(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| {
            (1..=128).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:@-".contains(&b))
        })
        .ok_or("BAD_ID")
}
pub fn member(name: &str) -> bool {
    static MEMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[A-Za-z0-9_-][A-Za-z0-9_.-]{0,126}\.(?:md|html|json|svg)$").unwrap()
    });
    static RESERVED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:con|prn|aux|nul|com[0-9]|lpt[0-9])\.").unwrap());
    MEMBER.is_match(name) && !RESERVED.is_match(name)
}
fn statements(body: &str) -> Set {
    static SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\r?\n|\||<br\s*/?>").unwrap());
    static LIST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:[-*+] |[0-9]+[.)] )\s*").unwrap());
    SEP.split(body)
        .map(|s| LIST.replace(s.trim(), "").into_owned())
        .collect()
}
fn rule_text(v: &Value) -> Result<&str> {
    static BAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[\r\n|]|<br\s*/?>").unwrap());
    let s = text(v)?;
    ensure(
        s.trim() == s && !BAD.is_match(s) && s.chars().any(char::is_alphanumeric),
        "BAD_RULE_TEXT",
    )?;
    Ok(s)
}
fn quote(rule: &Value, test: bool) -> Result<String> {
    Ok(format!(
        "[{}] {}",
        ident(&rule["id"])?,
        text(&rule[if test { "test" } else { "behavior" }])?
    ))
}
fn rule_documents(files: &Value, gate: u8, v2: bool) -> Result<BTreeMap<&'static str, Set>> {
    let names: &[&str] = match gate {
        1 if v2 && files.get("facts.md").is_none() => &["scope.md"],
        1 => &["scope.md", "facts.md"],
        2 if v2 => &["design.md"],
        2 => &["structure.md", "states.md"],
        3 => &["controls.md", "map.md"],
        4 => &["prd.md", "acceptance.md"],
        _ => return Err("BAD_GATE"),
    };
    names
        .iter()
        .map(|n| Ok((*n, statements(text(&files[n])?))))
        .collect()
}
fn enough(s: &str) -> bool {
    s.chars()
        .filter(|c| c.is_alphanumeric() || *c == '_')
        .take(2)
        .count()
        > 1
}

/// Derive G1 rules from the primary scope document. Never invent a second
/// version of the same rule in the internal structured record.
pub fn brief(data: &Value) -> Result<Value> {
    static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[-*+] +").unwrap());
    static ANCHOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\[([A-Za-z0-9_.:@-]+)\] (.+)$").unwrap());
    exact(data, &["files", "summary", "rules"])?;
    artifacts::names(&data["files"], 1, true)?;
    let prose = artifacts::PROSE.replace_all(text(&data["files"]["scope.md"])?, "");
    let mut anchors = BTreeMap::new();
    let mut has_analysis = false;
    for line in prose.lines() {
        let line = BULLET.replace(line.trim(), "");
        if let Some(m) = ANCHOR.captures(&line) {
            ensure(
                anchors.insert(m[1].to_owned(), m[2].to_owned()).is_none(),
                "G1 同一规则只写一次",
            )?;
        } else if !line.starts_with('#') && line.chars().any(char::is_alphanumeric) {
            has_analysis |= enough(&line);
        }
    }
    // R2 checks the actual analysis against the source, regardless of punctuation.
    ensure(has_analysis, "G1 请说明业务原因、现状分析和方向依据")?;
    let mut result = data.clone();
    let mut seen = Set::new();
    for rule in result["rules"].as_array_mut().ok_or("RULES")? {
        let key = ident(&rule["id"])?;
        let behavior = anchors.get(key).ok_or("ORPHAN_RULE")?;
        ensure(
            rule.get("behavior").is_none_or(|v| v == behavior),
            "G1 规则与正文冲突",
        )?;
        seen.insert(key.into());
        rule["behavior"] = json!(behavior);
    }
    ensure(seen.len() == anchors.len(), "G1 正文编号与规则须一一对应")?;
    Ok(result)
}

pub fn candidate(data: &Value, ctx: &Value) -> Result<Value> {
    let gate = gate(ctx)?;
    let v2 = ctx["workflow"] == "v2";
    let mut keys = vec!["files", "summary", "rules"];
    if v2 && gate == 4 {
        keys.push("assembly")
    }
    exact(data, &keys)?;
    text(&data["summary"])?;
    let files = &data["files"];
    let contents = files.as_object().filter(|m| m.len() <= 60).ok_or("FILES")?;
    artifacts::names(files, gate, v2)?;
    let mut seen = Set::new();
    for (file, body) in contents {
        ensure(member(file) && file.len() <= 128, "FILE_TYPE")?;
        ensure(seen.insert(file.to_ascii_lowercase()), "AMBIGUOUS_NAMES")?;
        text(body)?;
    }
    let prior = ctx["prior_rules"].as_array().ok_or("BAD_RULES")?;
    let rules = data["rules"]
        .as_array()
        .filter(|r| !r.is_empty())
        .ok_or("RULES")?;
    if gate == 4 {
        ensure(
            prior.len() == 3 && prior[2].as_array().is_some_and(|a| !a.is_empty()),
            "MISSING_G3_RULES",
        )?;
        ensure(!v2 || prior[2] == data["rules"], "G3_RULE_CHANGED")?;
    }
    let documents = rule_documents(files, gate, v2)?;
    let mut seen = BTreeMap::new();
    let mut sources = Set::new();
    let entries = ctx["entries"].as_object().ok_or("UNKNOWN_SOURCE")?;
    for rule in rules {
        exact(rule, &["id", "source", "behavior", "test"])?;
        let id = ident(&rule["id"])?;
        ensure(seen.insert(id, rule).is_none(), "DUPLICATE_RULE")?;
        let source = text(&rule["source"])?;
        ensure(entries.contains_key(source), "UNKNOWN_SOURCE")?;
        sources.insert(source.into());
        rule_text(&rule["behavior"])?;
        rule_text(&rule["test"])?;
        let behavior = quote(rule, false)?;
        if gate == 4 {
            ensure(
                documents["prd.md"].contains(&behavior)
                    && documents["acceptance.md"].contains(&quote(rule, true)?),
                "UNTRACED",
            )?;
        } else {
            ensure(
                documents.values().any(|s| s.contains(&behavior)),
                "ORPHAN_RULE",
            )?;
        }
    }
    ensure(sources.len() == entries.len(), "MISSING_SOURCE")?;
    for (i, previous) in prior.iter().enumerate() {
        for old in previous.as_array().ok_or("BAD_RULES")? {
            let rule = *seen.get(ident(&old["id"])?).ok_or("LOST_RULE")?;
            ensure(rule["source"] == old["source"], "SOURCE_REASSIGNED")?;
            if gate == 4 && i == 2 {
                ensure(rule == old, "G3_RULE_CHANGED")?;
            }
            ensure(!v2 || rule == old, "APPROVED_RULE_CHANGED")?;
        }
    }
    if v2 {
        artifacts::validate(
            data,
            gate,
            ctx,
            seen.keys().map(|s| s.to_string()).collect(),
        )?;
    }
    Ok(
        json!({"coverage":sources,"rule_ids":seen.keys().collect::<Vec<_>>(),"files":contents.keys().collect::<Vec<_>>()}),
    )
}

fn gate(ctx: &Value) -> Result<u8> {
    ctx["gate"]
        .as_u64()
        .filter(|n| (1..=4).contains(n))
        .map(|n| n as u8)
        .ok_or("BAD_GATE")
}
pub fn upstream_plan(ctx: &Value, items: &Value) -> Result<()> {
    let mut needed = std::collections::BTreeMap::new();
    for (i, rules) in ctx["prior_rules"]
        .as_array()
        .ok_or("BAD_CHAIN")?
        .iter()
        .enumerate()
    {
        for r in rules.as_array().ok_or("BAD_CHAIN")? {
            needed.insert(format!("G{}/{}", i + 1, ident(&r["id"])?), &r["source"]);
        }
    }
    let mut seen = BTreeSet::new();
    for row in items.as_array().ok_or("PLAN")? {
        if let Some(covers) = row.get("covers") {
            for id in covers.as_array().ok_or("BAD_UPSTREAM")? {
                let k = text(id)?;
                if needed.get(k).copied() != Some(&row["source"]) {
                    return Err("BAD_UPSTREAM");
                }
                if row["hypothesis"] != true {
                    seen.insert(k.to_string());
                }
            }
        }
    }
    if needed.keys().ne(seen.iter()) {
        return Err("INCOMPLETE_UPSTREAM");
    }
    Ok(())
}

pub fn plan(items: &Value, ctx: &Value) -> Result<Value> {
    let items = items
        .as_array()
        .filter(|a| (1..=100).contains(&a.len()))
        .ok_or("PLAN")?;
    let entries = ctx["entries"].as_object().ok_or("PLAN")?;
    let mut ids = BTreeSet::new();
    let mut sources = BTreeSet::new();
    for (i, item) in items.iter().enumerate() {
        let mut keys = vec!["id", "source", "step", "expected"];
        if ctx["assured"] == true && item.get("covers").is_some() {
            keys.push("covers");
        }
        if ctx["gate"] == 1
            && (i == 0 || ctx["assured"] == true && item.get("counterexample").is_some())
        {
            let case = text(&item["counterexample"])
                .map_err(|_| "MISSING_GOAL_CHECK")?
                .trim();
            ensure(
                item["step"] != case && item["expected"] != case,
                "MISSING_GOAL_CHECK",
            )?;
            keys.push("counterexample");
        }
        if ctx["assured"] == true && ctx["gate"] == 3 && item.get("case").is_some() {
            ident(&item["case"])?;
            keys.push("case");
        }
        if item.get("hypothesis").is_some() {
            ensure(
                ctx["assured"] == true
                    && ctx["workflow"] == "v2"
                    && gate(ctx)? > 1
                    && item["hypothesis"] == true,
                "PLAN",
            )?;
            keys.push("hypothesis");
        }
        exact(item, &keys)?;
        text(&item["step"])?;
        text(&item["expected"])?;
        let source = text(&item["source"])?;
        ensure(
            ids.insert(ident(&item["id"])?) && entries.contains_key(source),
            "PLAN",
        )?;
        if item["hypothesis"] != true {
            sources.insert(source);
        }
    }
    ensure(sources.len() == entries.len(), "INCOMPLETE_PLAN")?;
    Ok(json!({"check_ids":ids}))
}

#[cfg(test)]
mod brief_tests {
    use super::*;
    #[test]
    fn prose_is_required_but_punctuation_is_not_evidence() {
        let draft = |body: &str| json!({"files":{"scope.md":format!("{body}\n[B1] 保留当前位置")},"summary":"连续审核","rules":[{"id":"B1"}]});
        for line in [
            "保存后列表跳回首页导致重复查找",
            "保存后列表跳回首页，导致重复查找",
        ] {
            assert_eq!(
                brief(&draft(line)).unwrap()["rules"][0]["behavior"],
                "保留当前位置"
            );
        }
        assert!(brief(&draft("# 目标")).is_err());
        assert!(brief(&draft("说明\n[B1] 重复规则")).is_err());
    }
}

#[cfg(test)]
#[test]
fn first_counterexample_required_and_every_additional_one_checked() {
    let mut cases = json!([{"id":"T1","source":"row1","step":"交接","expected":"看到遗漏","counterexample":"换班后无清单"},
    {"id":"T2","source":"row1","step":"停用","expected":"排除停用","counterexample":"误列停用设备"}]);
    let mut ctx = json!({"entries":{"row1":"查漏"},"gate":1});
    assert_eq!(plan(&cases, &ctx), Err("BAD_FORMAT"));
    ctx["assured"] = json!(true);
    plan(&cases, &ctx).unwrap();
    for bad in [json!(""), json!("停用"), json!("排除停用"), json!({})] {
        cases[1]["counterexample"] = bad;
        assert_eq!(plan(&cases, &ctx), Err("MISSING_GOAL_CHECK"));
    }
    cases[1].as_object_mut().unwrap().remove("counterexample");
    plan(&cases, &ctx).unwrap();
    cases[0].as_object_mut().unwrap().remove("counterexample");
    assert_eq!(plan(&cases, &ctx), Err("MISSING_GOAL_CHECK"));
}
