//! Separate owner receipts for the fast path. These never sign standard gates.
use super::*;
use gex_core::workflow::routing::{FastLab, Policy, State};

fn policy(path: &Value) -> Checked<Policy> {
    match path["final_only"].as_bool() {
        Some(true) => Ok(Policy::FinalOnly),
        Some(false) => Ok(Policy::Both),
        None if path.get("final_only").is_none() => Ok(Policy::Both),
        _ => Err(CHANGED),
    }
}

fn receipt_at(single: bool, i: usize) -> (usize, &'static str, &'static str) {
    match (single, i) {
        (false, 0) => (2, "确认范围", "FAST_F1"),
        _ => (if single { 5 } else { 6 }, "确认交付", "FAST_F2"),
    }
}
fn prompt(lab: &FastLab) -> Checked<String> {
    let events = lab.history();
    let mut parts = vec![];
    let scope = &events[0]["body"];
    for (label, key) in [
        ("目标", "goal"),
        ("现状", "current"),
        ("改动", "change"),
        ("边界", "boundary"),
        ("风险", "risk"),
        ("回退", "rollback"),
    ] {
        parts.push(format!("【{label}】{}", text(&scope[key])?));
    }
    match lab.state() {
        State::F1Confirmation => {
            parts.push("回复「确认范围」后开始局部设计与独立验收。".to_owned())
        }
        State::F2Plan => return Ok("范围已确认，等待局部设计和独立验收。".into()),
        State::F2Confirmation | State::Delivered => {
            let plan_index = if lab.policy() == Policy::Both { 3 } else { 2 };
            let packet = &events[plan_index + 2]["body"];
            for (label, key) in [
                ("改动前", "before"),
                ("改动后", "after"),
                ("设计", "design"),
                ("验证", "verification"),
                ("相邻回归", "adjacent"),
                ("增量规格", "prd"),
                ("交付", "delivery"),
            ] {
                parts.push(format!("【{label}】{}", text(&packet["draft"][key])?));
            }
            let review = &packet["review"];
            parts.push(format!("【独立验收】{}", text(&review["reason"])?));
            for item in events[plan_index]["body"].as_array().ok_or(CHANGED)? {
                let row = review["observations"]
                    .as_array()
                    .ok_or(CHANGED)?
                    .iter()
                    .find(|o| o["id"] == item["id"])
                    .ok_or(CHANGED)?;
                parts.push(format!(
                    "【{}】{}，预期{}，实际{}",
                    text(&item["id"])?,
                    text(&item["step"])?,
                    text(&item["expected"])?,
                    text(&row["actual"])?
                ));
            }
            parts.push(
                if lab.state() == State::Delivered {
                    "快速交付已确认。"
                } else {
                    "回复「确认交付」签认本次快速交付。"
                }
                .into(),
            );
        }
        _ => return Err(Failure("NOT_READY")),
    }
    Ok(parts.join("\n"))
}

fn stage(lab: &FastLab) -> Checked<&'static str> {
    Ok(match lab.state() {
        State::F1Confirmation => "FAST_F1",
        State::F2Plan => "FAST_RUN",
        State::F2Confirmation => "FAST_F2",
        State::Delivered => "FAST_DONE",
        _ => return Err(Failure("NOT_READY")),
    })
}

impl Workflow {
    fn persist_fast(
        &self,
        task: &str,
        mut a: Attempt,
        lab: &FastLab,
        receipts: Value,
        now: i64,
    ) -> Checked<Value> {
        let state = stage(lab)?;
        let archive = store(&self.db, &json!(lab.history()))?;
        a.body["fast_path"] = json!({"final_only":lab.policy()==Policy::FinalOnly,"evidence":a.body["fast_path"]["evidence"],"archive":archive,"head":lab.pin(),"receipts":receipts,
            "message":prompt(lab)?,"state":state});
        self.update(task, &a, state)?;
        self.event(task, now, state)?;
        self.status_inner(task)
    }

    /// Only the trusted dispatcher can publish reviewed results. Never consume
    /// confirmation events from the submitted history.
    pub fn stage_fast(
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
            let mut a = self.active(task)?;
            ensure(
                self.routes["transport"] == "paired-v1"
                    && self.restart.is_none()
                    && !self.amending(task)?
                    && a.gate == 1
                    && a.packet.is_none()
                    && object(&self.db, &self.version(task)?)?
                        .get("family")
                        .is_none(),
                "STANDARD_REQUIRED",
            )?;
            ensure(self.status_inner(task)?["rev"] == rev, "STALE")?;
            let lab = self.fast_projection_inner(actor, task, trial.policy(), true)?;
            let (verified, receipts) = match a.state.as_str() {
                "HUMAN" | "FAST_READY"
                    if lab.state() == State::F1Confirmation && trial.pin() == lab.pin() =>
                {
                    (lab, json!([]))
                }
                "HUMAN" | "FAST_READY"
                    if trial.policy() == Policy::FinalOnly
                        && trial.state() == State::F2Confirmation =>
                {
                    (
                        lab.resume_verified(trial.history(), trial.pin())
                            .map_err(Failure)?,
                        json!([]),
                    )
                }
                "FAST_RUN" if trial.state() == State::F2Confirmation => {
                    let v = lab
                        .resume_verified(trial.history(), trial.pin())
                        .map_err(Failure)?;
                    (v, a.body["fast_path"]["receipts"].clone())
                }
                _ => return Err(Failure("NOT_READY")),
            };
            check_runs(
                task,
                verified.history(),
                runs,
                verified.policy() == Policy::FinalOnly,
            )?;
            usage::fast::record(self, task, &mut a, runs)?;
            a.body["fast_path"] = json!({"evidence":store(&self.db,&json!(runs))?});
            self.persist_fast(task, a, &verified, receipts, now)
        })
    }

    /// Reconstruct both confirmations from authenticated request records.
    pub(super) fn fast_replay(
        &self,
        task: &str,
        generation: i64,
        path: &Value,
        mut lab: FastLab,
    ) -> Checked<FastLab> {
        let history = object(&self.db, text(&path["archive"])?)?;
        let events = history.as_array().ok_or(CHANGED)?;
        let receipts = path["receipts"].as_array().ok_or(CHANGED)?;
        let single = policy(path)? == Policy::FinalOnly;
        ensure(
            lab.policy() == policy(path)? && receipts.len() <= if single { 1 } else { 2 },
            "BAD_CHAIN",
        )?;
        for (i, r) in receipts.iter().enumerate() {
            let (at, message, state) = receipt_at(single, i);
            let e = events.get(at).ok_or(CHANGED)?;
            lab = lab
                .resume_verified(&events[..at], text(&e["previous"])?)
                .map_err(Failure)?;
            let rev = r["rev"].as_i64().ok_or(CHANGED)?;
            let actor = text(&r["actor"])?;
            let id = text(&r["request"])?;
            ensure(
                actor == self.profile["owner_actor"].as_str().unwrap_or("local"),
                "FORBIDDEN",
            )?;
            let signature = hash(
                &json!(["record_reply",{"task_id":task,"generation":generation,"rev":rev,"request_id":id,"reply":message}]),
            )?;
            let saved = self.replay(actor, id, &signature)?.ok_or(CHANGED)?;
            ensure(
                saved["fast_head"] == hash(e)?
                    && self
                        .db
                        .prepare(
                            "SELECT 1 FROM event WHERE task=? AND gen=? AND seq=? AND state=?",
                        )?
                        .exists(params![task, generation, rev, state])?,
                "BAD_CHAIN",
            )?;
            let key = hash(&json!([self.scope, actor, signature, lab.pin()]))?;
            lab.confirm_bound(&key).map_err(Failure)?;
        }
        let lab = lab
            .resume_verified(events, text(&path["head"])?)
            .map_err(Failure)?;
        ensure(
            path["state"] == stage(&lab)? && path["message"] == prompt(&lab)?,
            "BAD_CHAIN",
        )?;
        Ok(lab)
    }

    pub(super) fn confirm_fast(
        &self,
        input: &Reply<'_>,
        signature: &str,
        a: Attempt,
        now: i64,
    ) -> Checked<Value> {
        let expected = match a.state.as_str() {
            "FAST_F1" => "确认范围",
            "FAST_F2" => "确认交付",
            _ => return Err(Failure("NOT_READY")),
        };
        ensure(
            !input.supply_input && input.message == expected,
            "FAST_CONFIRMATION_REQUIRED",
        )?;
        let card: String = self.db.query_row(
            "SELECT card FROM board_link WHERE task=?",
            [input.task],
            |row| row.get(0),
        )?;
        self.require_notice(&card, input.task, input.rev)?;
        let mut lab = self.fast_projection_inner(
            input.actor,
            input.task,
            policy(&a.body["fast_path"])?,
            true,
        )?;
        ensure(stage(&lab)? == a.state, "BAD_CHAIN")?;
        let key = hash(&json!([self.scope, input.actor, signature, lab.pin()]))?;
        lab.confirm_bound(&key).map_err(Failure)?;
        let mut receipts = a.body["fast_path"]["receipts"].clone();
        receipts.as_array_mut().ok_or(CHANGED)?.push(json!({
            "actor":input.actor,"request":input.request_id,"rev":input.rev}));
        let result = self.persist_fast(input.task, a, &lab, receipts, now)?;
        self.remember(input.actor, input.request_id, signature, &result)?;
        Ok(result)
    }
}

pub(super) fn check_runs(
    task: &str,
    events: &[Value],
    runs: &[Value],
    single: bool,
) -> Checked<()> {
    // The first notice precedes the scope reply and all F2 calls.
    if !single && events.len() == 2 {
        return ensure(
            runs.is_empty() && events[1]["to"] == "F1Confirmation",
            "BAD_CHAIN",
        );
    }
    let start = if single { 2 } else { 3 };
    ensure(
        events.len() == start + runs.len() && runs.len() <= 3,
        "BAD_CHAIN",
    )?;
    let mut ids = BTreeSet::new();
    for (index, phase) in ["R1", "W", "R2"].iter().take(runs.len()).enumerate() {
        let p = &runs[index];
        let binding = hash(&json!([
            "fast-shadow-v1",
            task,
            phase,
            events[start + index]["previous"],
            text(&p["prompt_sha256"])?
        ]))?;
        ensure(
            p["phase"] == *phase
                && p["binding"] == binding
                && p["isolation"]["isolated"] == true
                && p["harness"] == if *phase == "W" { "codex" } else { "pi" }
                && ids.insert(text(&p["run_id"])?)
                && ids.insert(text(&p["profile_sha256"])?),
            "BAD_CHAIN",
        )?;
    }
    Ok(())
}

// Backups must be independently verifiable even without opening a live Workflow.
pub(crate) fn check_archive(
    db: &Connection,
    task: &str,
    generation: i64,
    path: &Value,
) -> Checked<()> {
    let history = object(db, text(&path["archive"])?)?;
    let events = history.as_array().ok_or(CHANGED)?;
    let evidence = object(db, text(&path["evidence"])?)?;
    let single = policy(path)? == Policy::FinalOnly;
    let machine = if path["state"] == "FAST_DONE" {
        events.split_last().ok_or(CHANGED)?.1
    } else {
        events
    };
    check_runs(task, machine, evidence.as_array().ok_or(CHANGED)?, single)?;
    let receipts = path["receipts"].as_array().ok_or(CHANGED)?;
    let expected = match path["state"].as_str() {
        Some("FAST_F2") if single => (5, 0),
        Some("FAST_DONE") if single => (6, 1),
        _ if single => return Err(CHANGED),
        Some("FAST_F1") => (2, 0),
        Some("FAST_RUN") => (3, 1),
        Some("FAST_F2") => (6, 1),
        Some("FAST_DONE") => (7, 2),
        _ => return Err(CHANGED),
    };
    ensure(
        (events.len(), receipts.len()) == expected
            && path["head"] == hash(events.last().ok_or(CHANGED)?)?,
        "CHANGED",
    )?;
    for (i, r) in receipts.iter().enumerate() {
        let (at, message, state) = receipt_at(single, i);
        let rev = r["rev"].as_i64().ok_or(CHANGED)?;
        let id = text(&r["request"])?;
        let signature = hash(
            &json!(["record_reply",{"task_id":task,"generation":generation,"rev":rev,"request_id":id,"reply":message}]),
        )?;
        let response: String = db
            .query_row(
                "SELECT response FROM request WHERE actor=? AND id=? AND digest=?",
                params![text(&r["actor"])?, id, signature],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(CHANGED)?;
        ensure(
            parse(&response)?["fast_head"] == hash(&events[at])?
                && db
                    .prepare("SELECT 1 FROM event WHERE task=? AND gen=? AND seq=? AND state=?")?
                    .exists(params![task, generation, rev, state])?,
            "CHANGED",
        )?;
    }
    Ok(())
}

pub(crate) fn check_veto(db: &Connection, task: &str, generation: i64, key: &Value) -> Checked<()> {
    let record = object(db, text(key)?)?;
    let source = object(db, text(&record["version"])?)?;
    let history = object(db, text(&source["fast_restart_history"])?)?;
    let events = history.as_array().ok_or(CHANGED)?;
    let last = events.last().ok_or(CHANGED)?;
    let runs = record["runs"].as_array().ok_or(CHANGED)?;
    ensure(
        record["task"] == task
            && record["generation"] == generation
            && source["require_all_gates"] == true
            && source["fast_restart_head"] == hash(last)?
            && text(&last["escalation"])? == record["reason"]
            && !runs.is_empty(),
        "CHANGED",
    )?;
    check_runs(
        task,
        events,
        runs,
        record["final_only"].as_bool().ok_or(CHANGED)?,
    )
}
