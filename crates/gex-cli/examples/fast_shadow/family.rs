//! Exercise real workflow transitions on a separate clone, never the input file.
#[path = "finish.rs"]
mod finish;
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
    if std::env::args().nth(1).as_deref() == Some("linked") {
        return linked(
            flow,
            &file,
            &profile,
            task,
            [child("from"), child("to"), child("partial")],
            t,
        );
    }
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

fn linked(
    flow: Workflow,
    file: &std::path::Path,
    profile: &Value,
    task: &str,
    ids: [&str; 3],
    t: i64,
) -> Result<(), Box<dyn std::error::Error>> {
    let [from, to, _] = ids;
    use gex_engine::Engine;
    use gex_runtime::Client;
    use std::sync::atomic::AtomicBool;
    let cancel = AtomicBool::new(false);
    let engine = Engine {
        flow: &flow,
        client: Client {
            routes: flow.routes(),
            isolated: true,
            cancel: &cancel,
        },
    };
    for id in [from, to] {
        for expected in ["PLAN", "REVIEW", "HUMAN"] {
            let result = engine.step(id)?;
            let st = flow.status("local", id)?;
            assert_eq!(st["state"], expected, "{result}");
        }
        let st = flow.status("local", id)?;
        let status = flow.reply(
            &Reply {
                actor: "local",
                task: id,
                generation: st["generation"].as_i64().unwrap(),
                rev: st["rev"].as_i64().unwrap(),
                request_id: &format!("design-{id}"),
                message: "通过",
                supply_input: false,
            },
            t + 20,
        )?;
        assert_eq!(status["gate"], 3);
        assert_eq!(
            flow.issue(id, t + 20, 90).unwrap_err().code(),
            "MECHANISM_REQUIRED"
        );
    }
    assert!(engine.review_mechanism("intruder", from, to).is_err());
    assert!(engine.review_mechanism("local", to, from).is_err());
    assert_eq!(
        engine.review_mechanism("local", from, to),
        Err("UNRESOLVED_RISK")
    );
    assert_eq!(
        flow.issue(from, t + 20, 90).unwrap_err().code(),
        "MECHANISM_REQUIRED"
    );
    let first = flow.mechanism_input("local", from, to)?;
    assert!(first["previous"].is_null());
    let saved = &first["frozen"];
    assert_eq!(saved["plan"]["checks"], json!(["L1"]));
    assert_eq!(saved["run"]["phase"], "R1");
    assert!(flow.family_issues("intruder", task).is_err());
    let issues = flow.family_issues("local", task)?;
    assert_eq!(issues["issues"][0]["checks"][0]["actual"], "未找到交接证明");
    assert_eq!(issues["issues"][0]["affected"], json!(["from", "to"]));
    assert!(
        flow.freeze_mechanism_plan("local", &first["input"], &saved["plan"], &saved["run"])
            .is_err()
    );
    let bad = json!({"plan":{},"runs":[saved["run"],{}],"review":{}});
    assert!(
        flow.record_mechanism("local", &first["input"], &bad)
            .is_err()
    );
    assert_eq!(flow.family_issues("local", task)?, issues);
    let check = engine.review_mechanism("local", from, to)?;
    assert_eq!(flow.family_issues("local", task)?["issues"], json!([]));
    assert_eq!(flow.mechanism_input("local", from, to)?["frozen"], *saved);
    assert!(check["ready"].is_string() && check["receipt"].is_string());
    let routes = flow.routes().clone();
    drop(flow);
    let flow = Workflow::open(Connection::open(file)?, profile.clone(), routes, "new-boot")?;
    let engine = Engine {
        flow: &flow,
        client: Client {
            routes: flow.routes(),
            isolated: true,
            cancel: &cancel,
        },
    };
    assert_eq!(check, engine.review_mechanism("local", from, to)?);
    assert_eq!(
        engine.audit_delivery_pair("local", from, to, [&[], &[]], ["", ""]),
        Err("NO_DELIVERY")
    );
    let frozen = flow.frozen_mechanism("local", from, to)?;
    for (task, side) in [(from, "left"), (to, "right")] {
        let st = flow.status("local", task)?;
        let docs = flow.documents(task, st["rev"].as_i64().unwrap())?;
        assert_eq!(
            frozen["input"][side]["design"],
            gex_delivery::portfolio::design(&st, &docs[1])?
        );
    }
    finish::verify(file, profile, flow.routes(), task, ids)?;
    let now = gex_platform::local::now()?;
    let upstream = flow.issue(from, now, 90)?;
    let downstream = flow.issue(to, now, 90)?;
    for row in [&upstream, &downstream] {
        assert_eq!(row["gate"], 3);
        assert_eq!(row["lease"]["joint"], json!([check["receipt"]]));
    }
    let scope = profile["scope"].as_str().unwrap();
    assert_eq!(
        history(file, scope, History::Usage(task))?["totals"]["calls"],
        6
    );
    let mut altered = downstream["lease"].clone();
    altered["joint"] = json!([]);
    assert_eq!(
        flow.renew(&altered, now + 1, 90).unwrap_err().code(),
        "STALE_PAIR"
    );
    flow.renew(&downstream["lease"], now + 1, 90)?;
    let st = flow.status("local", from)?;
    let changed = flow.reply(
        &Reply {
            actor: "local",
            task: from,
            generation: st["generation"].as_i64().unwrap(),
            rev: st["rev"].as_i64().unwrap(),
            request_id: "reopen-source",
            message: "更正G2：改为先锁定再改期",
            supply_input: false,
        },
        now + 1,
    )?;
    assert_eq!(changed["gate"], 2);
    assert!(flow.renew(&downstream["lease"], now + 2, 90).is_err());
    assert!(engine.review_mechanism("local", from, to).is_err());
    assert!(flow.frozen_mechanism("local", from, to).is_err());

    println!(
        "{}",
        json!({"state":"PAIR_RELEASED","root":task,"path":file.exists(),"profile":profile.is_object()})
    );
    Ok(())
}
