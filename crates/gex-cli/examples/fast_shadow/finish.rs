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
    ids: [&str; 3],
) -> Result<(), Box<dyn std::error::Error>> {
    let [from, to, partial] = ids;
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
    assert_eq!(
        flow.family_issues("local", root)?["issues"][0]["stage"],
        "handoff"
    );
    let before = history(
        &copy,
        profile["scope"].as_str().unwrap(),
        History::Usage(root),
    )?;
    assert_eq!(before["totals"]["calls"], 7);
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
    assert_eq!(usage["totals"]["calls"], 8);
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
    let mut files = std::collections::BTreeMap::from([
        ("from".to_owned(), archives[0].clone()),
        ("to".to_owned(), archives[1].clone()),
    ]);
    let receipts = [report["receipt"].as_str().unwrap().to_owned()];
    let manifest = flow.family_manifest("local", root)?;
    assert_eq!(manifest["members"]["partial"]["task"], partial);
    assert_eq!(
        restored.review_family("local", root, &files, &receipts),
        Err("INCOMPLETE_SET")
    );
    assert!(
        restored
            .review_family("other", root, &files, &receipts)
            .is_err()
    );
    for gate in 1..=4 {
        for expected in ["PLAN", "REVIEW", "HUMAN"] {
            let result = restored.step(partial)?;
            let st = flow.status("local", partial)?;
            assert_eq!(
                st["state"], expected,
                "partial {gate} {result} {}",
                st["feedback"]
            );
        }
        let st = flow.status("local", partial)?;
        assert_eq!(st["gate"], gate);
        flow.reply(
            &Reply {
                actor: "local",
                task: partial,
                generation: st["generation"].as_i64().unwrap(),
                rev: st["rev"].as_i64().unwrap(),
                request_id: &format!("partial-{gate}"),
                message: "通过",
                supply_input: false,
            },
            gex_platform::local::now()?,
        )?;
    }
    let st = flow.status("local", partial)?;
    assert_eq!(st["state"], "CLOSED");
    let docs = flow.documents(partial, st["rev"].as_i64().unwrap())?;
    files.insert("partial".to_owned(), gex_delivery::export(&st, &docs)?.0);
    assert_eq!(receipts.len(), 1);
    assert_eq!(files.len(), 3);
    assert_eq!(flow.status("local", root)?["action"], "REVIEW_FAMILY");
    assert_eq!(
        restored.review_family("local", root, &files, &[]),
        Err("INCOMPLETE_SET")
    );
    let mut swapped = files.clone();
    swapped.insert("partial".to_owned(), files["from"].clone());
    assert_eq!(
        restored.review_family("local", root, &swapped, &receipts),
        Err("PACKAGE_MISMATCH")
    );
    let failed = restored.review_family("local", root, &files, &receipts)?;
    assert_eq!(failed["stopped"], "OPEN_GOAL", "{failed}");
    let now = gex_platform::local::now()?;
    assert!(
        flow.confirm_family("local", root, "bad", failed["audit"].as_str().unwrap(), now)
            .is_err()
    );
    let open = flow.family_issues("local", root)?;
    assert_eq!(open["issues"][0]["audit"], failed["audit"]);
    assert_eq!(open["issues"][0]["stage"], "family");
    assert!(flow.family_issues("other", root).is_err());
    let view = restored.review_family("local", root, &files, &receipts)?;
    assert_eq!(view["state"], "HUMAN", "{view}");
    let key = view["receipt"].as_str().unwrap();
    assert!(flow.confirm_family("other", root, "bad", key, now).is_err());
    assert!(
        flow.confirm_family("local", root, "bad", &receipts[0], now)
            .is_err()
    );
    let preview = flow.family_impact("local", root, "B1")?;
    assert!(preview["parent"]["existing_seal"].is_null());
    assert!(flow.family_impact("other", root, "B1").is_err());
    assert!(
        flow.confirm_family(
            "local",
            root,
            "wrong",
            preview["binding"].as_str().unwrap(),
            now
        )
        .is_err()
    );
    let signed = flow.confirm_family("local", root, "done", key, now)?;
    assert_eq!(signed["state"], "CLOSED");
    assert_eq!(
        flow.confirm_family("local", root, "done", key, now)?,
        signed
    );
    assert!(
        flow.confirm_family("local", root, "again", key, now)
            .is_err()
    );
    let full = flow.family_impact("local", root, "B1")?;
    assert_ne!(full["binding"], preview["binding"]);
    assert_eq!(full["parent"]["existing_seal"], signed["seal"]);
    assert_eq!(full["affected"]["to"]["earliest"], 1);
    assert!(full["affected"]["partial"].get("linked_items").is_none());
    let st = flow.status("local", root)?;
    assert_eq!(st["family"]["seal"], signed["seal"]);
    assert_eq!(st["action"], "READ_FAMILY_DELIVERY");
    assert_eq!(st["state"], "APPROVED");
    assert_eq!(
        restored.review_family("local", root, &files, &receipts)?["approval"]["seal"],
        signed["seal"]
    );
    assert_eq!(
        restored.review_family("local", root, &swapped, &receipts),
        Err("PACKAGE_MISMATCH")
    );
    let usage = history(
        &copy,
        profile["scope"].as_str().unwrap(),
        History::Usage(root),
    )?;
    assert_eq!(usage["totals"]["calls"], 11);
    assert_eq!(usage["gates"]["G4"]["calls"], 5);
    drop(flow);
    let reopened = Workflow::open(
        Connection::open(&copy)?,
        profile.clone(),
        routes.clone(),
        "parent-restart",
    )?;
    assert_eq!(
        reopened.confirm_family("local", root, "done", key, now)?,
        signed
    );
    let saved = reopened.status("local", root)?;
    let corrected = reopened.reply(
        &Reply {
            actor: "local",
            task: root,
            generation: saved["generation"].as_i64().unwrap(),
            rev: saved["rev"].as_i64().unwrap(),
            request_id: "reopen-parent-after-close",
            message: "更正G1：变更预约目标",
            supply_input: false,
        },
        now + 1,
    )?;
    assert_eq!(corrected["state"], "WORK");
    assert!(corrected.get("family").is_none());
    assert!(
        reopened
            .confirm_family("local", root, "done", key, now + 2)
            .is_err()
    );
    assert!(reopened.family_manifest("local", root).is_err());
    assert!(reopened.family_impact("local", root, "B1").is_err());
    assert!(reopened.family_issues("local", root).is_err());
    Ok(())
}
