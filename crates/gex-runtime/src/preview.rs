//! Replay a frozen candidate through the bundled offline Ego driver.
//! The candidate is data. Neither its HTML nor its selectors are executable Node code.
use super::*;
use gex_core::checks::{preview, text};
use gex_platform::decode;
use std::sync::LazyLock;

const INVALID: &str = "PREVIEW_UNAVAILABLE";
const DRIVER: &str = include_str!("../../../gex_echo/preview/generic.mjs");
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

#[cfg(target_os = "macos")]
fn ensure_ego_lite(cancel: &AtomicBool) -> Result<()> {
    // Query the bundle without activating a window or sending a reopen event.
    let mut status = Command::new("/usr/bin/osascript");
    status.args(["-l","JavaScript","-e",r#"ObjC.import('AppKit'); $.NSRunningApplication.runningApplicationsWithBundleIdentifier('com.citrolabs.ego.lite').count"#]);
    let count = process::invoke(
        &mut status,
        b"",
        Instant::now() + Duration::from_secs(8),
        cancel,
    )?;
    let n = std::str::from_utf8(&count)
        .map_err(|_| INVALID)?
        .trim()
        .parse::<usize>()
        .map_err(|_| INVALID)?;
    if n == 0 {
        let mut open = Command::new("/usr/bin/open");
        open.args([
            "-gj",
            "-b",
            "com.citrolabs.ego.lite",
            "--args",
            "--no-startup-window",
        ]);
        process::invoke(
            &mut open,
            b"",
            Instant::now() + Duration::from_secs(10),
            cancel,
        )?;
    }
    Ok(())
}

fn run(input: &Value, cancel: &AtomicBool) -> Result<(Value, Vec<u8>)> {
    let path = env::var_os("PATH").ok_or(INVALID)?;
    let exe = env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .flat_map(|p| {
            if cfg!(windows) {
                vec![p.join("ego-browser.exe"), p.join("ego-browser.cmd")]
            } else {
                vec![p.join("ego-browser")]
            }
        })
        .find(|p| executable(p))
        .ok_or(INVALID)?;
    let parent = env::temp_dir().canonicalize().map_err(|_| INVALID)?;
    let temp = tempfile::Builder::new()
        .prefix("gex-ui-")
        .tempdir_in(&parent)
        .map_err(|_| INVALID)?;
    let root = temp.path();
    let command = |option: &str, script: &str, timeout| {
        let mut cmd = Command::new(&exe);
        cmd.current_dir(root).arg(option);
        #[cfg(target_os = "macos")]
        cmd.env_clear()
            .env("PATH", &path)
            .env("HOME", home()?)
            .env("TMPDIR", &parent);
        #[cfg(not(target_os = "macos"))]
        cmd.env_clear()
            .env("PATH", &path)
            .env("HOME", root)
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("EGO_LINUX_TASK_SPACE_STORAGE", "isolated")
            .env("EGO_LINUX_HEADLESS", "1");
        #[cfg(windows)]
        cmd.env("SystemRoot", env::var_os("SystemRoot").ok_or(INVALID)?)
            .env("USERPROFILE", root)
            .env("APPDATA", root.join("roaming"))
            .env("LOCALAPPDATA", root.join("local"))
            .env("TEMP", root)
            .env("TMP", root);
        process::invoke(
            &mut cmd,
            script.as_bytes(),
            Instant::now() + Duration::from_secs(timeout),
            cancel,
        )
    };
    command("skill", "", 20)?;
    #[cfg(target_os = "macos")]
    ensure_ego_lite(cancel)?;
    create_once(&root.join("input.json"), wire(input)?.as_bytes())?;
    let challenge = text(&input["binding"]["challenge"])?;
    let driver = DRIVER.replace("产品原型主路径验证", &format!("Gex-{challenge}"));
    let source = format!("const dir={}\n{driver}\n{FINISH}", json!(root));
    let observe = || -> Result<(Value, Vec<u8>)> {
        command("nodejs", &source, 100)?;
        let mut report = decode(&read_regular(&root.join("report"), 1 << 20, false)?)?;
        let _space = report
            .as_object_mut()
            .and_then(|o| o.remove("space"))
            .and_then(|n| n.as_u64())
            .ok_or(INVALID)?;
        check(report["binding"] == input["binding"])?;
        let image = read_regular(&root.join("screen.png"), 1 << 20, false)?;
        Ok((report, image))
    };
    let result = observe();
    // Never stop a shared desktop host. The portable port uses unique profile roots.
    #[cfg(not(target_os = "macos"))]
    command("--stop", "", 20)?;
    result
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
