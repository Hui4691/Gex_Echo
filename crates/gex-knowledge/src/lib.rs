//! Role-scoped methods, memory and project resources.
pub mod catalog;
pub mod disclosure;
pub mod library;
pub mod registry;
mod research;
use gex_core::{Encoding, encode, sha256};
use gex_platform::{Result, check_path, create_once, decode, home, project::Project, read_regular};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub const MEMORY_LIMIT: usize = 65536;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Personal,
    Project,
}

static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:https?://\S*[?@]|-----BEGIN .*PRIVATE KEY|\bBearer\s+\S+|\b(?:password|api[_ -]?key|token|secret|cookie|authorization)\s*[:=]|(?:sk-|gh[pousr]_)[\w-]{16,}|[\w.+-]+@[\w.-]+\.\w+|\b1[3-9]\d{9}\b)"
).unwrap()
});

fn personal_path() -> Result<PathBuf> {
    Ok(home()?.join(".config/gex-echo-community/personal.json"))
}

/// Resolve the v2 shadow index without making it mandatory for older
/// installations. The environment override is used by packages and tests.
pub(crate) fn knowledge_root() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("GEX_ECHO_KNOWLEDGE_ROOT") {
        let path = PathBuf::from(path);
        check_path(&path)?;
        return Ok(path);
    }
    Ok(home()?.join(".config/gex-echo-community/knowledge"))
}

fn v2_personal_path() -> Result<PathBuf> {
    Ok(knowledge_root()?.join("memory/personal-judgments.json"))
}

fn read_personal_v2(path: &Path) -> Result<Vec<Value>> {
    check_path(path)?;
    if !path.exists() {
        return Err("SOURCE_UNAVAILABLE");
    }
    let config = decode(&read_regular(path, MEMORY_LIMIT, true)?)?;
    let rows = config.get("entries").ok_or("BAD_PERSONAL_MEMORY")?;
    Ok(entries(rows, Kind::Personal)?
        .iter()
        .map(|row| match row.get("gates") {
            Some(gates) => json!({"gates":gates,"summary":row["summary"]}),
            None => row["summary"].clone(),
        })
        .collect())
}
fn bytes(value: &Value) -> Result<Vec<u8>> {
    Ok(encode(value, Encoding::Prompt)
        .map_err(|_| "INVALID_JSON")?
        .into_bytes())
}

fn implementation(source: &str, title: &str) -> bool {
    static WIKI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)repo[-_.\s]*wiki").unwrap());
    static SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9]*$").unwrap());
    static END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[#?\s]|:\d+").unwrap());
    if WIKI.is_match(source) || WIKI.is_match(title) {
        return true;
    }
    let reference = END.split(source).next().unwrap_or_default();
    let path = reference
        .split_once("://")
        .map(|(_, s)| s.split_once('/').map_or("", |(_, p)| p))
        .unwrap_or(reference);
    let suffix = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    !matches!(
        suffix.as_str(),
        "txt"
            | "md"
            | "mdx"
            | "rst"
            | "csv"
            | "tsv"
            | "pdf"
            | "docx"
            | "xlsx"
            | "pptx"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
    ) && SUFFIX.is_match(&suffix)
}

fn entries(rows: &Value, kind: Kind) -> Result<&[Value]> {
    let rows = rows
        .as_array()
        .filter(|s| !s.is_empty())
        .ok_or("EMPTY_MEMORY")?;
    let names: &[&str] = match kind {
        Kind::Personal => &["source", "summary"],
        Kind::Project => &["source", "summary", "id", "type"],
    };
    let mut seen = BTreeSet::new();
    for row in rows {
        let fields = row.as_object().ok_or("MEMORY_FIELDS")?;
        let scoped = kind == Kind::Personal && fields.contains_key("gates");
        if scoped {
            let gates = row["gates"].as_array().ok_or("MEMORY_FIELDS")?;
            let mut unique = BTreeSet::new();
            if gates.is_empty()
                || !gates.iter().all(|g| {
                    g.as_u64()
                        .is_some_and(|n| (1..=4).contains(&n) && unique.insert(n))
                })
            {
                return Err("MEMORY_FIELDS");
            }
        }
        if fields.len() != names.len() + usize::from(scoped)
            || names.iter().any(|k| !fields.contains_key(*k))
        {
            return Err("MEMORY_FIELDS");
        }
        if names.iter().any(|name| {
            let v = &row[*name];
            v.as_str()
                .is_none_or(|s| s.trim().is_empty() || SECRET.is_match(s))
        }) {
            return Err("UNSAFE_OR_EMPTY_MEMORY");
        }
        let summary = row["summary"].as_str().ok_or("MEMORY_FIELDS")?;
        let key = if kind == Kind::Personal {
            summary
        } else {
            let source = row["source"].as_str().ok_or("MEMORY_FIELDS")?;
            if !matches!(row["type"].as_str(), Some("fact" | "constraint"))
                || implementation(source, summary)
            {
                return Err("BAD_SOURCE");
            }
            row["id"].as_str().ok_or("MEMORY_FIELDS")?
        };
        if !seen.insert(key) {
            return Err("DUPLICATE_RESOURCE");
        }
    }
    Ok(rows)
}

pub fn preferences() -> Result<Vec<Value>> {
    if let Ok(path) = v2_personal_path()
        && path.exists()
    {
        return read_personal_v2(&path);
    }
    let path = personal_path()?;
    check_path(&path)?;
    if !path.exists() {
        return Ok(vec![]);
    }
    let config = decode(&read_regular(&path, MEMORY_LIMIT, true)?)?;
    if config
        .as_object()
        .is_none_or(|obj| obj.len() != 1 || !obj.contains_key("preferences"))
    {
        return Err("BAD_PERSONAL_MEMORY");
    }
    Ok(entries(&config["preferences"], Kind::Personal)?
        .iter()
        .map(|row| match row.get("gates") {
            Some(gates) => json!({"gates":gates,"summary":row["summary"]}),
            None => row["summary"].clone(),
        })
        .collect())
}

/// Recompute every preview from the input rows, authoritative scope and destination.
/// Never trust a caller-supplied preview object's path or serialized contents.
pub fn memory(root: &Path, kind: Kind, raw: &[u8], confirmation: Option<&str>) -> Result<Value> {
    if raw.len() > MEMORY_LIMIT {
        return Err("MEMORY_TOO_LARGE");
    }
    let rows = decode(raw)?;
    entries(&rows, kind)?;
    let (path, content) = match kind {
        Kind::Personal => (personal_path()?, json!({"preferences":rows})),
        Kind::Project => {
            let project = Project::load(root)?;
            if project.workflow != "v2" {
                return Err("WRONG_PROJECT");
            }
            (
                root.join(".gex/knowledge.json"),
                json!({"project":project.scope(),"entries":rows}),
            )
        }
    };
    check_path(&path)?;
    if path.exists() {
        return Err("MEMORY_ALREADY_EXISTS");
    }
    let data = bytes(&content)?;
    if data.len() > MEMORY_LIMIT {
        return Err("MEMORY_TOO_LARGE");
    }
    let mut result = json!({"path":path.to_str().ok_or("UNSAFE_PATH")?,"content":content});
    let hash = sha256(&bytes(&result)?);
    if let Some(confirm) = confirmation {
        if hash != confirm {
            return Err("PREVIEW_CHANGED");
        }
        create_once(&path, &data)?;
        Ok(json!({"path":path,"created":true}))
    } else {
        result["confirmation"] = json!(hash);
        Ok(result)
    }
}

#[cfg(test)]
mod preference_tests {
    use super::*;
    #[test]
    fn gates_are_unique_and_personal_only() {
        for gates in [json!([]), json!([0]), json!([5]), json!([1, 1]), json!("2")] {
            assert!(
                entries(
                    &json!([{"source":"s","summary":"q","gates":gates}]),
                    Kind::Personal
                )
                .is_err()
            );
        }
        assert!(
            entries(
                &json!([{"source":"s","summary":"q","gates":[2,3]}]),
                Kind::Personal
            )
            .is_ok()
        );
        assert!(
            entries(
                &json!([{"source":"s","summary":"q","gates":[2,3],"id":"x","type":"fact"}]),
                Kind::Project
            )
            .is_err()
        );
    }

    #[test]
    fn v2_personal_index_preserves_gate_scope() {
        let dir = std::env::temp_dir().join(format!("gex-knowledge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("personal-judgments.json");
        std::fs::write(
            &path,
            r#"{"entries":[{"source":"memory.md","summary":"仅工作端参考","gates":[1,2]}]}"#
                .as_bytes(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let rows = read_personal_v2(&path).unwrap();
        assert_eq!(rows, vec![json!({"gates":[1,2],"summary":"仅工作端参考"})]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
