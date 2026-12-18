//! Linux-only experiment. Invoke inside an isolated fixture with a clean HOME.
//! Neither an existing database path nor an approval action can be supplied.
#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use gex_engine::trial::Trial;
    use gex_knowledge::{catalog::policy_versions, library::snapshot};
    use gex_runtime::pi::Route;
    use gex_storage::workflow::Workflow;
    use serde_json::{Value, json};
    use std::{path::Path, sync::atomic::AtomicBool, time::Duration};
    if std::env::args().nth(1).as_deref() == Some("gateway") {
        return Ok(gex_runtime::pi::gateway()?);
    }
    let args: Value = serde_json::from_reader(std::io::stdin().lock())?;
    let cancel = AtomicBool::new(false);
    let route = Route {
        binary: Path::new(args["pi"].as_str().ok_or("PI_BINARY")?),
        worker: Path::new(args["codex"].as_str().ok_or("WORKER_BINARY")?),
        model: "demo",
        family: "fixture",
        worker_family: "openai",
        thinking: "off",
        endpoint: Path::new(args["endpoint"].as_str().ok_or("PI_ENDPOINT")?),
        timeout: Duration::from_secs(15),
        images: false,
    };
    let fixed = &args["draft"];
    let routes = Trial::routes(&route, fixed, &cancel)?;
    let scope = "offline/g1";
    let profile = json!({"scope":scope,"actors":["local"],"skills":policy_versions("v1")?});
    let db = rusqlite::Connection::open_in_memory()?;
    let flow = Workflow::open(db, profile, routes, "test")?;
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
    let lab = Trial {
        flow: &flow,
        route,
        cancel: &cancel,
        fixed,
    };
    for _ in 0..3 {
        let st = lab.step(task)?;
        println!(
            "{}",
            json!({"state":st["state"],"detail":st["detail"],"trial":st["trial"]})
        );
        if !matches!(st["state"].as_str(), Some("PLAN" | "REVIEW")) {
            break;
        }
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Linux only")
}
