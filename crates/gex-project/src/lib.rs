//! Project MCP data lives in the caller-selected community installation.
//! Registry paths belong to the host. Tool requests use registered identifiers.
mod documents;
mod gate;
mod onboarding;
mod proposals;
use gex_core::sha256;
use gex_platform::{
    Result, check_path, create_once, decode, directory, local::document_lock, read_regular,
    replace_owned,
};
use regex::{Regex, RegexBuilder};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

static RULES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../mcp/rules.json")).expect("project contracts")
});
static PATTERNS: LazyLock<BTreeMap<String, Regex>> = LazyLock::new(|| {
    RULES["patterns"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, value)| {
            let reg = RegexBuilder::new(value.as_str().unwrap())
                .dot_matches_new_line(name.contains("STATE_COMMENT"))
                .case_insensitive(matches!(
                    name.as_str(),
                    "FAKE_APPROVAL_RE" | "BARE_CONTINUE_RE" | "WAIVER_INTENT_RE" | "TOKEN_FILE_RE"
                ))
                .build()
                .expect("project pattern");
            (name.clone(), reg)
        })
        .collect()
});
const CARD: &str = "项目认知卡.md";
const CHECKPOINT: &str = "进度与决策.md";
const MAX: usize = 262144;
const BAD: &str = "BAD_PROJECT";
const PATH: &str = "UNSAFE_PATH";
fn now() -> String {
    let utc = OffsetDateTime::now_utc();
    format!(
        "{}T{:02}:{:02}:{:02}+00:00",
        utc.date(),
        utc.hour(),
        utc.minute(),
        utc.second()
    )
}
fn check(ok: bool, code: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(code) }
}
fn string(v: &Value) -> Result<&str> {
    v.as_str().ok_or(BAD)
}
fn map(v: &Value) -> Result<&serde_json::Map<String, Value>> {
    v.as_object().ok_or(BAD)
}
fn default(v: &Value, k: &str, d: Value) -> Value {
    v.get(k).cloned().unwrap_or(d)
}
fn array(v: &Value) -> Result<&[Value]> {
    if v.is_null() {
        return Ok(&[]);
    }
    v.as_array().map(Vec::as_slice).ok_or(BAD)
}
fn piece(s: &str) -> Result<()> {
    let stem = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|n| n.chars().count() == 1 && "123456789¹²³".contains(n))
    });
    check(
        !reserved
            && !s.is_empty()
            && !s.ends_with([' ', '.'])
            && !s.contains(['<', '>', ':', '"', '|', '?', '*', '/', '\\'])
            && !s.chars().any(char::is_control),
        PATH,
    )
}
fn id(v: &str) -> Result<String> {
    let v = v.trim().replace('\\', "/");
    for p in v.split('/') {
        piece(p)?;
    }
    Ok(v)
}
fn scoped(root: &Path, v: &str) -> Result<PathBuf> {
    let path = root.join(id(v)?);
    check_path(&path)?;
    Ok(path)
}
fn registered(base: &Path, relative: &str) -> Result<PathBuf> {
    let path = if let Some(v) = relative.strip_prefix("~/") {
        gex_platform::home()?.join(v)
    } else {
        base.join(relative)
    };
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => check(result.pop(), PATH)?,
            part => result.push(part),
        }
    }
    check_path(&result)?;
    Ok(result)
}
fn bytes(p: &Path) -> Result<Vec<u8>> {
    read_regular(p, 8 * 1024 * 1024, false)
}
fn utf8(raw: &[u8]) -> Result<&str> {
    std::str::from_utf8(raw.strip_prefix(&[239, 187, 191]).unwrap_or(raw))
        .map_err(|_| "BAD_ENCODING")
}
fn contents(p: &Path) -> Result<String> {
    Ok(utf8(&bytes(p)?)?.replace("\r\n", "\n").replace('\r', "\n"))
}
fn doc(p: &Path) -> Result<Value> {
    Ok(json!({"path":p,"text":contents(p)?}))
}
fn old(p: &Path) -> Result<Option<Vec<u8>>> {
    check_path(p)?;
    if p.try_exists().map_err(|_| PATH)? {
        Ok(Some(bytes(p)?))
    } else {
        Ok(None)
    }
}
fn write(path: &Path, prior: Option<&[u8]>, body: &[u8]) -> Result<()> {
    if let Some(data) = prior {
        replace_owned(path, data, body)
    } else {
        create_once(path, body)
    }
}
fn rev(raw: Option<&[u8]>) -> String {
    raw.map(sha256).unwrap_or_else(|| "new".into())
}
fn entries(p: &Path) -> Result<Vec<PathBuf>> {
    check_path(p)?;
    if !p.is_dir() {
        return Ok(vec![]);
    }
    let mut items = vec![];
    for item in fs::read_dir(p).map_err(|_| PATH)? {
        let item = item.map_err(|_| PATH)?;
        let kind = item.file_type().map_err(|_| PATH)?;
        if kind.is_dir() || kind.is_file() {
            items.push(item.path());
        }
    }
    items.sort();
    Ok(items)
}
fn filename(p: &Path) -> Result<&str> {
    p.file_name().and_then(|s| s.to_str()).ok_or(PATH)
}
fn relative(base: &Path, p: &Path) -> Result<String> {
    Ok(p.strip_prefix(base)
        .map_err(|_| PATH)?
        .to_str()
        .ok_or(PATH)?
        .replace('\\', "/"))
}
pub struct Projects {
    pub workflow_v2: bool,
    root: PathBuf,
    here: PathBuf,
}
struct Entry {
    key: String,
    root: PathBuf,
    demands: PathBuf,
    spec: Value,
}
impl Projects {
    pub fn open(root: &Path) -> Result<Self> {
        check_path(root)?;
        let here = root.join("mcp");
        check_path(&here)?;
        check(
            here.join("workspaces.json").is_file()
                || here.join("workspaces.example.json").is_file(),
            "MISSING_PROJECT_REGISTRY",
        )?;
        // Older installations have only the registry. Their saved gates and
        // stdio contract must continue to describe the original deliverables.
        let workflow_v2 = if let Some(bytes) = old(&here.join("workflow-v2.json"))? {
            check(decode(&bytes)? == json!({"workflow":"v2"}), BAD)?;
            true
        } else {
            false
        };
        Ok(Self {
            workflow_v2,
            root: root.into(),
            here,
        })
    }
    fn config(&self) -> Result<Value> {
        for name in ["workspaces.json", "workspaces.example.json"] {
            let p = self.here.join(name);
            if let Some(data) = old(&p)? {
                let cfg = decode(utf8(&data)?.as_bytes())?;
                map(&cfg["projects"])?;
                return Ok(cfg);
            }
        }
        Err(BAD)
    }
    fn lock(&self, key: &str) -> Result<File> {
        let folder = self.here.join(".locks");
        directory(&folder, false)?;
        document_lock(&folder.join(format!("{key}.lock")))
    }
    fn project(&self, cfg: &Value, name: &str) -> Result<Entry> {
        let query = name.trim().to_lowercase();
        for (key, spec) in map(&cfg["projects"])? {
            if key.to_lowercase() != query
                && !array(&spec["aliases"])?
                    .iter()
                    .any(|s| s.as_str().is_some_and(|v| v.to_lowercase() == query))
            {
                continue;
            }
            let root = registered(&self.here, string(&spec["root"])?)?;
            let demands = scoped(&root, string(&spec["demands"])?)?;
            return Ok(Entry {
                key: key.clone(),
                root,
                demands,
                spec: spec.clone(),
            });
        }
        Err("UNKNOWN_PROJECT")
    }

    pub fn call(&self, name: &str, args: &Value) -> Result<Value> {
        match name {
            "open_work" => self.open_work(args),
            "init_project" => self.init(args),
            "save_progress" => self.save_progress(args),
            "read_skill" => self.skill(args),
            "read_standard" => self.standard(args),
            "read_project_plugin" => self.plugin(args),
            "propose_evolution" | "list_evolution" | "apply_evolution" | "rollback_evolution" => {
                self.evolve(name, args)
            }
            _ => Err("NOT_AVAILABLE"),
        }
    }
}
