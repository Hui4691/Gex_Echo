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
    if env::args().nth(1).as_deref() == Some("bundle") {
        let mut st = before;
        for phase in ["WORK", "PLAN", "REVIEW"] {
            assert_eq!(st["gate"], 1);
            assert_eq!(st["state"], phase);
            st = engine.step(&task)?;
        }
        assert_eq!(st["gate"], 2, "{st}");
        assert_eq!(st["state"], "WORK");
        println!("{st}");
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("occupied") {
        let mut stale = Shadow::start(&engine, actor, &task)?;
        let issued = flow
            .issue(&task, gex_platform::local::now()?, 60)
            .map_err(|e| e.code())?;
        assert_eq!(issued["gate"], 2);
        assert_eq!(issued["lease"]["phase"], "W");
        assert_eq!(stale.step(), Err("STANDARD_REQUIRED"));
        assert!(matches!(
            Shadow::start(&engine, actor, &task),
            Err("STANDARD_REQUIRED")
        ));
        println!("blocked");
        return Ok(());
    }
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
    if let Some(mode @ ("resume-test" | "resume-final")) = env::args().nth(1).as_deref() {
        let both = mode == "resume-test";
        let dir = root.join("fast-journal");
        gex_platform::directory(&dir, false)?;
        let expected = env::args().nth(2).ok_or("missing digest")?;
        let fresh = |receipt: &str| -> Result<Shadow<'_>, &'static str> {
            let mut trial = Shadow::with_policy(&engine, actor, &task, Policy::Both)?;
            let pin = trial.lab().pin().to_owned();
            trial.simulate_confirmation(&pin, receipt)?;
            Ok(trial)
        };
        let mut trial = if both {
            fresh("scope")?
        } else {
            Shadow::start(&engine, actor, &task)?
        };
        if expected != "start" {
            assert!(expected.len() == 64 && expected.bytes().all(|c| c.is_ascii_hexdigit()));
            let record: serde_json::Value = gex_platform::decode(&gex_platform::read_regular(
                &dir.join(&expected),
                128 * 1024 * 1024,
                true,
            )?)?;
            assert!(fresh("other")?.resume(&record, &expected).is_err());
            let other = if both {
                Shadow::start(&engine, actor, &task)?
            } else {
                fresh("scope")?
            };
            assert!(other.resume(&record, &expected).is_err());
            let mut wrong = record.clone();
            wrong["answers"][0] = json!("{}");
            assert!(fresh("scope")?.resume(&wrong, &expected).is_err());
            let changed = gex_core::digest(&wrong)?;
            assert!(matches!(
                (if both {
                    fresh("scope")?
                } else {
                    Shadow::start(&engine, actor, &task)?
                })
                .resume(&wrong, &changed),
                Err("UNBOUND_SOURCE")
            ));
            trial = trial.resume(&record, &expected)?;
        }
        let state = match trial.step_once(&dir) {
            Err("FAST_STEP_UNCERTAIN") => {
                println!("{}", json!({"busy":true}));
                return Ok(());
            }
            other => other?,
        };
        assert_eq!(trial.package(), Err("FAST_NOT_DELIVERED"));
        let pin = match state {
            State::F2 | State::F2Review => {
                let (checkpoint, digest) = trial.checkpoint()?;
                let file = dir.join(&digest);
                let bytes = serde_json::to_vec(&checkpoint)?;
                match gex_platform::create_once(&file, &bytes) {
                    Err("ALREADY_EXISTS") => {
                        assert_eq!(gex_platform::read_regular(&file, bytes.len(), true)?, bytes)
                    }
                    other => other?,
                }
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
        let package = if trial.lab().state() == State::Delivered {
            let sha = trial.export_package(&root)?;
            let mut data = trial.package()?;
            assert!(gex_delivery::fast::verify(trial.lab(), "other-source", &data).is_err());
            data[0] ^= 1;
            assert!(trial.verify_package(&data).is_err());
            Some(sha)
        } else {
            assert_eq!(trial.export_package(&root), Err("FAST_NOT_DELIVERED"));
            None
        };
        assert_eq!(before, flow.status(actor, &task).map_err(|e| e.code())?);
        println!(
            "{}",
            json!({"package":package,"pin":pin,"state":format!("{:?}",trial.lab().state()),"events":trial.lab().history().len(),"runs":trial.runs()})
        );
        return Ok(());
    }
    if let Some(mode @ ("offer" | "finish" | "confirmed" | "single" | "single-confirmed")) =
        env::args().nth(1).as_deref()
    {
        let single = mode.starts_with("single");
        let policy = if single {
            Policy::FinalOnly
        } else {
            Policy::Both
        };
        let mut trial = Shadow::with_policy(&engine, actor, &task, policy)?;
        let rev = before["rev"].as_i64().ok_or("rev")?;
        if matches!(mode, "confirmed" | "single-confirmed") {
            let other = if single {
                Policy::Both
            } else {
                Policy::FinalOnly
            };
            assert!(Shadow::with_policy(&engine, actor, &task, other).is_err());
            let lab = trial.lab();
            assert_eq!(lab.state(), State::Delivered);
            let source = gex_core::digest(&lab.history()[1]).map_err(|_| "invalid")?;
            let bytes = gex_delivery::fast::package(lab, &source)?;
            gex_delivery::fast::verify(lab, &source, &bytes)?;
            println!("{}", gex_core::sha256(&bytes));
            return Ok(());
        }
        if mode == "finish" || mode == "single" {
            assert_eq!(trial.lab().state(), State::F2Plan);
            let dir = root.join("owner-journal");
            gex_platform::directory(&dir, false)?;
            for _ in 0..3 {
                trial.step_once(&dir)?;
            }
            assert_eq!(trial.lab().state(), State::F2Confirmation);
        } else {
            assert_eq!(trial.lab().state(), State::F1Confirmation);
            let mut fake = Shadow::with_policy(&engine, actor, &task, Policy::Both)?;
            let head = fake.lab().pin().to_owned();
            fake.simulate_confirmation(&head, "pretend")?;
            assert!(fake.stage_owner(rev, gex_platform::local::now()?).is_err());
        }
        if single {
            // A final-only task cannot borrow the extra F1 event of a two-stop trial.
            let mut other = Shadow::with_policy(&engine, actor, &task, Policy::Both)?;
            let pin = other.lab().pin().to_owned();
            other.simulate_confirmation(&pin, "borrowed")?;
            assert_ne!(trial.lab().history()[2]["previous"], other.lab().pin());
            let mut wrong = trial.runs().to_vec();
            wrong[0]["binding"] = json!(
                gex_core::digest(&json!([
                    "fast-shadow-v1",
                    task,
                    "R1",
                    other.lab().pin(),
                    wrong[0]["prompt_sha256"]
                ]))
                .unwrap()
            );
            assert_eq!(
                flow.stage_fast(
                    actor,
                    &task,
                    rev,
                    trial.lab(),
                    &wrong,
                    gex_platform::local::now()?
                )
                .unwrap_err()
                .code(),
                "BAD_CHAIN"
            );
        }
        let hold = |v| trial.stage_owner(v, gex_platform::local::now()?);
        assert_eq!(hold(rev - 1), Err("STALE"));
        let dir = root.join("owner-journal");
        if mode == "finish" {
            assert_eq!(
                engine.dispatch_fast(&task, rev, Policy::Legacy, &dir),
                Err("STALE")
            );
        } else {
            for disabled in [Policy::Legacy, Policy::RequireAllGates] {
                assert_eq!(engine.dispatch_fast(&task, rev, disabled, &dir)?, None);
            }
        }
        let status = engine
            .dispatch_fast(&task, rev, policy, &dir)?
            .ok_or("no fast path")?;
        assert_eq!(hold(rev), Err("STALE"));
        assert_eq!(status["fast_head"], trial.lab().pin());
        assert_eq!(status["rev"], rev + 1);
        assert!(status["packet"].is_null());
        println!("{status}");
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("veto-status") {
        assert_eq!(before["route_preview"]["route"]["track"], "standard");
        assert!(Shadow::start(&engine, actor, &task).is_err());
        println!("{}", before["route_preview"]);
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("escalate") {
        let mut trial = Shadow::start(&engine, actor, &task)?;
        let dir = root.join("escalation-journal");
        gex_platform::directory(&dir, false)?;
        while matches!(
            trial.lab().state(),
            State::F2Plan | State::F2 | State::F2Review
        ) {
            trial.step_once(&dir)?;
        }
        let rev = before["rev"].as_i64().ok_or("rev")?;
        assert_eq!(trial.lab().state(), State::Standard(1));
        assert_eq!(
            trial.stage_owner(rev - 1, gex_platform::local::now()?),
            Err("STALE")
        );
        let next = engine
            .dispatch_fast(&task, rev, Policy::FinalOnly, &dir)?
            .ok_or("no veto")?;
        assert!(trial.stage_owner(rev, gex_platform::local::now()?).is_err());
        assert_eq!(next["state"], "WORK");
        assert_eq!(next["rev"], rev + 1);
        println!("{next}");
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("hold") {
        let mut trial = Shadow::start(&engine, actor, &task)?;
        let dir = root.join("scope-journal");
        gex_platform::directory(&dir, false)?;
        while matches!(
            trial.lab().state(),
            State::F2Plan | State::F2 | State::F2Review
        ) {
            trial.step_once(&dir)?;
        }
        assert_eq!(trial.lab().state(), State::ScopeDecision);
        let rev = before["rev"].as_i64().ok_or("rev")?;
        let now = gex_platform::local::now()?;
        let hold = |v| {
            flow.hold_fast_scope(actor, &task, v, trial.lab(), trial.runs(), now)
                .map_err(|e| e.code())
        };
        assert_eq!(hold(rev - 1), Err("STALE"));
        assert_eq!(flow.status(actor, &task).map_err(|e| e.code())?, before);
        // Aborting the last event must also roll back the draft invalidation,
        // job retirement and review policy change.
        let fault = Connection::open("shadow.sqlite")?;
        let snapshot = || -> rusqlite::Result<(i64, i64, i64)> {
            fault.query_row(
                "SELECT (SELECT count(*) FROM attempt),(SELECT count(*) FROM job),
                (SELECT count(*) FROM event)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
        };
        let prior = snapshot()?;
        fault.execute_batch(
            "CREATE TRIGGER fail_hold BEFORE INSERT ON event
            WHEN new.detail='FAST_SCOPE_REQUIRED' BEGIN SELECT RAISE(ABORT,'test failure'); END;",
        )?;
        assert!(hold(rev).is_err());
        fault.execute_batch("DROP TRIGGER fail_hold")?;
        assert_eq!(snapshot()?, prior);
        assert_eq!(flow.status(actor, &task).map_err(|e| e.code())?, before);
        let pending = engine
            .dispatch_fast(&task, rev, Policy::FinalOnly, &dir)?
            .ok_or("no scope")?;
        assert_eq!(hold(rev), Err("STALE"));
        assert_eq!(pending["scope_head"], trial.lab().pin());
        assert_eq!(pending["state"], "NEEDS_INPUT");
        assert_eq!(pending["action"], "SUPPLY_INPUT");
        assert_eq!(pending["rev"], rev + 1);
        assert!(pending["packet"].is_null());
        assert_eq!(trial.scope_notice(), Err("STANDARD_REQUIRED"));
        println!("{pending}");
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("scope") {
        let mut trial = Shadow::start(&engine, actor, &task)?;
        assert_eq!(trial.scope_notice(), Err("NO_SCOPE_DECISION"));
        let dir = root.join("scope-journal");
        gex_platform::directory(&dir, false)?;
        for _ in 0..3 {
            if trial.step_once(&dir)? == State::ScopeDecision {
                break;
            }
        }
        assert_eq!(trial.lab().state(), State::ScopeDecision);
        let notice = trial.scope_notice()?;
        let pin = trial.lab().pin().to_owned();
        assert_eq!(notice["head"], pin);
        assert_eq!(
            trial.simulate_confirmation(&pin, "delivery"),
            Err("NO_CONFIRMATION")
        );
        assert_eq!(trial.package(), Err("FAST_NOT_DELIVERED"));
        assert!(trial.checkpoint().is_err());
        assert_eq!(trial.scope_notice()?, notice);
        let runs = trial.runs().len();
        assert_eq!(trial.recheck_standard(), Err("FAST_ESCALATION_REQUIRED"));
        assert_eq!(flow.status(actor, &task).map_err(|e| e.code())?, before);
        println!("{}", json!({"notice":notice,"runs":runs}));
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("fallback") {
        let mut trial = Shadow::start(&engine, actor, &task)?;
        assert_eq!(trial.run()?, State::Standard(1));
        let status = trial.recheck_standard()?;
        assert_eq!(flow.status(actor, &task).map_err(|e| e.code())?, before);
        println!("{status}");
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
