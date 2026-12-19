//! Owner-operated channels. A card is selected by its registered driver only.
mod alma;
mod config;
mod input;
mod multica;
mod native;
mod queue;
mod reanalyze;
mod reply;
mod report;
use crate::{local, progress};
use alma::Alma;
use gex_core::{digest, sha256, workflow::Phase};
use gex_platform::{
    check_path, decode, directory, home,
    local::{document_lock, now, owned, prepare_db, try_lock},
    project::Project,
    read_regular,
};
use gex_storage::workflow::{Card, Reply, Workflow};
use multica::Multica;
use regex::Regex;
use reply::Decision;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
type Result<T> = std::result::Result<T, String>;
fn map(v: &Value) -> Result<&serde_json::Map<String, Value>> {
    v.as_object().ok_or_else(|| "BOARD_OBJECT".into())
}
fn array(v: &Value) -> Result<&[Value]> {
    if v.is_null() {
        return Ok(&[]);
    }
    v.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "BOARD_ARRAY".into())
}
fn string(v: &Value) -> Result<&str> {
    v.as_str().ok_or_else(|| "BOARD_TEXT".into())
}
fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
        .ok_or_else(|| "BOARD_TEXT".into())
}
fn number(v: &Value) -> Result<i64> {
    v.as_i64()
        .filter(|n| *n > 0)
        .ok_or_else(|| "BOARD_NUMBER".into())
}
fn ensure(v: bool, err: &str) -> Result<()> {
    if v { Ok(()) } else { Err(err.into()) }
}
fn token(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
fn valid_uuid(s: &str) -> Result<()> {
    static ID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$").unwrap());
    ensure(ID.is_match(s), "MULTICA_ID")
}
fn uuid(v: &Value) -> Result<&str> {
    let s = text(v)?;
    valid_uuid(s)?;
    Ok(s)
}
fn absent(v: &Value, keys: &[&str]) -> bool {
    keys.iter().all(|k| {
        let x = &v[*k];
        x.is_null()
            || x == false
            || x == 0
            || x == ""
            || x.as_array().is_some_and(Vec::is_empty)
            || x.as_object().is_some_and(serde_json::Map::is_empty)
    })
}
fn pane(c: &Value) -> Result<&str> {
    text(&c["chat"]["paneId"]).map_err(|_| "WRONG_PANE".into())
}
fn idle(c: &Value) -> bool {
    matches!(c["chat"]["status"].as_str(), Some("idle" | "done"))
}
fn working(s: &str) -> bool {
    s == "FAST_READY" || Phase::for_state(s).is_some()
}
fn end(s: &str) -> bool {
    matches!(s, "CLOSED" | "TRIAL_ENDED" | "CANCELLED" | "FAST_DONE")
}

#[derive(clap::Args)]
pub struct Options {
    #[arg(long)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}
#[derive(clap::Subcommand)]
enum Action {
    /// 轮询已配置的看板。--once 只处理一步
    Watch {
        #[arg(long)]
        once: bool,
    },
    /// 只读查询任务用量。分项目看板指定 --key
    Usage {
        task: String,
        #[arg(long)]
        key: Option<String>,
    },
    /// 只读核验 Multica 卡片能否接单，不创建任务
    CheckIssue {
        issue: String,
    },
    /// 在原 Multica 卡重新冻结方法和项目资料，只限待本人确认的第一关
    Reanalyze {
        card: String,
        generation: i64,
        rev: i64,
    },
    /// 查询当前 Alma 对话绑定的卡片
    Status,
    Reply(Response),
    Answer(Response),
    Retry(Response),
    /// 由 Multica 守护进程启动
    Native,
}
#[derive(clap::Args)]
struct Response {
    card: String,
    generation: i64,
    rev: i64,
    text: String,
}

enum Driver {
    Alma(Alma),
    Multica(Box<Multica>),
}
impl Driver {
    fn owns(&self, cid: &str) -> bool {
        match self {
            Self::Alma(_) => cid.starts_with("c_"),
            Self::Multica(_) => cid.starts_with("mc_"),
        }
    }
    fn board_id(&self) -> &str {
        match self {
            Self::Alma(a) => &a.id,
            Self::Multica(m) => &m.id,
        }
    }
    fn card(&self, cid: &str) -> Result<Value> {
        match self {
            Self::Alma(a) => a.card(Some(cid)),
            Self::Multica(m) => m.card(cid),
        }
    }
    fn sync(&self, c: &Value, st: &Value) -> Result<Value> {
        match self {
            Self::Alma(a) => a.sync(c, st),
            Self::Multica(m) => m.sync(c, st),
        }
    }
}
struct Board {
    home: PathBuf,
    project: Project,
    scope: String,
    flow: Workflow,
    drivers: Vec<Driver>,
    stop: Arc<AtomicBool>,
}
impl Board {
    fn current(&self) -> Result<Option<String>> {
        self.flow.current_card().map_err(|e| e.code().into())
    }
    fn rows(&self) -> Result<Vec<Value>> {
        self.flow.board_rows().map_err(|e| e.code().into())
    }
    fn driver(&self, cid: &str) -> Result<&Driver> {
        self.drivers
            .iter()
            .find(|d| d.owns(cid))
            .ok_or_else(|| "BOARD_UNAVAILABLE".into())
    }
    fn material(&self, c: &Value, title: &str) -> Result<input::Material> {
        input::prepare(self.driver(text(&c["id"])?)?, &self.project.name, c, title)
    }
    fn status(&self, c: &Value) -> Result<Value> {
        let mut st = self
            .flow
            .card_status(text(&c["id"])?, pane(c)?)
            .map_err(|e| e.code())?;
        local::feedback(&mut st)?;
        Ok(st)
    }
    fn direct(&self, action: Action) -> Result<Value> {
        let _lock = document_lock(&self.home.join("project.lock"))?;
        let a = self
            .drivers
            .iter()
            .find_map(|d| {
                if let Driver::Alma(a) = d {
                    Some(a)
                } else {
                    None
                }
            })
            .ok_or("NO_ACTIVE_CONVERSATION")?;
        let card = a.card(None)?;
        let st = self.status(&card)?;
        let (command, arg) = match action {
            Action::Reply(arg) => ("reply", arg),
            Action::Answer(arg) => ("answer", arg),
            Action::Retry(arg) => ("retry", arg),
            Action::Status => return Ok(local::describe(&st)),
            _ => return Err("BAD_ACTION".into()),
        };
        ensure(card["id"] == arg.card, "WRONG_CARD")?;
        ensure(
            st["generation"] == arg.generation && st["rev"] == arg.rev,
            "STALE",
        )?;
        self.submit(
            &card,
            &st,
            Decision {
                command,
                message: arg.text,
            },
        )?;
        let current = self.status(&card)?;
        Ok(
            json!({"state":current["state"],"gate":current["gate"],"generation":current["generation"],"rev":current["rev"]}),
        )
    }
}

pub fn run(options: Options) -> Result<()> {
    let cfg = config::Config::load(options.config)?;
    let stop = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        signal_hook::flag::register(sig, stop.clone()).map_err(|_| "SIGNAL_SETUP")?;
    }
    match options.action {
        Action::Usage { task, key } => println!("{:#}", cfg.usage(key.as_deref(), &task)?),
        Action::Watch { once } => {
            let _guard = try_lock(&cfg.base.join("watch.lock"))?;
            let mut boards = cfg.boards(stop.clone())?;
            let mut last = String::new();
            while !stop.load(Ordering::Relaxed) {
                let output = queue::tick(&mut boards);
                if once {
                    println!(
                        "{:#}",
                        output?
                            .map(|st| local::describe(&st))
                            .unwrap_or(json!({"state":"IDLE"}))
                    );
                    return Ok(());
                }
                let (msg, delay) = match output {
                    Ok(Some(st)) => (
                        format!(
                            "G{} V{} R{} {}",
                            st["gate"],
                            st["generation"],
                            st["rev"],
                            text(&st["state"])?
                        ),
                        70,
                    ),
                    Ok(None) => ("idle".to_owned(), 70),
                    Err(e) => (e, 100),
                };
                let delay = if msg != last {
                    println!("{msg}");
                    last = msg;
                    2
                } else {
                    delay
                };
                for _ in 0..delay {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
        Action::Reanalyze {
            card,
            generation,
            rev,
        } => {
            let id = card.strip_prefix("mc_").ok_or("MULTICA_ID")?;
            valid_uuid(id)?;
            let board = cfg.open(cfg.routes.get(id).map(String::as_str), stop)?;
            println!("{:#}", board.reanalyze(&card, generation, rev)?);
        }
        Action::CheckIssue { issue } => {
            let mc = Multica::new(&cfg.channels["multica"], cfg.base.join("inbox"), stop)?;
            println!("{}", mc.inspect_issue(&issue)?);
        }
        Action::Native => native::execute(&cfg, &stop)?,
        action => println!("{:#}", cfg.open(None, stop)?.direct(action)?),
    }
    Ok(())
}
pub fn from_daemon() -> Result<()> {
    run(Options {
        config: None,
        action: Action::Native,
    })
}
