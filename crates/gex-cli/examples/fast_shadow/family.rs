//! Exercise real workflow transitions on a separate clone, never the input file.
use gex_storage::workflow::{
    Reply, SplitConsent, Workflow,
    history::{History, history},
};
use rusqlite::{Connection, backup::Backup};
use serde_json::{Value, json};
use std::time::Duration;
pub(super) fn verify(
    db: &Connection,
    task: &str,
    profile: Value,
    routes: Value,
    boot: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let file = root.path().join("family.sqlite");
    let mut target = Connection::open(&file)?;
    Backup::new(db, &mut target)?.run_to_completion(128, Duration::from_millis(1), None)?;
    let flow = Workflow::open(target, profile.clone(), routes.clone(), boot)?;
    let st = flow.status("local", task)?;
    assert_eq!(st["state"], "HUMAN");
    let t = gex_platform::local::now()?;
    let full = json!({"id":"from","rules":["B1"],"requires":[],"track":"standard","independent":true,
        "result":"说明冲突","owner":"访客","success":"保留说明",
        "goal":"针对 GOAL_SENTINEL，仅局部优化中文预订冲突提示并补充改期指引。",
        "scope":"保留预订冲突说明并补充改期指引，仅修改提示文案。","direction":"可在原提示内补充改期指引，无需改动预订逻辑。",
        "evidence":"现有提示为“该时间段已被预订，请选择其他时间。”，需保留冲突说明。",
        "acceptance":"核对提示仍保留冲突说明且仅新增改期指引。"});
    let mut downstream = full.clone();
    downstream["id"] = json!("to");
    downstream["requires"] = json!(["from"]);
    downstream["result"] = json!("按提示另选时段");
    let mut local = full.clone();
    local["id"] = json!("partial");
    local["result"] = json!("其他独立入口");
    local.as_object_mut().unwrap().remove("evidence");
    let rows = json!([full, downstream, local]);
    let mut bad = rows.clone();
    bad[0]["direction"] = json!("UNSUPPORTED");
    assert_eq!(
        flow.split_offer("local", task, &bad).unwrap_err().code(),
        "UNBOUND_COVERAGE"
    );
    for (field, value) in [
        ("scope", json!("。")),
        ("acceptance", full["goal"].clone()),
        ("direction", full["evidence"].clone()),
    ] {
        let mut bad = rows.clone();
        bad[0][field] = value;
        assert_eq!(
            flow.split_offer("local", task, &bad).unwrap_err().code(),
            "UNBOUND_COVERAGE"
        );
    }
    let offer = flow.split_offer("local", task, &rows)?;
    assert!(offer["preview"].get("selection").is_none());
    let consent = || SplitConsent {
        actor: "local",
        request: "split-once",
        approve_candidate: st["candidate"].as_str().unwrap(),
        approve_split: offer["id"].as_str().unwrap(),
    };
    let mut changed = offer.clone();
    changed["binding"]["children"][0]["result"] = json!("another");
    assert!(flow.confirm_split(consent(), &changed, t).is_err());
    assert_eq!(flow.status("local", task)?, st);
    let group = flow.confirm_split(consent(), &offer, t)?;
    assert_eq!(flow.confirm_split(consent(), &offer, t)?, group);
    assert_eq!(group["children"]["partial"]["check"], json!(["evidence"]));
    assert_eq!(group["children"]["from"]["gate"], 2);
    assert_eq!(flow.status("local", task)?["state"], "APPROVED");
    assert!(flow.issue(task, t, 60).is_err());
    let child = |id: &str| group["children"][id]["task"].as_str().unwrap();
    let scope = profile["scope"].as_str().unwrap();
    let usage = history(&file, scope, History::Usage(child("from")))?;
    assert_eq!(usage["totals"]["calls"], 0);
    assert_eq!(
        history(&file, scope, History::Usage(task))?["totals"]["calls"],
        3
    );
    drop(flow);
    let flow = Workflow::open(
        Connection::open(&file)?,
        profile.clone(),
        routes,
        "restart-split",
    )?;
    assert_eq!(flow.confirm_split(consent(), &offer, t)?, group);
    assert_eq!(
        flow.issue(child("to"), t, 60).unwrap_err().code(),
        "WAIT_UPSTREAM_DESIGN"
    );
    let a = flow.issue(child("from"), t, 60)?;
    let b = flow.issue(child("partial"), t, 60)?;
    assert_eq!(a["gate"], 2);
    assert_eq!(b["gate"], 1);
    let status = flow.status("local", task)?;
    let pending = flow.reply(
        &Reply {
            actor: "local",
            task,
            generation: status["generation"].as_i64().unwrap(),
            rev: status["rev"].as_i64().unwrap(),
            request_id: "supersede",
            message: "更正G1：改为重新确定需求范围",
            supply_input: false,
        },
        t + 1,
    )?;
    assert_eq!(pending["state"], "WORK");
    for issued in [a, b] {
        assert_eq!(
            flow.renew(&issued["lease"], t + 2, 60).unwrap_err().code(),
            "STALE_PARENT"
        );
    }
    assert!(flow.confirm_split(consent(), &offer, t + 3).is_err());
    assert_eq!(
        flow.issue(child("to"), t + 2, 60).unwrap_err().code(),
        "STALE_PARENT"
    );
    assert_eq!(
        history(&file, scope, History::Tasks)?
            .as_array()
            .unwrap()
            .len(),
        4
    );
    println!("{}", json!({"state":"PARENT_REOPENED","tasks":4}));
    Ok(())
}
