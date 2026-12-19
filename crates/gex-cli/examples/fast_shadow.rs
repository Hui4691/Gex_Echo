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
    if env::args().nth(1).as_deref() == Some("locked") {
        assert_eq!(before["require_all_gates"], true);
        assert_eq!(before["route_preview"]["route"]["track"], "standard");
        assert_eq!(before["route_preview"]["route"]["force_each"], true);
        for policy in [Policy::Both, Policy::FinalOnly] {
            assert!(matches!(
                Shadow::with_policy(&engine, actor, &task, policy),
                Err("STANDARD_REQUIRED")
            ));
        }
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("resume-test") {
        let expected = env::args().nth(2).ok_or("missing digest")?;
        let fresh = |receipt: &str| -> Result<Shadow<'_>, &'static str> {
            let mut trial = Shadow::with_policy(&engine, actor, &task, Policy::Both)?;
            let pin = trial.lab().pin().to_owned();
            trial.simulate_confirmation(&pin, receipt)?;
            Ok(trial)
        };
        let mut trial = fresh("scope")?;
        if expected != "start" {
            assert!(expected.len() == 64 && expected.bytes().all(|c| c.is_ascii_hexdigit()));
            let record: serde_json::Value =
                serde_json::from_slice(&std::fs::read(root.join(&expected))?)?;
            assert!(fresh("other")?.resume(&record, &expected).is_err());
            assert!(
                Shadow::start(&engine, actor, &task)?
                    .resume(&record, &expected)
                    .is_err()
            );
            let mut wrong = record.clone();
            wrong["answers"][0] = json!("{}");
            assert!(fresh("scope")?.resume(&wrong, &expected).is_err());
            let changed = gex_core::digest(&wrong)?;
            assert!(matches!(
                fresh("scope")?.resume(&wrong, &changed),
                Err("UNBOUND_SOURCE")
            ));
            trial = trial.resume(&record, &expected)?;
        }
        let pin = match trial.step()? {
            State::F2 | State::F2Review => {
                use std::os::unix::fs::OpenOptionsExt;
                let (checkpoint, digest) = trial.checkpoint()?;
                let file = std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(root.join(&digest))?;
                serde_json::to_writer(&file, &checkpoint)?;
                file.sync_all()?;
                digest
            }
            State::F2Confirmation => {
                let pin = trial.lab().pin().to_owned();
                trial.simulate_confirmation(&pin, "delivery")?;
                assert!(trial.checkpoint().is_err());
                trial.lab().pin().to_owned()
            }
            State::Standard(1) => {
                assert_eq!(trial.lab().standard().count(), 4);
                assert!(trial.checkpoint().is_err());
                trial.lab().pin().to_owned()
            }
            _ => return Err("unexpected resume outcome".into()),
        };
        assert_eq!(before, flow.status(actor, &task).map_err(|e| e.code())?);
        println!(
            "{}",
            json!({"pin":pin,"state":format!("{:?}",trial.lab().state()),"events":trial.lab().history().len(),"runs":trial.runs()})
        );
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("two-stops") {
        let mut preview = Shadow::with_policy(&engine, actor, &task, Policy::Both)?;
        let first = preview.lab().pin().to_owned();
        assert_eq!(preview.lab().state(), State::F1Confirmation);
        assert_eq!(preview.run(), Err("CONFIRMATION_REQUIRED"));
        assert!(preview.runs().is_empty());
        let other = Shadow::start(&engine, actor, &task)?;
        assert_eq!(
            preview.simulate_confirmation(other.lab().pin(), "scope"),
            Err("STALE")
        );
        assert_eq!(
            preview.simulate_confirmation(&first, "scope")?,
            State::F2Plan
        );
        assert_eq!(
            preview.simulate_confirmation(&first, "scope"),
            Err("NO_CONFIRMATION")
        );
        assert!(preview.runs().is_empty());
        let state = preview.run()?;
        let second = preview.lab().pin().to_owned();
        match state {
            State::F2Confirmation => {
                assert_eq!(
                    preview.simulate_confirmation(&first, "delivery"),
                    Err("STALE")
                );
                assert_eq!(
                    preview.simulate_confirmation(&second, " scope "),
                    Err("STALE")
                );
                assert_eq!(
                    preview.simulate_confirmation(&second, "delivery")?,
                    State::Delivered
                );
            }
            State::Standard(1) => assert_eq!(preview.lab().standard().count(), 4),
            _ => return Err("unexpected fast outcome".into()),
        }
        assert_eq!(
            preview.simulate_confirmation(&second, "again"),
            Err("NO_CONFIRMATION")
        );
        assert_eq!(preview.run(), Err("STALE"));
        let lab = preview.lab();
        let replay = flow
            .reviewed_fast_lab(actor, &task, Policy::Both)
            .map_err(|e| e.code())?
            .restore(lab.history(), lab.pin())?;
        assert_eq!(replay.state(), lab.state());
        assert_eq!(before, flow.status(actor, &task).map_err(|e| e.code())?);
        println!(
            "{}",
            json!({"state":format!("{:?}",lab.state()),"events":lab.history().len(),"runs":preview.runs()})
        );
        return Ok(());
    }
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
