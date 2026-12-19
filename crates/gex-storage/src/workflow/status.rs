use super::*;
use gex_core::workflow::routing::{FastLab, Policy, shadow};

impl Workflow {
    pub(super) fn version(&self, task: &str) -> Checked<String> {
        Ok(self
            .db
            .query_row("SELECT version FROM task WHERE id=?", [task], |r| r.get(0))?)
    }

    /// Rebuild a shadow route from a verified G1. Neither the caller nor the
    /// model can supply an alternative source list or change a live review.
    pub fn fast_lab(&self, actor: &str, task: &str, policy: Policy) -> Checked<FastLab> {
        self.fast_projection(actor, task, policy, false)
    }

    /// Shadow only. Inherit a verified, still-current G1 once, without
    /// accepting a replacement draft or generating a live confirmation.
    pub fn reviewed_fast_lab(&self, actor: &str, task: &str, policy: Policy) -> Checked<FastLab> {
        self.fast_projection(actor, task, policy, true)
    }

    // A bundled G1 remains eligible only until the very first G2 claim.
    // Never move the live head, reopen a job or manufacture an owner stop.
    pub(super) fn fast_basis_attempt(&self, task: &str) -> Checked<Attempt> {
        let head = self.head(task)?;
        if head.gate == 1
            && (matches!(head.state.as_str(), "HUMAN" | "FAST_READY")
                || head.body.get("fast_path").is_some())
        {
            return Ok(head);
        }
        ensure(
            head.gate == 2
                && head.state == "WORK"
                && head.retries == 0
                && self.routes["transport"] == "paired-v1"
                && !self.amending(task)?
                && self
                    .db
                    .prepare(
                        "SELECT 1 FROM job WHERE task=? AND gen=? AND phase='W'
                    AND status='OPEN' AND fence=0 AND deadline=0 AND result IS NULL",
                    )?
                    .exists(params![task, head.generation])?,
            "STANDARD_REQUIRED",
        )?;
        let first = self
            .pending(task)?
            .into_iter()
            .next()
            .ok_or(Failure("STANDARD_REQUIRED"))?;
        ensure(
            first.gate == 1
                && first.state == "BUNDLED"
                && first.packet.is_none()
                && head.generation == first.generation + 1
                && head.body["parents"] == json!([first.seal]),
            "STANDARD_REQUIRED",
        )?;
        Ok(first)
    }

    fn fast_projection(
        &self,
        actor: &str,
        task: &str,
        policy: Policy,
        inherit: bool,
    ) -> Checked<FastLab> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let lab = self.fast_projection_inner(actor, task, policy, inherit)?;
        tx.commit()?;
        Ok(lab)
    }

    // Called under a read snapshot or under the scope transition write lock.
    pub(super) fn fast_projection_inner(
        &self,
        actor: &str,
        task: &str,
        policy: Policy,
        inherit: bool,
    ) -> Checked<FastLab> {
        self.access(actor, task)?;
        let st = self.status_inner(task)?;
        let held = st.get("fast_head").is_some();
        let (_, standard, trial) = self.path(task)?.ok_or(Failure("STANDARD_REQUIRED"))?;
        ensure(
            !trial
                && ((held
                    && inherit
                    && policy
                        == (if st["fast_final_only"] == true {
                            Policy::FinalOnly
                        } else {
                            Policy::Both
                        })
                    && st["gate"] == 1)
                    || (st["gate"] == 1
                        && matches!(st["state"].as_str(), Some("HUMAN" | "FAST_READY"))
                        && st["route_preview"]["route"]["track"] == "fast")
                    || (st["gate"] == 2
                        && st["state"] == "WORK"
                        && standard != Reviews::Each
                        && self.routes["transport"] == "paired-v1")),
            "STANDARD_REQUIRED",
        )?;
        if let Some(mode) = st.get("fast_review") {
            ensure(
                matches!(
                    (mode.as_str(), policy),
                    (Some("both"), Policy::Both) | (Some("final"), Policy::FinalOnly)
                ),
                "BAD_REVIEW_POLICY",
            )?;
        }
        let head = self.fast_basis_attempt(task)?;
        let generation = head.generation;
        let decisions = if inherit {
            Some(self.decisions_for(task, &head)?)
        } else {
            None
        };
        let mut body = head.body;
        // Rebuild the original G1 basis before replay. F2 accounting is
        // sealed with the outcome, never part of the prior scope decision.
        let fields = body.as_object_mut().ok_or(CHANGED)?;
        fields.remove("fast_meter");
        let lane = fields.remove("fast_path");
        ensure(lane.is_some() == held, "BAD_CHAIN")?;
        let source = object(&self.db, &self.version(task)?)?;
        body["entries"] = source["entries"].clone();
        if held || st["gate"] == 2 {
            ensure(
                source["require_all_gates"] != true
                    && source.get("family").is_none()
                    && shadow(&body, policy)["route"]["track"] == "fast",
                "STANDARD_REQUIRED",
            )?;
        }
        for phase in ["W", "R1", "R2"] {
            let receipt = &body[format!("proof_{phase}")];
            let key = text(&body[phase]["evidence"])?;
            let proof = object(&self.db, key)?;
            let context = text(&proof["invocation"])?;
            let raw: String = self
                .db
                .query_row(
                    "SELECT i.manifest FROM invocation i JOIN job j USING(task,gen,phase,fence)
             WHERE i.task=? AND i.gen=? AND i.phase=? AND i.context=?
             AND j.status='DONE' AND j.result=?",
                    params![task, generation, phase, context, hash(receipt)?],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(Failure("UNBOUND_SOURCE"))?;
            let manifest = parse(&raw)?;
            let lease = &manifest["lease"];
            ensure(
                hash(&manifest)? == context
                    && manifest["source"] == st["version"]
                    && manifest["gate"] == 1
                    && lease["task"] == task
                    && lease["gen"] == generation
                    && lease["phase"] == phase
                    && proof["phase"] == phase
                    && proof["source"] == st["version"]
                    && receipt["verified"] == true
                    && receipt["trace"] == key
                    && receipt["binding"] == hash(&json!([SCOPE, lease, body[phase]]))?,
                "UNBOUND_SOURCE",
            )?;
            if phase == "W" {
                body["fast_basis"] = json!({"task":task,"source":st["version"],"generation":generation,
            "trace":key,"originals":proof["fast_originals"]});
            }
        }
        let lab = if let Some(decisions) = decisions {
            // Only the verified candidate can contribute rules. Never forward its files,
            // the reviewer's observations, role-specific reads or worker preferences.
            let candidate = object(&self.db, text(&body["W"]["candidate"])?)?;
            let mut reviewed = json!({"rules":candidate["rules"]});
            if let Some(rows) = source.get("clarifications") {
                let mut answers = vec![];
                for row in rows.as_array().ok_or(CHANGED)? {
                    answers.push(
                        json!({"question":text(&row["question"])?,"answer":text(&row["answer"])?}),
                    );
                }
                if !answers.is_empty() {
                    reviewed["clarifications"] = json!(answers)
                }
            }
            if decisions != json!({"project":{},"task":{}}) {
                reviewed["decisions"] = decisions;
            }
            body["fast_basis"]["reviewed"] = reviewed;
            FastLab::from_reviewed(&body, policy, standard)
        } else {
            FastLab::open(&body, policy, standard)
        }
        .map_err(Failure)?;
        if let Some(path) = lane {
            return self.fast_replay(task, generation, &path, lab);
        }
        Ok(lab)
    }

    pub fn status(&self, actor: &str, task: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        self.access(actor, task)?;
        validate(&tx)?;
        let result = self.status_inner(task)?;
        tx.commit()?;
        Ok(result)
    }

    pub(super) fn status_inner(&self, task: &str) -> Checked<Value> {
        let a = self.head(task)?;
        let (origin, version, paused): (String, String, Option<String>) = self.db.query_row(
            "SELECT origin,version,paused FROM task WHERE id=?",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let source = object(&self.db, &version)?;
        let source_ids: Vec<_> = source["entries"]
            .as_object()
            .ok_or(INVALID)?
            .keys()
            .collect();
        let (rev, detail): (i64, String) = self.db.query_row(
            "SELECT seq,detail FROM event WHERE task=? ORDER BY seq DESC LIMIT 1",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let state = paused.as_deref().unwrap_or(&a.state);
        let action = match state {
            "HUMAN" | "ARBITRATION" => "AWAIT_CHAT_REPLY",
            "NEEDS_INPUT" => "SUPPLY_INPUT",
            "DEFERRED" => "RESUME",
            "WAIT_RELATED" => "WAIT_FOR_FAMILY_APPROVAL",
            "CLOSED" => "READ_DELIVERY",
            "TRIAL_ENDED" => "END_TRIAL",
            s if Phase::for_state(s).is_some() => "WAIT",
            _ => "CHECK_RUNTIME",
        };
        let body = &a.body;
        let question = ["R2", "R1", "W"]
            .into_iter()
            .find_map(|p| body[p].get("question"));
        let mut result = json!({
            "task_id":task,"generation":a.generation,"gate":a.gate,"rev":rev,"deployment_scope":self.scope,
            "source_ids":source_ids,"state":state,"source":origin,"version":version,"revisions":a.retries,
            "question":question,"feedback":body["feedback"],"report":body["R2"]["report"],
            "changes":{},"decision_checks":null,"detail":paused.as_ref().map(|_|detail),
            "candidate":body["W"]["candidate"],"packet":a.packet,"action":action,"workflow":"v1"
        });
        if state=="APPROVED" && a.gate==1 && let Some(packet)=a.packet.as_deref()
            && self.db.prepare("SELECT 1 FROM challenge WHERE task=? AND gen=? AND packet=? AND reason LIKE 'split/1/%'")?.exists(params![task,a.generation,packet])? {
            result["action"]=json!("REVIEW_FAMILY");
            if let Some(summary)=self.signed_family(task,packet)?{
                result["family"]=summary;
                result["action"]=json!("READ_FAMILY_DELIVERY");
            }
        }
        if state == "CLOSED" {
            let delivery_rev: i64 = self.db.query_row(
                "SELECT min(seq) FROM event WHERE task=? AND gen=? AND state='CLOSED'",
                params![task, a.generation],
                |r| r.get(0),
            )?;
            result["delivery_rev"] = json!(delivery_rev);
        }
        if state == "HUMAN" {
            result["changes"] = body["W"]["changes"].clone();
            result["decision_checks"] = body["R2"]["decision_checks"].clone();
        }
        if let Some((_, required, trial)) = self.path(task)? {
            result["workflow"] = json!("v2");
            if state == "ARBITRATION"
                && let Some(options) = a.directions()
            {
                result["directions"] = options;
            }
            let policy = if source["require_all_gates"] == true {
                ensure(required == Reviews::Each, "BAD_REVIEW_POLICY")?;
                result["require_all_gates"] = json!(true);
                Policy::RequireAllGates
            } else {
                Policy::Legacy
            };
            result["review_count"] = json!(required.count());
            result["trial_g2"] = json!(trial);
            if matches!(state, "FAST_READY" | "FAST_RUN")
                && let Some(mode) = source.get("fast_review")
            {
                result["fast_review"] = mode.clone();
                result["action"] = json!("RUN_FAST");
            }
            result["review_gates"] = json!([]);
            result["risk"] = body["review"].clone();
            if a.gate == 1
                && matches!(state, "HUMAN" | "FAST_READY")
                && !trial
                && ["W", "R1", "R2"]
                    .iter()
                    .any(|role| body[role]["risk"].get("track").is_some())
            {
                let mut projection = body.clone();
                projection["entries"] = source["entries"].clone();
                result["route_preview"] = shadow(&projection, policy);
            }
            let revision: Option<String> = self
                .db
                .query_row(
                    "SELECT b.detail FROM amendment b JOIN retained_attempt r USING(task)
                JOIN attempt a USING(task,gen) WHERE b.task=? AND a.gate=?",
                    params![task, a.gate],
                    |r| r.get(0),
                )
                .optional()?;
            result["revision"] = revision
                .map(|r| parse(&r))
                .transpose()?
                .unwrap_or(Value::Null);
            if state == "HUMAN" {
                result["review_gates"] = json!(
                    self.pending(task)?
                        .iter()
                        .map(|x| x.gate)
                        .collect::<Vec<_>>()
                );
                for field in ["changes", "decision_checks", "reuse"] {
                    result[field] = json!({});
                }
                for (name, item) in self.proposed(task)? {
                    result["changes"][&name] = json!(item.value);
                    result["decision_checks"][&name] = item.check.clone();
                    result["reuse"][&name] = self.reuse(&item)?;
                }
                if a.gate == 1 {
                    result["disposition"] = body["W"]["disposition"].clone();
                }
            }
            if state == "NEEDS_INPUT"
                && let Some(scope) = body.get("fast_scope")
            {
                ensure(
                    a.gate == 1
                        && scope["head"] == source["fast_restart_head"]
                        && scope["archive"] == source["fast_restart_history"]
                        && source["require_all_gates"] == true,
                    "BAD_CHAIN",
                )?;
                result["question"] = json!(format!(
                    "范围待本人确认。{} 请回复「补充：本次允许变更的对象与边界」，答复后从第一关重新分析。",
                    text(&scope["detail"])?
                ));
                result["scope_head"] = scope["head"].clone();
            }
            if state == "NEEDS_INPUT"
                && let Some(target) = ["R2", "R1", "W"]
                    .into_iter()
                    .find_map(|p| body[p]["reopen_gate"].as_u64())
            {
                result["reopen_gate"] = json!(target);
                result["question"] = json!(format!(
                    "{}（答复后从 G{target} 重新确认）",
                    text(&result["question"])?
                ));
            }
        }
        if let Some(lane) = body.get("fast_path") {
            ensure(
                lane["state"] == a.state && a.gate == 1 && a.packet.is_none(),
                "BAD_CHAIN",
            )?;
            result["fast_final_only"] = json!(lane["final_only"] == true);
            result["fast_head"] = lane["head"].clone();
            result["question"] = lane["message"].clone();
            result["action"] = json!(match state {
                "FAST_F1" | "FAST_F2" => "AWAIT_CHAT_REPLY",
                "FAST_RUN" => "RUN_FAST",
                "FAST_DONE" => "READ_FAST_DELIVERY",
                _ => "CHECK_RUNTIME",
            });
        }
        if matches!(state, "DEFERRED" | "CANCELLED")
            && let Some(packet) = a.packet
        {
            result["detail"] = json!(self.db.query_row(
                "SELECT reason FROM challenge WHERE packet=?",
                [packet],
                |r| r.get::<_, String>(0)
            )?);
        }
        if state == "TRIAL_ENDED" {
            result["detail"] = json!("试验结束，未正式交付");
        }
        let mut stmt=self.db.prepare("SELECT m.version,m.gen,m.k,m.v,i.business_key,i.replaces,r.reason
            FROM memory m LEFT JOIN memory_identity i USING(version) LEFT JOIN memory_revocation r USING(version)
            WHERE m.task=? ORDER BY m.version")?;
        let history = stmt
            .query_map([task], |r| {
                Ok(json!({
                    "version":r.get::<_,i64>(0)?,"gen":r.get::<_,i64>(1)?,"k":r.get::<_,String>(2)?,
                    "v":r.get::<_,String>(3)?,"business_key":r.get::<_,Option<String>>(4)?,
                    "replaces":r.get::<_,Option<i64>>(5)?,"reason":r.get::<_,Option<String>>(6)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if !history.is_empty() {
            result["memory_history"] = Value::Array(history);
        }
        Ok(result)
    }
}
