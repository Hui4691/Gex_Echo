//! Differential test fixture, not a model-facing protocol.
use gex_knowledge::disclosure::Scope;
use gex_platform::Result;
use serde_json::{Value, json};
use std::io::{self, Read};

fn run() -> Result<Value> {
    let mut bytes = Vec::new();
    io::stdin()
        .take(12 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| "BAD_INPUT")?;
    let input = gex_platform::decode(&bytes)?;
    let mut scope = Scope::new(&input["context"])?;
    let snapshot = |s: &Scope| json!({"payload":s.render(),"usage":s.usage(),"max":s.max_turns()});
    let mut history = vec![snapshot(&scope)];
    for action in input["turns"].as_array().ok_or("BAD_INPUT")? {
        let mut answer = action.get("finish").cloned();
        let error = if let Some(result) = &mut answer {
            scope.finish(result)
        } else {
            scope.expand(action)
        }
        .err();
        let mut entry = snapshot(&scope);
        entry["error"] = json!(error);
        entry["answer"] = json!(answer);
        history.push(entry);
    }
    Ok(json!(history))
}

fn main() {
    match run() {
        Ok(value) => println!("{value}"),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1)
        }
    }
}
