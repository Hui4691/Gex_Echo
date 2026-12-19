//! Test-only companion to tests/paired_shadow.py. No task or route arguments.
#[cfg(all(target_os = "linux", feature = "pi-runtime"))]
#[path = "fast_shadow/family.rs"]
mod family;
#[cfg(all(target_os = "linux", feature = "pi-runtime"))]
#[path = "fast_shadow/joint.rs"]
mod joint;
#[cfg(all(target_os = "linux", feature = "pi-runtime"))]
#[path = "fast_shadow/queue.rs"]
mod queue;
#[cfg(all(target_os = "linux", feature = "pi-runtime"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use gex_core::workflow::routing::{Policy, State};
    use gex_engine::{Engine, fast::Shadow};
    use gex_runtime::{Client, active_routes, pi::gateway_entry};
    use gex_storage::workflow::Workflow;
    use rusqlite::{Connection, OpenFlags};
    use serde_json::json;
    use std::{env, process::ExitCode, sync::atomic::AtomicBool};
    if let Some(code) = gateway_entry() {
        std::process::exit(i32::from(code != ExitCode::SUCCESS))
    }
    let root = env::current_dir()?;
    let routes = active_routes()?;
    for role in ["worker", "reviewer"] {
        assert_eq!(
            routes[role]["socket"],
            json!(root.join(format!("{role}.sock")))
        );
    }
    let db = Connection::open_with_flags(
        "shadow.sqlite",
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let (task, config): (String, String) = db.query_row(
        "SELECT id,config FROM task WHERE (SELECT count(*) FROM task)=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let boot: String = db.query_row("SELECT boot FROM deployment", [], |r| r.get(0))?;
    if env::args().nth(1).as_deref() == Some("reserve") {
        return queue::verify(&db, &task, serde_json::from_str(&config)?, routes, &boot);
    }
    if env::args().nth(1).as_deref() == Some("family")
        || env::args().nth(1).as_deref() == Some("linked")
    {
        return family::verify(&db, &task, serde_json::from_str(&config)?, routes, &boot);
    }
    let flow =
        Workflow::open(db, serde_json::from_str(&config)?, routes, &boot).map_err(|e| e.code())?;
    let actor = "local";
    let before = flow.status(actor, &task).map_err(|e| e.code())?;
    let engine = Engine {
        flow: &flow,
        client: Client {
            routes: flow.routes(),
            isolated: true,
            cancel: &AtomicBool::new(false),
        },
    };
    if let Some(mode) = env::args().nth(1) {
        let current = || {
            let view = flow.status(actor, &task).map_err(|e| e.code())?;
            if view != before {
                return Err("STALE");
            }
            Ok(())
        };
        println!("{}", joint::run(&engine, &current, &mode)?);
        current()?;
        return Ok(());
    }
    let mut trial = Shadow::start(&engine, actor, &task)?;
    assert!(
        trial.lab().planning_basis()?["scope"]["goal"]
            .as_str()
            .unwrap()
            .contains("GOAL_SENTINEL")
    );
    assert_eq!(
        flow.reviewed_fast_lab(actor, &task, Policy::Both)
            .map_err(|e| e.code())?
            .state(),
        State::F1Confirmation
    );
    for policy in [Policy::Legacy, Policy::RequireAllGates] {
        assert!(flow.reviewed_fast_lab(actor, &task, policy).is_err());
    }
    let outcome = trial.run();
    assert_eq!(trial.run(), Err("STALE"));
    if outcome == Err("NOT_AVAILABLE") {
        assert_eq!(
            flow.status(actor, &task).unwrap_err().code(),
            "NOT_AVAILABLE"
        );
        println!(
            "{}",
            json!({"state":"NOT_AVAILABLE","calls":trial.runs().len(),"events":trial.lab().history().len()})
        );
        return Ok(());
    }
    assert_eq!(before, flow.status(actor, &task).map_err(|e| e.code())?);
    let lab = trial.lab();
    let replay = flow
        .reviewed_fast_lab(actor, &task, Policy::FinalOnly)
        .map_err(|e| e.code())?
        .restore(lab.history(), lab.pin())?;
    assert_eq!(lab.state(), replay.state());
    let state = match outcome {
        Ok(state) => format!("{state:?}"),
        Err(code) => code.to_owned(),
    };
    println!(
        "{}",
        json!({"state":state,"escalation":lab.history().last().and_then(|v|v.get("escalation")),"standard":lab.standard().count(),"events":lab.history().len(),"runs":trial.runs()})
    );
    Ok(())
}
#[cfg(not(all(target_os = "linux", feature = "pi-runtime")))]
fn main() {}
