//! Replay a frozen candidate through the bundled offline Ego driver.
//! The candidate is data. Neither its HTML nor its selectors are executable Node code.
use super::*;
use gex_core::checks::{preview, text};
#[cfg(target_os = "linux")]
use gex_platform::decode;
use std::sync::LazyLock;

const INVALID: &str = "PREVIEW_UNAVAILABLE";
const DRIVER: &str = include_str!("../../../gex_echo/preview/generic.mjs");
#[cfg(target_os = "linux")]
const FINISH: &str = r#"
const spaces=await listTaskSpaces(), tabs=await task.tabs()
const {targetInfos}=await task.cdp('Target.getTargets')
const other=targetInfos.filter(t=>t.type==='page' && t.targetId!==tabs[0]?.targetId)
if (spaces.length!==1 || tabs.length!==1 || other.some(t=>t.url!=='about:blank'))
    throw Error('unexpected session')
await task.finish({keep:[]})
"#;
pub static VERSION: LazyLock<String> = LazyLock::new(|| {
    sha256(
        format!(
            "click-path-v1\n{DRIVER}\n{}\n{}",
            include_str!("preview.rs"),
            include_str!("../../gex-core/src/checks/preview.rs")
        )
        .as_bytes(),
    )
});

pub struct Capture {
    pub actual: Value,
    pub files: Value,
    pub screen: Vec<u8>,
    pub proof: Value,
}

fn hash(v: &Value) -> Result<String> {
    digest(v).map_err(|_| INVALID)
}
fn wire(v: &Value) -> Result<String> {
    encode(v, Encoding::Prompt).map_err(|_| INVALID)
}

#[cfg(target_os = "linux")]
fn run(input: &Value, cancel: &AtomicBool) -> Result<(Value, Vec<u8>)> {
    let path = env::var_os("PATH").ok_or(INVALID)?;
    let exe = env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("ego-browser"))
        .find(|p| executable(p))
        .ok_or(INVALID)?;
    let temp = tempfile::Builder::new()
        .prefix("gex-ui-")
        .tempdir_in("/tmp")
        .map_err(|_| INVALID)?;
    let root = temp.path();
    let command = |option: &str, script: &str, timeout| {
        let mut cmd = Command::new(&exe);
        cmd.current_dir(root)
            .env_clear()
            .env("PATH", &path)
            .env("HOME", root)
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("EGO_LINUX_TASK_SPACE_STORAGE", "isolated")
            .env("EGO_LINUX_HEADLESS", "1")
            .arg(option);
        process::invoke(
            &mut cmd,
            script.as_bytes(),
            Instant::now() + Duration::from_secs(timeout),
            cancel,
        )
    };
    command("skill", "", 20)?;
    create_once(&root.join("input.json"), wire(input)?.as_bytes())?;
    let source = format!("const dir={}\n{DRIVER}", json!(root));
    command("nodejs", &source, 100)?;
    let mut report = decode(&read_regular(&root.join("report"), 1 << 20, false)?)?;
    let space = report
        .as_object_mut()
        .and_then(|o| o.remove("space"))
        .and_then(|n| n.as_u64())
        .ok_or(INVALID)?;
    check(report["binding"] == input["binding"])?;
    let image = read_regular(&root.join("screen.png"), 1 << 20, false)?;
    command(
        "nodejs",
        &format!("const task=await taskSpace({space})\n{FINISH}"),
        20,
    )?;
    // This host belongs exclusively to the invocation's empty HOME and XDG roots.
    command("--stop", "", 20)?;
    Ok((report, image))
}

#[cfg(not(target_os = "linux"))]
fn run(_: &Value, _: &AtomicBool) -> Result<(Value, Vec<u8>)> {
    Err(INVALID)
}

pub fn capture(ctx: &Value, version: &Value, cancel: &AtomicBool) -> Result<Capture> {
    let build = || {
        check(
            version.as_str() == Some(VERSION.as_str()) && ctx["gate"] == 3 && ctx["phase"] == "R2",
        )?;
        let files = &ctx["candidate"]["files"];
        let actions = preview::actions(files)?;
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| INVALID)?;
        let binding = json!({"operation":"preview.verify@1","version":version,
            "candidate":hash(&ctx["candidate"])?,"plan":hash(&ctx["plan"])?,"challenge":sha256(&random)});
        let input =
            json!({"html":text(&files["prototype.html"])?,"actions":actions,"binding":binding});
        let (record, screen) = run(&input, cancel)?;
        protocol::manifest(&[&screen], false)?;
        let bytes = wire(&record)?;
        check(bytes.len() <= 1 << 20 && record["binding"] == binding)?;
        let network = record["network"].as_array().ok_or(INVALID)?;
        let clicks = record["clicks"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or(INVALID)?;
        let actual = json!({"digest":binding["candidate"],"plan":binding["plan"],"screenshot":sha256(&screen),
             "trace":sha256(bytes.as_bytes()),"external_requests":network.len(),"clicks":clicks,
             "before":clicks[0]["before"],"after":clicks[clicks.len()-1]["after"]});
        let files = json!({"trace":STANDARD.encode(bytes),"screenshot":STANDARD.encode(&screen)});
        let proof = json!({"binding":version,"version":version,"capture":hash(&files)?,
            "trace":actual["trace"],"observation":hash(&actual)?});
        Ok(Capture {
            actual,
            files,
            screen,
            proof,
        })
    };
    build().map_err(|e| if e == "INTERRUPTED" { e } else { INVALID })
}
