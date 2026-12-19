//! Exercise approval only on an additional temporary clone of the test ledger.
use gex_core::digest;
use gex_storage::{
    shadow::Shadow,
    workflow::{Reply, Workflow},
};
use rusqlite::{Connection, backup::Backup};
use serde_json::{Value, json};
use std::time::Duration;

pub(super) fn verify(
    db: &Connection,
    task: &str,
    config: Value,
    routes: Value,
    boot: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let file = root.path().join("queue.sqlite");
    let mut target = Connection::open(&file)?;
    Backup::new(db, &mut target)?.run_to_completion(128, Duration::from_millis(1), None)?;
    let flow = Workflow::open(target, config, routes, boot)?;
    let st = flow.status("local", task)?;
    assert_eq!(st["state"], "HUMAN");
    assert_eq!(st["gate"], 1);
    let generation = st["generation"].as_i64().ok_or("GEN")?;
    let next = flow.reply(
        &Reply {
            actor: "local",
            task,
            generation,
            rev: st["rev"].as_i64().ok_or("REV")?,
            request_id: "fixture-split",
            message: "通过",
            supply_input: false,
        },
        gex_platform::local::now()?,
    )?;
    assert_eq!(next["state"], "WORK");
    assert_eq!(next["gate"], 2);
    drop(flow);
    // The confirmation creates the packet. A pre-approval status cannot prove it.
    let packet: String = Connection::open(&file)?.query_row(
        "SELECT packet FROM attempt WHERE task=? AND gen=? AND valid=1 AND state='APPROVED'",
        rusqlite::params![task, generation],
        |row| row.get(0),
    )?;
    let mut shadow = Shadow::copy(&file)?;
    let rule = json!({"id":"d","version":"1","status":"active","applies_to":["one","two"]});
    let parent = json!({"gate":1,"state":"APPROVED","task":task,"generation":generation,
        "packet":packet,"version":st["version"],"candidate":st["candidate"],"decisions":[rule]});
    let mut children = vec![];
    for (id, deps) in [("one", json!([])), ("two", json!(["one"]))] {
        children.push(json!({"id":id,"requires":deps,"owner":"team","independent":true,
            "success":"ok","result":id,"track":"standard","inherits":[{"id":"d","version":"1","digest":digest(&rule)?}]}));
    }
    let children = json!(children);
    let approval = json!({"actor":"local","action":"SPLIT","request":"fixture-select",
        "parent":digest(&parent)?,"children":digest(&children)?});
    let split = shadow.reserve_split("local", &parent, &children, &approval)?;
    assert_eq!(split["waves"], json!([["one"], ["two"]]));
    assert_eq!(split["children"]["one"]["start"], 1);
    assert_eq!(
        shadow.reserve_split("local", &parent, &children, &approval)?,
        split
    );
    println!("{}", json!({"state":"RESERVED","simulation":true}));
    Ok(())
}
