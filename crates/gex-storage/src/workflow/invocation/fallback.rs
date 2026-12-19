//! Rehearse a veto in a private in-memory copy. No writes to the source ledger.
use super::*;
use gex_core::workflow::routing::{FastLab, Policy, State};
use rusqlite::backup::Backup;
use std::time::Duration;

pub(crate) struct Restart {
    task: String,
    version: String,
    generation: i64,
    reason: String,
    positions: BTreeMap<String, Vec<Value>>,
}

impl Workflow {
    /// Read actual same-role reopens from the replacement calls, never from
    /// the list of eligible positions. Return no role text or simulated signatures.
    pub fn restart_receipts(&self, actor: &str, task: &str) -> Checked<Value> {
        self.access(actor, task)?;
        let restart = self.restart.as_ref().ok_or(Failure("WRONG_DEPLOYMENT"))?;
        // A fresh review may already have returned this generation for repair.
        // Report only the generation that actually received the locations.
        ensure(
            task == restart.task && self.version(task)? == restart.version,
            "STALE",
        )?;
        let raw: String = self.db.query_row(
            "SELECT body FROM attempt WHERE task=? AND gen=? AND gate=1",
            params![task, restart.generation],
            |row| row.get(0),
        )?;
        let body = parse(&raw)?;
        let mut counts = json!({});
        for phase in ["W", "R1", "R2"] {
            if let Some(key) = body[phase]["evidence"].as_str() {
                let proof = object(&self.db, key)?;
                ensure(
                    proof["phase"] == phase && proof["source"] == restart.version,
                    "UNBOUND_SOURCE",
                )?;
                counts[phase] = json!(
                    proof["usage"]["reads"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|row| row["action"] == "REUSE" && row["gate"] == 1)
                        .count()
                );
            }
        }
        Ok(counts)
    }

    /// Verify the source, reapply the shadow transitions and invalidate the
    /// unsigned G1 in the copy. Never accept a new scope or approval here.
    pub fn standard_trial(
        &self,
        actor: &str,
        task: &str,
        policy: Policy,
        trial: &FastLab,
        now: i64,
    ) -> Checked<Self> {
        ensure(
            self.restart.is_none() && self.routes["transport"] == "paired-v1",
            "WRONG_DEPLOYMENT",
        )?;
        self.access(actor, task)?;
        let mut db = Connection::open_in_memory()?;
        Backup::new(&self.db, &mut db)?.run_to_completion(128, Duration::from_millis(1), None)?;
        let boot: String = db.query_row("SELECT boot FROM deployment", [], |r| r.get(0))?;
        let mut copy = Self::open(db, self.profile.clone(), self.routes.clone(), &boot)?;
        let basis = copy.reviewed_fast_lab(actor, task, policy)?;
        let lab = if copy.head(task)?.state == "FAST_RUN" {
            basis.resume_verified(trial.history(), trial.pin())
        } else {
            basis.restore(trial.history(), trial.pin())
        }
        .map_err(Failure)?;
        let last = lab.history().last().ok_or(CHANGED)?;
        ensure(
            lab.state() == State::Standard(1)
                && last.get("escalation").is_some()
                && !copy.amending(task)?,
            "FAST_ESCALATION_REQUIRED",
        )?;
        let reason = text(&last["escalation"])?.to_owned();
        let restart = copy.write(|| {
            let old = copy.fast_basis_attempt(task)?;
            let mut source = object(&copy.db, &copy.version(task)?)?;
            let mut positions = BTreeMap::new();
            // reviewed_fast_lab checked the invocation, role, generation and source.
            if source["library"].get("research").is_some()
                && source["library"]["frame_trial"] == false
            {
                for phase in ["W", "R1", "R2"] {
                    let proof = object(&copy.db, text(&old.body[phase]["evidence"])?)?;
                    let mut rows = vec![];
                    excerpts::collect(&proof, 1, &mut rows);
                    for r in &mut rows {
                        r["restart"] = json!(true);
                    }
                    positions.insert(phase.to_owned(), rows);
                }
            }
            source["require_all_gates"] = json!(true);
            source["review_count"] = json!(4);
            source["fast_restart_head"] = json!(lab.pin());
            source["fast_restart_history"] = json!(store(&copy.db, &json!(lab.history()))?);
            copy.db
                .execute("UPDATE review_path SET required=4 WHERE task=?", [task])?;
            copy.replace_input(task, 1, &source, now, false)?;
            let head = copy.head(task)?;
            ensure(
                head.state == "WORK"
                    && head.gate == 1
                    && head.generation > old.generation
                    && head.packet.is_none(),
                "BAD_CHAIN",
            )?;
            Ok(Restart {
                task: task.to_owned(),
                version: copy.version(task)?,
                generation: head.generation,
                reason,
                positions,
            })
        })?;
        copy.restart = Some(restart);
        Ok(copy)
    }
}

impl Restart {
    pub(super) fn project(
        &self,
        task: &str,
        head: &Attempt,
        issued: &Value,
        ctx: &mut Value,
    ) -> Checked<()> {
        ensure(
            task == self.task
                && head.gate == 1
                && head.generation == self.generation
                && issued["source"] == self.version,
            "STALE",
        )?;
        let phase = text(&issued["lease"]["phase"])?;
        if let Some(rows) = self.positions.get(phase).filter(|r| !r.is_empty()) {
            ctx["prior_excerpts"] = json!(rows);
        }
        if phase == "W" {
            ctx["fast_veto"] = json!(self.reason);
        }
        Ok(())
    }
}
