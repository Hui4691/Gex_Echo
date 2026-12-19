//! Shared pm.assembly/1 rules for the writer and a recipient without the source ledger.
use super::*;

pub(super) fn page_table(paths: &Ordered, demo: bool) -> Result<String> {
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
            "[场景演示](demo.md)".to_owned()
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

    Ok(pages.join("\n"))
}

pub(super) fn destinations(files: &Value, scope_acceptance: bool) -> Value {
    let mut uses = json!({
        "G1/scope.md":["prd.md"],
        "G2/design.md":["prd.md"],
        "G2/sequence.md":["sequence.md","prd.md"],
        "G2/scenarios.md":["prd.md","architecture.md","acceptance.md"],
        "G3/controls.md":["prd.md"],
        "G3/map.md":["map.md","prd.md","architecture.md","acceptance.md"]
    });
    if scope_acceptance {
        uses["G1/scope.md"] = json!(["prd.md", "acceptance.md"]);
    }
    if files.get("flow.md").is_some() {
        uses["G1/facts.md"] = json!(["prd.md"]);
        uses["G1/flow.md"] = json!(["flow.md", "prd.md", "acceptance.md"]);
    }
    let name = if files.get("demo.md").is_some() {
        "demo.md"
    } else {
        "prototype.html"
    };
    uses[format!("G3/{name}")] = json!([name]);
    if files.get("guide.md").is_some() {
        for key in ["G2/scenarios.md", "G3/map.md"] {
            uses[key].as_array_mut().unwrap().push(json!("guide.md"));
        }
    }
    uses
}

/// Raw scope and controls are intentionally absent from the ZIP. Validate only
/// reconstructible structure here. The trusted outer digest still pins the bytes.
pub fn verify_handoff(files: &Value, sources: &Value, cases: &Value) -> Result<()> {
    let stale = "STALE_SOURCE";
    // Both historical scope variants are valid, including before carry_limits.
    let scope_acceptance = sources["G1/scope.md"]["uses"] == json!(["prd.md", "acceptance.md"]);
    let expected = destinations(files, scope_acceptance);
    let targets = expected.as_object().ok_or(stale)?;
    ensure(
        sources
            .as_object()
            .is_some_and(|s| s.len() == targets.len()),
        stale,
    )?;
    for (source, uses) in targets {
        let meta = &sources[source];
        ensure(meta["uses"] == *uses, stale)?;
        if source == "G3/controls.md" {
            exact(meta, &["sha256", "uses", "blocks"])?;
        } else {
            exact(meta, &["sha256", "uses"])?;
        }
    }
    let paths = Ordered::parse(text(&files["map.md"])?, 'P')?;
    let blocks = sources["G3/controls.md"]["blocks"]
        .as_object()
        .ok_or(stale)?;
    ensure(
        blocks.len() == paths.rows.len() && paths.rows.keys().all(|k| blocks.contains_key(k)),
        stale,
    )?;
    let scenarios = artifacts::coverage(&paths.rows, 6)?;
    let listed = cases.as_object().ok_or("SCENARIO_MISMATCH")?;
    ensure(
        scenarios.len() == listed.len() && scenarios.iter().all(|id| listed.contains_key(id)),
        "SCENARIO_MISMATCH",
    )?;
    artifacts::validate_entry(files, &paths.rows, &scenarios)?;
    let table = page_table(&paths, files.get("demo.md").is_some())?;
    ensure(text(&files["prd.md"])?.contains(&table), "STALE_PAGE_LINK")
}
