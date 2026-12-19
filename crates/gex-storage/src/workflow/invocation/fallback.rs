//! Share the same vetted G1 restart between in-memory rehearsal and durable escalation.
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

    fn restart_from_veto(
        &self,
        task: &str,
        lab: &FastLab,
        reason: String,
        now: i64,
    ) -> Checked<Restart> {
        let old = self.fast_basis_attempt(task)?;
        let mut source = object(&self.db, &self.version(task)?)?;
        let mut positions = BTreeMap::new();
        // reviewed_fast_lab checked the invocation, role, generation and source.
        if source["library"].get("research").is_some() && source["library"]["frame_trial"] == false
        {
            for phase in ["W", "R1", "R2"] {
                let proof = object(&self.db, text(&old.body[phase]["evidence"])?)?;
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
        source["fast_restart_history"] = json!(store(&self.db, &json!(lab.history()))?);
        self.db
            .execute("UPDATE review_path SET required=4 WHERE task=?", [task])?;
        self.replace_input(task, 1, &source, now, false)?;
        let head = self.head(task)?;
        ensure(
            head.state == "WORK"
                && head.gate == 1
                && head.generation > old.generation
                && head.packet.is_none(),
            "BAD_CHAIN",
        )?;
        Ok(Restart {
            task: task.to_owned(),
            version: self.version(task)?,
            generation: head.generation,
            reason,
            positions,
        })
    }

    /// A candidate can require a stricter review, never confer approval.
    pub fn escalate_fast(
        &self,
        actor: &str,
        task: &str,
        rev: i64,
        trial: &FastLab,
        runs: &[Value],
        now: i64,
    ) -> Checked<Value> {
        self.write(|| {
            self.access(actor, task)?;
            ensure(
                self.restart.is_none()
                    && self.routes["transport"] == "paired-v1"
                    && !self.amending(task)?,
                "STANDARD_REQUIRED",
            )?;
            ensure(self.status_inner(task)?["rev"] == rev, "STALE")?;
            let old = self.active(task)?;
            let policy = match old.state.as_str() {
                "HUMAN" | "FAST_READY" => Policy::FinalOnly,
                "FAST_RUN" => Policy::Both,
                _ => return Err(Failure("NOT_READY")),
            };
            let lab = self
                .fast_projection_inner(actor, task, policy, true)?
                .resume_verified(trial.history(), trial.pin())
                .map_err(Failure)?;
            let source = object(&self.db, &self.version(task)?)?;
            ensure(
                old.gate == 1
                    && old.packet.is_none()
                    && source.get("family").is_none()
                    && source.get("fast_restart_head").is_none()
                    && source["require_all_gates"] != true
                    && lab.state() == State::Standard(1)
                    && !runs.is_empty(),
                "FAST_ESCALATION_REQUIRED",
            )?;
            fast_owner::check_runs(task, lab.history(), runs, policy == Policy::FinalOnly)?;
            let reason = text(&lab.history().last().ok_or(CHANGED)?["escalation"])?.to_owned();
            let restart = self.restart_from_veto(task, &lab, reason, now)?;
            let record = json!({
                "task":task, "generation":restart.generation, "version":restart.version,
                "reason":restart.reason, "positions":restart.positions, "runs":runs,
                "final_only":policy==Policy::FinalOnly
            });
            let mut next = self.head(task)?;
            usage::fast::record(self, task, &mut next, runs)?;
            next.body["veto_archive"] = json!(store(&self.db, &record)?);
            self.reseal(task, &next, &next.state)?;
            self.status_inner(task)
        })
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
        let restart = copy.write(|| copy.restart_from_veto(task, &lab, reason, now))?;
        copy.restart = Some(restart);
        Ok(copy)
    }
}

impl Restart {
    pub(super) fn persisted(
        flow: &Workflow,
        task: &str,
        head: &Attempt,
        version: &str,
    ) -> Checked<Option<Self>> {
        if head.gate != 1 {
            return Ok(None);
        }
        let Some(key) = head.body.get("veto_archive") else {
            return Ok(None);
        };
        let v = object(&flow.db, text(key)?)?;
        ensure(
            v["task"] == task && v["generation"] == head.generation && v["version"] == version,
            "BAD_CHAIN",
        )?;
        Ok(Some(Self {
            task: task.to_owned(),
            version: version.to_owned(),
            generation: head.generation,
            reason: text(&v["reason"])?.to_owned(),
            positions: serde_json::from_value(v["positions"].clone()).map_err(|_| CHANGED)?,
        }))
    }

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
