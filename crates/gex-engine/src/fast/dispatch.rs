//! Host-only policy decision. No route or filesystem arguments from model outputs.
use super::*;
use std::path::Path;

impl Engine<'_> {
    /// Return None for unchanged standard routing. Once a fast review has begun,
    /// a stop or a failure must be explicit and cannot silently fall through.
    pub fn dispatch_fast(
        &self,
        task: &str,
        rev: i64,
        policy: Policy,
        journal: &Path,
    ) -> Result<Option<Value>> {
        let actor = "local";
        let status = self.flow.status(actor, task).map_err(|e| e.code())?;
        if status["rev"] != rev {
            return Err("STALE");
        }
        match status["state"].as_str() {
            Some("FAST_RUN") if policy == Policy::Both => {}
            Some("FAST_RUN") => return Err("STALE"),
            Some("HUMAN" | "FAST_READY")
                if matches!(policy, Policy::FinalOnly | Policy::Both)
                    && status["gate"] == 1
                    && status["workflow"] == "v2"
                    && status["route_preview"]["route"]["track"] == "fast"
                    && status["require_all_gates"] != true
                    && status["trial_g2"] == false
                    && status.get("family").is_none() => {}
            _ => return Ok(None),
        }
        // Keep legacy projects on their existing policy. The caller is a
        // trusted host with an isolated client and an owner-only journal.
        let mut task_run = Shadow::with_policy(self, actor, task, policy)?;
        while matches!(
            task_run.lab.state(),
            State::F2Plan | State::F2 | State::F2Review
        ) {
            task_run.step_once(journal)?;
        }
        let result = match task_run.lab.state() {
            State::ScopeDecision => self
                .flow
                .hold_fast_scope(actor, task, rev, &task_run.lab, task_run.runs(), now()?)
                .map_err(|e| e.code())?,
            State::Standard(1) | State::F1Confirmation | State::F2Confirmation => {
                task_run.stage_owner(rev, now()?)?
            }
            _ => return Err("BAD_CHAIN"),
        };
        Ok(Some(result))
    }
}
