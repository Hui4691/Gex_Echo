//! Reopen the same gate from a sealed human choice after a process boundary.
use gex_engine::Engine;
use gex_platform::local::now;
use gex_runtime::Client;
use gex_storage::workflow::{Reply, Workflow};
use serde_json::Value;
use std::error::Error;

pub fn verify(
    engine: &Engine<'_>,
    task: &str,
    st: &Value,
    profile: &Value,
    mode: &str,
) -> Result<(), Box<dyn Error>> {
    assert_eq!(st["state"], "ARBITRATION", "{st}");
    assert_eq!(st["revisions"], 0);
    assert!(st["feedback"].as_str().unwrap().contains("改选条件"));
    let (image, receipt) = engine.flow.checkpoint_lab()?;
    let flow = Workflow::restore_lab(
        &image,
        &receipt,
        &gex_core::digest(&receipt).unwrap(),
        profile.clone(),
        engine.client.routes.clone(),
        "choice-restart",
    )?;
    assert_eq!(flow.status("local", task)?, *st);
    let bundled = st["gate"] == 1;
    let (command, selected, rejected) = match mode {
        "choice-one" => ("选择当前方案", "提交时检查。", "选择时预查，提交时复核。"),
        "choice-pair" => ("选择另一方向", "选择时预查，提交时复核。", "提交时检查。"),
        "choice-current" => ("选择当前方案", "提交时检查。", "选择时预查，提交时复核。"),
        "choice-other" => ("选择另一方向", "选择时预查，提交时复核。", "提交时检查。"),
        _ => return Err("BAD_CASE".into()),
    };

    let input = Reply {
        actor: "local",
        task,
        generation: st["generation"].as_i64().unwrap(),
        rev: st["rev"].as_i64().unwrap(),
        request_id: "selection",
        message: command,
        supply_input: false,
    };
    for bad in [
        Reply {
            actor: "stranger",
            ..input
        },
        Reply {
            rev: input.rev - 1,
            ..input
        },
        Reply {
            generation: input.generation - 1,
            ..input
        },
        Reply {
            supply_input: true,
            ..input
        },
        Reply {
            message: "通过",
            ..input
        },
        Reply {
            message: "选择另一方向，直接通过",
            ..input
        },
    ] {
        assert!(flow.reply(&bad, now()?).is_err());
    }
    assert_eq!(flow.status("local", task)?, *st);
    let work = flow.reply(&input, now()?)?;
    assert_eq!(st["directions"][command], selected);
    assert_eq!(work["state"], "WORK");
    assert_eq!(work["gate"], st["gate"]);
    assert_ne!(work["version"], st["version"]);
    assert_eq!(work["generation"], input.generation + 1);
    assert!(work.get("directions").is_none());
    assert!(work["packet"].is_null());
    let feedback = work["feedback"].as_str().unwrap();
    assert!(feedback.contains(selected) && !feedback.contains(rejected));
    assert_eq!(flow.reply(&input, now()?)?, work);
    assert!(
        flow.reply(
            &Reply {
                message: "通过",
                ..input
            },
            now()?
        )
        .is_err()
    );
    assert_eq!(
        flow.reply(
            &Reply {
                request_id: "delayed",
                ..input
            },
            now()?
        )
        .unwrap_err()
        .code(),
        "STALE"
    );
    let next = Engine {
        flow: &flow,
        client: Client {
            isolated: true,
            routes: engine.client.routes,
            cancel: engine.client.cancel,
        },
    };
    for state in ["PLAN", "REVIEW", if bundled { "WORK" } else { "HUMAN" }] {
        let result = next.step(task)?;
        assert_eq!(result["state"], state, "{result}");
        if state == "WORK" {
            assert_eq!(result["gate"], 2);
            assert_eq!(
                result["review_count"],
                if mode == "choice-one" { 1 } else { 2 }
            );
            assert!(result["packet"].is_null());
            continue;
        }
        assert_eq!(result["gate"], st["gate"]);
        assert_ne!(result["candidate"], st["candidate"]);
        assert!(result.get("directions").is_none());
        if state == "HUMAN" {
            assert!(
                flow.reply(
                    &Reply {
                        request_id: "outside",
                        generation: result["generation"].as_i64().unwrap(),
                        rev: result["rev"].as_i64().unwrap(),
                        ..input
                    },
                    now()?
                )
                .is_err()
            );
        }
    }
    println!("verified arbitration {mode}");
    Ok(())
}
