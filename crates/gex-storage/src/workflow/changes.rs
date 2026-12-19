use super::*;

impl Workflow {
    pub(super) fn replace(&self, task: &str, gate: u8, source: &Value, now: i64) -> Checked<()> {
        self.replace_input(task, gate, source, now, false)?;
        self.invalidate_dependents(now)
    }

    // Batch callers retire all approved scopes before walking indirect links.
    pub(super) fn replace_input(
        &self,
        task: &str,
        gate: u8,
        source: &Value,
        now: i64,
        wait_related: bool,
    ) -> Checked<()> {
        self.reset_input(task, gate, source, wait_related)?;
        self.event(
            task,
            now,
            if wait_related {
                "RELATED_REVIEW_HELD"
            } else {
                "INPUT_UPDATED"
            },
        )
    }

    /// Reset within the caller's write transaction. Emit only the final
    /// state to subscribers when the reset also opens a scope question.
    pub(super) fn reset_input(
        &self,
        task: &str,
        gate: u8,
        source: &Value,
        wait_related: bool,
    ) -> Checked<()> {
        let mut first = self.group_start(task, gate)?;
        if source["workflow"] == "v2"
            && self
                .path(task)?
                .is_some_and(|(_, required, _)| required == Reviews::Each)
            && let Some(staged) = self.pending(task)?.first()
            && staged.state == "BUNDLED"
        {
            first = first.min(staged.gate);
        }
        let version = store(&self.db, source)?;
        self.db.execute(
            "UPDATE task SET version=?,paused=? WHERE id=?",
            params![version, wait_related.then_some("WAIT_RELATED"), task],
        )?;
        self.reopen(task, first, &self.definition(&version)?, None)
    }

    pub(super) fn clarify(
        &self,
        task: &str,
        status: &Value,
        correction: Option<u8>,
        answer: &str,
        now: i64,
    ) -> Checked<()> {
        let current = status["gate"].as_u64().ok_or(CHANGED)? as u8;
        let announced = status["reopen_gate"].as_u64().map(|g| g as u8);
        let mut source = object(&self.db, text(&status["version"])?)?;
        let (gate, question) = if let Some(g) = correction.or(announced) {
            ensure(
                matches!(
                    status["state"].as_str(),
                    Some("HUMAN" | "NEEDS_INPUT" | "ARBITRATION")
                ) || (current == 1 && status["state"] == "APPROVED" && g == 1)
                    || (current == 3
                        && g == 2
                        && status["state"] == "WORK"
                        && source.get("family").is_some()),
                "NOT_READY",
            )?;
            ensure((1..=current).contains(&g), "BAD_GATE")?;
            let first = g.min(announced.unwrap_or(g));
            ensure(!self.amending(task)?, "FINISH_AMENDMENT_FIRST")?;
            source["revision"] = json!(true);
            self.db
                .execute("UPDATE review_path SET required=4 WHERE task=?", [task])?;
            let prior = status["question"].as_str().unwrap_or("");
            (
                first,
                format!("更正 G{first}，本次答复取代冲突的旧结论。{prior}"),
            )
        } else if status.get("scope_head").is_some() {
            // The question may contain a proposed design. Only the owner's
            // answer is an input to the fresh blind plan.
            ensure(
                current == 1
                    && status["state"] == "NEEDS_INPUT"
                    && status["scope_head"] == source["fast_restart_head"],
                "STALE",
            )?;
            (1, "本人明确的本次变更范围与边界".to_owned())
        } else if status["state"] == "DEFERRED" {
            (1, "恢复条件".to_owned())
        } else {
            ensure(status["state"] == "NEEDS_INPUT", "INPUT_NOT_REQUESTED")?;
            (current, text(&status["question"])?.to_owned())
        };
        let answer = answer.trim();
        ensure(!answer.is_empty(), "REASON_REQUIRED")?;
        if source.get("clarifications").is_none() {
            source["clarifications"] = json!([]);
        }
        source["clarifications"]
            .as_array_mut()
            .ok_or(CHANGED)?
            .push(json!({"question":question,"answer":answer}));
        self.replace(task, gate, &source, now)
    }
    pub(super) fn amending(&self, task: &str) -> Checked<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM amendment WHERE task=?)",
            [task],
            |r| r.get(0),
        )?)
    }
    // Reference the same published-memory view as Python, including retained baselines.
    pub(super) fn invalidate_dependents(&self, now: i64) -> Checked<()> {
        loop {
            let next:Option<(String,u8)>=self.db.query_row(
                "SELECT a.task,min(a.gate) FROM projection p JOIN attempt a ON p.task=a.task AND p.gen=a.gen
                 JOIN memory m ON p.version=m.version LEFT JOIN memory_carry c ON c.version=m.version
                 JOIN attempt parent ON m.task=parent.task AND coalesce(c.gen,m.gen)=parent.gen
                 LEFT JOIN retained_attempt r ON r.task=parent.task AND r.gen=parent.gen
                 LEFT JOIN retained_attempt baseline ON baseline.task=a.task AND baseline.gen=a.gen
                 LEFT JOIN memory_revocation revoked ON revoked.version=m.version
                 WHERE (a.valid=1 OR baseline.task IS NOT NULL) AND p.task<>m.task AND r.task IS NULL
                   AND (parent.valid=0 OR revoked.version IS NOT NULL)
                   AND NOT EXISTS(SELECT 1 FROM attempt h WHERE h.task=a.task AND h.head=1 AND h.state IN ('TRIAL_ENDED','CANCELLED'))
                 GROUP BY a.task ORDER BY a.task LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let Some((task, gate)) = next else {
                return Ok(());
            };
            ensure(!self.amending(&task)?, "AMENDMENT_ACTIVE")?;
            let a = self.head(&task)?;
            let definition = hash(&json!({"profile":self.pin,"snapshot":self.version(&task)?}))?;
            let input = hash(&json!([definition, "dependency", a.generation]))?;
            self.reopen(&task, gate, &input, None)?;
            self.db
                .execute("UPDATE task SET paused=NULL WHERE id=?", [&task])?;
            self.event(&task, now, "DEPENDENCY_REVOKED")?;
        }
    }
}
