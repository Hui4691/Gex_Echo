//! Only invoke test clients under the temporary directory of the test.
use base64::{Engine, engine::general_purpose::STANDARD};
use gex_platform::Result;
use gex_runtime::{Client, active_routes, protocol};
use serde_json::{Value, json};
use std::{env, io, sync::atomic::AtomicBool, time::Duration};

#[cfg(feature = "pi-runtime")]
#[path = "../src/protocol/archive.rs"]
mod archive;
#[cfg(feature = "pi-runtime")]
#[path = "../src/protocol/frames.rs"]
mod frames;

fn run() -> Result<Value> {
    let input: Value = serde_json::from_reader(io::stdin()).map_err(|_| "BAD_INPUT")?;
    if let Some(raw) = input["raw"].as_str() {
        #[cfg(feature = "pi-runtime")]
        if input["harness"] == "archive-v1" {
            return Ok(json!(archive::review(&frames::rows(raw.as_bytes())?)?));
        }
        return Ok(json!(protocol::answer(
            raw.as_bytes(),
            input["harness"].as_str().ok_or("BAD_INPUT")?
        )?));
    }
    let cwd = env::current_dir().map_err(|_| "BAD_INPUT")?;
    if env::var_os("HOME").as_deref() != Some(cwd.as_os_str()) || !cwd.starts_with(env::temp_dir())
    {
        return Err("BAD_INPUT");
    }
    let mut routes = active_routes()?;
    let reviewer = if cfg!(feature = "pi-runtime") {
        "pi"
    } else {
        "claude"
    };
    for (key, name) in [("worker", "codex"), ("reviewer", reviewer)] {
        let path = cwd.join(name);
        if !path.is_file() || path.is_symlink() {
            return Err("BAD_INPUT");
        }
        routes[key]["binary"] = json!(path);
    }
    let cancel = AtomicBool::new(input["cancel"] == true);
    let client = Client {
        routes: &routes,
        isolated: input["isolated"] == true,
        cancel: &cancel,
    };
    let images = input["images"]
        .as_array()
        .ok_or("BAD_INPUT")?
        .iter()
        .map(|v| {
            STANDARD
                .decode(v.as_str().ok_or("BAD_INPUT")?)
                .map_err(|_| "BAD_INPUT")
        })
        .collect::<Result<Vec<_>>>()?;
    let refs: Vec<_> = images.iter().map(Vec::as_slice).collect();
    let result = client.run(
        input["phase"].as_str().ok_or("BAD_INPUT")?,
        input["prompt"].as_str().ok_or("BAD_INPUT")?,
        "offline",
        Duration::from_millis(input["timeout"].as_u64().unwrap_or(3000)),
        &refs,
    )?;
    Ok(json!({"text":result.text,"evidence":result.evidence}))
}

fn main() -> std::process::ExitCode {
    #[cfg(all(target_os = "linux", feature = "pi-runtime"))]
    if let Some(exit) = gex_runtime::pi::gateway_entry() {
        return exit;
    }
    match run() {
        Ok(value) => {
            println!("{value}");
            std::process::ExitCode::SUCCESS
        }
        Err(code) => {
            eprintln!("{code}");
            std::process::ExitCode::FAILURE
        }
    }
}
