//! Offline cross-language driver. The application does not expose this protocol.
use gex_storage::workflow::{Reply, Workflow};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

fn run(r: &Value) -> Result<Value, Box<dyn std::error::Error>> {
    let profile = &r["profile"];
    if profile["scope"] != "offline/workflow" {
        return Err("WRONG_DEPLOYMENT".into());
    }
    let db = Connection::open_with_flags(
        "fixture.sqlite",
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let engine = Workflow::open(
        db,
        profile.clone(),
        r["routes"].clone(),
        r["boot"].as_str().ok_or("BAD_BOOT")?,
    )?;
    let task = r["task"].as_str().unwrap_or_default();
    let actor = r["actor"].as_str().ok_or("BAD_ACTOR")?;
    let now = r["now"].as_i64().ok_or("NO_TIME")?;
    let id = r["request_id"].as_str().unwrap_or_default();
    Ok(match r["action"].as_str() {
        Some("create") => engine.create(actor, id, id, id, &r["source"], now)?,
        Some("maintain") => engine.maintain(
            actor,
            r["command"].as_str().ok_or("BAD_REQUEST")?,
            &r["args"],
            now,
        )?,
        Some("status") => engine.status(actor, task)?,
        Some("issue") => engine.issue(task, now, 60)?,
        Some("renew") => {
            engine.renew(&r["lease"], now, 60)?;
            Value::Null
        }
        Some("complete") => json!(engine.complete(
            &r["lease"],
            &r["output"],
            &r["receipt"],
            r["objects"].as_array().ok_or("NO_OBJECTS")?,
            now
        )?),
        Some("reply" | "answer") => engine.reply(
            &Reply {
                actor,
                task,
                request_id: id,
                message: r["message"].as_str().ok_or("NO_MESSAGE")?,
                generation: r["generation"].as_i64().ok_or("BAD_GEN")?,
                rev: r["rev"].as_i64().ok_or("BAD_REV")?,
                supply_input: r["action"] == "answer",
            },
            now,
        )?,
        _ => return Err("UNKNOWN_ACTION".into()),
    })
}

fn main() {
    let request: Value = serde_json::from_reader(std::io::stdin().lock()).expect("test input");
    match run(&request) {
        Ok(v) => println!("{v}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
