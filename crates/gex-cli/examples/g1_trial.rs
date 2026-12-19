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
    let (model, family, worker_family) = match args.get("route").and_then(Value::as_str) {
        None if args.get("route").is_none() => ("demo", "fixture", "openai"),
        Some("agy-cli/gemini-4-neon") => ("agy-cli/gemini-4-neon", "gemini", "openai"),
        Some("workbuddy/glm-5.3-flash")
            if args["fixed_source"] == "workbuddy/deepseek-v4.1-flash" =>
        {
            ("workbuddy/glm-5.3-flash", "glm", "deepseek")
        }
        _ => return Err("UNKNOWN_ROUTE".into()),
    };
    let subscription = model != "demo";
    let route = Route {
        binary: Path::new(args["pi"].as_str().ok_or("PI_BINARY")?),
        worker: Path::new(args["codex"].as_str().ok_or("WORKER_BINARY")?),
        model,
        family,
        worker_family,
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
    let mut source = json!({"workflow":"v2","product_version":gex_engine::review_version(),"method_versions":policy_versions("v2")?,
        "library":snapshot(&std::env::current_dir()?,scope,&[],false,None)?,
        "scope":"fixture","entries":{"row1":args["need"]},"preferences":[],"media":[],"review_count":4});
    // One synthetic task only. These hypotheses are never part of a project
    // dictionary, and are covered by both the snapshot pin and task version.
    if let Some(leads) = args.get("term_leads") {
        if !matches!(mode, "P2" | "bridge") || !source["library"]["research"].is_object() {
            return Err("INVALID_TERM_SCOPE".into());
        }
        gex_knowledge::disclosure::investigation::validate_leads(leads)?;
        let lib = &mut source["library"];
        lib["research"]["term_leads"] = leads.clone();
        lib["version"] = json!(gex_knowledge::library::version(lib)?);
    }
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
