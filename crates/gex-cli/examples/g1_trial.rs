//! Linux-only experiment. Invoke inside an isolated fixture with a clean HOME.
//! Neither an existing database path nor an approval action can be supplied.
#[cfg(target_os = "linux")]
#[path = "g1_trial/snapshot.rs"]
mod snapshot;
#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use gex_engine::trial::Trial;
    use gex_knowledge::{catalog::policy_versions, library::snapshot};
    use gex_runtime::pi::Route;
    use gex_storage::workflow::Workflow;
    use serde_json::{Value, json};
    use std::{path::Path, sync::atomic::AtomicBool, time::Duration};
    if std::env::args().nth(1).as_deref() == Some("snapshot") {
        return snapshot::serve();
    }
    if std::env::args().nth(1).as_deref() == Some("gateway") {
        return Ok(gex_runtime::pi::gateway()?);
    }
    let args: Value = serde_json::from_reader(std::io::stdin().lock())?;
    let cancel = AtomicBool::new(false);
    // Still only a local socket. The independent fixture runner controls the
    // subscription, request limit, permitted inputs and provider receipts.
    let subscription = match args.get("route").and_then(Value::as_str) {
        None if args.get("route").is_none() => false,
        Some("agy-cli/gemini-4-neon") => true,
        _ => return Err("UNKNOWN_ROUTE".into()),
    };
    let route = Route {
        binary: Path::new(args["pi"].as_str().ok_or("PI_BINARY")?),
        worker: Path::new(args["codex"].as_str().ok_or("WORKER_BINARY")?),
        model: if subscription {
            "agy-cli/gemini-4-neon"
        } else {
            "demo"
        },
        family: if subscription { "gemini" } else { "fixture" },
        worker_family: "openai",
        thinking: "off",
        endpoint: Path::new(args["endpoint"].as_str().ok_or("PI_ENDPOINT")?),
        timeout: Duration::from_secs(if subscription { 240 } else { 15 }),
        images: false,
    };
    let fixed = &args["draft"];
    let mode = match args["mode"].as_str() {
        Some("P1") => "P1",
        Some("bridge") => "bridge",
        Some("P2") => "P2",
        Some("P0") => "P0",
        _ => return Err("PI_TRIAL_MODE".into()),
    };
    let routes = Trial::routes(&route, fixed, mode, &cancel)?;
    let scope = "offline/g1";
    let profile = json!({"scope":scope,"actors":["local"],"skills":policy_versions("v1")?});
    let dir = tempfile::tempdir()?;
    let open = || -> Result<Workflow, Box<dyn std::error::Error>> {
        Ok(Workflow::open(
            rusqlite::Connection::open(dir.path().join("trial.sqlite"))?,
            profile.clone(),
            routes.clone(),
            "test",
        )?)
    };
    let flow = open()?;
    let source = json!({"workflow":"v2","product_version":gex_engine::product_version(),"method_versions":policy_versions("v2")?,
        "library":snapshot(&std::env::current_dir()?,scope,&[],false,None)?,
        "scope":"fixture","entries":{"row1":args["need"]},"preferences":[],"media":[],"review_count":4});
    let st = flow.create(
        "local",
        "sample",
        "sample",
        "sample",
        &source,
        gex_platform::local::now()?,
    )?;
    let task = st["task_id"].as_str().ok_or("NO_TASK")?;
    let mut flow = flow;
    let mut retry = args["recovery"] == true;
    for _ in 0..4 {
        let st = Trial {
            flow: &flow,
            route: route.clone(),
            cancel: &cancel,
            fixed,
            mode,
        }
        .step(task)?;
        println!(
            "{}",
            json!({"state":st["state"],"detail":st["detail"],"trial":st["trial"]})
        );
        if retry && st["state"] == "BLOCKED_RUNTIME" {
            retry = false;
            drop(flow);
            flow = open()?;
            let live = flow.status("local", task)?;
            if live["state"] != st["state"] || live["rev"] != st["rev"] {
                return Err("RESTART_MISMATCH".into());
            }
            flow.retry(
                task,
                st["generation"].as_i64().ok_or("GEN")?,
                st["rev"].as_i64().ok_or("REV")?,
                gex_platform::local::now()?,
            )?;
        } else if !matches!(st["state"].as_str(), Some("PLAN" | "REVIEW")) {
            break;
        }
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Linux only")
}
