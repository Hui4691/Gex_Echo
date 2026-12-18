//! Mixed historical states in a single disposable database.
use super::checkpoint::approved;
use gex_engine::Engine;
use gex_platform::local::now;
use gex_storage::workflow::{Reply, Workflow};
use serde_json::Value;
use std::{collections::BTreeMap, error::Error};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
pub fn enabled() -> bool {
    std::env::var_os("TEST_BATCH").is_some()
}

pub fn populate(flow: &Workflow, engine: &Engine<'_>, source: &Value) -> Result<()> {
    for limit in [3, 4] {
        let name = format!("mixed{limit}");
        let created = flow.create("local", &name, &name, &name, source, now()?)?;
        let task = created["task_id"].as_str().ok_or("TASK")?;
        for gate in 1..=limit {
            let work = engine.step(task)?;
            assert_eq!(work["state"], "PLAN", "gate {gate} {work}");
            let planned = engine.step(task)?;
            assert_eq!(planned["state"], "REVIEW");
            if gate == 3 && limit == 3 {
                break;
            }
            let state = engine.step(task)?;
            assert_eq!(state["state"], "HUMAN");
            flow.reply(
                &Reply {
                    actor: "local",
                    task,
                    generation: state["generation"].as_i64().ok_or("GEN")?,
                    rev: state["rev"].as_i64().ok_or("REV")?,
                    request_id: &format!("mixed{limit}-{gate}"),
                    message: "通过",
                    supply_input: false,
                },
                now()?,
            )?;
        }
    }
    Ok(())
}

pub fn migrate(flow: &Workflow, routes: Value) -> Result<Workflow> {
    let mut expected = BTreeMap::new();
    let mut states = vec![];
    for (external, kind) in [
        ("example", "HUMAN"),
        ("mixed3", "REVIEW"),
        ("mixed4", "CLOSED"),
    ] {
        let state = flow.lookup("local", external)?;
        assert_eq!(state["state"], kind);
        expected.insert(
            state["task_id"].as_str().ok_or("TASK")?.to_owned(),
            state["generation"].as_i64().ok_or("GEN")?,
        );
        states.push(state);
    }
    let mut bad = expected.clone();
    *bad.values_mut().last().unwrap() += 1;
    assert!(
        matches!(flow.cutover_batch_lab(&bad,routes.clone(),now()?),Err(e) if e.code()=="STALE")
    );
    bad.pop_last();
    assert!(
        matches!(flow.cutover_batch_lab(&bad,routes.clone(),now()?),Err(e) if e.code()=="WRONG_DEPLOYMENT")
    );
    let copy = flow.cutover_batch_lab(&expected, routes, now()?)?;
    for before in states {
        let task = before["task_id"].as_str().ok_or("TASK")?;
        let after = copy.status("local", task)?;
        assert_eq!(before, flow.status("local", task)?);
        assert_eq!(approved(flow, &before)?, approved(&copy, &after)?);
        let events = copy.events("local", task, 0)?;
        assert_eq!(
            copy.restart_review_lab(task, expected[task], now()?)?,
            after
        );
        assert_eq!(copy.events("local", task, 0)?, events);
        if before["state"] == "CLOSED" {
            assert_eq!(after, before);
            assert_eq!(events, flow.events("local", task, 0)?);
        } else {
            if before["gate"] == 2 {
                let rev = before["rev"].as_i64().ok_or("REV")?;
                flow.require_notice("mc_sample", task, rev)?;
                assert_eq!(
                    copy.require_notice("mc_sample", task, rev)
                        .unwrap_err()
                        .code(),
                    "STALE"
                );
            }
            assert_eq!(after["state"], "PLAN");
            assert_eq!(after["candidate"], before["candidate"]);
            let stale = Reply {
                actor: "local",
                task,
                generation: expected[task],
                rev: before["rev"].as_i64().ok_or("REV")?,
                request_id: &format!("expired{}", before["gate"]),
                message: "通过",
                supply_input: false,
            };
            assert_eq!(copy.reply(&stale, now()?).unwrap_err().code(), "STALE");
        }
    }
    Ok(copy)
}

// A synthetic historic client could leave an unsigned challenge and a read-back
// notice. Seed only the disposable pre-cutover image, before its supervisor pin.
pub fn legacy_notice(bytes: &[u8], state: &Value) -> Result<Vec<u8>> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    db.deserialize_read_exact(rusqlite::MAIN_DB, bytes, bytes.len(), true)?;
    let mut copy = rusqlite::Connection::open_in_memory()?;
    rusqlite::backup::Backup::new(&db, &mut copy)?.run_to_completion(
        128,
        std::time::Duration::from_millis(1),
        None,
    )?;
    copy.execute_batch(include_str!("../../../../gex_echo/board.sql"))?;
    copy.execute_batch(include_str!("../../../../gex_echo/multica.sql"))?;
    let task = state["task_id"].as_str().ok_or("TASK")?;
    let rev = state["rev"].as_i64().ok_or("REV")?;
    copy.execute("INSERT INTO board_link(card,task,pane,original,rendered,notified) VALUES('mc_sample',?,'multica:sample','sample',?,?)",rusqlite::params![task,rev,rev])?;
    copy.execute(
        "INSERT INTO mc_notice VALUES('mc_sample',?,'old-comment','old-signature')",
        [rev],
    )?;
    assert_eq!(copy.execute("INSERT INTO challenge SELECT 'pending',task,gen,rev+1,2147483647,'pending-packet','APPROVE','[]','' FROM attempt WHERE task=? AND head=1 AND state='HUMAN'",[task])?,1);
    Ok(copy.serialize(rusqlite::MAIN_DB)?.to_vec())
}

pub fn new_notice(flow: &Workflow, state: &Value, previous: i64) -> Result<()> {
    let task = state["task_id"].as_str().ok_or("TASK")?;
    let rev = state["rev"].as_i64().ok_or("REV")?;
    assert!(rev > previous);
    flow.rendered("mc_sample", task, rev, "sample", || Ok(()))?;
    assert_eq!(
        flow.require_notice("mc_sample", task, rev)
            .unwrap_err()
            .code(),
        "NOT_NOTIFIED"
    );
    for _ in 0..2 {
        flow.delivered(
            "mc_sample",
            "multica:sample",
            rev,
            Some(("new-comment".into(), "new-signature".into())),
            false,
        )?;
        flow.require_notice("mc_sample", task, rev)?;
    }
    assert_eq!(
        flow.require_notice("mc_sample", task, previous)
            .unwrap_err()
            .code(),
        "STALE"
    );
    assert_eq!(
        flow.notice("mc_sample", previous)?,
        Some(("old-comment".into(), "old-signature".into()))
    );
    Ok(())
}
