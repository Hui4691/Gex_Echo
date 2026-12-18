//! G1 experiment. The caller supplies a dedicated loopback gateway and runs in
//! a restricted network namespace. No credential or settings from the user profile.
use super::*;
use gex_platform::decode;
mod events;
mod tools;
pub use tools::{Handler, TOOLS};
mod gateway;
pub use gateway::gateway;
const BAD: &str = "PI_PROTOCOL";
const ID: &str = "PI_MODEL_MISMATCH";

#[derive(Clone)]
pub struct Route<'a> {
    pub binary: &'a Path,
    pub worker: &'a Path,
    pub endpoint: &'a Path,
    pub model: &'a str,
    pub family: &'a str,
    pub worker_family: &'a str,
    pub thinking: &'a str,
    pub timeout: Duration,
    pub images: bool,
}

impl Route<'_> {
    fn validate(&self) -> Result<()> {
        use std::os::unix::fs::FileTypeExt;
        if !self.endpoint.is_absolute()
            || !self
                .endpoint
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket())
        {
            return Err("PI_ENDPOINT");
        }
        if self.model.is_empty()
            || self.family.trim().is_empty()
            || self.worker_family.trim().is_empty()
            || self
                .family
                .trim()
                .eq_ignore_ascii_case(self.worker_family.trim())
            || !matches!(self.thinking, "off" | "low" | "medium" | "high" | "xhigh")
            || self.timeout.is_zero()
            || self.timeout > Duration::from_secs(300)
        {
            return Err(ID);
        }
        if !executable(self.binary) || !self.binary.is_absolute() {
            return Err("PI_BINARY");
        }
        if !executable(self.worker)
            || !self.worker.is_absolute()
            || self.binary.canonicalize().ok() == self.worker.canonicalize().ok()
        {
            return Err("WORKER_BINARY");
        }
        Ok(())
    }

    // Each run owns an isolated network namespace. Inside it
    // mount only one client profile, never the ledger, fixture, or sibling home.
    fn isolated(&self, root: &Path) -> Result<Command> {
        let mut command = Command::new("/usr/bin/bwrap");
        command
            .env_clear()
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
            .arg(self.binary)
            .args(["/opt/pi/pi", "--ro-bind"])
            .arg(self.binary.with_file_name("package.json"))
            .args(["/opt/pi/package.json", "--ro-bind"])
            .arg(self.endpoint)
            .args(["/endpoint", "--ro-bind"])
            .arg(std::env::current_exe().map_err(|_| BLOCKED)?)
            .args(["/trial", "--bind"])
            .arg(root)
            .args([
                "/agent",
                "--chdir",
                "/agent",
                "--setenv",
                "HOME",
                "/agent",
                "--setenv",
                "PI_CODING_AGENT_DIR",
                "/agent",
                "/trial",
                "gateway",
            ]);
        Ok(command)
    }
    pub fn probe(&self, cancel: &AtomicBool) -> Result<Value> {
        self.validate()?;
        let home = tempfile::tempdir().map_err(|_| BLOCKED)?;
        let version = transport(self.isolated(home.path())?.arg("--version"), b"", 5, cancel)?;
        if version.trim_ascii() != b"1.4.0" {
            return Err("PI_VERSION");
        }
        Ok(
            json!({"version":"1.4.0","model":self.model,"declared_family":self.family,
            "image_declared":self.images,"image_verified":false,"thinking":self.thinking,
            "endpoint":sha256(self.endpoint.as_os_str().as_encoded_bytes()),"timeout_ms":self.timeout.as_millis()}),
        )
    }

    pub fn run<'a>(
        &self,
        phase: &str,
        prompt: &str,
        binding: &str,
        cancel: &AtomicBool,
        dispatch: Option<(bool, &'a mut Handler<'a>)>,
    ) -> Result<Reply> {
        self.validate()?;
        check(
            matches!(phase, "R1" | "R2")
                && !prompt.is_empty()
                && prompt.len() <= 2097152
                && !binding.is_empty(),
        )?;
        let tmp = tempfile::tempdir().map_err(|_| BLOCKED)?;
        let work = tmp.path().join("work");
        directory(&work, true)?;
        let models = json!({"providers":{"gex":{"api":"openai-responses",
            "baseUrl":"http://127.0.0.1:17773/v1","apiKey":"GEX_LOCAL",
            "models":[{"id":self.model,"name":self.model,"input":["text"],"contextWindow":64000,"maxTokens":8192,"reasoning":self.thinking!="off"}]}}});
        create_once(
            &tmp.path().join("models.json"),
            models.to_string().as_bytes(),
        )?;
        let mut cmd = self.isolated(tmp.path())?;
        cmd.current_dir(&work)
            .env("GEX_LOCAL", "offline")
            .env("LANG", "C.UTF-8")
            .args([
                "--mode",
                "rpc",
                "--no-session",
                "--offline",
                "--no-skills",
                "--no-prompt-templates",
                "--no-context-files",
                "--no-approve",
                "--no-themes",
                "--no-extensions",
                "--provider",
                "gex",
                "--model",
                self.model,
                "--thinking",
                self.thinking,
            ]);
        let mut bridge = if let Some((stage, dispatch)) = dispatch {
            Some(tools::Bridge::start(
                tmp.path(),
                &mut cmd,
                dispatch,
                stage,
                phase,
            )?)
        } else {
            cmd.args(["--no-mcp", "--no-tools"]);
            None
        };
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|_| BLOCKED)?;
        let id = format!("{:032x}", u128::from_le_bytes(nonce));
        let request = format!("{}\n", json!({"id":id,"type":"prompt","message":prompt}));
        let mut session = events::Stream::new(&id, self);
        let started = Instant::now();
        process::stream(
            &mut cmd,
            request.as_bytes(),
            started + self.timeout,
            cancel,
            Some(&mut |line| {
                let event = decode(line)?;
                let settled = session.push(&event)?;
                if event["type"] == "tool_execution_start" {
                    session.expected = Some(bridge.as_mut().ok_or(BAD)?.exchange(
                        &event,
                        cancel,
                        started + self.timeout,
                    )?);
                }
                Ok(settled)
            }),
        )?;
        let (text, meter) = session.finish()?;
        let evidence = json!({"phase":phase,"binding":binding,"harness":"pi","run_id":id,
            "prompt_sha256":sha256(prompt.as_bytes()),"text_sha256":sha256(text.as_bytes()),
            "image_sha256":[],"elapsed_ms":started.elapsed().as_millis(),"meter":meter});
        Ok(Reply { text, evidence })
    }
}
