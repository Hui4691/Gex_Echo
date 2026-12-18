//! Offline comparison harness for structured evidence, without a model or ledger.
use gex_core::checks::{self, compose, preview};
use serde_json::{Value, json};
use std::io;

fn check(input: &Value) -> Result<Value, &'static str> {
    let ctx = &input["context"];
    let value = &input["data"];
    match input["action"].as_str() {
        Some("brief") => checks::brief(value),
        Some("plan") => checks::plan(value, ctx),
        Some("review") => checks::review(value, ctx),
        Some("analysis") => {
            checks::analysis_evidence(&ctx["candidate"]["files"], value)?;
            Ok(json!(true))
        }
        Some("candidate") => checks::candidate(value, ctx),
        Some("compose") => compose::compose(&ctx["prior"], value),
        Some("verify") => {
            compose::verify(&ctx["prior"], value)?;
            Ok(json!(true))
        }
        Some("interaction") => {
            preview::interaction(ctx)?;
            Ok(json!(true))
        }
        _ => Err("BAD_INPUT"),
    }
}
fn main() {
    let result = serde_json::from_reader(io::stdin())
        .map_err(|_| "BAD_INPUT")
        .and_then(|v| check(&v));
    match result {
        Ok(v) => println!("{v}"),
        Err(code) => {
            eprintln!("{code}");
            std::process::exit(1)
        }
    }
}
