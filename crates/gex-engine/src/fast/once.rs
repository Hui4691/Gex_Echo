//! A private host journal for isolated fast steps. Never store it in a model sandbox.
use super::*;
use gex_platform::{create_once, local::owned, read_regular, replace_checked};
use std::path::Path;

const LIMIT: usize = 64 * 1024 * 1024;

impl Shadow<'_> {
    /// Use one stable, owner-only directory for all contenders. A pending call
    /// may already have reached the provider, so timeouts never release it.
    pub fn step_once(&mut self, dir: &Path) -> Result<State> {
        self.current()?;
        if self.lab.state() == State::F1Confirmation {
            return Err("CONFIRMATION_REQUIRED");
        }
        if self.attempted
            || !matches!(
                self.lab.state(),
                State::F2Plan | State::F2 | State::F2Review
            )
        {
            return Err("STALE");
        }
        owned(dir, true)?;
        let key = hash(&json!([
            "fast-step-v1",
            self.task,
            self.source_pin,
            self.lab.pin()
        ]))?;
        let path = dir.join(format!("step-{key}"));
        let pending = format!("pending-{key}");
        match create_once(&path, pending.as_bytes()) {
            Ok(()) => {
                let state = self.step()?;
                self.attempted = true;
                let result = json!({"key":key,"head":self.lab.pin(),"proof":self.runs.last(),
                    "answer":self.answers.last()});
                let bytes = serde_json::to_vec(&json!({"digest":hash(&result)?,"result":result}))
                    .map_err(|_| "INVALID_JSON")?;
                if bytes.len() > LIMIT {
                    return Err("FILE_SIZE");
                }
                replace_checked(&path, pending.as_bytes(), &bytes)?;
                self.attempted = !matches!(state, State::F2 | State::F2Review);
                Ok(state)
            }
            Err("ALREADY_EXISTS") => {
                let bytes = read_regular(&path, LIMIT, true)?;
                if bytes == pending.as_bytes() {
                    return Err("FAST_STEP_UNCERTAIN");
                }
                let envelope = decode(&bytes)?;
                let result = &envelope["result"];
                if result["key"] != key || hash(result)? != text(&envelope["digest"])? {
                    return Err("STALE");
                }
                self.attempted = true;
                self.advance(Some((&result["proof"], text(&result["answer"])?)))?;
                if result["head"] != self.lab.pin() {
                    return Err("STALE");
                }
                let state = self.lab.state();
                self.attempted = !matches!(state, State::F2 | State::F2Review);
                Ok(state)
            }
            Err(e) => Err(e),
        }
    }
}
