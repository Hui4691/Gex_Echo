use super::*;
use gex_core::{
    Encoding,
    checks::{self, compose, exact, ident, text},
    digest, encode,
};
use serde_json::json;

const BAD: &str = "INVALID_ARCHIVE";
fn require(condition: bool, code: &'static str) -> Result<()> {
    if condition { Ok(()) } else { Err(code) }
}
fn pin(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|v| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        .ok_or("INVALID_DIGEST")
}
fn head(st: &Value) -> Result<Value> {
    let mut head = json!({});
    for key in [
        "deployment_scope",
        "source",
        "source_ids",
        "version",
        "task_id",
        "state",
        "generation",
        "gate",
        "rev",
        "candidate",
        "packet",
    ] {
        head[key] = st.get(key).ok_or(BAD)?.clone();
    }
    if let Some(rev) = st.get("delivery_rev") {
        head["rev"] = rev.clone();
    }
    if st["workflow"] == "v2" {
        head["workflow"] = json!("v2");
    }
    ident(&head["task_id"])?;
    ident(&head["source"])?;
    text(&head["deployment_scope"])?;
    pin(&head["version"])?;
    require(
        head["state"] == "CLOSED"
            && head["gate"] == 4
            && head["generation"].as_u64().is_some_and(|v| v > 0)
            && head["rev"].as_u64().is_some_and(|v| v > 0),
        "NOT_CLOSED",
    )?;
    let mut seen = BTreeSet::new();
    for id in head["source_ids"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("INVALID_SOURCES")?
    {
        require(seen.insert(ident(id)?), "INVALID_SOURCES")?;
    }
    Ok(head)
}
fn build(st: &Value, rows: &[Value]) -> Result<Vec<u8>> {
    let head = head(st)?;
    require(rows.len() == 4, "INCOMPLETE_CHAIN")?;
    let v2 = head["workflow"] == "v2";
    let synthetic = text(&head["deployment_scope"])?
        .to_lowercase()
        .split('/')
        .any(|s| matches!(s, "offline" | "test" | "fixture" | "integration" | "demo"));
    let mut manifest = json!({"format":if v2{"pm.delivery/2"}else{"pm.delivery/1"},
        "kind":if synthetic{"SYNTHETIC"}else{"SERVICE_SNAPSHOT"},"identity_attested":false});
    let mut entries = json!({});
    for id in head["source_ids"].as_array().ok_or(BAD)? {
        entries[ident(id)?] = json!(true);
    }
    let mut prior_rules = vec![];
    let mut gates = vec![];
    let mut trace = json!({});
    let mut files = json!({});
    let mut approvals = vec![];
    let mut last = 0;
    let mut packets = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        let gate = i + 1;
        let generation = row["generation"].as_u64().ok_or(BAD)?;
        require(row["gate"] == gate && generation > last, "GENERATION")?;
        last = generation;
        text(&row["review"])?;
        let packet = pin(&row["packet"])?;
        if packets.insert(packet) {
            let group: Vec<_> = rows
                .iter()
                .filter(|r| r["packet"] == packet)
                .map(|r| &r["gate"])
                .collect();
            approvals.push(group);
        } else {
            require(
                v2 && i > 0 && rows[i - 1]["packet"] == packet,
                "APPROVAL_SCOPE",
            )?;
        }
        let original = &row["original"];
        require(
            pin(&row["candidate"])? == digest(original).map_err(|_| BAD)?,
            "ARTIFACT_CHANGED",
        )?;
        let mut ctx = json!({"entries":entries,"gate":gate,"prior_rules":prior_rules,"workflow":head["workflow"]});
        if i > 0 {
            ctx["upstream"] = rows[i - 1]["original"].clone();
        }
        checks::candidate(original, &ctx)?;
        prior_rules.push(&original["rules"]);
        let mut item = json!({"gate":gate,"generation":generation,"candidate":row["candidate"]});
        if !v2 {
            for rule in original["rules"].as_array().ok_or(BAD)? {
                let id = ident(&rule["id"])?;
                if trace.get(id).is_none() {
                    trace[id] = json!({"source":rule["source"],"gates":[]});
                }
                require(trace[id]["source"] == rule["source"], "SOURCE_REASSIGNED")?;
                trace[id]["gates"]
                    .as_array_mut()
                    .ok_or(BAD)?
                    .push(json!(gate));
            }
            for key in ["rules", "summary"] {
                item[key] = original[key].clone();
            }
            item["review"] = row["review"].clone();
            item["packet"] = json!(packet);
            for (key, body) in original["files"].as_object().ok_or(BAD)? {
                let raw = text(body)?.as_bytes();
                files[format!("G{gate}/{key}")] = body.clone();
                item["files"][key] = json!({"size":raw.len(),"sha256":sha256(raw)});
            }
        }
        gates.push(item);
    }
    for key in ["candidate", "generation", "packet"] {
        require(rows[3][key] == head[key], "CHAIN_MISMATCH")?;
    }
    manifest["gates"] = json!(gates);
    if v2 {
        let final_draft = &rows[3]["original"];
        compose::verify(
            &json!(rows[..3].iter().map(|r| &r["original"]).collect::<Vec<_>>()),
            final_draft,
        )?;
        let meta = &final_draft["assembly"];
        for key in ["task_id", "rev", "generation"] {
            manifest[key] = head[key].clone();
        }
        for key in ["template", "sources", "cases"] {
            manifest[key] = meta[key].clone();
        }
        manifest["files"] = meta["outputs"].clone();
        manifest["rules"] = json!(
            final_draft["rules"]
                .as_array()
                .ok_or(BAD)?
                .iter()
                .map(|r| &r["id"])
                .collect::<Vec<_>>()
        );
        manifest["approvals"] = json!(approvals);
        files = final_draft["files"].clone();
    } else {
        manifest["head"] = head;
        manifest["trace"] = trace;
    }
    archive::write(&manifest, &files)
}

fn check_v2(m: &Value, files: &Value) -> Result<()> {
    exact(
        m,
        &[
            "format",
            "kind",
            "identity_attested",
            "task_id",
            "rev",
            "generation",
            "template",
            "sources",
            "files",
            "cases",
            "rules",
            "gates",
            "approvals",
        ],
    )?;
    require(
        m["identity_attested"] == false && m["template"] == "pm.assembly/1",
        "ASSEMBLY_VERSION",
    )?;
    ident(&m["task_id"])?;
    let mut order = vec![];
    for group in m["approvals"].as_array().ok_or(BAD)? {
        order.extend(
            group
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or("APPROVAL_SCOPE")?
                .iter()
                .cloned(),
        );
    }
    require(
        order == json!([1, 2, 3, 4]).as_array().ok_or(BAD)?.clone(),
        "APPROVAL_SCOPE",
    )?;
    let gates = m["gates"]
        .as_array()
        .filter(|a| a.len() == 4)
        .ok_or("INCOMPLETE_CHAIN")?;
    let mut last = 0;
    for (i, row) in gates.iter().enumerate() {
        exact(row, &["gate", "generation", "candidate"])?;
        pin(&row["candidate"])?;
        let generation = row["generation"].as_u64().ok_or("GENERATION")?;
        require(
            row["gate"] == i + 1 && generation > last,
            "INCOMPLETE_CHAIN",
        )?;
        last = generation;
    }
    require(m["generation"] == last, "GENERATION")?;
    checks::package(files, &m["files"], &m["cases"])?;
    let sources = m["sources"].as_object().ok_or(BAD)?;
    for (source, info) in sources {
        let (gate, original) = source.split_once('/').ok_or(BAD)?;
        require(
            matches!(gate, "G1" | "G2" | "G3") && checks::member(original),
            "INVALID_MEMBER",
        )?;
        pin(&info["sha256"])?;
        for key in info["uses"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("UNUSED_SOURCE")?
        {
            require(files.get(text(key)?).is_some(), "UNUSED_SOURCE")?;
        }
        if let Some(body) = files.get(original) {
            require(
                info["sha256"] == sha256(text(body)?.as_bytes()),
                "STALE_SOURCE",
            )?;
        }
    }
    for key in [
        "G1/scope.md",
        "G2/design.md",
        "G2/sequence.md",
        "G2/scenarios.md",
        "G3/map.md",
        "G3/controls.md",
    ] {
        require(sources.contains_key(key), "STALE_SOURCE")?;
    }
    for key in ["sequence.md", "architecture.md", "flow.md"] {
        if let Some(body) = files.get(key) {
            require(
                text(body)?.contains("\x60\x60\x60mermaid"),
                "MISSING_DIAGRAM",
            )?;
        }
    }
    Ok(())
}
fn check_v1(m: &Value, files: &Value, data: &[u8]) -> Result<()> {
    let mut rows = m["gates"]
        .as_array()
        .filter(|a| a.len() == 4)
        .ok_or(BAD)?
        .clone();
    for row in &mut rows {
        let gate = row["gate"].as_u64().ok_or(BAD)?;
        let mut content = json!({});
        for (name, meta) in row["files"]
            .as_object()
            .filter(|v| v.len() <= 60)
            .ok_or(BAD)?
        {
            let value = &files[format!("G{gate}/{name}")];
            let body = text(value)?.as_bytes();
            require(
                meta["sha256"] == sha256(body) && meta["size"] == body.len(),
                "FILE_CHANGED",
            )?;
            content[name] = value.clone();
        }
        row["original"] = json!({"summary":row["summary"],"rules":row["rules"],"files":content});
    }
    require(build(&m["head"], &rows)? == data, "NONCANONICAL_ARCHIVE")
}
pub fn verify(data: &[u8], expected: &str, render: bool) -> Result<Value> {
    pin(&json!(expected))?;
    require(sha256(data) == expected, "ARCHIVE_CHANGED")?;
    let (m, files) = archive::read(data)?;
    let v2 = m["format"] == "pm.delivery/2";
    let head = if v2 {
        check_v2(&m, &files)?;
        &m
    } else {
        require(m["format"] == "pm.delivery/1", BAD)?;
        check_v1(&m, &files, data)?;
        &m["head"]
    };
    let rules = if v2 {
        m["rules"].as_array().ok_or(BAD)?.len()
    } else {
        m["trace"].as_object().ok_or(BAD)?.len()
    };
    let mut report = json!({"kind":m["kind"],"identity_attested":false,"archive_sha256":expected,
        "manifest_sha256":sha256(encode(&m,Encoding::Prompt).map_err(|_|BAD)?.as_bytes()),"size":data.len(),
        "files":files.as_object().ok_or(BAD)?.len(),"gates":4,"rules":rules,"generation":head["generation"],"rev":head["rev"]});
    if v2 {
        report["approvals"] = json!(m["approvals"].as_array().ok_or(BAD)?.len());
    }
    if render || v2 {
        let count = validate_diagrams(&files)?;
        require(count > 0, "MISSING_DIAGRAM")?;
        if render {
            report["rendered_diagrams"] = json!(count);
        }
    }
    Ok(report)
}
pub fn export(status: &Value, rows: &[Value]) -> Result<(Vec<u8>, Value)> {
    let bytes = build(status, rows)?;
    let report = verify(&bytes, &sha256(&bytes), false)?;
    Ok((bytes, report))
}
