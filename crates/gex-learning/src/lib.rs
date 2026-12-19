//! Post-close, local-only learning. Proposals and challenges cannot install anything.
pub mod evaluation;
mod proposal;
mod review;
use gex_core::{digest, sha256};
use gex_knowledge::{catalog, registry};
use gex_platform::{
    Result, check_path, create_once, decode, directory,
    local::{owned, owner},
    project::Project,
    read_regular,
};
use gex_runtime::Client;
use gex_storage::workflow::history::{History, history};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};

const BAD: &str = "STALE_BINDING";
const SCOPE: &str = "BAD_SCOPE";
const MAX: usize = 2 * 1024 * 1024;

fn ensure(ok: bool, code: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(code) }
}
fn hash(value: &Value) -> Result<String> {
    digest(value).map_err(|_| "INVALID_JSON")
}
fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("MISSING_CONTENT")
}
fn target(name: &str) -> bool {
    static KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^[WR]/[a-z][a-z0-9-]{0,63}$").unwrap());
    KEY.is_match(name)
}
fn cause(key: &str) -> Result<&'static str> {
    match key {
        "source" => Ok("补来源或核对过期证据"),
        "directory" => Ok("调整可发现性、权限或补读额度"),
        "worker" => Ok("W"),
        "reviewer" => Ok("R"),
        "direction" => Ok("仅本单或另行复用项目决定"),
        "preference" => Ok("个人偏好另行处理"),
        _ => Err("BAD_FEEDBACK"),
    }
}
fn ledger(root: &Path, scope: &str, query: History<'_>) -> Result<Value> {
    let dir = root.join(".gex");
    let db = dir.join("board.sqlite");
    owned(&dir, true)?;
    owned(&dir.join("project.json"), false)?;
    owned(&db, false)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let path = dir.join(format!("board.sqlite{suffix}"));
        check_path(&path)?;
        if path.exists() {
            owned(&path, false)?;
        }
    }
    let project = Project::load(root)?;
    ensure(project.workflow == "v2", "V2_REQUIRED")?;
    ensure(project.scope() == scope, "WRONG_PROJECT")?;
    history(&db, scope, query).map_err(|e| e.code())
}

pub struct Evolution<'a> {
    root: PathBuf,
    project: String,
    folder: PathBuf,
    client: Client<'a>,
}

impl<'a> Evolution<'a> {
    pub fn open(root: &Path, client: Client<'a>) -> Result<Self> {
        let p = Project::load(root)?;
        ensure(p.workflow == "v2", "V2_REQUIRED")?;
        let folder = root.join(".gex/learning");
        owned(&root.join(".gex"), true)?;
        check_path(&folder)?;
        Ok(Self {
            root: root.into(),
            project: p.scope(),
            folder,
            client,
        })
    }
    pub fn list(&self) -> Result<Value> {
        let tasks = if self
            .root
            .join(".gex/board.sqlite")
            .try_exists()
            .map_err(|_| "FORBIDDEN")?
        {
            ledger(&self.root, &self.project, History::Tasks)?
        } else {
            json!([])
        };
        let mut records = vec![];
        if self.folder.try_exists().map_err(|_| "FORBIDDEN")? {
            owned(&self.folder, true)?;
            for item in fs::read_dir(&self.folder).map_err(|_| "FORBIDDEN")? {
                let path = item.map_err(|_| "FORBIDDEN")?.path();
                if path.extension().is_some_and(|v| v == "json") {
                    owned(&path, false)?;
                    records.push(
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .ok_or("BAD_ID")?
                            .to_string(),
                    );
                }
            }
            records.sort();
        }
        Ok(
            json!({"project":self.project,"tasks":tasks,"records":records,"package":catalog::specialties(&self.project)?}),
        )
    }
    pub fn usage(&self, task: &str) -> Result<Value> {
        ledger(&self.root, &self.project, History::Usage(task))
    }
    pub fn reads(&self, task: &str) -> Result<Value> {
        ledger(&self.root, &self.project, History::Reads(task))
    }
    fn closed(&self, task: &str) -> Result<Value> {
        ledger(&self.root, &self.project, History::Closed(task))
    }
    fn save(&self, kind: &str, value: Value) -> Result<Value> {
        directory(&self.folder, false)?;
        owned(&self.folder, true)?;
        let key = hash(&value)?;
        let path = self.folder.join(format!("{kind}-{key}.json"));
        let bytes = format!("{value:#}\n");
        ensure(bytes.len() <= MAX, "FILE_SIZE")?;
        if !path.try_exists().map_err(|_| "FORBIDDEN")? {
            create_once(&path, bytes.as_bytes())?;
        }
        let mut result = self.get(kind, &key)?;
        result["id"] = json!(key);
        Ok(result)
    }
    fn get(&self, kind: &str, key: &str) -> Result<Value> {
        ensure(key.len() == 64 && registry::valid_id(key), "BAD_ID")?;
        let path = self.folder.join(format!("{kind}-{key}.json"));
        owned(&self.folder, true)?;
        owned(&path, false)?;
        let value = decode(&read_regular(&path, MAX, false)?)?;
        ensure(value.is_object() && hash(&value)? == key, BAD)?;
        Ok(value)
    }
    fn model(&self, phase: &str, payload: &Value) -> Result<(Value, Value)> {
        let prompt = format!("{payload:#}\n");
        let binding = hash(&json!([phase, prompt]))?;
        let res = self.client.run(
            phase,
            &prompt,
            &binding,
            Duration::from_secs(self.client.gate_secs(phase)),
            &[],
        )?;
        let proof = res.evidence;
        let role = if phase == "W" { "worker" } else { "reviewer" };
        ensure(
            proof["phase"] == phase
                && proof["binding"] == binding
                && proof["harness"] == self.client.routes[role]["harness"]
                && proof["prompt_sha256"] == sha256(prompt.as_bytes())
                && proof["text_sha256"] == sha256(res.text.as_bytes())
                && text(&proof["run_id"]).is_ok()
                && proof["fixture_only"] != true,
            "RUN_MISMATCH",
        )?;
        Ok((decode(res.text.as_bytes())?, proof))
    }
    pub fn record(&self, task: &str, signal: &str, key: &str, note: &str) -> Result<Value> {
        ensure(
            matches!(
                signal,
                "correction"
                    | "joint-miss"
                    | "test"
                    | "review"
                    | "production"
                    | "positive"
                    | "false-alarm"
            ),
            "BAD_FEEDBACK",
        )?;
        let action = cause(key)?;
        ensure(!note.trim().is_empty(), "MISSING_CONTENT")?;
        self.save("feedback",json!({"source":self.closed(task)?,"signal":signal,"cause":key,"note":note.trim(),"action":action}))
    }
}
