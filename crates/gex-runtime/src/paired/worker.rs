//! Same Responses transport as the review client, with a separate, pinned
//! endpoint and read-only scratch profile. Only explicit ChatGPT mode exposes a read-only Codex login file.
use super::*;
mod inquiry;

fn command(w: &Value, home: &Path, staged: bool) -> Result<Command> {
    let native = w["login"] == "chatgpt";
    let mut cmd = Command::new("/usr/bin/bwrap");
    cmd.env_clear()
        .args([
            "--die-with-parent",
            "--unshare-all",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--symlink",
            "usr/bin",
            "/bin",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
        ])
        .arg(path(&w["binary"])?)
        .args(["/opt/codex", "--ro-bind"])
        .arg(path(&w["socket"])?)
        .args(["/endpoint", "--ro-bind"])
        .arg(env::current_exe().map_err(|_| BLOCKED)?)
        .args(["/trial", "--bind"])
        .arg(home)
        .args([
            "/agent",
            "--chdir",
            "/tmp",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "CODEX_HOME",
            "/agent",
            "--setenv",
            "GEX_WORKER_GATEWAY",
            if native {
                "chatgpt"
            } else if staged {
                "snapshot"
            } else {
                "1"
            },
            "--setenv",
            "GEX_LOCAL",
            "offline",
            "--setenv",
            "LANG",
            "C.UTF-8",
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
        ]);
    if native {
        let auth = std::path::PathBuf::from(env::var_os("HOME").ok_or("WORKER_LOGIN")?)
            .join(".codex/auth.json");
        gex_platform::check_path(&auth).map_err(|_| "WORKER_LOGIN")?;
        use std::os::unix::fs::MetadataExt;
        let m = auth.symlink_metadata().map_err(|_| "WORKER_LOGIN")?;
        if !m.is_file() || m.uid() != rustix::process::getuid().as_raw() || m.mode() & 0o077 != 0 {
            return Err("WORKER_LOGIN");
        }
        cmd.arg("--ro-bind").arg(auth).args([
            "/agent/auth.json",
            "--ro-bind",
            "/etc/ssl/certs",
            "/etc/ssl/certs",
            "--setenv",
            "HTTPS_PROXY",
            "http://127.0.0.1:17773",
            "--setenv",
            "https_proxy",
            "http://127.0.0.1:17773",
        ]);
    }
    cmd.args(["/trial", "gateway"]);
    Ok(cmd)
}

pub(super) fn probe(w: &Value, cancel: &AtomicBool, deadline: Instant) -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|_| BLOCKED)?;
    let version = process::invoke(
        command(w, tmp.path(), false)?.arg("--version"),
        b"",
        deadline.min(Instant::now() + Duration::from_secs(6)),
        cancel,
    )?;
    if version.trim_ascii() != b"codex-cli 0.177.4" {
        return Err("WORKER_VERSION");
    }
    Ok(())
}

fn configure(w: &Value, root: &Path, staged: bool) -> Result<()> {
    let system = if staged {
        "Use only the five gex snapshot tools. Submit the payload via submit_gate and return only its receipt JSON. Do not use resource interfaces."
    } else {
        SYSTEM
    };
    let id = string(&w["model"])?;
    let effort = string(&w["thinking"])?;
    let catalog = json!({"models":[{
        "slug":id,"display_name":id,"base_instructions":system,"priority":0,"visibility":"list","supported_in_api":true,
        "shell_type":"shell_command","support_verbosity":true,
        "supported_reasoning_levels":(["low","medium","high","xhigh"].map(|level|json!({"effort":level,"description":level}))),
        "default_reasoning_level":effort,"experimental_supported_tools":[],
        "apply_patch_tool_type":null,"supports_search_tool":false,
        "input_modalities":["text","image"],"supports_parallel_tool_calls":false,
        "truncation_policy":{"mode":"tokens","limit":10000}
    }]});
    create_once(&root.join("catalog.json"), catalog.to_string().as_bytes())?;
    let mut config = format!(
        r#"model="{id}"
model_reasoning_effort="{effort}"
model_catalog_json="/agent/catalog.json"
model_provider="gex"
check_for_update_on_startup=false
developer_instructions="{system}"
project_doc_max_bytes=0
web_search="disabled"
approval_policy="never"
tools.experimental_request_user_input.enabled=false
sandbox_mode="read-only"
[model_providers.gex]
name="gex"
base_url="http://127.0.0.1:17773/v1"
wire_api="responses"
env_key="GEX_LOCAL"
supports_websockets=false
request_max_retries=0
stream_max_retries=0
[agents]
enabled=false
[features]
apps=false
plugins=false
hooks=false
memories=false
multi_agent_v2=false
shell_tool=false
unified_exec=false
shell_snapshot=false
image_generation=false
view_image=false
code_mode=false
code_mode_host=false
remote_plugin=false
tool_search=false
apply_patch_freeform=false
goals=false
"#
    );
    if w["login"] == "chatgpt" {
        let start = config.find("[model_providers.gex]").ok_or(BLOCKED)?;
        let end = config.find("[agents]").ok_or(BLOCKED)?;
        config.replace_range(start..end, "");
        config = config.replace(r#"model_provider="gex""#, r#"model_provider="openai""#);
    }
    if staged {
        config.push_str(inquiry::CONFIG);
    }
    create_once(&root.join("config.toml"), config.as_bytes())
}

pub(super) fn invoke<'h>(
    w: &Value,
    cancel: &AtomicBool,
    prompt: &str,
    binding: &str,
    deadline: Instant,
    images: &[&[u8]],
    handler: Option<&'h mut pi::Handler<'h>>,
) -> Result<Reply> {
    let hashes = protocol::manifest(images, false)?;
    let tmp = tempfile::tempdir().map_err(|_| BLOCKED)?;
    configure(w, tmp.path(), handler.is_some())?;
    let mut cmd = command(w, tmp.path(), handler.is_some())?;
    cmd.args([
        "exec",
        "--ephemeral",
        "--skip-git-repo-check",
        "--json",
        "--color",
        "never",
        "-s",
        "read-only",
    ]);
    for (i, image) in images.iter().enumerate() {
        let name = format!("{i}.png");
        create_once(&tmp.path().join(&name), image)?;
        cmd.arg("-i").arg(format!("/agent/{name}"));
    }
    let (text, meter) = if let Some(dispatch) = handler {
        let mut socket = pi::Bridge::listen(tmp.path(), dispatch)?;
        inquiry::run(
            cmd.arg("-"),
            prompt,
            deadline,
            cancel,
            &mut socket,
            tmp.path(),
        )?
    } else {
        let raw = process::invoke(cmd.arg("-"), prompt.as_bytes(), deadline, cancel)?;
        protocol::response(&raw, "codex")?
    };
    if !meter["uncached_input_tokens"].is_u64()
        || !meter["output_tokens"].is_u64()
        || !meter["model"].is_null() && meter["model"] != w["model"]
    {
        return Err("WORKER_RECEIPT");
    }
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| BLOCKED)?;
    let evidence = json!({"phase":"W","harness":"codex","binding":binding,"run_id":format!("{:032x}",u128::from_le_bytes(nonce)),
        "profile_sha256":sha256(tmp.path().as_os_str().as_encoded_bytes()),"prompt_sha256":sha256(prompt.as_bytes()),"text_sha256":sha256(text.as_bytes()),"image_sha256":hashes,"meter":meter});
    Ok(Reply { text, evidence })
}
