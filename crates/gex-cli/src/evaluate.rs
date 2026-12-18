use clap::Subcommand;
use gex_learning::evaluation::{Trial, freeze, read};
use gex_platform::Result;
use gex_runtime::{Client, default_routes};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::atomic::AtomicBool};

#[derive(Subcommand)]
pub enum Action {
    Freeze {
        folder: PathBuf,
        cases: PathBuf,
        #[arg(long)]
        setup: Option<PathBuf>,
        #[arg(long)]
        holdout: bool,
        #[arg(long)]
        materials_first: bool,
    },
    Calibrate {
        folder: PathBuf,
    },
    Readback {
        folder: PathBuf,
        id: String,
    },
    Run {
        folder: PathBuf,
        #[arg(long, default_value_t = 3)]
        repeats: u8,
        #[arg(long)]
        full: bool,
    },
    Retire {
        folder: PathBuf,
        reason: String,
    },
    Report {
        folder: PathBuf,
    },
}
pub fn run(action: Action) -> Result<Value> {
    match action {
        Action::Freeze {
            folder,
            cases,
            setup,
            holdout,
            materials_first,
        } => freeze(
            &folder,
            &read(&cases)?,
            holdout,
            setup.as_deref().map(read).transpose()?.unwrap_or(json!({})),
            materials_first,
        ),
        Action::Calibrate { folder } => Trial::open(&folder)?.calibrate(),
        Action::Readback { folder, id } => Trial::open(&folder)?.readback(&id),
        Action::Run {
            folder,
            repeats,
            full,
        } => {
            let routes = default_routes();
            let cancel = AtomicBool::new(false);
            Trial::open(&folder)?.run(
                &Client {
                    routes: &routes,
                    cancel: &cancel,
                    isolated: true,
                },
                repeats,
                full,
            )
        }
        Action::Retire { folder, reason } => Trial::open(&folder)?.retire(&reason),
        Action::Report { folder } => Trial::open(&folder)?.report(),
    }
}
