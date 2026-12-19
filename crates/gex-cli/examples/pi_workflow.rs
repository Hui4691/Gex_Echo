//! Disposable integration fixture only. No live routes, task paths or user input.
#[cfg(target_os = "linux")]
#[path = "pi_workflow/batch.rs"]
mod batch;
#[cfg(target_os = "linux")]
#[path = "pi_workflow/checkpoint.rs"]
mod checkpoint;
#[cfg(target_os = "linux")]
#[path = "pi_workflow/choice.rs"]
mod choice;
#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use gex_engine::Engine;
    use gex_knowledge::catalog::policy_versions;
    use gex_platform::local::now;
    use gex_runtime::{Client, pi::Route};
    use gex_storage::workflow::{Reply, Workflow};
    use serde_json::json;
    use std::{env, path::Path, sync::atomic::AtomicBool, time::Duration};
    if std::env::args().nth(1).as_deref() == Some("gateway") {
        return Ok(gex_runtime::pi::gateway()?);
    }
    let recovery = env::var_os("TEST_RECOVERY").is_some();
    let cancel = AtomicBool::new(false);
    let home = env::current_dir()?;
    let worker = home.join("bin/codex");
    let endpoint = home.join("gateway");
    let pi = env::var("TEST_PI")?;
    let route = Route {
        binary: Path::new(&pi),
        worker: &worker,
        endpoint: &endpoint,
        model: "demo",
        family: "fixture",
        worker_family: "openai",
        thinking: "off",
        images: true,
        timeout: Duration::from_secs(20),
    };
    // Replaying history and checking an archive must not start a client.
    // The paired reader probes the selected client only on an actual review.
    let paired = env::var_os("TEST_PAIRED_RESTART").is_some();
    let capabilities = if paired {
        json!(null)
    } else {
        route.probe(&cancel)?
    };
    let mut routes = json!({"worker":{"harness":"codex","binary":worker},"reviewer":{"harness":"pi","binary":pi,"fixture":true,"socket":endpoint,"capabilities":capabilities}});
    let sample = env::var("TEST_PI_CASE")
        .ok()
        .map(|n| n.parse::<u8>())
        .transpose()?;
    if let Some(g) = sample {
        if recovery || !(2..=4).contains(&g) {
            return Err("BAD_SAMPLE".into());
        }
        routes["reviewer"]["sample_gate"] = json!(g);
        routes["reviewer"]["fixed_plan"] = json!(env::var("TEST_FIXED_PLAN").as_deref() == Ok("1"));
        let mut sample_route = route.clone();
        sample_route.model = "workbuddy/glm-5.3-flash";
        sample_route.family = "glm";
        sample_route.worker_family = "fixture";
        sample_route.timeout = Duration::from_secs(190);
        routes["reviewer"]["sample_capabilities"] = sample_route.probe(&cancel)?;
    }
    let legacy = env::var("TEST_LEGACY_GATE")
        .ok()
        .map(|s| s.parse::<u8>())
        .transpose()?;
    let mut origin = routes.clone();
    if let Some(gate) = legacy {
        if !recovery || sample.is_some() || !matches!(gate, 2..=4) {
            return Err("BAD_CUTOVER".into());
        }
        origin["reviewer"] =
            json!({"harness":"claude-code","fixture":true,"binary":home.join("bin/legacy-demo")});
    }
    let profile =
        json!({"scope":"offline/review","actors":["local"],"skills":policy_versions("v1")?});
    let disk = env::var("TEST_DISK_STEP").ok();
    if paired {
        if legacy.is_none() || disk.is_none() || sample.is_some() {
            return Err("FIXTURE_ONLY".into());
        }
        // The source fixture and target must agree on the full worker identity.
        origin["worker"] = json!({"harness":"codex","binary":worker,"socket":home.join("worker.sock"),
            "model":"gpt-5.5","family":"openai","thinking":"high"});
        routes["worker"] = origin["worker"].clone();
        if disk.as_deref() != Some("save") && legacy != Some(4) {
            routes = checkpoint::paired_fixture(&home, &worker, Path::new(&pi))?;
        }
    }
    if let Some(label) = disk.as_deref()
        && label != "save"
    {
        return checkpoint::resume(
            label,
            legacy.ok_or("FIXTURE_ONLY")?,
            profile,
            origin,
            routes,
            &cancel,
        );
    }
    let flow = Workflow::open(
        rusqlite::Connection::open_in_memory()?,
        profile.clone(),
        origin.clone(),
        "lab",
    )?;
    let choice = env::var("TEST_CHOICE").ok();
    let (choice_gate, reviews) = match choice.as_deref() {
        Some("choice-one") => (1, 1),
        Some("choice-pair") => (1, 2),
        _ => (2, 4),
    };
    let source = json!({"workflow":"v2","product_version":gex_engine::review_version(),"method_versions":policy_versions("v2")?,
    "scope":"fixture","entries":{"row1":"访客提交预约，值班员需要避免重复占用。现在各窗口分别登记，无法及时看到彼此的占用情况。已有共享日历，可在确认前统一核对时段。"},"preferences":[],"media":[],"review_count":reviews,"library":{}});
    let status = flow.create("local", "example", "sample", "create", &source, now()?)?;
    let task = status["task_id"].as_str().ok_or("NO_TASK")?;
    let engine = Engine {
        flow: &flow,
        client: Client {
            routes: &origin,
            isolated: true,
            cancel: &cancel,
        },
    };
    if batch::enabled() {
        assert!(paired && legacy == Some(2));
        batch::populate(&flow, &engine, &source)?;
    }
    for gate in 1..=4 {
        for expected in ["PLAN", "REVIEW", "HUMAN"] {
            let st = engine.step(task)?;
            println!("{} {} {}", gate, st["state"], st["detail"]);
            if sample == Some(gate) && (st["state"] == "HUMAN" || st["state"] != expected) {
                println!("isolated gate result {}", st["state"]);
                return Ok(());
            }
            if gate == choice_gate
                && expected == "HUMAN"
                && let Some(mode) = choice.as_deref()
            {
                assert!(!recovery && sample.is_none() && legacy.is_none());
                return choice::verify(&engine, task, &st, &profile, mode);
            }
            if gate == 2 && expected == "HUMAN" && env::var_os("TEST_SCOPE_RETRY").is_some() {
                assert!(!recovery && sample.is_none() && legacy.is_none());
                assert_eq!(st["state"], "BLOCKED_RUNTIME");
                assert_eq!(st["detail"], "UNBOUND_REVISION");
                assert_eq!(st["revisions"], 0);
                let generation = st["generation"].as_i64().ok_or("GEN")?;
                let rev = st["rev"].as_i64().ok_or("REV")?;
                let reopened = flow.retry(task, generation, rev, now()?)?;
                assert_eq!(reopened["state"], "REVIEW");
                assert_eq!(reopened["candidate"], st["candidate"]);
                assert_eq!(
                    flow.retry(task, generation, rev, now()?)
                        .unwrap_err()
                        .code(),
                    "STALE"
                );
                let work = engine.step(task)?;
                assert_eq!(work["state"], "WORK");
                assert_eq!(work["revisions"], 1);
                let feedback = work["feedback"].as_str().ok_or("FEEDBACK")?;
                assert!(feedback.contains("两单同时生效") && !feedback.contains("取消"));
                for state in ["PLAN", "REVIEW", "HUMAN"] {
                    let current = engine.step(task)?;
                    println!("recheck {} {}", current["state"], current["detail"]);
                    assert_eq!(current["state"], state);
                    assert_eq!(current["revisions"], 1);
                    assert_ne!(current["candidate"], st["candidate"]);
                }
                println!("scoped revision verified");
                return Ok(());
            }
            if st["state"] != expected || st["gate"] != gate {
                return Err("FAILED_GATE".into());
            }
            if recovery
                && legacy.is_none_or(|v| v == gate)
                && ((gate == 2 && expected == "HUMAN") || (gate == 3 && expected == "REVIEW"))
            {
                if disk.is_some() && legacy.is_some() {
                    return checkpoint::save("old", &flow, &st);
                }
                let generation = st["generation"].as_i64().ok_or("GEN")?;
                let copy = if legacy.is_some() {
                    assert!(
                        flow.cutover_lab(task, generation - 1, routes.clone(), now()?)
                            .is_err()
                    );
                    flow.cutover_lab(task, generation, routes.clone(), now()?)?
                } else {
                    flow.recovery_lab()?
                };
                let fresh = copy.restart_review_lab(task, generation, now()?)?;
                assert_eq!(fresh["gate"], gate);
                assert_eq!(fresh["state"], "PLAN");
                assert_eq!(fresh["candidate"], st["candidate"]);
                assert_eq!(fresh["generation"], generation + 1);
                assert_eq!(copy.restart_review_lab(task, generation, now()?)?, fresh);
                let runner = Engine {
                    flow: &copy,
                    client: Client {
                        routes: &routes,
                        isolated: true,
                        cancel: &cancel,
                    },
                };
                assert_eq!(runner.step(task)?["state"], "REVIEW");
                let renewed = runner.step(task)?;
                assert_eq!(renewed["state"], "HUMAN");
                let prior = Reply {
                    actor: "local",
                    task,
                    generation,
                    rev: st["rev"].as_i64().ok_or("REV")?,
                    request_id: "old",
                    message: "通过",
                    supply_input: false,
                };
                assert_eq!(copy.reply(&prior, now()?).unwrap_err().code(), "STALE");
                assert_eq!(copy.status("local", task)?["rev"], renewed["rev"]);
                assert_eq!(flow.status("local", task)?["generation"], generation);
                println!("recovered G{gate} with new review, old reply fenced");
                if legacy.is_some() {
                    assert_eq!(flow.status("local", task)?, st);
                    println!("cutover G{gate} verified");
                    return Ok(());
                }
            }
        }
        let st = flow.status("local", task)?;
        if gate == 1 {
            assert_eq!(st["route_preview"]["simulation"], true);
            use gex_core::workflow::routing::{Policy, State};
            if env::var_os("TEST_FAST").is_some() {
                assert_eq!(st["route_preview"]["route"]["track"], "fast");
                assert!(flow.fast_lab("other", task, Policy::FinalOnly).is_err());
                assert!(flow.fast_lab("local", task, Policy::Legacy).is_err());
                let mut lab = flow.fast_lab("local", task, Policy::FinalOnly)?;
                let pin = lab.pin().to_owned();
                let (image, receipt) = flow.checkpoint_lab()?;
                let restored = Workflow::restore_lab(
                    &image,
                    &receipt,
                    &gex_core::digest(&receipt).unwrap(),
                    profile.clone(),
                    origin.clone(),
                    "fast-reboot",
                )?;
                for (id, expected) in [("row1", State::F2Plan), ("unknown", State::Standard(1))] {
                    let mut fresh = flow.fast_lab("local", task, Policy::FinalOnly)?;
                    assert_eq!(fresh.pin(), pin);
                    let draft = json!({"current":"error","goal":"clarify","change":"label","boundary":"one","risk":"low","rollback":"restore","impact":"local","evidence":[id]});
                    assert_eq!(lab.freeze_draft("stale", &draft), Err("STALE"));
                    fresh.freeze_draft(&pin, &draft)?;
                    let basis = fresh.review_basis()?;
                    let observations: Vec<_> = basis["plan"]
                        .as_array()
                        .ok_or("PLAN")?
                        .iter()
                        .map(|case| json!({"id":case["id"],"actual":"unchanged"}))
                        .collect();
                    let review = json!({"verdict":"PASS","draft":gex_core::digest(&draft).unwrap(),"impact":"local","reason":"one","plan":basis["binding"],"observations":observations});
                    assert_eq!(fresh.submit_review(&pin, &review), Err("STALE"));
                    let revision = fresh.pin().to_owned();
                    fresh.submit_review(&revision, &review)?;
                    assert_eq!(fresh.state(), expected);
                    let saved = serde_json::to_vec(fresh.history())?;
                    let events: Vec<serde_json::Value> = serde_json::from_slice(&saved)?;
                    let mut resumed = restored
                        .fast_lab("local", task, Policy::FinalOnly)?
                        .restore(&events, fresh.pin())?;
                    assert_eq!(resumed.state(), expected);
                    assert_eq!(resumed.history(), fresh.history());
                    if expected == State::F2Plan {
                        let scope = resumed.planning_basis()?;
                        assert_eq!(scope["scope"]["goal"], "clarify");
                        let plan = json!([{"id":"F2A","source":"row1","step":"retry export","expected":"clear message"}]);
                        let revision = resumed.pin().to_owned();
                        resumed.freeze_plan(&revision, &plan)?;
                        let second = json!({"before":"error","after":"retry","design":"label","verification":"retry export","adjacent":"success","prd":"delta","delivery":"message","impact":"local","evidence":[id]});
                        let revision = resumed.pin().to_owned();
                        resumed.freeze_draft(&revision, &second)?;
                        let mut again = restored
                            .fast_lab("local", task, Policy::FinalOnly)?
                            .restore(resumed.history(), resumed.pin())?;
                        let current = again.pin().to_owned();
                        assert_eq!(
                            again.submit_review(&current, &review),
                            Err("UNBOUND_REVIEW")
                        );
                        let basis = again.review_basis()?;
                        assert_eq!(basis["plan"], plan);
                        again.submit_review(&current,&json!({"verdict":"PASS","draft":gex_core::digest(&second).unwrap(),"plan":basis["binding"],"observations":[{"id":"F2A","actual":"retry shown"}],"reason":"one","impact":"local"}))?;
                        assert_eq!(again.state(), State::F2Confirmation);
                        let revision = again.pin().to_owned();
                        again.owner(&revision, "synthetic-final")?;
                        assert_eq!(again.state(), State::Delivered);
                        println!("shadow F2 restarted and stale review rejected");
                    }
                }
                assert_eq!(flow.status("local", task)?, st);
                println!("shadow source verified");
            } else {
                assert_eq!(st["route_preview"]["route"]["track"], "standard");
                assert!(flow.fast_lab("local", task, Policy::FinalOnly).is_err());
            }
            assert_eq!(st["review_count"], 4);
        }
        let next = flow.reply(
            &Reply {
                actor: "local",
                task,
                generation: st["generation"].as_i64().ok_or("GEN")?,
                rev: st["rev"].as_i64().ok_or("REV")?,
                request_id: &format!("sim-{gate}"),
                message: "通过",
                supply_input: false,
            },
            now()?,
        )?;
        if gate == 4 && next["state"] != "CLOSED" {
            return Err("NOT_CLOSED".into());
        }
    }
    if recovery {
        let closed = flow.status("local", task)?;
        if legacy.is_some() {
            if disk.is_some() {
                return checkpoint::save("old", &flow, &closed);
            }
            assert!(
                matches!(flow.cutover_lab(task,closed["generation"].as_i64().ok_or("GEN")?,routes,now()?),Err(e) if e.code()=="ARCHIVE_ONLY")
            );
            assert_eq!(flow.status("local", task)?, closed);
            println!("archive read only");
            return Ok(());
        }
        let copy = flow.recovery_lab()?;
        assert_eq!(
            copy.restart_review_lab(task, closed["generation"].as_i64().ok_or("GEN")?, now()?)?,
            closed
        );
    }
    println!("synthetic CLOSED");
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn main() {}
