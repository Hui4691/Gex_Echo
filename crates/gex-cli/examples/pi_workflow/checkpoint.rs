//! Test-only snapshots. The supervising fixture retains the receipt pin across
//! child exits. Never load production paths, start a fallback or read secrets.
use gex_engine::Engine;
use gex_platform::{create_once, local::now, read_regular};
use gex_runtime::Client;
use gex_storage::workflow::{Reply, Workflow};
use serde_json::{Value, json};
use std::{env, error::Error, sync::atomic::AtomicBool};

type Outcome = Result<(), Box<dyn Error>>;

pub(super) fn approved(flow: &Workflow, state: &Value) -> Result<String, Box<dyn Error>> {
    let rows = flow.documents(
        state["task_id"].as_str().ok_or("TASK")?,
        state["rev"].as_i64().ok_or("REV")?,
    )?;
    let signed = rows
        .into_iter()
        .filter(|row| row["approved"] == true)
        .collect::<Vec<_>>();
    let count = state["gate"].as_u64().ok_or("GATE")? as usize;
    assert_eq!(
        signed.len(),
        if state["state"] == "CLOSED" {
            count
        } else {
            count - 1
        }
    );
    Ok(gex_core::digest(&json!(signed))?)
}

pub fn save(label: &str, flow: &Workflow, original: &Value) -> Outcome {
    let (bytes, receipt) = flow.checkpoint_lab()?;
    let (bytes, receipt) = if label == "old" && super::batch::enabled() {
        let seeded = super::batch::legacy_notice(&bytes, original)?;
        let mut updated = receipt;
        updated["image"] = json!(gex_core::sha256(&seeded));
        (seeded, updated)
    } else {
        (bytes, receipt)
    };
    let mut header = json!({"label":label,"receipt":receipt,"task":original["task_id"],"gen":original["generation"],
        "rev":original["rev"],"candidate":original["candidate"],"state":flow.status("local", original["task_id"].as_str().ok_or("TASK")?)?});
    let root = env::current_dir()?;
    let signed = approved(flow, &header["state"])?;
    if label != "old" {
        assert_eq!(original["approved_hash"], signed);
    }
    header["approved_hash"] = json!(signed);
    if header["state"]["state"] == "CLOSED" {
        let task = original["task_id"].as_str().ok_or("TASK")?;
        let rows = flow.documents(task, original["rev"].as_i64().ok_or("REV")?)?;
        let (zip, report) = gex_delivery::export(&header["state"], &rows)?;
        create_once(&root.join("legacy.zip"), &zip)?;
        header["package"] = report["archive_sha256"].clone();
    }
    create_once(&root.join(format!("{label}.sqlite")), &bytes)?;
    create_once(
        &root.join(format!("{label}.json")),
        &serde_json::to_vec(&header)?,
    )?;
    println!("pin {label} {}", gex_core::digest(&header)?);
    Ok(())
}

// Keep the offline marker on the checkpoint. Never transfer it to the CLI
// or accept a caller-supplied network target in the replay fixture.
pub fn paired_fixture(
    root: &std::path::Path,
    worker: &std::path::Path,
    pi: &std::path::Path,
) -> Result<Value, Box<dyn Error>> {
    let mut target = gex_runtime::active_routes()?;
    assert_eq!(target["transport"], "paired-v1");
    assert_eq!(target["worker"]["binary"], json!(worker));
    assert_eq!(target["reviewer"]["binary"], json!(pi));
    assert_eq!(target["reviewer"]["socket"], json!(root.join("gateway")));
    assert_eq!(target["reviewer"]["model"], "workbuddy/glm-5.3-flash");
    target["reviewer"]["fixture"] = json!(true);
    Ok(target)
}

pub fn resume(
    label: &str,
    gate: u8,
    profile: Value,
    legacy: Value,
    pi: Value,
    cancel: &AtomicBool,
) -> Outcome {
    assert!(matches!(label, "old" | "new" | "reviewed"));
    let root = env::current_dir()?;
    let path = root.join(format!("{label}.sqlite"));
    let bytes = read_regular(&path, 64 * 1024 * 1024, true)?;
    let header = gex_platform::decode(&read_regular(
        &root.join(format!("{label}.json")),
        1024 * 1024,
        true,
    )?)?;
    if header["label"] != label || gex_core::digest(&header)? != env::var("TEST_DISK_PIN")? {
        return Err("WRONG_PIN".into());
    }
    let task = header["task"].as_str().ok_or("TASK")?;
    let generation = header["gen"].as_i64().ok_or("GEN")?;
    let receipt = &header["receipt"];
    let digest = gex_core::digest(receipt)?;
    let active = if label == "old" { &legacy } else { &pi };
    let load = |data: &[u8], r: &Value, routes: &Value| {
        Workflow::restore_lab(
            data,
            r,
            &digest,
            profile.clone(),
            routes.clone(),
            "second-boot",
        )
    };
    for invalid in [
        load(&bytes[..bytes.len() - 1], receipt, active),
        load(&bytes, &json!({}), active),
        load(&bytes, receipt, if label == "old" { &pi } else { &legacy }),
    ] {
        assert!(matches!(invalid,Err(e) if e.code()=="CHECKPOINT_MISMATCH"));
    }
    if label == "old" {
        gex_storage::inspect(&path)?;
    } else {
        // A plain on-disk open has no trusted retired manifest.
        assert_eq!(gex_storage::inspect(&path).unwrap_err(), "ROUTES_CHANGED");
    }
    let flow = load(&bytes, receipt, active)?;
    let status = flow.status("local", task)?;
    assert_eq!(status, header["state"]);
    assert_eq!(status["gate"], gate);
    assert_eq!(status["candidate"], header["candidate"]);
    assert_eq!(approved(&flow, &status)?, header["approved_hash"]);
    if label == "old" {
        if gate == 4 {
            let zip = read_regular(&root.join("legacy.zip"), 64 * 1024 * 1024, true)?;
            let expected = header["package"].as_str().ok_or("NO_PACKAGE")?;
            let report = gex_delivery::verify(&zip, expected, true)?;
            assert_eq!(report["gates"], 4);
            assert!(gex_delivery::verify(&zip[..zip.len() - 1], expected, true).is_err());
            let rows = flow.documents(task, status["rev"].as_i64().ok_or("REV")?)?;
            assert_eq!(gex_delivery::export(&status, &rows)?.0, zip);
            println!("archive hash and identical bytes verified");
            assert_eq!(status["state"], "CLOSED");
            assert!(
                matches!(flow.cutover_lab(task,generation,pi,now()?),Err(e) if e.code()=="ARCHIVE_ONLY")
            );
            assert_eq!(flow.status("local", task)?, status);
            println!("archive read only");
            return Ok(());
        }
        let copy = if super::batch::enabled() {
            super::batch::migrate(&flow, pi)?
        } else {
            flow.cutover_lab(task, generation, pi, now()?)?
        };
        assert_eq!(flow.status("local", task)?, status);
        return save(
            "new",
            &copy,
            &json!({"task_id":task,"generation":generation,"rev":header["rev"],"candidate":header["candidate"],"approved_hash":header["approved_hash"]}),
        );
    }
    assert_eq!(status["generation"], generation + 1);
    let repeated = flow.restart_review_lab(task, generation, now()?)?;
    assert_eq!(repeated, status);
    let stale = Reply {
        actor: "local",
        task,
        generation,
        rev: header["rev"].as_i64().ok_or("REV")?,
        request_id: "expired",
        message: "通过",
        supply_input: false,
    };
    assert_eq!(flow.reply(&stale, now()?).unwrap_err().code(), "STALE");
    assert_eq!(flow.status("local", task)?, status);
    if label == "reviewed" {
        assert_eq!(status["state"], "HUMAN");
        let owner = Reply {
            generation: generation + 1,
            rev: status["rev"].as_i64().ok_or("REV")?,
            request_id: "new-review",
            ..stale
        };
        let advanced = flow.reply(&owner, now()?)?;
        assert_eq!(advanced["gate"], gate + 1);
        assert_eq!(advanced["state"], "WORK");
        assert_eq!(flow.reply(&owner, now()?)?, advanced);
        assert_eq!(flow.status("local", task)?, advanced);
        assert_eq!(
            flow.reply(
                &Reply {
                    request_id: "late",
                    ..owner
                },
                now()?
            )
            .unwrap_err()
            .code(),
            "STALE"
        );
        println!("fresh owner accepted once G{gate}");
        println!("cutover G{gate} verified after disk restart");
        return Ok(());
    }
    assert_eq!(status["state"], "PLAN");
    let mut client_routes = pi;
    if client_routes["transport"] == "paired-v1" {
        assert_eq!(
            client_routes["reviewer"]
                .as_object_mut()
                .unwrap()
                .remove("fixture"),
            Some(json!(true))
        );
        assert_eq!(client_routes, gex_runtime::active_routes()?);
    }
    let engine = Engine {
        flow: &flow,
        client: Client {
            routes: &client_routes,
            isolated: true,
            cancel,
        },
    };
    assert_eq!(engine.step(task)?["state"], "REVIEW");
    let reviewed = engine.step(task)?;
    assert_eq!(reviewed["state"], "HUMAN");
    if super::batch::enabled() {
        super::batch::new_notice(&flow, &reviewed, header["rev"].as_i64().ok_or("REV")?)?;
        let other = flow.lookup("local", "mixed3")?;
        let id = other["task_id"].as_str().ok_or("TASK")?;
        assert_eq!(other["state"], "PLAN");
        assert_eq!(engine.step(id)?["state"], "REVIEW");
        let done = engine.step(id)?;
        assert_eq!(done["state"], "HUMAN");
        assert_eq!(done["candidate"], other["candidate"]);
        assert_eq!(flow.lookup("local", "mixed4")?["state"], "CLOSED");
    }
    assert_eq!(reviewed["candidate"], header["candidate"]);
    save(
        "reviewed",
        &flow,
        &json!({"task_id":task,"generation":generation,"rev":header["rev"],"candidate":header["candidate"],"approved_hash":header["approved_hash"]}),
    )
}
