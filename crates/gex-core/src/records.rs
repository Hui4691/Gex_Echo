//! Resolve product rule, scenario and page references without asking a model
//! to decide which approved records may change.
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
type Result<T> = std::result::Result<T, &'static str>;
type Set = BTreeSet<String>;
pub type Records = BTreeMap<String, Value>;

pub fn table(body: &str, prefix: char) -> Result<Records> {
    let columns = match prefix {
        'P' => [
            "编号", "名称", "上级", "类型", "入口", "操作", "锚点", "场景",
        ],
        _ => [
            "编号", "规则", "角色", "前提", "事件", "预期", "影响", "恢复",
        ],
    };
    let mut rows = body.lines().filter(|l| l.contains('|')).map(|line| {
        line.trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect::<Vec<_>>()
    });
    if rows.next().as_deref() != Some(&columns) {
        return Err("TABLE");
    }
    let divider = rows.next().ok_or("TABLE")?;
    if divider.len() != 8
        || divider.iter().any(|s| {
            let d = s.trim_matches(':');
            d.is_empty() || !d.chars().all(|ch| ch == '-')
        })
    {
        return Err("TABLE");
    }
    let mut result = Records::new();
    for row in rows {
        if row.len() != 8 || row.iter().any(|v| v.is_empty()) {
            return Err("TABLE_ROW");
        }
        let id = row[0];
        let n = id.strip_prefix(prefix).ok_or("TABLE_ROW")?;
        if n.is_empty()
            || n.starts_with('0')
            || !n.bytes().all(|c| c.is_ascii_digit())
            || result.contains_key(id)
        {
            return Err("TABLE_ROW");
        }
        if prefix == 'P'
            && row[2]
                .strip_prefix('P')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
            && !result.contains_key(row[2])
        {
            return Err("MISSING_PARENT");
        }
        result.insert(id.into(), json!(row[1..]));
    }
    if result.is_empty() {
        return Err("TABLE");
    }
    Ok(result)
}
pub(crate) static PAGE_HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^##[ \t]+(P[1-9]\d*)(?:[ \t]+[^\r\n]*)?\r?$").unwrap());

pub fn sections(body: &str) -> Result<BTreeMap<String, &str>> {
    let mut result = BTreeMap::new();
    let mut headings = PAGE_HEADING.captures_iter(body).peekable();
    while let Some(h) = headings.next() {
        let end = headings
            .peek()
            .map_or(body.len(), |next| next.get(0).unwrap().start());
        let section = &body[h.get(0).unwrap().end()..end];
        if section.trim().is_empty() || result.insert(h[1].to_string(), section).is_some() {
            return Err("BAD_SECTION");
        }
    }
    Ok(result)
}
pub fn index(candidate: &Value, changes: &Value) -> Result<Records> {
    let mut records = Records::new();
    for rule in candidate["rules"].as_array().ok_or("BAD_RULES")? {
        let id = rule["id"].as_str().ok_or("BAD_RULES")?;
        records.insert(id.to_owned(), rule.clone());
    }
    let files = &candidate["files"];
    if let Some(md) = files.get("scenarios.md") {
        records.extend(table(md.as_str().ok_or("TABLE")?, 'S')?);
    }
    if let Some(md) = files.get("controls.md") {
        let descriptions = sections(md.as_str().ok_or("BAD_SECTION")?)?;
        for (id, page) in table(files["map.md"].as_str().ok_or("TABLE")?, 'P')? {
            let item = json!([page, descriptions.get(&id)]);
            records.insert(id, item);
        }
    }
    records.extend(changes.as_object().ok_or("BAD_CHANGE")?.clone());
    Ok(records)
}

#[derive(Default)]
pub struct Dependencies {
    known: BTreeMap<String, u8>,
    rules: Set,
    decisions: BTreeMap<String, Set>,
    scenarios: BTreeMap<String, Set>,
    pages: BTreeMap<String, Set>,
}
pub fn ids(cell: &Value) -> Result<Set> {
    Ok(cell
        .as_str()
        .ok_or("TABLE_ROW")?
        .split([',', '，', '、'])
        .map(|s| s.trim().to_owned())
        .collect())
}
impl Dependencies {
    pub fn add(&mut self, gate: u8, candidate: &Value, draft: &Value) -> Result<Records> {
        let records = index(candidate, &draft["changes"])?;
        for key in records.keys() {
            self.known.entry(key.clone()).or_insert(gate);
        }
        let rules: Set = candidate["rules"]
            .as_array()
            .ok_or("BAD_RULES")?
            .iter()
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect();
        self.rules.extend(rules.clone());
        for key in draft["changes"].as_object().ok_or("BAD_CHANGE")?.keys() {
            let linked = draft["business_keys"][key]["rules"]
                .as_array()
                .filter(|a| !a.is_empty());
            let keys = linked
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_else(|| rules.clone());
            self.decisions.insert(key.clone(), keys);
        }
        let files = &candidate["files"];
        if let Some(md) = files["scenarios.md"].as_str() {
            for (id, row) in table(md, 'S')? {
                self.scenarios.insert(id, ids(&row[0])?);
            }
        }
        if files.get("controls.md").is_some() {
            for (id, row) in table(files["map.md"].as_str().ok_or("TABLE")?, 'P')? {
                self.pages.insert(id, ids(&row[6])?);
            }
        }
        Ok(records)
    }
    pub fn impact(&self, kind: &str, items: &[String], current: u8) -> Result<Value> {
        let mut first = match kind {
            "goal" | "scope" => 1,
            "permission" | "rule" => 2,
            "path" => 3,
            "copy" => current,
            _ => return Err("BAD_CHANGE"),
        };
        if first > current {
            return Err("BAD_GATE");
        }
        if items.is_empty() || items.iter().any(String::is_empty) {
            return Err("BAD_CHANGE");
        }
        if items.iter().any(|key| !self.known.contains_key(key)) {
            return Err("UNKNOWN_CONTENT");
        }
        let original: Set = items.iter().cloned().collect();
        let mut affected = original.clone();
        let expanded = matches!(kind, "goal" | "scope" | "permission");
        if expanded {
            affected.extend(
                self.known
                    .iter()
                    .filter(|(_, g)| **g >= first)
                    .map(|(k, _)| k.clone()),
            );
        } else if kind == "rule" {
            for key in items {
                if !self.rules.contains(key)
                    && !self.decisions.contains_key(key)
                    && !self.scenarios.contains_key(key)
                {
                    return Err("WRONG_CONTENT_GATE");
                }
                first = first.min(self.known[key]);
                if let Some(links) = self.decisions.get(key) {
                    affected.extend(links.clone());
                }
            }
            for (key, links) in &self.decisions {
                if !original.is_disjoint(links) {
                    affected.insert(key.clone());
                }
            }
            for group in [&self.scenarios, &self.pages] {
                for (key, links) in group {
                    if !affected.is_disjoint(links) {
                        affected.insert(key.clone());
                    }
                }
            }
        } else {
            if kind == "copy" {
                first = self.known[&items[0]];
            }
            if items.iter().any(|key| self.known[key] != first) {
                return Err("WRONG_CONTENT_GATE");
            }
        }
        let preserved: Vec<_> = self
            .known
            .keys()
            .filter(|k| !affected.contains(*k))
            .collect();
        Ok(
            json!({"kind":kind,"items":items,"earliest":first,"affected":affected,
                  "preserved":preserved,"expanded":expanded}),
        )
    }
}

#[test]
fn headings_preserve_page_identity_and_nonempty_bodies() {
    let doc = "## P1 访客预约入口\r\n提交\r\n## P2\n审核";
    assert_eq!(sections(doc).unwrap()["P1"].trim(), "提交");
    assert_eq!(sections(doc).unwrap()["P2"].trim(), "审核");
    assert!(sections("## P1 入口\n甲\n## P1\n乙").is_err());
    assert!(sections("## P1 入口\n## P2\n乙").is_err());
    assert!(sections("## P1x\n甲").unwrap().is_empty());
}
