//! A project owner opts into discovery via a private file. Never interpret
//! paths, scope changes, or Git commands from a model or task description.
use super::*;
use std::collections::BTreeMap;

pub(crate) type Archive = BTreeMap<String, Value>;
const LIMIT: usize = 96 * 1024 * 1024;
const BAD: &str = "BAD_RESEARCH_POLICY";
const STALE: &str = "RESEARCH_SNAPSHOT_UNAVAILABLE";

fn store(key: &str) -> Result<PathBuf> {
    if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(STALE);
    }
    Ok(home()?
        .join(".local/share/gex-echo-community/research")
        .join(key))
}
pub(crate) fn load(meta: &Value) -> Result<Archive> {
    let key = meta["sha256"].as_str().ok_or(STALE)?;
    let bytes = read_regular(&store(key)?, LIMIT, true).map_err(|_| STALE)?;
    if sha256(&bytes) != key {
        return Err(STALE);
    }
    serde_json::from_slice(&bytes).map_err(|_| STALE)
}

fn safe(path: &str, code: bool) -> Result<()> {
    let p = Path::new(path);
    if path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
        || path.split('/').any(|s| {
            s.starts_with('.')
                || s.is_empty()
                || matches!(s, "node_modules" | "target" | "vendor" | "dist" | "build")
        })
        || p.is_absolute()
    {
        return Err("UNSAFE_PATH");
    }
    let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
    if !(if code {
        matches!(
            ext,
            "vue"
                | "java"
                | "kt"
                | "ts"
                | "js"
                | "tsx"
                | "jsx"
                | "py"
                | "go"
                | "rs"
                | "cs"
                | "swift"
                | "rb"
                | "php"
                | "cpp"
                | "h"
        )
    } else {
        matches!(ext, "md" | "mdx" | "txt" | "rst")
    }) {
        return Err(BAD);
    }
    Ok(())
}

fn body(root: &Path, path: &str) -> Result<String> {
    let file = root.join(path);
    let data = read_regular(&file, 2 * 1024 * 1024, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if file.metadata().map_err(|_| BAD)?.nlink() != 1 {
            return Err("UNSAFE_PATH");
        }
    }
    let s = String::from_utf8(data).map_err(|_| "SOURCE_ENCODING")?;
    if s.contains('\0') || s.trim().is_empty() {
        return Err("EMPTY_SOURCE");
    }
    Ok(s)
}

fn add(docs: &mut Archive, id: &str, mut meta: Value, s: String, bytes: &mut usize) -> Result<()> {
    *bytes += s.len();
    if *bytes > LIMIT || docs.len() >= 20000 {
        return Err("RESEARCH_LIMIT");
    }
    meta["sha256"] = json!(sha256(s.as_bytes()));
    meta["body"] = Value::String(s);
    if docs.insert(id.into(), meta).is_some() {
        return Err(BAD);
    }
    Ok(())
}

fn skills(project: &str, docs: &mut Archive, bytes: &mut usize) -> Result<Value> {
    // Read the installed edition. No project-specific skill can silently
    // replace a reviewed role or introduce executable tooling.
    let exe = std::env::current_exe().map_err(|_| BAD)?;
    let root = exe
        .parent()
        .and_then(Path::parent)
        .ok_or(BAD)?
        .join("skills");
    let mut catalog = json!({});
    let settings = decode(&read_regular(&root.join("research.json"), 65536, false)?)?;
    for (id, policy) in settings.as_object().ok_or(BAD)? {
        if policy
            .get("projects")
            .is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().any(|p| p == project)))
        {
            continue;
        }
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(BAD);
        }
        let roles = policy["roles"]
            .as_str()
            .filter(|s| matches!(*s, "WR" | "W" | "R"))
            .ok_or(BAD)?;
        let root = if policy["magpie"] == true {
            home()?.join(".config/magpie/library/skills")
        } else {
            root.clone()
        };
        let p = format!("{id}/SKILL.md");
        let text = body(&root, &p)?;
        let description = text
            .lines()
            .find_map(|l| l.strip_prefix("description: "))
            .ok_or(BAD)?;
        let mut refs = BTreeSet::new();
        let dir = root.join(id).join("references");
        check_path(&dir)?;
        if dir.try_exists().map_err(|_| BAD)? {
            for file in std::fs::read_dir(&dir).map_err(|_| BAD)? {
                let name = file
                    .map_err(|_| BAD)?
                    .file_name()
                    .into_string()
                    .map_err(|_| BAD)?;
                if name.ends_with(".md") {
                    refs.insert(name);
                }
            }
        }
        for link in text.split("](references/").skip(1) {
            let name = link.split_once(')').ok_or(BAD)?.0;
            safe(name, false)?;
            refs.insert(name.to_owned());
        }
        for name in &refs {
            safe(name, false)?;
            let file = format!("{id}/references/{name}");
            add(
                docs,
                &format!("{id}/{name}"),
                json!({"kind":"skill","path":file,"roles":roles}),
                body(&root, &file)?,
                bytes,
            )?;
        }
        catalog[id] = json!({"description":description,"references":refs,"roles":roles});
        add(
            docs,
            id,
            json!({"kind":"skill","path":p,"roles":roles}),
            text,
            bytes,
        )?;
    }
    Ok(catalog)
}

pub(crate) fn freeze(root: &Path, rows: &[Value], project: &str) -> Result<Option<Value>> {
    let path = root.join(".gex/research.json");
    check_path(&path)?;
    if !path.try_exists().map_err(|_| BAD)? {
        return Ok(None);
    }
    let cfg = decode(&read_regular(&path, 2 * 1024 * 1024, true)?)?;
    if cfg.as_object().is_none_or(|m| {
        m.keys()
            .any(|k| !matches!(k.as_str(), "wiki" | "code" | "skills"))
    }) {
        return Err(BAD);
    }
    let mut docs = Archive::new();
    let mut bytes = 0;
    let mut paths = BTreeSet::new();
    let mut meta = json!({"project":project,"format":1});
    for kind in ["wiki", "code"] {
        let list = cfg[kind].as_array().ok_or(BAD)?;
        for (i, value) in list.iter().enumerate() {
            let name = value.as_str().ok_or(BAD)?;
            let (id, p, mut doc) = if kind == "wiki" {
                let row = rows.iter().find(|r| r["id"] == name).ok_or(BAD)?;
                if !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    || row["type"] != "implementation"
                    || !row["lines"].is_null()
                    || row.get("status").is_some_and(|v| v != "valid")
                {
                    return Err(BAD);
                }
                let mut info = json!({"title":row["purpose"]});
                for k in [
                    "gates",
                    "roles",
                    "environment",
                    "deployment",
                    "date",
                    "code_version",
                ] {
                    if let Some(v) = row.get(k) {
                        info[k] = v.clone()
                    }
                }
                (name.to_owned(), row["path"].as_str().ok_or(BAD)?, info)
            } else {
                (format!("C{}", i + 1), name, json!({}))
            };
            safe(p, kind == "code")?;
            if !paths.insert(p) {
                return Err(BAD);
            }
            doc["kind"] = json!(kind);
            doc["path"] = json!(p);
            let s = body(root, p)?;
            static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r#"(?i)(?:password|access[_-]?key|api[_-]?key|secret|access[_-]?token|private[_-]?key)\s*[:=]\s*["'][^"'\s]{4}|-----BEGIN .*PRIVATE KEY|\b(?:sk-|gh[pousr]_)[A-Za-z0-9_\-]{20,}"#).unwrap()
            });
            if CREDENTIAL.is_match(&s) {
                return Err("RESEARCH_SENSITIVE_SOURCE");
            }
            add(&mut docs, &id, doc, s, &mut bytes)?;
        }
        meta[kind] = json!(list.len());
    }
    if cfg["skills"] == true {
        meta["skills"] = skills(project, &mut docs, &mut bytes)?;
    } else if cfg["skills"] != false {
        return Err(BAD);
    }
    if docs.is_empty() {
        return Err(BAD);
    }
    let data = serde_json::to_vec(&docs).map_err(|_| BAD)?;
    if data.len() > LIMIT {
        return Err("RESEARCH_LIMIT");
    }
    let key = sha256(&data);
    let file = store(&key)?;
    let result = if file.try_exists().map_err(|_| STALE)? {
        Err("ALREADY_EXISTS")
    } else {
        create_once(&file, &data)
    };
    match result {
        Ok(()) => {}
        Err("ALREADY_EXISTS") if read_regular(&file, LIMIT, true)? == data => {}
        _ => return Err(STALE),
    }
    meta["sha256"] = json!(key);
    Ok(Some(meta))
}
