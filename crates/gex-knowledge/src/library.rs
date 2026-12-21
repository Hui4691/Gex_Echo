use super::*;
use crate::catalog::{hash, specialties};
use std::path::Component;
use std::time::SystemTime;
use time::OffsetDateTime;
const LIMIT: usize = 2 * 1024 * 1024;

pub fn version(library: &Value) -> Result<String> {
    let mut fields = vec![&library["project"], &library["entries"], &library["pack"]];
    if let Some(frame) = library.get("frame_trial") {
        fields.push(frame)
    }
    if let Some(policy) = library.get("research") {
        fields.push(policy)
    }
    if let Some(source) = library.get("knowledge_source") {
        fields.push(source)
    }
    hash(&json!(fields))
}
pub fn timestamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or_else(|e| -e.duration().as_secs_f64());
    // The existing index records stat's floating point seconds, rounded to microseconds.
    let whole = seconds.floor();
    let micros = ((seconds - whole) * 1e6).round_ties_even() as i64;
    let utc = OffsetDateTime::from_unix_timestamp_nanos(
        (whole as i128 * 1_000_000 + i128::from(micros)) * 1000,
    )
    .unwrap_or_else(|_| time.into());
    let fraction = if utc.microsecond() == 0 {
        String::new()
    } else {
        format!(".{:06}", utc.microsecond())
    };
    format!(
        "{}T{:02}:{:02}:{:02}{fraction}+00:00",
        utc.date(),
        utc.hour(),
        utc.minute(),
        utc.second()
    )
}

fn stamp(path: &Path) -> Result<String> {
    path.metadata()
        .and_then(|s| s.modified())
        .map(timestamp)
        .map_err(|_| "SOURCE_UNAVAILABLE")
}

fn v2_index(root: &Path) -> Result<Option<PathBuf>> {
    let config = root.join(".gex/project.json");
    if !config.exists() {
        return Ok(None);
    }
    let raw = decode(&read_regular(&config, 65536, false)?)?;
    let name = raw["project"]["name"].as_str().ok_or("BAD_PROJECT_NAME")?;
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err("BAD_PROJECT_NAME");
    }
    let path = knowledge_root()?
        .join("projects")
        .join(name)
        .join("index.json");
    check_path(&path)?;
    Ok(path.exists().then_some(path))
}

fn excerpt(path: &Path, lines: &Value) -> Result<String> {
    let data = read_regular(path, LIMIT, false)?;
    let data = if let Some(range) = lines.as_array() {
        let first = range[0].as_u64().ok_or("MISSING_LINES")? as usize;
        let last = range[1].as_u64().ok_or("MISSING_LINES")? as usize;
        let mut rows = vec![];
        let mut start = 0;
        let mut i = 0;
        while i < data.len() {
            if matches!(data[i], b'\n' | b'\r') {
                rows.push(&data[start..i]);
                if data[i] == b'\r' && data.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                start = i + 1;
            }
            i += 1;
        }
        if start < data.len() {
            rows.push(&data[start..]);
        }
        rows.get(first - 1..last)
            .ok_or("MISSING_LINES")?
            .join(&b'\n')
    } else {
        data
    };
    let text = std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data))
        .map_err(|_| "SOURCE_ENCODING")?;
    if text.trim().is_empty() {
        return Err("EMPTY_SOURCE");
    }
    Ok(text.into())
}
fn nonempty(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.trim().is_empty())
}

/// No file access is allowed until *all* requested implementation grants have
/// an unambiguous match in this project's catalog.
fn resource(row: &Value) -> Result<Value> {
    if !row.is_object() {
        return Err("BAD_SOURCE");
    }
    let path = row["path"].as_str().filter(|s| !s.is_empty());
    if !row["path"].is_null() && path.is_none() {
        return Err("UNSAFE_PATH");
    }
    let source = nonempty(&row["source"]).or(path).ok_or("BAD_SOURCE")?;
    let purpose = ["purpose", "title", "summary"]
        .iter()
        .find_map(|k| nonempty(&row[k]))
        .ok_or("BAD_SOURCE")?;
    let mut kind = row
        .get("type")
        .map_or(Some("fact"), Value::as_str)
        .ok_or("BAD_SOURCE")?;
    if !matches!(
        kind,
        "constraint"
            | "fact"
            | "observation"
            | "design"
            | "history"
            | "preference"
            | "ui"
            | "implementation"
    ) {
        return Err("BAD_SOURCE");
    }
    let lines = &row["lines"];
    if !lines.is_null()
        && !lines.as_array().is_some_and(|a| {
            a.len() == 2
                && a[0]
                    .as_u64()
                    .is_some_and(|i| i > 0 && i <= a[1].as_u64().unwrap_or(0))
        })
    {
        return Err("MISSING_LINES");
    }
    let key = match row.get("id") {
        None | Some(Value::Null) => {
            hash(&json!([path.unwrap_or(source), lines]))?[..16].to_string()
        }
        Some(v) => nonempty(v).ok_or("BAD_SOURCE")?.into(),
    };
    if let Some(s) = path {
        let file = Path::new(s);
        if file.is_absolute()
            || file.components().any(|c| {
                matches!(c, Component::ParentDir | Component::Prefix(_))
                    || c.as_os_str() == ".git"
                    || c.as_os_str() == ".gex"
            })
        {
            return Err("UNSAFE_PATH");
        }
        let ext = file
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !matches!(ext.as_str(), "txt" | "md" | "mdx" | "rst" | "csv" | "tsv")
            || implementation(s, purpose)
        {
            kind = "implementation"
        }
    }
    if implementation(source, purpose) {
        kind = "implementation"
    }
    let mut out = row.clone();
    out["id"] = json!(key);
    out["source"] = json!(source);
    out["purpose"] = json!(purpose);
    out["type"] = json!(kind);
    Ok(out)
}

fn fallback(item: &Value, default: Value) -> Value {
    if item.is_null() || item == "" {
        default
    } else {
        item.clone()
    }
}
fn entry(root: &Path, index: &str, row: &Value) -> Result<Value> {
    let kind = row["type"].as_str().ok_or("BAD_SOURCE")?;
    let gates = row.get("gates").cloned().unwrap_or_else(|| {
        if kind == "ui" {
            json!([3])
        } else {
            json!([1, 2, 3, 4])
        }
    });
    let roles = if kind == "preference" {
        json!(["W"])
    } else {
        row.get("roles")
            .cloned()
            .unwrap_or_else(|| json!(["W", "R"]))
    };
    let status = row
        .get("status")
        .map_or(Some("valid"), Value::as_str)
        .ok_or("BAD_SOURCE")?;
    if !gates
        .as_array()
        .is_some_and(|a| !a.is_empty() && a.iter().all(|n| matches!(n.as_u64(), Some(1..=4))))
        || !roles.as_array().is_some_and(|a| {
            !a.is_empty()
                && a.iter().all(|s| s == "W" || s == "R")
                && (kind != "constraint"
                    || (a.iter().any(|s| s == "W") && a.iter().any(|s| s == "R")))
        })
    {
        return Err("BAD_SCOPE");
    }
    if !matches!(status, "valid" | "expired" | "pending") {
        return Err("BAD_SOURCE");
    }
    let mut item = json!({"id":row["id"],"title":row["purpose"],"type":kind,"source":row["source"],"gates":gates,"roles":roles,"status":status});
    // Explicit project policy. Freeze it in the library version, not in the
    // client-facing source text or the hash of the underlying evidence.
    if kind == "fact"
        && let Some(terms) = row.get("prefetch_on")
    {
        if !terms.as_array().is_some_and(|a| {
            (1..=8).contains(&a.len())
                && a.iter().all(|v| {
                    nonempty(v)
                        .is_some_and(|s| s.trim() == s && (2..=64).contains(&s.chars().count()))
                })
        }) {
            return Err("BAD_SOURCE");
        }
        item["prefetch_on"] = terms.clone();
    }
    let path = row["path"].as_str();
    if matches!(kind, "observation" | "implementation") {
        item["environment"] = fallback(
            &row["environment"],
            if path.is_some() {
                json!("本地文件")
            } else {
                json!("待核")
            },
        );
    }
    if kind == "implementation" {
        item["deployment"] = fallback(&row["deployment"], json!("待核"));
    }
    let mut modified = index.to_string();
    let mut content = json!({});
    if kind != "implementation" || path.is_none() {
        for key in ["summary", "detail", "evidence"] {
            if nonempty(&row[key]).is_some() {
                content[key] = row[key].clone();
            }
        }
    }
    if let Some(s) = path {
        item["path"] = json!(s);
        if !row["lines"].is_null() {
            item["lines"] = row["lines"].clone();
        }
        let file = root.join(s);
        match excerpt(&file, &row["lines"]) {
            Ok(text) => {
                content["evidence"] = json!(text);
                modified = stamp(&file)?;
            }
            Err("UNSAFE_PATH") => return Err("UNSAFE_PATH"),
            Err(_) => {
                item["status"] = json!("pending");
                item["gap"] = json!("无法读取指定文件或行号");
            }
        }
    }
    if content == json!({}) {
        if item["gap"].is_null() {
            item["gap"] = json!("待补授权摘录");
        }
        if item["status"] == "valid" {
            item["status"] = json!("pending");
        }
    }
    item["date"] = fallback(&row["date"], json!(&modified[..10]));
    item["modified"] = json!(modified);
    item["content_hash"] = json!(hash(&content)?);
    item["version"] = fallback(&row["version"], item["content_hash"].clone());
    if kind == "implementation" {
        item["classification"] = json!("当前实现事实，非产品设计约束");
        item["code_version"] = fallback(&row["code_version"], item["version"].clone());
    }
    if item["status"] == "valid" {
        if content["summary"].is_null() {
            content["summary"] = row["purpose"].clone();
        }
        for (key, value) in content.as_object().ok_or("BAD_SOURCE")? {
            item[key] = value.clone();
        }
    }
    Ok(item)
}

pub fn snapshot(
    root: &Path,
    project: &str,
    grants: &[String],
    trial: bool,
    previous: Option<&Value>,
) -> Result<Value> {
    if previous.is_some_and(|p| p["project"] != project) {
        return Err("WRONG_PROJECT");
    }
    if grants.iter().any(|s| s.trim().is_empty()) {
        return Err("BAD_SCOPE");
    }
    let legacy_index = root.join(".gex/knowledge.json");
    check_path(&legacy_index)?;
    let v2 = v2_index(root)?;
    let index = v2.clone().unwrap_or_else(|| legacy_index.clone());
    check_path(&index)?;
    let mut selected = vec![];
    let mut registered = vec![];
    let mut granted = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut source_hash = None;
    if index.try_exists().map_err(|_| "SOURCE_UNAVAILABLE")? {
        let raw = decode(&read_regular(&index, LIMIT, false)?)?;
        source_hash = Some(sha256(&read_regular(&index, LIMIT, false)?));
        if raw.get("project").is_some_and(|v| v != project) {
            if v2.is_some() && raw["project"].as_str() != Some(project) {
                // The v2 project index is keyed by the configured project name,
                // while the workflow scope uses project/<stable-key>.
                // Its entries remain valid after the scope is frozen locally.
            } else {
                return Err("WRONG_PROJECT");
            }
        }
        for row in raw["entries"].as_array().ok_or("BAD_SOURCE")? {
            let row = resource(row)?;
            let id = row["id"].as_str().ok_or("BAD_SOURCE")?;
            if !seen.insert(id.to_owned()) {
                return Err("DUPLICATE_RESOURCE");
            }
            if row["type"] == "implementation" {
                registered.push(row.clone());
                let mut allow = false;
                for token in grants.iter().collect::<BTreeSet<_>>() {
                    if id == token || row["path"] == *token {
                        if !granted.insert(token) {
                            return Err("AMBIGUOUS_IMPLEMENTATION");
                        }
                        allow = true;
                    }
                }
                if !allow {
                    continue;
                }
            }
            selected.push(row);
        }
    }
    if grants.iter().any(|g| !granted.contains(g)) {
        return Err("MISSING_IMPLEMENTATION");
    }
    let mut entries = json!({});
    if !selected.is_empty() {
        let modified = stamp(&index)?;
        for row in selected {
            let id = row["id"].as_str().ok_or("BAD_SOURCE")?;
            let mut item = entry(root, &modified, &row)?;
            if let Some(old) = previous
                .map(|p| &p["entries"][id]["content_hash"])
                .filter(|v| v.is_string() && **v != item["content_hash"])
            {
                item["changed_from"] = old.clone();
            }
            entries[id] = item;
        }
    }
    let mut library = json!({"project":project,"entries":entries,"pack":specialties(project)?,"frame_trial":trial});
    if let Some(path) = v2 {
        library["knowledge_source"] = json!({
            "scheme":"gex-echo-knowledge-memory-v2",
            "layer":"L0/L1/L2",
            "path":path.to_str().ok_or("UNSAFE_PATH")?,
            "sha256":source_hash.ok_or("SOURCE_UNAVAILABLE")?
        });
    } else {
        library["knowledge_source"] = json!({"scheme":"legacy-project-json","path":legacy_index.to_str().ok_or("UNSAFE_PATH")?});
    }
    if let Some(info) = crate::research::freeze(root, &registered, project)? {
        library["research"] = info;
    }
    library["version"] = json!(version(&library)?);
    Ok(library)
}
