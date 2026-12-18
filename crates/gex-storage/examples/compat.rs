//! Development-only oracle for tests/test_rust_compat.py. Never installed by gex-rs.
use gex_core::{Encoding, encode, replies};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

fn run(request: &Value) -> Result<Value, String> {
    match request["action"].as_str() {
        Some("wire") => {
            let input = &request["input"];
            Ok(json!([
                encode(input, Encoding::Ledger)?,
                encode(input, Encoding::Routes)?,
                encode(input, Encoding::Prompt)?
            ]))
        }
        Some("reply") => {
            let text = request["text"].as_str().ok_or("BAD_REPLY")?;
            let changes: Vec<String> =
                serde_json::from_value(request["changes"].clone()).map_err(|_| "BAD_PICK")?;
            let result = replies::parse(text, &changes)
                .map(|v| json!(v))
                .unwrap_or_else(|e| json!(e));
            Ok(json!([result, replies::correction(text)]))
        }
        Some("claim") => {
            let mut db = Connection::open_with_flags(
                "fixture.sqlite",
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .map_err(|_| "OPEN_FAILED")?;
            db.execute_batch(
                "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL",
            )
            .map_err(|_| "CONFIG_FAILED")?;
            gex_storage::claim(
                &mut db,
                "offline/rust-compat",
                request["routes"].as_str().ok_or("NO_ROUTES")?,
                request["task"].as_str().ok_or("NO_TASK")?,
                request["now"].as_i64().ok_or("NO_TIME")?,
                60,
            )
        }
        _ => Err("UNKNOWN_ACTION".into()),
    }
}

fn main() {
    let input: Value = serde_json::from_reader(std::io::stdin().lock()).expect("test input");
    match run(&input) {
        Ok(result) => println!("{result}"),
        Err(code) => {
            eprintln!("{code}");
            std::process::exit(1);
        }
    }
}
