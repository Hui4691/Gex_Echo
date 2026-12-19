mod action;
#[cfg(target_os = "linux")]
pub mod family;
pub(crate) mod routing;
pub mod task;
use crate::progress;
use clap::Args;
use gex_core::{Encoding, digest, encode};
use gex_knowledge::{catalog::policy_versions, library::snapshot, preferences};
use gex_platform::{
    local::{boot, lock_project, now},
    project::Project,
    read_regular,
};
use gex_storage::workflow::{Card, Workflow};
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::LazyLock,
};

const MAX_SOURCE: usize = 128 * 1024;

#[derive(Args, Default)]
pub struct New {
    title: String,
    #[arg(long, conflicts_with = "file")]
    body: Option<String>,
    #[arg(long)]
    file: Option<PathBuf>,
    #[arg(long)]
    implementation: Vec<String>,
    #[arg(long)]
    frame_trial: bool,
    #[arg(long)]
    trial_g2: bool,
    #[arg(long)]
    revision: bool,
}

pub(crate) fn plain_title(title: &str) -> Result<String, String> {
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:第[1-4]关 · (?:需求分析|产品设计|页面与交互设计|页面结构|交互原型|交付) · [^|\n]{1,24} · V[0-9]+ \| )+").unwrap()
    });
    let title = PREFIX.replace(title, "").trim().to_string();
    if title.is_empty() || title.contains('\0') {
        return Err("CHANNEL_TITLE".into());
    }
    Ok(title)
}

fn brief(name: &str, request: &New) -> Result<(String, Value), String> {
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?i)https?://").unwrap());
    static ONLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^https?://\S+$").unwrap());
    let title = plain_title(&request.title)?;
    let raw = if let Some(file) = &request.file {
        let data = read_regular(
            &std::path::absolute(file).map_err(|_| "UNSAFE_PATH")?,
            MAX_SOURCE,
            false,
        )?;
        std::str::from_utf8(&data)
            .map_err(|_| "ATTACHMENT_UTF8")?
            .trim_start_matches('\u{feff}')
            .to_owned()
    } else {
        request.body.clone().unwrap_or_default()
    };
    let body = raw.trim();
    let text = if body.is_empty() {
        title.clone()
    } else {
        format!("{title}\n{body}")
    };
    if text.contains('\0') {
        return Err("CARD_TEXT".into());
    }
    if text.len() > MAX_SOURCE {
        return Err("SOURCE_TOO_LARGE".into());
    }
    let first: String = title
        .split(['\n', '\r'])
        .next()
        .unwrap_or_default()
        .chars()
        .take(100)
        .collect();
    let mut scope = format!("{name} / {first}");
    if LINK.is_match(&text) {
        if ONLY.is_match(if body.is_empty() { &title } else { body }) {
            return Err("LINK_TEXT_REQUIRED".into());
        }
        scope.push_str("（只收到卡片与附件，链接内容未读取，缺少依据请先澄清）");
    }
    let source = json!({"scope":scope,"entries":{"row1":text},"media":[]});
    if encode(&source, Encoding::Prompt)?.len() > MAX_SOURCE {
        return Err("SOURCE_TOO_LARGE".into());
    }
    Ok((title, source))
}

pub struct Local {
    project: Project,
    flow: Workflow,
    _guard: File,
}

impl Local {
    pub fn open(root: &Path) -> Result<Self, String> {
        let project = Project::load(root)?;
        let dir = root.join(".gex");
        let guard = lock_project(&dir)?;
        Self::with_guard(project, guard)
    }
    fn with_guard(project: Project, guard: File) -> Result<Self, String> {
        let dir = project.root.join(".gex");
        let binding = digest(&json!([
            project.root,
            project.name,
            project.output,
            project.key,
            ["local"],
            null
        ]))?;
        let flow = open_flow(&dir, &project.scope(), &binding)?;
        Ok(Self {
            project,
            flow,
            _guard: guard,
        })
    }
    fn snapshot(&self, request: &New) -> Result<(String, Value), String> {
        let p = &self.project;
        let (title, mut source) = brief(&p.name, request)?;
        freeze(p, &self.flow, &p.scope(), &mut source, request)?;
        Ok((title, source))
    }
    pub fn create(&self, request: New) -> Result<Value, String> {
        if self.flow.current_card().map_err(|e| e.code())?.is_some() {
            return Err("ACTIVE_TASK".into());
        }
        let (title, mut source) = self.snapshot(&request)?;
        freeze_fast(&self.project, &mut source);
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(|_| "NO_ENTROPY")?;
        let cid = format!("local_{:016x}", u64::from_le_bytes(bytes));
        self.flow
            .intake(
                Card {
                    board: "local",
                    id: &cid,
                    pane: &cid,
                    title: &title,
                    source: &source,
                    media: &Default::default(),
                },
                now()?,
            )
            .map_err(|e| e.code())?;
        self.status()
    }

    pub fn status(&self) -> Result<Value, String> {
        let Some(cid) = self.flow.latest_card().map_err(|e| e.code())? else {
            return Ok(json!({"state":"IDLE","project":self.project.name}));
        };
        self.present(&cid)
    }
    fn present(&self, cid: &str) -> Result<Value, String> {
        if !cid.starts_with("local_") {
            return Err("WRONG_CHANNEL".into());
        }
        let mut st = self.flow.card_status(cid, cid).map_err(|e| e.code())?;
        feedback(&mut st)?;
        progress::present(&self.project, &self.flow, &mut st)?;
        Ok(describe(&st))
    }
}

pub(crate) fn open_flow(dir: &Path, scope: &str, binding: &str) -> Result<Workflow, String> {
    let profile = json!({"scope":scope,"actors":["local"],"skills":policy_versions("v1")?});
    let routes = gex_runtime::active_routes()?;
    let db = Connection::open_with_flags(
        dir.join("board.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "INVALID_SNAPSHOT")?;
    let flow = if db
        .table_exists(Some("main"), "review_origin")
        .map_err(|_| "INVALID_SNAPSHOT")?
    {
        let map = std::env::var("GEX_REVIEW_MANIFESTS").map_err(|_| "CHECKPOINT_MISMATCH")?;
        let map: std::collections::BTreeMap<String, String> =
            serde_json::from_str(&map).map_err(|_| "CHECKPOINT_MISMATCH")?;
        let pin = map.get(scope).ok_or("CHECKPOINT_MISMATCH")?;
        Workflow::open_migrated(db, profile, routes, &boot()?, pin)
    } else {
        Workflow::open(db, profile, routes, &boot()?)
    }
    .map_err(|e| e.code())?;
    flow.bind_board(binding).map_err(|e| e.code())?;
    Ok(flow)
}

// Only an explicit project opt-in in the isolated Linux build can start this lane.
pub(crate) fn freeze_fast(p: &Project, source: &mut Value) {
    if cfg!(all(target_os = "linux", feature = "fast-trial"))
        && !p.require_all_gates
        && source["trial_g2"] != true
        && source["revision"] != true
        && let Some(mode) = &p.fast_review
    {
        source["fast_review"] = json!(mode);
    }
}

pub(crate) fn auto_fast(st: &Value) -> bool {
    matches!(st["state"].as_str(), Some("FAST_READY" | "FAST_RUN"))
        && st.get("fast_review").is_some()
}

pub(crate) fn dispatch(
    flow: &Workflow,
    st: &Value,
    home: &Path,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Value, String> {
    #[cfg(all(target_os = "linux", feature = "fast-trial"))]
    {
        use gex_core::workflow::routing::Policy;
        let policy = match st["fast_review"].as_str() {
            Some("final") => Policy::FinalOnly,
            Some("both") => Policy::Both,
            _ => return Err("BAD_REVIEW_POLICY".into()),
        };
        let dir = home.join("fast-journal");
        gex_platform::directory(&dir, false)?;
        let engine = gex_engine::Engine {
            flow,
            client: gex_runtime::Client {
                routes: flow.routes(),
                isolated: true,
                cancel,
            },
        };
        engine
            .dispatch_fast(
                st["task_id"].as_str().ok_or("NO_TASK")?,
                st["rev"].as_i64().ok_or("STALE")?,
                policy,
                &dir,
            )?
            .ok_or_else(|| "STANDARD_REQUIRED".into())
    }
    #[cfg(not(all(target_os = "linux", feature = "fast-trial")))]
    {
        let _ = (flow, st, home, cancel);
        Err("FAST_TRIAL_REQUIRED".into())
    }
}

pub(crate) fn freeze(
    p: &Project,
    flow: &Workflow,
    scope: &str,
    source: &mut Value,
    request: &New,
) -> Result<(), String> {
    if p.workflow == "v2" {
        let previous = flow.previous_library().map_err(|e| e.code())?;
        source["library"] = snapshot(
            &p.root,
            scope,
            &request.implementation,
            request.frame_trial,
            previous.as_ref(),
        )?;
        source["workflow"] = json!("v2");
        source["method_versions"] = policy_versions("v2")?;
        source["product_version"] = json!(gex_engine::review_version());
        source["preferences"] = json!(preferences()?);
        source["review_count"] = json!(p.reviews);
        if p.require_all_gates {
            source["require_all_gates"] = json!(true);
        }
        source["revision"] = json!(request.revision);
        source["trial_g2"] = json!(request.trial_g2);
    } else if request.frame_trial
        || request.trial_g2
        || request.revision
        || !request.implementation.is_empty()
    {
        return Err("V2_REQUIRED".into());
    }
    Ok(())
}

pub(crate) fn feedback(st: &mut Value) -> Result<(), String> {
    let state = st["state"].as_str().ok_or("INVALID_STATE")?.to_owned();
    if matches!(state.as_str(), "HUMAN" | "CLOSED") {
        st["feedback"] = Value::Null;
    } else if matches!(state.as_str(), "PLAN" | "REVIEW")
        && let Some(reason) = st["feedback"].as_str()
    {
        st["feedback"] = json!(format!("上一版退回原因（本版已通过预检）　{reason}"));
    }
    Ok(())
}

pub(crate) fn describe(st: &Value) -> Value {
    let mut data = json!({});
    for k in [
        "state",
        "gate",
        "generation",
        "rev",
        "report",
        "changes",
        "question",
        "fast_final_only",
        "fast_archive",
        "detail",
        "decision_checks",
        "card",
        "title",
        "folder",
        "feedback",
        "directions",
        "workflow",
        "disposition",
        "review_count",
        "require_all_gates",
        "review_gates",
        "risk",
        "revision",
        "reuse",
        "memory_history",
        "family",
        "trial_g2",
        "delivery_rev",
        "summary",
        "file_hashes",
        "files",
        "self_check",
        "included",
    ] {
        if let Some(value) = st.get(k) {
            data[k] = value.clone();
        }
    }
    routing::compare(st, &mut data);
    if let Some(message) = progress::review_pause(st) {
        data["review_pause"] = json!(message);
    }
    data
}
