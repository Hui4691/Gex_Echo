use super::*;

pub(super) static PROSE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\x60{3}mermaid.*?\x60{3}").unwrap());
pub(super) static DIAGRAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ms)^\x60{3}mermaid[ \t]*\r?\n(.*?)\r?\n\x60{3}[ \t]*\r?$").unwrap()
});
pub(super) fn names(files: &Value, gate: u8, v2: bool) -> Result<()> {
    let mut required = match (gate, v2) {
        (1, true) if files.get("facts.md").is_some() || files.get("flow.md").is_some() => {
            vec!["scope.md", "facts.md", "flow.md"]
        }
        (1, true) => vec!["scope.md"],
        (1, false) => vec!["scope.md", "facts.md"],
        (2, true) => vec!["design.md", "sequence.md", "scenarios.md"],
        (2, false) => vec!["structure.md", "states.md"],
        (3, _) => vec!["prototype.html", "map.md", "controls.md"],
        (4, true) => vec![
            "prd.md",
            "acceptance.md",
            "architecture.md",
            "sequence.md",
            "map.md",
            "prototype.html",
        ],
        (4, false) => vec!["prd.md", "diagrams.md", "acceptance.md", "guide.md"],
        _ => return Err("BAD_GATE"),
    };
    if v2 && gate == 4 {
        for key in ["flow.md", "guide.md"] {
            if files.get(key).is_some() {
                required.push(key);
            }
        }
    }
    if v2 && files.get("demo.md").is_some() {
        for name in &mut required {
            if *name == "prototype.html" {
                *name = "demo.md";
            }
        }
    }
    ensure(
        (!v2 || files.as_object().is_some_and(|m| m.len() == required.len()))
            && required.iter().all(|k| files.get(k).is_some()),
        "FILES",
    )
}

pub fn diagram(body: &str, flow: bool) -> Result<String> {
    static FLOW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:flowchart|graph)\b").unwrap());
    static SEQ: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^sequenceDiagram\b").unwrap());
    let re = if flow { &FLOW } else { &SEQ };
    let captures = DIAGRAM
        .captures_iter(body)
        .find(|c| re.is_match(&c[1]) && c[1].lines().count() > 1)
        .ok_or("DIAGRAM")?;
    ensure(
        !PROSE.replace_all(body, "").trim().is_empty(),
        "DIAGRAM_NOTES",
    )?;
    Ok(format!(
        "\x60\x60\x60mermaid\n{}\n\x60\x60\x60",
        &captures[1]
    ))
}
pub fn table_order(body: &str) -> Vec<&str> {
    body.lines()
        .filter(|s| s.contains('|'))
        .skip(2)
        .filter_map(|s| s.trim().trim_matches('|').split('|').next().map(str::trim))
        .collect()
}
pub(super) fn coverage(rows: &records::Records, index: usize) -> Result<Set> {
    let mut result = Set::new();
    for row in rows.values() {
        result.extend(records::ids(&row[index])?)
    }
    Ok(result)
}
pub(super) fn validate(data: &Value, gate: u8, ctx: &Value, rules: Set) -> Result<()> {
    let files = &data["files"];
    match gate {
        1 => {
            if let Some(flow) = files.get("flow.md") {
                diagram(text(flow)?, true)?;
            } else {
                let body = text(&files["scope.md"])?;
                let fences = body
                    .lines()
                    .filter(|s| s.starts_with("\x60\x60\x60mermaid"))
                    .count();
                ensure(fences <= 1, "MULTIPLE_DIAGRAMS")?;
                if fences == 1 {
                    diagram(body, true)?;
                }
            }
        }
        2 => {
            diagram(text(&files["sequence.md"])?, false)?;
            let rows = records::table(text(&files["scenarios.md"])?, 'S')?;
            ensure(coverage(&rows, 0)? == rules, "SCENARIO_RULES")?;
        }
        3 => {
            static SECTION: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"(?m)^##[ \t]+(P[1-9]\d*)[ \t]*\r?$").unwrap());
            let map = text(&files["map.md"])?;
            let pages = records::table(map, 'P')?;
            for page in pages.values() {
                ensure(
                    text(&page[1])?.split('/').all(|s| !s.trim().is_empty()),
                    "INVALID_MENU",
                )?;
            }
            let controls = text(&files["controls.md"])?;
            let sections = records::sections(controls)?;
            let order: Vec<_> = SECTION
                .captures_iter(controls)
                .map(|m| m[1].to_owned())
                .collect();
            ensure(
                sections.len() == pages.len() && order == table_order(map),
                "PAGE_ORDER",
            )?;
            let scenarios = coverage(&pages, 6)?;
            if ctx["upstream"].is_object() {
                let rows = records::table(text(&ctx["upstream"]["files"]["scenarios.md"])?, 'S')?;
                ensure(coverage(&rows, 0)? == rules, "G2_SCENARIO_REQUIRED")?;
                ensure(rows.keys().eq(scenarios.iter()), "SCENARIO_MISMATCH")?;
            }
            validate_entry(files, &pages, &scenarios)?;
        }
        4 => {
            let meta = &data["assembly"];
            exact(
                meta,
                &[
                    "template", "versions", "sources", "delta", "cases", "outputs",
                ],
            )?;
            ensure(meta["template"] == "pm.assembly/1", "ASSEMBLY_VERSION")?;
            package(files, &meta["outputs"], &meta["cases"])?;
        }
        _ => return Err("BAD_GATE"),
    }
    Ok(())
}

pub fn package(files: &Value, outputs: &Value, case_hashes: &Value) -> Result<()> {
    static SID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^##[ \t]+(S[1-9]\d*)[ \t]*\r?$").unwrap());
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\]\(([^)\s]+)").unwrap());
    names(files, 4, true)?;
    let body = text(&files["acceptance.md"])?;
    let mut headings = SID.captures_iter(body).peekable();
    let mut cases = json!({});
    while let Some(m) = headings.next() {
        let end = headings
            .peek()
            .map_or(body.len(), |m| m.get(0).unwrap().start());
        let case = body[m.get(0).unwrap().end()..end].trim();
        ensure(
            !case.is_empty() && cases.get(&m[1]).is_none(),
            "BAD_SECTION",
        )?;
        cases[&m[1]] = json!(sha256(case.as_bytes()));
    }
    ensure(&cases == case_hashes, "FROZEN_CASE_CHANGED")?;
    let files = files.as_object().ok_or("INVALID_FILES")?;
    ensure(
        outputs.as_object().is_some_and(|m| m.len() == files.len()),
        "INVALID_FILES",
    )?;
    for (name, body) in files {
        let body = text(body)?;
        ensure(outputs[name] == sha256(body.as_bytes()), "FILE_CHANGED")?;
        if name.ends_with(".md") {
            for link in LINK.captures_iter(body) {
                ensure(
                    link[1].starts_with('#')
                        || files.contains_key(link[1].split('#').next().unwrap_or("")),
                    "OFFLINE_LINK",
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn validate_entry(
    files: &Value,
    pages: &records::Records,
    scenarios: &Set,
) -> Result<()> {
    if let Some(body) = files.get("demo.md") {
        for page in pages.values() {
            ensure(page[2] == "节点" && page[5] == "-", "INVALID_NODE")?;
        }
        static ID: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?:^|[^A-Za-z0-9])(S[1-9]\d*)").unwrap());
        let seen: Set = ID
            .captures_iter(text(body)?)
            .map(|c| c[1].to_owned())
            .collect();
        ensure(scenarios.is_subset(&seen), "MISSING_SCENARIO")?;
    } else {
        preview::scenarios(files, pages, scenarios)?;
    }
    Ok(())
}
