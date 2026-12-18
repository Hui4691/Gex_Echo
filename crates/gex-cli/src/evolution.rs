use clap::Subcommand;
use gex_learning::Evolution;
use gex_platform::{Result, decode, read_regular};
use gex_runtime::{Client, default_routes};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

#[derive(Subcommand)]
pub enum Action {
    List,
    Reads {
        task: String,
    },
    Record {
        task: String,
        signal: String,
        cause: String,
        note: String,
    },
    Propose {
        feedback: String,
        key: String,
        scope: String,
        invalid_if: String,
        #[arg(long, conflicts_with = "retire")]
        method: Option<PathBuf>,
        #[arg(long)]
        retire: bool,
    },
    Challenge {
        candidate: String,
        cases: PathBuf,
    },
    Approve {
        review: String,
        scope: String,
    },
    Rollback {
        commit: String,
    },
    Reverse {
        commit: String,
    },
}
fn data(path: PathBuf) -> Result<Value> {
    let path = std::path::absolute(path).map_err(|_| "UNSAFE_PATH")?;
    decode(&read_regular(&path, 2 * 1024 * 1024, false)?)
}
pub fn run(root: &Path, config: Option<PathBuf>, action: Action) -> Result<Value> {
    let config = config
        .map(std::path::absolute)
        .transpose()
        .map_err(|_| "BAD_PROJECT_ROOT")?;
    let root = if let Some(path) = &config {
        let dir = path
            .parent()
            .and_then(Path::parent)
            .ok_or("BAD_PROJECT_ROOT")?;
        if path != &dir.join(".gex/project.json") {
            return Err("WRONG_PROJECT");
        }
        dir
    } else {
        root
    };
    let routes = default_routes();
    let cancel = AtomicBool::new(false);
    let service = Evolution::open(
        root,
        Client {
            routes: &routes,
            cancel: &cancel,
            isolated: true,
        },
    )?;
    match action {
        Action::List => service.list(),
        Action::Reads { task } => service.reads(&task),
        Action::Record {
            task,
            signal,
            cause,
            note,
        } => service.record(&task, &signal, &cause, &note),
        Action::Propose {
            feedback,
            key,
            scope,
            invalid_if,
            method,
            retire,
        } => service.propose(
            &feedback,
            &key,
            &scope,
            &invalid_if,
            method.map(data).transpose()?,
            retire,
        ),
        Action::Challenge { candidate, cases } => service.challenge(&candidate, &data(cases)?),
        Action::Approve { review, scope } => service.approve(&review, &scope),
        Action::Rollback { commit } => service.rollback(&commit),
        Action::Reverse { commit } => service.reverse(&commit),
    }
}
