//! Replay a frozen candidate through the bundled offline Ego driver.
//! The candidate is data. Neither its HTML nor its selectors are executable Node code.
use super::*;
use gex_core::checks::{preview, text};
use gex_platform::decode;
use std::sync::LazyLock;

mod draft;
pub use draft::{DraftCheck, draft};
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
            concat!(include_str!("preview.rs"), include_str!("preview/draft.rs")),
            include_str!("../../gex-core/src/checks/preview.rs")
        )
        .as_bytes(),
    )
});

pub struct Capture {
    pub actual: Value,
    pub files: Value,
    pub screen: Vec<u8>,
    pub layout: Value,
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
    check(version.as_str() == Some(VERSION.as_str()) && ctx["gate"] == 3 && ctx["phase"] == "R2")?;
    observe(ctx, version, cancel, "preview.verify@1")
}

fn observe(ctx: &Value, version: &Value, cancel: &AtomicBool, operation: &str) -> Result<Capture> {
    let build = || {
        let files = &ctx["candidate"]["files"];
        let actions = preview::actions(files)?;
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| INVALID)?;
        let binding = json!({"operation":operation,"version":version,
            "candidate":hash(&ctx["candidate"])?,"plan":hash(&ctx["plan"])?,"challenge":sha256(&random)});
        let input = json!({"html":text(&files["prototype.html"])?,"actions":actions,"binding":binding,"measures":ctx["invariants"]});
        let (record, screen) = run(&input, cancel)?;
        protocol::manifest(&[&screen], false)?;
        let bytes = wire(&record)?;
        check(bytes.len() <= 1 << 20 && record["binding"] == binding)?;
        let network = record["network"].as_array().ok_or(INVALID)?;
        let clicks = record["clicks"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or(INVALID)?;
        let mut actual = json!({"digest":binding["candidate"],"plan":binding["plan"],"screenshot":sha256(&screen),
             "trace":sha256(bytes.as_bytes()),"external_requests":network.len(),"clicks":clicks,
             "before":clicks[0]["before"],"after":clicks[clicks.len()-1]["after"]});
        if ctx.get("invariants").is_some() {
            actual["observed"] = record["observed"].clone();
        }
        let files = json!({"trace":STANDARD.encode(bytes),"screenshot":STANDARD.encode(&screen)});
        let mut proof = json!({"binding":version,"version":version,"capture":hash(&files)?,
            "trace":actual["trace"],"observation":hash(&actual)?});
        if operation == "preview.draft@1" {
            proof["diagnostics"] = record["diagnostics"].clone();
        }
        let layout = &record["layout"];
        for stage in ["initial", "terminal", "narrow"] {
            check(layout[stage]["width"].as_u64().is_some_and(|v| v > 0))?;
        }
        Ok(Capture {
            layout: layout.clone(),
            actual,
            files,
            screen,
            proof,
        })
    };
    build().map_err(|e| if e == "INTERRUPTED" { e } else { INVALID })
}

#[cfg(test)]
mod extended_tests {
    use super::*;
    #[test]
    fn offline_forms() {
        if env::var("PM_VERIFY_BROWSER").as_deref() != Ok("1") {
            return;
        }
        let html = r##"<html><body><style>@media(max-width:780px){body{min-width:1100px}}</style>
            <svg width="160" height="32"><text x="0" y="20">Location</text><text x="2" y="20">Label</text></svg>
            <a href="#gone">broken</a><input aria-label="Query" data-pm="q" data-pm-value="实际输入">
            <button data-pm="tip">Tip</button><input type="file" data-pm="upload" aria-label="Upload">
            <output>start</output>
            <script>
            const out=document.querySelector('output'),q=document.querySelector('input')
            q.onkeydown=e=>out.innerText=e.key+q.value
            document.querySelector('button').onmouseenter=()=>out.innerText='Help'
            document.querySelector('[type=file]').onchange=async e=>{const f=e.target.files[0];const image=await createImageBitmap(f);out.innerText=f.name+' '+image.width}
            </script></body></html>"##;
        let mut ctx = json!({"gate":3,"phase":"R2","plan":[],"preview_profile":"click-path-v1","candidate":{"files":{"prototype.html":html,"controls.md":"fields","map.md":"S1: fill@q enter@q escape@q hover@tip file@upload\nS2: fill@q"}}});
        let capture = capture(&ctx, &json!(*VERSION), &AtomicBool::new(false)).unwrap();
        for stage in ["initial", "terminal", "narrow"] {
            assert_eq!(capture.layout[stage]["overlaps"], 1);
            assert_eq!(capture.layout[stage]["broken"], 1);
        }
        assert!(capture.layout["narrow"]["width"].as_u64().unwrap() <= 768);
        assert!(capture.layout["narrow"]["overflow"].as_u64().unwrap() > 250);
        let trace: Value = serde_json::from_slice(
            &STANDARD
                .decode(capture.files["trace"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(trace["layout"], capture.layout);
        ctx["interaction"] = capture.actual;
        let rows = &ctx["interaction"]["clicks"];
        for (i, needle) in [
            (1, "Enter实际输入"),
            (2, "Escape实际输入"),
            (3, "Help"),
            (4, "sample.png 32"),
        ] {
            assert!(
                rows[i]["after"]["text"]
                    .as_str()
                    .is_some_and(|s| s.contains(needle)),
                "{rows}"
            );
        }
        assert_eq!(rows[0]["before"], rows[5]["before"]);
        preview::interaction(&ctx).unwrap();
    }
}

#[cfg(test)]
#[test]
fn replay_detects_double_booking_despite_conflict_message() {
    if env::var("PM_VERIFY_BROWSER").as_deref() != Ok("1") {
        return;
    }
    for (count, shown, ok) in [(1, "", true), (2, "", false), (1, "hidden", false)] {
        let html = format!(
            r#"<html><body><button data-pm="open">选择</button><button data-pm="confirm">确认</button>
        <output>选择时段</output>有效预约 <span data-pm-result="I1" {shown}>0</span>
        <script>const out=document.querySelector('output'),orders=['A'];
        document.querySelector('[data-pm=open]').onclick=()=>out.innerText='确认申请';
        document.querySelector('[data-pm=confirm]').onclick=()=>{{
          if ({count}===2) orders.push('B');
          document.querySelector('span').innerText=String(orders.length);
          out.innerText='时段冲突，请改选';
        }}</script></body></html>"#
        );
        let mut ctx = json!({"gate":3,"phase":"R2","plan":[],"preview_profile":"click-path-v1",
            "invariants":{"I1":{"case":"S1","expected":1}},
            "candidate":{"files":{"prototype.html":html,"controls.md":"booking","map.md":"S1: open confirm"}}});
        let result = capture(&ctx, &json!(*VERSION), &AtomicBool::new(false)).unwrap();
        ctx["interaction"] = result.actual;
        assert!(
            ctx["interaction"]["after"]["text"]
                .as_str()
                .unwrap()
                .contains("时段冲突")
        );
        let expected = if ok {
            Ok(())
        } else {
            Err("INTERACTION_FAILED")
        };
        assert_eq!(preview::interaction(&ctx), expected);
        assert_eq!(
            ctx["interaction"]["observed"][0][1],
            if shown.is_empty() {
                json!(count.to_string())
            } else {
                Value::Null
            }
        );
    }
}
