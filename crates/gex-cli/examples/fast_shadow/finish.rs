//! Follow the actual signed pair on a fork. The caller retains the same
//! database for the independent withdrawal and stale lease counterexample.
use super::*;
use gex_engine::Engine;
use gex_runtime::Client;
use std::sync::atomic::AtomicBool;

pub(super) fn verify(
    file: &std::path::Path,
    profile: &Value,
    routes: &Value,
    root: &str,
    from: &str,
    to: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let copy = file.with_file_name("end.sqlite");
    let mut target = Connection::open(&copy)?;
    Backup::new(&Connection::open(file)?, &mut target)?.run_to_completion(
        128,
        Duration::from_millis(1),
        None,
    )?;
    let flow = Workflow::open(target, profile.clone(), routes.clone(), "finish-boot")?;
    let cancel = AtomicBool::new(false);
    let engine = Engine {
        flow: &flow,
        client: Client {
            routes: flow.routes(),
            isolated: true,
            cancel: &cancel,
        },
    };
    let mut archives = vec![];
    for id in [from, to] {
        for gate in [3, 4] {
            for expected in ["PLAN", "REVIEW", "HUMAN"] {
                let result = engine.step(id)?;
                let st = flow.status("local", id)?;
                assert_eq!(st["state"], expected, "{gate} {result} {}", st["feedback"]);
            }
            let st = flow.status("local", id)?;
            assert_eq!(st["gate"], gate);
            flow.reply(
                &Reply {
                    actor: "local",
                    task: id,
                    generation: st["generation"].as_i64().unwrap(),
                    rev: st["rev"].as_i64().unwrap(),
                    request_id: &format!("end-{gate}-{id}"),
                    message: "通过",
                    supply_input: false,
                },
                gex_platform::local::now()?,
            )?;
        }
        let st = flow.status("local", id)?;
        assert_eq!(st["state"], "CLOSED");
        let docs = flow.documents(id, st["rev"].as_i64().unwrap())?;
        archives.push(gex_delivery::export(&st, &docs)?.0);
    }
    let quote = "保留预订冲突说明并补充改期指引，仅修改提示文案。";
    let audit = |a, b, quotes| engine.audit_delivery_pair("local", from, to, [a, b], quotes);
    let a = archives[0].as_slice();
    let b = archives[1].as_slice();
    assert_eq!(audit(b, a, [quote; 2]), Err("PACKAGE_MISMATCH"));
    assert_eq!(
        audit(a, b, [quote, "不存在的签认内容"]),
        Err("UNBOUND_SOURCE")
    );
    assert_eq!(audit(a, b, [quote; 2]), Err("OPEN_GOAL"));
    let before = history(
        &copy,
        profile["scope"].as_str().unwrap(),
        History::Usage(root),
    )?;
    assert_eq!(before["totals"]["calls"], 8);
    let report = audit(a, b, [quote; 2])?;
    assert_eq!(report["runs"].as_array().unwrap().len(), 1);
    assert_eq!(report["review"]["resolved"], true);
    assert!(report["receipt"].is_string() && report["result"]["delivery"].is_string());
    assert_eq!(report, audit(a, b, [quote; 2])?);
    assert_eq!(audit(b, a, [quote; 2]), Err("PACKAGE_MISMATCH"));
    let usage = history(
        &copy,
        profile["scope"].as_str().unwrap(),
        History::Usage(root),
    )?;
    assert_eq!(usage["totals"]["calls"], 9);
    assert_eq!(usage["gates"]["G4"]["calls"], 2);
    drop(flow);
    let flow = Workflow::open(
        Connection::open(&copy)?,
        profile.clone(),
        routes.clone(),
        "restore-boot",
    )?;
    let restored = Engine {
        flow: &flow,
        client: Client {
            routes: flow.routes(),
            isolated: true,
            cancel: &cancel,
        },
    };
    assert_eq!(
        restored.audit_delivery_pair("local", from, to, [a, b], [quote; 2])?,
        report
    );
    assert!(
        restored
            .audit_delivery_pair("outsider", from, to, [a, b], [quote; 2])
            .is_err()
    );
    assert_ne!(flow.status("local", root)?["state"], "CLOSED");
    Ok(())
}
