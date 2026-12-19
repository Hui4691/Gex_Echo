//! Invoke one projected prompt in a fresh client session. Only the trusted
//! host supplies routes, credentials, media and the request binding.
mod meter;
#[cfg(all(feature = "pi-runtime", not(target_os = "linux")))]
compile_error!("pi-runtime requires Linux process isolation");
#[cfg(all(feature = "pi-runtime", target_os = "linux"))]
mod paired;
#[cfg(feature = "pi-runtime")]
pub use paired::{active_routes, doctor};
#[cfg(not(feature = "pi-runtime"))]
pub fn active_routes() -> Result<Value> {
    Ok(default_routes())
}
#[cfg(not(feature = "pi-runtime"))]
pub fn doctor() -> Result<Value> {
    Ok(probe())
}

#[cfg(target_os = "linux")]
pub mod pi;
pub mod preview;
mod process;
pub mod protocol;
use base64::{Engine, engine::general_purpose::STANDARD};
use gex_core::{Encoding, digest, encode, sha256};
#[cfg(not(feature = "pi-runtime"))]
use gex_platform::home;
use gex_platform::{Result, create_once, directory, read_regular};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env,
    path::Path,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
#[cfg(not(feature = "pi-runtime"))]
use std::{ffi::OsString, path::PathBuf};

const SYSTEM: &str = "Return only the requested JSON object. Do not invoke any tools.";
const BLOCKED: &str = "BLOCKED_RUNTIME";
fn check(condition: bool) -> Result<()> {
    if condition { Ok(()) } else { Err(BLOCKED) }
}

/// Run an installed transport client with the same OS process boundaries as a model client.
pub fn transport(
    cmd: &mut Command,
    payload: &[u8],
    timeout: u64,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    process::invoke(
        cmd,
        payload,
        Instant::now() + Duration::from_secs(timeout),
        cancel,
    )
}

#[cfg(not(feature = "pi-runtime"))]
pub fn default_routes() -> Value {
    json!({"worker":{"binary":"","harness":"codex"},"reviewer":{"binary":"","harness":"claude-code"}})
}

fn executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}
#[cfg(not(feature = "pi-runtime"))]
fn binary(route: &Value) -> Result<PathBuf> {
    let name = match route["harness"].as_str() {
        Some("codex") => "codex",
        Some("claude-code") => "claude",
        _ => return Err(BLOCKED),
    };
    let specified = Path::new(route["binary"].as_str().ok_or(BLOCKED)?);
    if !specified.as_os_str().is_empty() {
        check(specified.is_absolute() && executable(specified))?;
        return Ok(specified.into());
    }
    let name = format!("{name}{}", env::consts::EXE_SUFFIX);
    env::split_paths(&env::var_os("PATH").ok_or(BLOCKED)?)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(&name))
        .find(|p| executable(p))
        .ok_or(BLOCKED)
}
#[cfg(not(feature = "pi-runtime"))]
pub fn probe() -> Value {
    let routes = default_routes();
    json!({"codex":binary(&routes["worker"]).is_ok(),"claude":binary(&routes["reviewer"]).is_ok()})
}
pub struct Reply {
    pub text: String,
    pub evidence: Value,
}
pub struct Client<'a> {
    pub routes: &'a Value,
    pub isolated: bool,
    pub cancel: &'a AtomicBool,
}
impl Client<'_> {
    #[cfg(target_os = "linux")]
    pub fn run_snapshot<'h>(
        &self,
        phase: &str,
        prompt: &str,
        binding: &str,
        images: &[&[u8]],
        handler: &'h mut pi::Handler<'h>,
    ) -> Result<Reply> {
        #[cfg(feature = "pi-runtime")]
        {
            check(
                self.routes["transport"] == "paired-v1"
                    && self.routes[if phase == "W" { "worker" } else { "reviewer" }]["investigation"]
                        == "g1-mcp-v1"
                    && matches!(phase, "W" | "R1" | "R2"),
            )?;
            paired::run(
                self,
                phase,
                prompt,
                binding,
                Duration::from_secs(300),
                images,
                Some(handler),
            )
        }
        #[cfg(not(feature = "pi-runtime"))]
        {
            let _ = (phase, prompt, binding, images, handler);
            Err("PI_ROUTE_REQUIRED")
        }
    }
    pub fn run(
        &self,
        phase: &str,
        prompt: &str,
        binding: &str,
        timeout: Duration,
        images: &[&[u8]],
    ) -> Result<Reply> {
        check(
            !prompt.trim().is_empty()
                && prompt.len() <= 2 * 1024 * 1024
                && !binding.is_empty()
                && !timeout.is_zero(),
        )?;
        #[cfg(feature = "pi-runtime")]
        {
            if self.routes["transport"] != "paired-v1" {
                return Err("PI_ROUTE_REQUIRED");
            }
            paired::run(self, phase, prompt, binding, timeout, images, None)
        }
        #[cfg(not(feature = "pi-runtime"))]
        self.original(phase, prompt, binding, timeout, images)
    }
    #[cfg(not(feature = "pi-runtime"))]
    fn original(
        &self,
        phase: &str,
        prompt: &str,
        binding: &str,
        timeout: Duration,
        images: &[&[u8]],
    ) -> Result<Reply> {
        let deadline = Instant::now().checked_add(timeout).ok_or(BLOCKED)?;
        let hashes = protocol::manifest(images, phase == "R2")?;
        let (route, other) = match phase {
            "W" => ("worker", "reviewer"),
            "R1" | "R2" => ("reviewer", "worker"),
            _ => return Err(BLOCKED),
        };
        let route = &self.routes[route];
        let harness = route["harness"].as_str().ok_or(BLOCKED)?;
        #[cfg(target_os = "linux")]
        if harness == "pi" {
            check(
                self.isolated
                    && route["fixture"] == true
                    && other == "worker"
                    && self.routes[other]["harness"] == "codex",
            )?;
            // A single designated gate can be exercised against a metered
            // provider. The whole mixed run remains fixture-only.
            let selected = if let Some(target) = route.get("sample_gate") {
                let payload = gex_platform::decode(prompt.as_bytes())?;
                check(matches!(target.as_u64(), Some(2..=4)) && payload["gate"].is_number())?;
                payload["gate"] == *target && (phase == "R2" || route["fixed_plan"] != true)
            } else {
                false
            };
            let mut reviewer = pi::Route {
                binary: Path::new(route["binary"].as_str().ok_or(BLOCKED)?),
                worker: Path::new(self.routes["worker"]["binary"].as_str().ok_or(BLOCKED)?),
                endpoint: Path::new(route["socket"].as_str().ok_or(BLOCKED)?),
                model: "demo",
                family: "fixture",
                worker_family: "openai",
                images: true,
                thinking: "off",
                timeout: Duration::from_secs(20).min(timeout),
            };
            let capabilities = if selected {
                reviewer = reviewer.flash_sample();
                &route["sample_capabilities"]
            } else {
                &route["capabilities"]
            };
            check(reviewer.timeout <= timeout && reviewer.probe(self.cancel)? == *capabilities)?;
            let mut response =
                reviewer.run_media(phase, prompt, binding, self.cancel, None, images)?;
            response.evidence["fixture_only"] = json!(true);
            return Ok(response);
        }
        let exe = binary(route)?;
        check(self.routes[other]["harness"] != harness)?;
        if let Ok(second) = binary(&self.routes[other]) {
            check(
                second.canonicalize().map_err(|_| BLOCKED)?
                    != exe.canonicalize().map_err(|_| BLOCKED)?,
            )?;
        }
        #[cfg(target_os = "macos")]
        let temp_root = "/private/tmp";
        #[cfg(all(unix, not(target_os = "macos")))]
        let temp_root = "/tmp";
        #[cfg(unix)]
        let tmp = tempfile::Builder::new()
            .prefix("gex-cli-")
            .tempdir_in(temp_root)
            .map_err(|_| BLOCKED)?;
        #[cfg(not(unix))]
        let tmp = tempfile::tempdir().map_err(|_| BLOCKED)?;
        let work = tmp.path().join("work");
        directory(&work, true)?;
        let (vars, proof) = profile(tmp.path(), harness, self.isolated, prompt)?;
        let channel = Session {
            exe,
            work,
            vars,
            deadline,
            cancel: self.cancel,
        };
        let raw = if harness == "codex" {
            channel.codex(prompt, images)?
        } else {
            channel.claude(prompt, images)?
        };
        tmp.close().map_err(|_| BLOCKED)?;
        let (text, meter) = protocol::response(&raw, harness)?;
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| BLOCKED)?;
        let mut evidence = json!({"run_id":format!("{:032x}",u128::from_le_bytes(nonce)),
            "phase":phase,"binding":binding,"harness":harness,"prompt_sha256":sha256(prompt.as_bytes()),
            "text_sha256":sha256(text.as_bytes()),"image_sha256":hashes});
        if let Some(cost) = meter.get("cost_usd") {
            evidence["cost_usd"] = cost.clone();
        }
        evidence["meter"] = meter;
        if let Some(proof) = proof {
            evidence["isolation"] = proof;
        }
        Ok(Reply { text, evidence })
    }
}

#[cfg(not(feature = "pi-runtime"))]
type Environment = BTreeMap<String, OsString>;
#[cfg(not(feature = "pi-runtime"))]
fn profile(
    root: &Path,
    harness: &str,
    isolated: bool,
    prompt: &str,
) -> Result<(Environment, Option<Value>)> {
    let codex = harness == "codex";
    let (variable, folder, filename, tokens, endpoint): (_, _, _, &[&str], _) = if codex {
        (
            "CODEX_HOME",
            ".codex",
            "auth.json",
            &["CODEX_API_KEY", "OPENAI_API_KEY"],
            "OPENAI_BASE_URL",
        )
    } else {
        (
            "CLAUDE_CONFIG_DIR",
            ".claude",
            ".credentials.json",
            &[
                "CLAUDE_CODE_OAUTH_TOKEN",
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
            ],
            "ANTHROPIC_BASE_URL",
        )
    };
    let source = env::var_os(variable)
        .map(PathBuf::from)
        .unwrap_or(home()?.join(folder));
    check(source.is_absolute())?;
    let mut vars = Environment::new();
    if !isolated {
        for (k, v) in env::vars_os() {
            let Ok(key) = k.into_string() else { continue };
            if matches!(key.as_str(), "PWD" | "OLDPWD" | "CLAUDECODE")
                || [
                    "CODEX_APP_",
                    "CODEX_THREAD_",
                    "CODEX_SESSION_",
                    "CODEX_SAGE_",
                    "CODEX_TOOL_",
                    "CODEX_MCP_",
                    "CODEX_INTERNAL_",
                    "CLAUDE_CODE_SESSION",
                    "CLAUDE_CODE_REMOTE",
                    "MCP_",
                    "MAGPIE_",
                    "HERDR_",
                    "ALMA_",
                ]
                .iter()
                .any(|s| key.starts_with(s))
                || (codex && (key.starts_with("ANTHROPIC_") || key.starts_with("CLAUDE_")))
                || (!codex && (key.starts_with("OPENAI_") || key.starts_with("CODEX_")))
            {
                continue;
            }
            vars.insert(key, v);
        }
        if codex {
            let config = root.join(".codex");
            directory(&config, true)?;
            for name in ["config.toml", "auth.json"] {
                let file = source.join(name);
                if file.is_file() {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&file, config.join(name)).map_err(|_| BLOCKED)?;
                    #[cfg(windows)]
                    create_once(
                        &config.join(name),
                        &read_regular(&file, 4 * 1024 * 1024, name == "auth.json")?,
                    )?;
                    #[cfg(not(any(unix, windows)))]
                    return Err("UNSUPPORTED_PLATFORM");
                }
            }
            vars.insert("HOME".into(), root.into());
            vars.insert("CODEX_HOME".into(), config.into());
            vars.insert("XDG_CONFIG_HOME".into(), root.into());
            #[cfg(windows)]
            vars.insert("USERPROFILE".into(), root.into());
        }
        return Ok((vars, None));
    }
    for (key, value) in [
        ("PATH", "/bin:/usr/bin"),
        ("LANG", "C.UTF-8"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ] {
        vars.insert(key.into(), value.into());
    }
    vars.insert("GIT_CEILING_DIRECTORIES".into(), root.into());
    #[cfg(windows)]
    {
        let system = PathBuf::from(env::var_os("SystemRoot").ok_or(BLOCKED)?);
        check(system.is_absolute())?;
        vars.insert("SystemRoot".into(), system.clone().into());
        vars.insert("PATH".into(), system.join("System32").into());
        vars.insert("GIT_CONFIG_GLOBAL".into(), "NUL".into());
        vars.insert("USERPROFILE".into(), root.join("home").into());
        vars.insert("TEMP".into(), root.join("tmp").into());
        vars.insert("TMP".into(), root.join("tmp").into());
    }
    for (key, dir) in [
        ("HOME", "home"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_CACHE_HOME", "cache"),
        ("XDG_DATA_HOME", "data"),
        ("XDG_STATE_HOME", "state"),
        ("TMPDIR", "tmp"),
    ] {
        let path = root.join(dir);
        directory(&path, true)?;
        vars.insert(key.into(), path.into());
    }
    let profile = root.join("home").join(folder);
    directory(&profile, true)?;
    vars.insert(variable.into(), profile.as_os_str().to_owned());
    if let Some((key, value)) = tokens
        .iter()
        .find_map(|k| env::var_os(k).filter(|s| !s.is_empty()).map(|v| (*k, v)))
    {
        vars.insert(key.into(), value);
        if let Some(value) = env::var_os(endpoint).filter(|v| !v.is_empty()) {
            vars.insert(endpoint.into(), value);
        }
    } else if source.join(filename).is_file() {
        let bytes =
            read_regular(&source.join(filename), 1024 * 1024, false).map_err(|_| BLOCKED)?;
        create_once(&profile.join(filename), &bytes).map_err(|_| BLOCKED)?;
    }
    let proof = json!({"home":sha256(root.join("home").as_os_str().as_encoded_bytes()),"isolated":true,"loaded":null,
        "evidence":digest(&json!([harness,vars.keys().collect::<Vec<_>>(),sha256(root.join("work").as_os_str().as_encoded_bytes()),sha256(prompt.as_bytes())])).map_err(|_|BLOCKED)?});
    Ok((vars, Some(proof)))
}

#[cfg(not(feature = "pi-runtime"))]
struct Session<'a> {
    exe: PathBuf,
    work: PathBuf,
    vars: Environment,
    deadline: Instant,
    cancel: &'a AtomicBool,
}
#[cfg(not(feature = "pi-runtime"))]
impl Session<'_> {
    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.env_clear()
            .envs(&self.vars)
            .current_dir(&self.work)
            .args(args);
        cmd
    }
    fn call(&self, cmd: &mut Command, payload: &[u8]) -> Result<Vec<u8>> {
        process::invoke(cmd, payload, self.deadline, self.cancel)
    }
    fn active(&self, options: &[String]) -> Result<Vec<String>> {
        let raw = self.call(self.command(&["mcp", "list"]).args(options), b"")?;
        let mut names = vec![];
        for line in std::str::from_utf8(&raw).map_err(|_| BLOCKED)?.lines() {
            let parts: Vec<_> = line.split_whitespace().collect();
            if parts.contains(&"enabled") {
                check(
                    parts[0]
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_')),
                )?;
                names.push(parts[0].to_owned());
            }
        }
        Ok(names)
    }
    fn codex(&self, prompt: &str, images: &[&[u8]]) -> Result<Vec<u8>> {
        let mut options = vec![];
        for item in [
            "project_doc_max_bytes=0",
            &format!("developer_instructions=\"{SYSTEM}\""),
            "web_search=\"disabled\"",
            "notify=[]",
        ] {
            options.extend(["-c".to_owned(), item.into()]);
        }
        for feature in [
            "apps",
            "plugins",
            "hooks",
            "memories",
            "multi_agent",
            "multi_agent_v2",
            "shell_tool",
            "unified_exec",
            "shell_snapshot",
            "image_generation",
            "code_mode",
            "code_mode_host",
            "remote_plugin",
        ] {
            options.extend(["-c".to_owned(), format!("features.{feature}=false")]);
        }
        let names = self.active(&options)?;
        if !names.is_empty() {
            for name in names {
                options.extend(["-c".into(), format!("mcp_servers.{name}.enabled=false")]);
            }
            check(self.active(&options)?.is_empty())?;
        }
        let mut cmd = self.command(&[
            "exec",
            "--ephemeral",
            "--skip-git-repo-check",
            "--json",
            "--color",
            "never",
            "-s",
            "read-only",
        ]);
        cmd.args(&options);
        for (i, image) in images.iter().enumerate() {
            let path = self.work.join(format!("{}.png", i + 1));
            create_once(&path, image)?;
            cmd.arg("-i").arg(path);
        }
        self.call(cmd.arg("-"), prompt.as_bytes())
    }

    fn claude(&self, prompt: &str, images: &[&[u8]]) -> Result<Vec<u8>> {
        let mut cmd = self.command(&[
            "-p",
            "--safe-mode",
            "--setting-sources",
            "user",
            "--settings",
            r#"{"permissions":{"deny":["Read","Bash","WebFetch","WebSearch","Grep","Glob"]}}"#,
            "--disable-slash-commands",
            "--strict-mcp-config",
            "--mcp-config",
            r#"{"mcpServers":{}}"#,
            "--no-session-persistence",
            "--no-chrome",
            "--tools",
            "",
            "--max-turns",
            "1",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--system-prompt",
            SYSTEM,
        ]);
        let mut content:Vec<_>=images.iter().map(|img|json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":STANDARD.encode(img)}})).collect();
        content.push(json!({"type":"text","text":prompt}));
        let message = json!({"type":"user","message":{"role":"user","content":content}});
        let input = encode(&message, Encoding::Ledger).map_err(|_| BLOCKED)? + "\n";
        self.call(&mut cmd, input.as_bytes())
    }
}
