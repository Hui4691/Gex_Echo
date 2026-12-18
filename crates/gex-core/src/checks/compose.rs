//! G4 consumes the actual G1–G3 artifacts. The only new input is the delivery
//! summary, rollout notes, optional guide switch and data for existing scenarios.
use super::*;
use artifacts::{diagram, table_order};
use records::{Records, ids, sections, table};

fn prose(body: &str, anchors: &Set) -> String {
    body.lines()
        .filter(|line| !anchors.contains(line.trim().trim_start_matches(['-', '*', '+', ' '])))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

pub fn limits(body: &str) -> Vec<String> {
    static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\x60{3}.*?\x60{3}").unwrap());
    static NOTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^\s*(?:[-*+] )?(?:现状限定|适用范围|范围约束|适用边界|验收范围|试点范围|业务边界|本期范围)[：:]([^\n]+)").unwrap()
    });
    let mut seen = Set::new();
    NOTE.captures_iter(&FENCE.replace_all(body, ""))
        .map(|m| m[1].trim().to_owned())
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect()
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

struct Ordered<'a> {
    order: Vec<&'a str>,
    rows: Records,
}
impl<'a> Ordered<'a> {
    fn parse(body: &'a str, kind: char) -> Result<Self> {
        Ok(Self {
            order: table_order(body),
            rows: table(body, kind)?,
        })
    }
    fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.order.iter().map(|k| (*k, &self.rows[*k]))
    }
}
type Steps = BTreeMap<String, Vec<String>>;
fn relations(paths: &Ordered, rows: &Ordered) -> Result<(String, Steps)> {
    let mut graph = vec!["\x60\x60\x60mermaid".into(), "flowchart LR".into()];
    let mut steps: Steps = rows.order.iter().map(|s| (s.to_string(), vec![])).collect();
    let mut menus = BTreeMap::new();
    for (key, row) in paths.iter() {
        let title = text(&row[0])?;
        let mut parent = text(&row[1])?.to_owned();
        let action = text(&row[4])?;
        graph.push(format!(
            r#"  {key}["{} · {}"]"#,
            escape(title),
            text(&row[2])?
        ));
        if !paths.rows.contains_key(&parent) {
            let mut path = vec![];
            let mut previous = String::new();
            for part in parent.split('/') {
                path.push(part.trim().to_owned());
                let n = menus.len() + 1;
                previous = menus
                    .entry(path.clone())
                    .or_insert_with(|| {
                        let node = format!("M{n}");
                        graph.push(format!(r#"  {node}["{}"]"#, escape(part.trim())));
                        if !previous.is_empty() {
                            graph.push(format!("  {previous} --> {node}"));
                        }
                        node
                    })
                    .clone();
            }
            parent = previous;
        }
        graph.push(format!(
            r#"  {parent} -->|"{}"| {key}"#,
            escape(text(&row[3])?)
        ));
        for sid in text(&row[6])?.split([',', '，', '、']).map(str::trim) {
            steps
                .get_mut(sid)
                .ok_or("SCENARIO_MISMATCH")?
                .push(format!("{key} {title} · {action}"));
            graph.push(format!(r#"  {key} -->|"{}"| {sid}"#, escape(action)));
        }
    }
    for (sid, row) in rows.iter() {
        graph.push(format!(r#"  {sid}["{sid} {}"]"#, escape(text(&row[3])?)));
    }
    graph.push("\x60\x60\x60".into());
    Ok((graph.join("\n"), steps))
}
fn guide(rows: &Ordered, steps: &Steps) -> Result<String> {
    let mut order = vec![];
    let mut groups: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (sid, row) in rows.iter() {
        let role = text(&row[1])?;
        if !groups.contains_key(role) {
            order.push(role);
        }
        let path = steps[sid]
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}. {s}", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        groups.entry(role).or_default().push(format!(
            "### {sid} {}\n\n{}\n\n{path}\n\n{}。{}",
            text(&row[3])?,
            text(&row[2])?,
            text(&row[4])?,
            text(&row[6])?
        ));
    }
    let body = order
        .iter()
        .map(|role| format!("## {role}\n\n{}", groups[role].join("\n\n")))
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(format!("# 操作指南\n\n{body}\n"))
}
fn validated(prior: &Value) -> Result<Vec<String>> {
    let items = prior
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or("INCOMPLETE_CHAIN")?;
    let mut versions = vec![];
    let mut prior_rules = vec![];
    for (i, item) in items.iter().enumerate() {
        let mut entries = json!({});
        for r in item["rules"].as_array().ok_or("RULES")? {
            entries[text(&r["source"])?] = json!(true);
        }
        let mut ctx =
            json!({"gate":i+1,"entries":entries,"prior_rules":prior_rules,"workflow":"v2"});
        if i == 2 {
            ctx["upstream"] = items[1].clone();
        }
        candidate(item, &ctx)?;
        versions.push(digest(item).map_err(|_| "STALE_VERSION")?);
        prior_rules.push(&item["rules"]);
    }
    Ok(versions)
}
pub fn compose(prior: &Value, delta: &Value) -> Result<Value> {
    build(prior, delta, true)
}
fn build(prior: &Value, delta: &Value, carry_limits: bool) -> Result<Value> {
    let versions = validated(prior)?;
    let mut keys = vec!["summary", "cases", "rollout"];
    if delta.get("guide").is_some() {
        keys.push("guide");
        ensure(delta["guide"].is_boolean(), "BAD_DELTA")?;
    }
    exact(delta, &keys)?;
    text(&delta["summary"])?;
    let rollout = delta["rollout"].as_str().ok_or("BAD_DELTA")?;
    let demand = &prior[0]["files"];
    let design = &prior[1]["files"];
    let experience = &prior[2]["files"];
    let rules = prior[2]["rules"].as_array().ok_or("RULES")?;
    let scope = text(&demand["scope.md"])?;
    let scenarios = text(&design["scenarios.md"])?;
    let rows = Ordered::parse(scenarios, 'S')?;
    for (sid, value) in delta["cases"].as_object().ok_or("UNKNOWN_SCENARIO")? {
        ensure(rows.rows.contains_key(sid), "UNKNOWN_SCENARIO")?;
        rule_text(value)?;
    }
    let paths = Ordered::parse(text(&experience["map.md"])?, 'P')?;
    let controls = sections(text(&experience["controls.md"])?)?;
    let (graph, steps) = relations(&paths, &rows)?;
    let demo = experience.get("demo.md").is_some();
    let entry = if demo {
        "[场景演示](demo.md)"
    } else {
        "[交互原型](prototype.html)"
    };
    let anchors = rules
        .iter()
        .map(|r| quote(r, false))
        .collect::<Result<Set>>()?;
    let mut prd = vec![
        "# 产品需求规格".into(),
        "## 背景与目标".into(),
        prose(scope, &anchors),
    ];
    let mut acceptance = vec![
        "# 验收用例".into(),
        format!("{entry} · [功能地图](map.md) · [业务时序](sequence.md)"),
    ];
    let mut scope_uses = vec!["prd.md"];
    if let Some(flow) = demand.get("flow.md") {
        let flow = text(flow)?;
        prd.extend([
            prose(text(&demand["facts.md"])?, &anchors),
            "## 业务流程".into(),
            "[可编辑图源](flow.md)".into(),
            flow.into(),
        ]);
        acceptance.extend(["### 业务流程".into(), diagram(flow, true)?]);
    } else if artifacts::DIAGRAM.is_match(scope) {
        acceptance.push("[业务流程](prd.md#背景与目标)".into());
        scope_uses.push("acceptance.md");
    }
    let mut rule_table = vec!["| 规则 | 验收场景 |".to_owned(), "| --- | --- |".into()];
    let mut tests = vec![];
    for rule in rules {
        let mut scenarios = vec![];
        for (sid, row) in rows.iter() {
            if ids(&row[0])?.contains(ident(&rule["id"])?) {
                scenarios.push(sid);
            }
        }
        rule_table.push(format!(
            "| {} | {} |",
            quote(rule, false)?,
            scenarios.join("、")
        ));
        tests.push(format!("- {}", quote(rule, true)?));
    }
    prd.extend([
        "## 产品设计".into(),
        prose(text(&design["design.md"])?, &anchors),
        "### 业务规则".into(),
        rule_table.join("\n"),
        "### 业务时序".into(),
        "[可编辑图源](sequence.md)".into(),
        text(&design["sequence.md"])?.into(),
        "## 场景与恢复".into(),
        scenarios.into(),
        if demo {
            "## 处理节点"
        } else {
            "## 页面与交互"
        }
        .into(),
        "[功能地图](map.md) · [功能架构](architecture.md) · [验收用例](acceptance.md)".into(),
    ]);
    let mut pages = vec![
        if demo {
            "| 节点与触发 | 演示 | 详细说明 |"
        } else {
            "| 归属与入口 | 原型 | 详细说明 |"
        }
        .to_owned(),
        "| --- | --- | --- |".into(),
    ];
    for (key, row) in paths.iter() {
        let parent = text(&row[1])?;
        let parent = paths
            .rows
            .get(parent)
            .and_then(|p| p[0].as_str())
            .unwrap_or(parent);
        let link = if demo {
            entry.to_owned()
        } else {
            format!("[查看原型](prototype.html{})", text(&row[5])?)
        };
        pages.push(format!(
            "| {parent} → {}（{}） · {} | {link} | [{}](#{}) |",
            text(&row[0])?,
            text(&row[2])?,
            text(&row[3])?,
            text(&row[4])?,
            key.to_lowercase()
        ));
    }
    prd.push(pages.join("\n"));
    let mut blocks = json!({});
    for key in &paths.order {
        let body = controls.get(*key).ok_or("BAD_SECTION")?;
        blocks[key] = json!(sha256(body.as_bytes()));
        prd.push(format!("## {key}\n\n{}", prose(body, &anchors)));
    }
    if !rollout.trim().is_empty() {
        prd.extend(["## 依赖、上线与恢复".into(), rollout.into()]);
    }
    if carry_limits {
        let limits = limits(scope)
            .into_iter()
            .filter(|s| {
                !scenarios.contains(s)
                    && !rules
                        .iter()
                        .any(|r| r["test"].as_str().is_some_and(|v| v.contains(s)))
            })
            .map(|s| format!("- {s}"))
            .collect::<Vec<_>>();
        if !limits.is_empty() {
            if !scope_uses.contains(&"acceptance.md") {
                scope_uses.push("acceptance.md");
            }
            acceptance.extend(["### 验收范围".into(), limits.join("\n")]);
        }
    }
    acceptance.extend(["### 规则判据".into(), tests.join("\n")]);
    let mut cases = json!({});
    for (sid, row) in rows.iter() {
        let mut case = vec![
            format!("**{}** · {}", text(&row[3])?, text(&row[0])?),
            format!("- 角色与前提　{}，{}", text(&row[1])?, text(&row[2])?),
        ];
        if let Some(data) = delta["cases"].get(sid) {
            case.push(format!("- 测试数据与操作　{}", text(data)?));
        }
        case.extend([
            format!("- 操作路径　{}", steps[sid].join(" → ")),
            format!("- 预期　{}", text(&row[4])?),
            format!("- 影响　{}", text(&row[5])?),
            format!("- 恢复　{}", text(&row[6])?),
        ]);
        let body = case.join("\n");
        cases[sid] = json!(sha256(body.as_bytes()));
        acceptance.push(format!("## {sid}\n\n{body}"));
    }
    prd.retain(|s| !s.is_empty());
    let mut files = json!({"prd.md":prd.join("\n\n")+"\n","acceptance.md":acceptance.join("\n\n")+"\n",
        "architecture.md":format!("# 功能架构\n\n[功能地图](map.md)\n\n{graph}\n"),
        "sequence.md":design["sequence.md"],"map.md":experience["map.md"]});
    if let Some(flow) = demand.get("flow.md") {
        files["flow.md"] = flow.clone();
    }
    let name = if demo { "demo.md" } else { "prototype.html" };
    files[name] = experience[name].clone();
    let mut destinations = json!({"scope.md":scope_uses,"facts.md":["prd.md"],"flow.md":["flow.md","prd.md","acceptance.md"],
        "design.md":["prd.md"],"sequence.md":["sequence.md","prd.md"],"scenarios.md":["prd.md","architecture.md","acceptance.md"],
        "controls.md":["prd.md"],"map.md":["map.md","prd.md","architecture.md","acceptance.md"]});
    destinations[name] = json!([name]);
    if delta["guide"] == true {
        files["guide.md"] = json!(guide(&rows, &steps)?);
        for key in ["scenarios.md", "map.md"] {
            destinations[key]
                .as_array_mut()
                .ok_or("INVALID_FILES")?
                .push(json!("guide.md"));
        }
    }
    let mut sources = json!({});
    for i in 0..3 {
        for (key, value) in prior[i]["files"].as_object().ok_or("INVALID_FILES")? {
            sources[format!("G{}/{key}", i + 1)] =
                json!({"sha256":sha256(text(value)?.as_bytes()),"uses":destinations[key]});
        }
    }
    sources["G3/controls.md"]["blocks"] = blocks;
    let mut outputs = json!({});
    for (name, value) in files.as_object().ok_or("INVALID_FILES")? {
        outputs[name] = json!(sha256(text(value)?.as_bytes()));
    }
    artifacts::package(&files, &outputs, &cases)?;
    let mut extra = delta.clone();
    extra.as_object_mut().ok_or("BAD_DELTA")?.remove("summary");
    Ok(
        json!({"files":files,"rules":rules,"summary":delta["summary"],"assembly":{
        "template":"pm.assembly/1","versions":versions,"sources":sources,"cases":cases,"delta":extra,"outputs":outputs}}),
    )
}

pub fn verify(prior: &Value, final_draft: &Value) -> Result<()> {
    let mut delta = final_draft["assembly"]["delta"].clone();
    ensure(delta.is_object(), "BAD_DELTA")?;
    delta["summary"] = final_draft["summary"].clone();
    let expected = compose(prior, &delta)?;
    if final_draft == &expected {
        return Ok(());
    }
    if !limits(text(&prior[0]["files"]["scope.md"])?).is_empty()
        && final_draft == &build(prior, &delta, false)?
    {
        return Ok(());
    }
    ensure(
        final_draft["assembly"]["sources"] == expected["assembly"]["sources"],
        "STALE_SOURCE",
    )?;
    ensure(
        final_draft["assembly"]["versions"] == expected["assembly"]["versions"],
        "STALE_VERSION",
    )?;
    Err("ASSEMBLY_MISMATCH")
}
