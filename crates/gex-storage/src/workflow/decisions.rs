mod separate;
use super::*;
use gex_core::replies;

/// The host authenticates the actor. Both channels must supply the exact
/// task generation and event number presented to that actor.
pub struct Reply<'a> {
    pub actor: &'a str,
    pub task: &'a str,
    pub generation: i64,
    pub rev: i64,
    pub request_id: &'a str,
    pub message: &'a str,
    pub supply_input: bool,
}

struct Choice {
    action: String,
    picks: Vec<String>,
    reason: String,
    selection: Option<selection::Selection>,
}

impl Workflow {
    pub fn reply(&self, input: &Reply<'_>, now: i64) -> Checked<Value> {
        let Reply {
            actor,
            task,
            generation,
            rev,
            request_id: id,
            message,
            supply_input,
        } = *input;
        ensure(
            !message.is_empty() && message.chars().take(8001).count() <= 8000,
            "BAD_REPLY",
        )?;
        let (command, field) = if supply_input {
            ("supply_input", "answer")
        } else {
            ("record_reply", "reply")
        };
        let signature = hash(
            &json!([command,{"task_id":task,"generation":generation,"rev":rev,"request_id":id, (field):message}]),
        )?;
        self.write(|| {
            self.access(actor, task)?;
            let owner = self.profile["owner_actor"].as_str().unwrap_or("local");
            if !supply_input {
                ensure(actor == owner, "FORBIDDEN")?;
            }
            if self.replay(actor, id, &signature)?.is_some() {
                return self.status_inner(task);
            }
            let status = self.status_inner(task)?;
            ensure(
                status["generation"] == generation && status["rev"] == rev,
                "STALE",
            )?;
            let a = self.active(task)?;
            if status.get("fast_head").is_some() {
                ensure(actor == owner, "FORBIDDEN")?;
                return self.confirm_fast(input, &signature, a, now);
            }
            if status.get("scope_head").is_some() {
                ensure(actor == owner, "FORBIDDEN")?;
                ensure(
                    supply_input
                        && replies::parse(message, &[]).is_err()
                        && replies::correction(message).is_none()
                        && replies::direction(message).is_none(),
                    "SCOPE_ANSWER_REQUIRED",
                )?;
            }
            if supply_input {
                ensure(
                    a.state == "NEEDS_INPUT" && !message.trim().is_empty(),
                    "INPUT_NOT_REQUESTED",
                )?;
                if status.get("reopen_gate").is_some() {
                    ensure(actor == owner, "FORBIDDEN")?;
                }
                self.clarify(task, &status, None, message, now)?;
            } else if a.state == "DEFERRED" {
                let reason = message
                    .strip_prefix("恢复：")
                    .or_else(|| message.strip_prefix("恢复:"))
                    .ok_or(Failure("REASON_REQUIRED"))?;
                self.clarify(task, &status, None, reason, now)?;
            } else if a.v2()
                && let Some((gate, reason)) = replies::correction(message)
            {
                self.clarify(task, &status, Some(gate), &reason, now)?;
            } else {
                ensure(
                    matches!(a.state.as_str(), "HUMAN" | "ARBITRATION"),
                    "NOT_READY",
                )?;
                portfolio::check_dispatch(&self.db, task, a.gate)?;
                self.inspect_for_owner(task, &a)?;
                let items = self.proposed(task)?;
                let direction = replies::direction(message);
                let (action, picks, reason) = if let Some(key) = direction {
                    let chosen = status["directions"][key]
                        .as_str()
                        .ok_or(Failure("BAD_ACTION"))?;
                    (
                        "CHANGE_SCOPE".to_owned(),
                        vec![],
                        format!("本人{key}「{chosen}」"),
                    )
                } else {
                    replies::parse(message, &items.keys().cloned().collect::<Vec<_>>())
                        .map_err(Failure)?
                };
                // Only an exact, version-bound selection of the existing
                // direction grants W access to the old candidate. Never
                // infer authority from a matching free-form reason.
                let mut choice = Choice {
                    selection: direction
                        .map(|key| selection::Selection::new(&a, key))
                        .transpose()?,
                    action,
                    picks,
                    reason,
                };
                choice.check(&a)?;
                if a.gate == 1 && choice.action == "APPROVE" {
                    ensure(
                        object(&self.db, &self.version(task)?)?
                            .get("family_revision")
                            .is_none(),
                        "SPLIT_REQUIRED",
                    )?;
                }
                self.publish(task, &choice.picks, &items)?;
                let request = format!("chat-{}", hash(&json!([actor, id]))?);
                self.decide(task, a, &choice, &request, now, true)?;
                if choice.action == "APPROVE" {
                    self.finish_amendment(task, generation, now)?;
                }
                self.event(task, now, "DECISION")?;
            }
            let result = self.status_inner(task)?;
            self.remember(actor, id, &signature, &result)?;
            Ok(result)
        })
    }
    fn inspect_for_owner(&self, task: &str, head: &Attempt) -> Checked<()> {
        let version = self.version(task)?;
        object(&self.db, &version)?;
        if head.state == "ARBITRATION" && head.directions().is_none() {
            return Ok(());
        }
        for a in self.chain(task)? {
            let body = &a.body;
            let candidate = object(&self.db, text(&body["W"]["candidate"])?)?;
            let signed_reuse = if let Some(prior) = body.get("reused_from") {
                self.verify_reuse(task, &a, prior.as_i64().ok_or(CHANGED)?)?
            } else {
                false
            };
            for phase in ["W", "R1", "R2"] {
                let trace = object(&self.db, text(&body[phase]["evidence"])?)?;
                ensure(
                    hash(&trace)? == body[format!("proof_{phase}")]["trace"],
                    "CHANGED",
                )?;
                let key = text(&trace["source"])?;
                object(&self.db, key)?;
                ensure(
                    key == version || a.gate < head.gate || (phase == "W" && signed_reuse),
                    "CHANGED",
                )?;
            }
            if a.gate == 3 && !(a.v2() && candidate["files"].get("demo.md").is_some()) {
                let checks = &body["R2"]["check_evidence"];
                object(&self.db, text(&checks["interaction"])?)?;
                if !self.scope.starts_with("offline/") {
                    object(&self.db, text(&checks["files"])?)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn sign_scope(
        &self,
        task: &str,
        a: Attempt,
        request: &str,
        reason: &str,
        advance: bool,
        now: i64,
    ) -> Checked<()> {
        ensure(
            a.v2() && a.state == "HUMAN" && a.gate == 1 && a.body["W"]["disposition"] == "proceed",
            "SPLIT_NOT_READY",
        )?;
        if !advance {
            self.inspect_for_owner(task, &a)?;
        }
        let mut choice = Choice {
            action: "APPROVE".into(),
            picks: vec![],
            reason: reason.to_owned(),
            selection: None,
        };
        choice.check(&a)?;
        let id = format!("split-{}", hash(&json!([task, request, reason]))?);
        self.decide(task, a, &choice, &id, now, advance)?;
        self.event(task, now, if advance { "INHERIT" } else { "SPLIT" })
    }
    // The single owner command signs and consumes the challenge under the same
    // writer lock. No challenge or signing capability crosses a channel boundary.
    fn decide(
        &self,
        task: &str,
        a: Attempt,
        choice: &Choice,
        request: &str,
        now: i64,
        advance: bool,
    ) -> Checked<()> {
        let nonce = token::<16>()?;
        let expires = now.checked_add(120).ok_or(INVALID)?;
        let rev = a.rev.checked_add(1).ok_or(INVALID)?;
        let mut binding = json!([
            SCOPE,
            "owner",
            a.seal,
            rev,
            choice.action,
            choice.picks,
            choice.reason,
            nonce,
            expires
        ]);
        if a.v2() {
            let event: i64 =
                self.db
                    .query_row("SELECT max(seq) FROM event WHERE task=?", [task], |r| {
                        r.get(0)
                    })?;
            binding
                .as_array_mut()
                .ok_or(INVALID)?
                .push(json!([self.scope, task, event]));
        }
        let packet = hash(&binding)?;
        self.db.execute(
            "UPDATE attempt SET rev=?,packet=? WHERE task=? AND gen=?",
            params![rev, packet, task, a.generation],
        )?;
        self.db.execute(
            "INSERT INTO challenge VALUES(?,?,?,?,?,?,?,?,?)",
            params![
                nonce,
                task,
                a.generation,
                rev,
                expires,
                packet,
                choice.action,
                wire(&json!(choice.picks))?,
                choice.reason
            ],
        )?;
        let trial = self.path(task)?.is_some_and(|(_, _, trial)| trial);
        let insert = if trial {
            "INSERT INTO trial_decision VALUES(?,?,?)"
        } else {
            "INSERT INTO decision VALUES(?,?,?)"
        };
        self.db.execute(insert, params![request, nonce, packet])?;
        match choice.action.as_str() {
            "DEFER" | "CANCEL" => {
                let state = if choice.action == "DEFER" {
                    "DEFERRED"
                } else {
                    "CANCELLED"
                };
                self.db.execute(
                    "UPDATE attempt SET state=? WHERE task=? AND gen=?",
                    params![state, task, a.generation],
                )?;
            }
            "CHANGE_SCOPE" => {
                self.db.execute(
                    "UPDATE attempt SET state='REDEFINED',head=0,valid=0 WHERE task=? AND gen=?",
                    params![task, a.generation],
                )?;
                let next = hash(&json!([a.input()?, choice.reason, packet]))?;
                self.begin_with_selection(
                    task,
                    a.gate,
                    &next,
                    0,
                    Some(&choice.reason),
                    choice.selection.as_ref(),
                )?;
                let mut source = object(&self.db, &self.version(task)?)?;
                if source.get("clarifications").is_none() {
                    source["clarifications"] = json!([]);
                }
                let rows = source["clarifications"].as_array_mut().ok_or(CHANGED)?;
                let answer = json!({"question":"本人调整本关范围","answer":choice.reason});
                if let Some(selection) = &choice.selection {
                    selection.record(&a, rows, answer)?;
                } else {
                    rows.push(answer);
                }
                self.db.execute(
                    "UPDATE task SET version=? WHERE id=?",
                    params![store(&self.db, &source)?, task],
                )?;
            }
            "RETURN" => {
                let first = self.pending(task)?.into_iter().next().ok_or(CHANGED)?;
                if first.generation != a.generation {
                    self.db.execute("UPDATE attempt SET state='RETURNED',head=0,valid=0 WHERE task=? AND valid=1 AND gate>?",params![task,first.gate])?;
                    self.db.execute(
                        "UPDATE attempt SET head=1 WHERE task=? AND gen=?",
                        params![task, first.generation],
                    )?;
                }
                self.revise(task, first, &choice.reason)?;
            }
            "APPROVE" => {
                let last = a.gate == if trial { 2 } else { 4 };
                let state = match (trial, last) {
                    (true, true) => "TRIAL_ENDED",
                    (true, false) => "TRIAL_APPROVED",
                    (false, true) => "CLOSED",
                    (false, false) => "APPROVED",
                };
                self.db.execute("UPDATE attempt SET state='APPROVED',packet=? WHERE task=? AND valid=1 AND state='BUNDLED'",params![packet,task])?;
                self.db.execute(
                    "UPDATE attempt SET state=?,head=? WHERE task=? AND gen=?",
                    params![state, last || !advance, task, a.generation],
                )?;
                if !last && advance {
                    self.begin(task, a.gate + 1, a.input()?, 0, None)?;
                }
            }
            _ => return Err(Failure("BAD_ACTION")),
        }
        Ok(())
    }
}

impl Choice {
    fn check(&mut self, a: &Attempt) -> Checked<()> {
        let scope = a.v2() && a.gate == 1;
        if scope && self.action == "APPROVE" && a.body["W"]["disposition"] != "proceed" {
            ensure(self.picks.is_empty(), "BAD_PICK")?;
            let (action, reason) = match a.body["W"]["disposition"].as_str() {
                Some("defer") => ("DEFER", "认可第一关建议暂缓"),
                Some("stop") => ("CANCEL", "认可第一关建议终止"),
                _ => return Err(Failure("BAD_ACTION")),
            };
            self.action = action.to_owned();
            self.reason = reason.to_owned();
        }
        let permitted = if a.state == "ARBITRATION" {
            matches!(self.action.as_str(), "CHANGE_SCOPE" | "CANCEL")
        } else {
            matches!(self.action.as_str(), "APPROVE" | "RETURN")
                || scope && matches!(self.action.as_str(), "DEFER" | "CANCEL")
        };
        ensure(permitted, "BAD_ACTION")
    }
}
