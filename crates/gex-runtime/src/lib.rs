//! Invoke one projected prompt in a fresh client session. Only the trusted
//! host supplies routes, credentials, media and the request binding.
mod meter;
#[cfg(not(target_os = "linux"))]
compile_error!("pi-runtime requires Linux process isolation");
mod paired;
pub use paired::{active_routes, doctor};
#[cfg(target_os = "linux")]
pub mod pi;
pub mod preview;
mod process;
pub mod protocol;
use base64::{Engine, engine::general_purpose::STANDARD};
use gex_core::{Encoding, digest, encode, sha256};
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
pub struct Reply {
    pub text: String,
    pub evidence: Value,
}
pub struct Client<'a> {
    pub routes: &'a Value,
    pub isolated: bool,
    pub cancel: &'a AtomicBool,
}
pub const MAX_GATE_SECS: u64 = 900;
impl Client<'_> {
    pub fn gate_secs(&self, phase: &str) -> u64 {
        if matches!(phase, "R1" | "R2") {
            self.routes["reviewer"]["timeout_secs"]
                .as_u64()
                .unwrap_or(300)
                .min(MAX_GATE_SECS)
        } else {
            300
        }
    }
    #[cfg(target_os = "linux")]
    pub fn run_snapshot<'h>(
        &self,
        phase: &str,
        prompt: &str,
        binding: &str,
        images: &[&[u8]],
        handler: &'h mut pi::Handler<'h>,
    ) -> Result<Reply> {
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
            Duration::from_secs(self.gate_secs(phase)),
            images,
            Some(handler),
        )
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
        if self.routes["transport"] != "paired-v1" {
            return Err("PI_ROUTE_REQUIRED");
        }
        paired::run(self, phase, prompt, binding, timeout, images, None)
    }
}
