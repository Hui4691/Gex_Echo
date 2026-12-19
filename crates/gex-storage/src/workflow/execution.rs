use super::*;

fn required(v: &Value, key: &str) -> Checked<()> {
    let value = &v[key];
    ensure(
        text(value).is_ok()
            || key == "plan" && value.as_array().is_some_and(|a| !a.is_empty())
            || key == "check_evidence" && value.as_object().is_some_and(|o| !o.is_empty()),
        "MISSING_EVIDENCE",
    )
}

impl Workflow {
    /// Internal issuance. Never forward the lease, source key or task ledger to a model.
    pub fn issue(&self, task: &str, now: i64, ttl: i64) -> Checked<Value> {
        self.write(|| self.issue_inner(task, now, ttl))
    }
    pub(super) fn issue_inner(&self, task: &str, now: i64, ttl: i64) -> Checked<Value> {
        let deadline = now
            .checked_add(ttl)
            .filter(|&d| d > now)
            .ok_or(Failure("BAD_TTL"))?;
        let a = self.active(task)?;
        let phase = Phase::for_state(&a.state).ok_or(Failure("NO_ACTION"))?;
        let lease = crate::lease::claim_in(&self.db, &self.fingerprint, task, now, deadline)?;
        if phase == Phase::Work && lease["fence"] == 1 {
            self.db.execute(
                "INSERT INTO projection(task,gen,k,version)
                     SELECT ?,?,k,max(version) FROM published_memory GROUP BY k",
                params![task, a.generation],
            )?;
        }
        let mut view = phase.view(&a.body);
        let amendment = self.retained(task, a.gate, phase)?;
        if !amendment.is_null() {
            view["amendment"] = amendment;
        }
        Ok(json!({"lease":lease,"view":view,"gate":a.gate,"source":self.version(task)?}))
    }
    pub(super) fn live(&self, lease: &Value, now: i64) -> Checked<(Attempt, Phase)> {
        let task = text(&lease["task"])?;
        let a = self.active(task)?;
        ensure(
            portfolio::check_dispatch(&self.db, task, a.gate)? == lease["joint"],
            "STALE_PAIR",
        )?;
        ensure(lease["routes_hash"] == self.fingerprint, "ROUTES_CHANGED")?;
        let phase = Phase::for_state(&a.state).ok_or(Failure("STALE"))?;
        ensure(
            lease["gen"] == a.generation
                && lease["context"] == a.seal
                && lease["phase"] == phase.id(),
            "STALE",
        )?;
        let fence = lease["fence"].as_i64().ok_or(Failure("EXPIRED"))?;
        let active: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM job WHERE task=? AND gen=? AND phase=?
            AND fence=? AND status='OPEN' AND deadline>?)",
            params![task, a.generation, phase.id(), fence, now],
            |r| r.get(0),
        )?;
        ensure(active, "EXPIRED")?;
        Ok((a, phase))
    }
    pub fn renew(&self, lease: &Value, now: i64, ttl: i64) -> Checked<()> {
        self.write(|| {
            let (a, phase) = self.live(lease, now)?;
            self.extend_deadline(lease, &a, phase, now, ttl)
        })
    }
    pub(super) fn extend_deadline(
        &self,
        lease: &Value,
        a: &Attempt,
        phase: Phase,
        now: i64,
        ttl: i64,
    ) -> Checked<()> {
        let deadline = now
            .checked_add(ttl)
            .filter(|&d| d > now)
            .ok_or(Failure("BAD_TTL"))?;
        self.db.execute(
            "UPDATE job SET deadline=max(deadline,?) WHERE task=? AND gen=? AND phase=?",
            params![deadline, text(&lease["task"])?, a.generation, phase.id()],
        )?;
        Ok(())
    }
    /// This accepts host-verified, normalized results. It is not a model or channel endpoint.
    /// Artifacts, receipt, task state, event and outbox commit in one SQLite transaction.
    pub fn complete(
        &self,
        lease: &Value,
        output: &Value,
        receipt: &Value,
        objects: &[Value],
        now: i64,
    ) -> Checked<String> {
        self.write(|| self.complete_inner(lease, output, receipt, objects, now))
    }
    pub(super) fn complete_inner(
        &self,
        lease: &Value,
        output: &Value,
        receipt: &Value,
        objects: &[Value],
        now: i64,
    ) -> Checked<String> {
        let task = text(&lease["task"])?;
        let phase = text(&lease["phase"])?;
        let (role, key) = match phase {
            "W" => ("W", "worker"),
            "R1" | "R2" => ("R", "reviewer"),
            _ => return Err(Failure("BAD_RECEIPT")),
        };
        let binding = hash(&json!([SCOPE, lease, output]))?;
        ensure(
            receipt["verified"] == true
                && lease["routes_hash"] == self.fingerprint
                && receipt["routes_hash"] == self.fingerprint
                && receipt["binding"] == binding
                && receipt["route"] == json!([role, self.routes[key]["harness"]])
                && text(&receipt["trace"]).is_ok(),
            "BAD_RECEIPT",
        )?;
        let result = hash(receipt)?;
        let generation = lease["gen"].as_i64().ok_or(CHANGED)?;
        let fence = lease["fence"].as_i64().ok_or(CHANGED)?;
        let prior: Option<String> = self
            .db
            .query_row(
                "SELECT result FROM job WHERE task=? AND gen=? AND phase=?
                 AND status='DONE' AND fence=?",
                params![task, generation, phase, fence],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = prior {
            ensure(old == result, "CONFLICT")?;
            return Ok(binding);
        }
        let (mut a, stage) = self.live(lease, now)?;
        for item in objects {
            store(&self.db, item)?;
        }
        let trace = object(&self.db, text(&output["evidence"])?)?;
        ensure(
            receipt["trace"] == hash(&trace)?
                && trace["source"] == self.version(task)?
                && trace["phase"] == phase
                && trace["harness"] == self.routes[key]["harness"]
                && (self.scope.starts_with("offline/") || trace["fixture_only"] != true),
            "BAD_RECEIPT",
        )?;
        self.db.execute(
            "UPDATE job SET status='DONE',result=? WHERE task=? AND gen=? AND phase=?",
            params![result, task, generation, phase],
        )?;
        if let Some(seals) = lease.get("joint") {
            a.body["joint"] = seals.clone();
        }
        a.body[phase] = output.clone();
        a.body[format!("proof_{phase}")] = receipt.clone();
        self.accept(task, a, stage, output)?;
        self.event(task, now, phase)?;
        Ok(binding)
    }
    fn accept(&self, task: &str, mut a: Attempt, phase: Phase, out: &Value) -> Checked<()> {
        match out["verdict"].as_str() {
            Some("NEEDS_INPUT") => {
                required(out, "question")?;
                if let Some(target) = out.get("reopen_gate") {
                    ensure(
                        a.v2()
                            && target
                                .as_u64()
                                .is_some_and(|g| g > 0 && g < u64::from(a.gate)),
                        "BAD_GATE",
                    )?;
                }
                return self.update(task, &a, "NEEDS_INPUT");
            }
            Some("ARBITRATION") if a.v2() && a.gate <= 2 && phase == Phase::Review => {
                required(out, "reason")?;
                required(&out["basis"], "version")?;
                a.body["feedback"] = out["reason"].clone();
                return self.update(task, &a, "ARBITRATION");
            }
            Some("REVISE") => return self.revise(task, a, text(&out["reason"])?),
            Some("PASS") => {}
            _ => return Err(Failure("BAD_VERDICT")),
        }
        if a.v2()
            && a.gate == 1
            && let Some(reason) = gex_core::workflow::rework_reason(phase, &a.body, out)
        {
            return self.revise(task, a, reason);
        }
        match phase {
            Phase::Work => {
                required(out, "report")?;
                required(out, "check_evidence")?;
                ensure(out["machine"] == "PASS", "CHECK_FAILED")?;
                let candidate = object(&self.db, text(&out["candidate"])?)?;
                self.check_amendment(task, a.gate, &candidate, &out["changes"])?;
                let changes = out["changes"].as_object().ok_or(Failure("BAD_CHANGE"))?;
                ensure(
                    changes
                        .iter()
                        .all(|(k, v)| !k.trim().is_empty() && text(v).is_ok()),
                    "BAD_CHANGE",
                )?;
                let base = self.base(task, &a)?;
                ensure(
                    out.get("memory_base").is_none_or(|v| *v == base),
                    "MEMORY_CONFLICT",
                )?;
                a.body["base"] = base;
                self.update(task, &a, "PLAN")
            }
            Phase::Plan => {
                required(out, "plan")?;
                self.update(task, &a, "REVIEW")
            }
            Phase::Review => {
                required(out, "report")?;
                ensure(
                    out["blockers"] == json!([]) && out["machine"] == "PASS",
                    "OPEN_BLOCKER",
                )?;
                required(out, "check_evidence")?;
                let changes = a.body["W"]["changes"].as_object().ok_or(CHANGED)?;
                if a.v2() || !changes.is_empty() {
                    let checks = out["decision_checks"]
                        .as_object()
                        .ok_or(Failure("UNCHECKED_DECISION"))?;
                    ensure(
                        checks.len() == changes.len()
                            && changes.iter().all(|(k, v)| {
                                checks.get(k).and_then(Value::as_str).is_some_and(|s| {
                                    !s.trim().is_empty()
                                        && Some(s.trim()) != v.as_str().map(str::trim)
                                })
                            }),
                        "UNCHECKED_DECISION",
                    )?;
                }
                self.route_review(task, a)
            }
        }
    }
}
