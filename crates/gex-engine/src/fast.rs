//! Isolated fast review. Only the host can stage changes. Simulations cannot sign.
use super::*;
mod dispatch;
mod once;
use gex_core::{
    checks::exact,
    workflow::routing::{FastLab, Policy, State},
};
use std::collections::BTreeSet;

const PLAN: &str = "仅返回一种 JSON。独立判断是否仍可局部交付。发现影响超出局部或缺少必要证据时，分别返回 {stop:\"sensitive\",reason:\"具体影响\"} 或 {stop:\"missing_evidence\",reason:\"具体缺口\"}。需本人确认范围变化时优先返回 {stop:\"scope_changed\",reason:\"待确认范围\"}。停止时不要附计划。仅可局部交付时返回 {plan:[{id,source,step,expected,covers}]}。基于原始需求 entries 与第一步范围独立制定逐项验收计划，覆盖关键反例、相邻功能和回退。source 使用原文 ID。covers 按同一来源列出覆盖的 scope.rules 编号（如 [\"G1/B1\"]），全部规则须有验证。跨租户、批量部分成功涉及的权限、结果与重试要分别验证。";
const WORK: &str = "仅返回 JSON {draft:{before,after,design,verification,adjacent,prd,delivery,impact,evidence}}。给出可交付的改动前后差异、设计、验证、相邻影响、规格与交付说明。evidence 是原文 ID 数组。仅局部改动 impact 为 local。若需改变范围返回 {draft:{scope_changed:true,reason:\"待确认的具体变化及影响\"}}。";
const REVIEW: &str = "逐项核验计划、原始需求、范围及工作稿。仅返回 JSON {verdict,impact,reason,observations:[{id,actual}]}。每项计划恰好一条观察。通过为 PASS，缺陷为 REVISE。仅局部改动 impact 为 local，否则 sensitive。扩大可见组织、改变部分成功或重试行为即使只有一句也须升档。需本人重定范围时附 scope_changed:true。";

pub struct Shadow<'a> {
    actor: &'a str,
    source_pin: String,
    policy: Policy,
    task: &'a str,
    lab: FastLab,
    engine: &'a Engine<'a>,
    runs: Vec<Value>,
    ids: BTreeSet<String>,
    attempted: bool,
    context: Value,
    answers: Vec<String>,
}
impl<'a> Shadow<'a> {
    pub fn start(engine: &'a Engine<'a>, actor: &'a str, task: &'a str) -> Result<Self> {
        Self::with_policy(engine, actor, task, Policy::FinalOnly)
    }

    /// A preview cannot opt a project into a different confirmation policy.
    pub fn with_policy(
        engine: &'a Engine<'a>,
        actor: &'a str,
        task: &'a str,
        policy: Policy,
    ) -> Result<Self> {
        if !engine.client.isolated
            || engine.client.routes != engine.flow.routes()
            || engine.client.routes["transport"] != "paired-v1"
        {
            return Err("WRONG_DEPLOYMENT");
        }
        let lab = engine
            .flow
            .reviewed_fast_lab(actor, task, policy)
            .map_err(|e| e.code())?;
        Ok(Self {
            actor,
            policy,
            source_pin: lab.pin().to_owned(),
            task,
            lab,
            engine,
            runs: vec![],
            ids: BTreeSet::new(),
            attempted: false,
            context: Value::Null,
            answers: vec![],
        })
    }
    pub fn lab(&self) -> &FastLab {
        &self.lab
    }
    pub fn runs(&self) -> &[Value] {
        &self.runs
    }
    /// Rebuild the proposed notice from verified responses without calling a client.
    /// Simulated confirmations cannot be used as the source of a real notice.
    pub fn stage_owner(&self, rev: i64, now: i64) -> Result<Value> {
        self.current()?;
        let mut checked = Self::with_policy(self.engine, self.actor, self.task, self.policy)?;
        let count = match self.lab.state() {
            State::F1Confirmation => 0,
            State::F2Confirmation => 3,
            State::Standard(1) if (1..=3).contains(&self.runs.len()) => self.runs.len(),
            _ => return Err("NOT_READY"),
        };
        if self.runs.len() != count || self.answers.len() != count {
            return Err("MISSING_RECEIPT");
        }
        for (proof, raw) in self.runs.iter().zip(&self.answers) {
            checked.advance(Some((proof, raw)))?;
        }
        if checked.lab.pin() != self.lab.pin() || checked.runs != self.runs {
            return Err("STALE");
        }
        if checked.lab.state() == State::Standard(1) {
            return self
                .engine
                .flow
                .escalate_fast(self.actor, self.task, rev, &checked.lab, &checked.runs, now)
                .map_err(|e| e.code());
        }
        self.engine
            .flow
            .stage_fast(self.actor, self.task, rev, &checked.lab, &checked.runs, now)
            .map_err(|e| e.code())
    }
    fn current(&self) -> Result<()> {
        let source = self
            .engine
            .flow
            .reviewed_fast_lab(self.actor, self.task, self.policy)
            .map_err(|e| e.code())?;
        if source.pin() != self.source_pin {
            return Err("STALE");
        }
        Ok(())
    }
    fn invoke(
        &mut self,
        phase: &str,
        contract: &str,
        saved: Option<(&Value, &str)>,
    ) -> Result<Value> {
        self.current()?;
        let payload = json!({"phase":phase,"step":"F2","contract":contract,"context":self.context});
        let prompt = encode(&payload, Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
        let prompt_hash = sha256(prompt.as_bytes());
        let binding = hash(&json!([
            "fast-shadow-v1",
            self.task,
            phase,
            self.lab.pin(),
            prompt_hash
        ]))?;
        let (proof, raw) = if let Some((proof, raw)) = saved {
            (proof.clone(), raw.to_owned())
        } else {
            let answer = self.engine.client.run(
                phase,
                &prompt,
                &binding,
                Duration::from_secs(self.engine.client.gate_secs(phase)),
                &[],
            )?;
            (answer.evidence, answer.text)
        };
        self.runs.push(proof);
        self.answers.push(raw);
        self.current()?;
        let proof = self.runs.last_mut().ok_or("MISSING_RECEIPT")?;
        proof["meter"]["prompt_bytes"] = json!(prompt.len());
        receipts::verified(
            self.engine,
            &mut self.ids,
            proof,
            phase,
            &binding,
            &prompt_hash,
            self.answers.last().ok_or("MISSING_RECEIPT")?,
        )
    }
    /// Owner-facing notice, bound to a current stop. Never return the raw
    /// draft, review, plan or any surrogate approval token.
    pub fn scope_notice(&self) -> Result<Value> {
        self.current()?;
        self.lab.scope_notice()
    }

    /// Simulate a distinct owner response against the current verified source.
    /// Never treat a scope change, escalation or a stale reply as approval.
    pub fn simulate_confirmation(&mut self, pin: &str, record: &str) -> Result<State> {
        self.current()?;
        if !matches!(
            self.lab.state(),
            State::F1Confirmation | State::F2Confirmation
        ) {
            return Err("NO_CONFIRMATION");
        }
        self.lab.owner(pin, record)?;
        Ok(self.lab.state())
    }

    /// Intermediate host-only record. Keep the expected digest separately.
    /// Never accept a model-provided checkpoint or use it as owner approval.
    pub fn checkpoint(&self) -> Result<(Value, String)> {
        self.current()?;
        if self.attempted || !matches!(self.lab.state(), State::F2 | State::F2Review) {
            return Err("STALE");
        }
        let record = json!({"format":"fast-resume-v1","source":self.source_pin,
            "head":self.lab.pin(),"runs":self.runs,"answers":self.answers});
        let pin = hash(&record)?;
        Ok((record, pin))
    }

    /// Start with a fresh projection and independently replay any F1 confirmation
    /// first. Only verified completed phases may be skipped. No client calls here.
    pub fn resume(mut self, record: &Value, expected: &str) -> Result<Self> {
        if self.lab.state() != State::F2Plan
            || self.attempted
            || hash(record)? != expected
            || record["source"] != self.source_pin
        {
            return Err("STALE");
        }
        let runs = record["runs"].as_array().ok_or("STALE")?;
        let answers = record["answers"].as_array().ok_or("STALE")?;
        if !(1..=2).contains(&runs.len()) || runs.len() != answers.len() {
            return Err("STALE");
        }
        for (proof, raw) in runs.iter().zip(answers) {
            self.advance(Some((proof, raw.as_str().ok_or("STALE")?)))?;
        }
        if self.checkpoint()?.0 != *record {
            return Err("STALE");
        }
        Ok(self)
    }

    pub fn run(&mut self) -> Result<State> {
        loop {
            match self.step()? {
                State::F2 | State::F2Review => continue,
                state => return Ok(state),
            }
        }
    }

    pub fn step(&mut self) -> Result<State> {
        if self.lab.state() == State::F1Confirmation {
            self.current()?;
            return Err("CONFIRMATION_REQUIRED");
        }
        if std::mem::replace(&mut self.attempted, true) {
            return Err("STALE");
        }
        self.advance(None)?;
        let state = self.lab.state();
        self.attempted = !matches!(state, State::F2 | State::F2Review);
        Ok(state)
    }

    fn advance(&mut self, saved: Option<(&Value, &str)>) -> Result<()> {
        let pin = self.lab.pin().to_owned();
        match self.lab.state() {
            State::F2Plan => {
                let basis = self.lab.planning_basis()?;
                self.context = json!({"entries":basis["entries"],"scope":basis["scope"]});
                let plan = self.invoke("R1", PLAN, saved)?;
                if plan.get("stop").is_some() {
                    return self.lab.freeze_plan(&pin, &plan);
                }
                exact(&plan, &["plan"])?;
                if !plan["plan"].is_array() {
                    return Err("PLAN");
                }
                self.lab.freeze_plan(&pin, &plan["plan"])
            }
            State::F2 => {
                let w = self.invoke("W", WORK, saved)?;
                exact(&w, &["draft"])?;
                self.lab.freeze_draft(&pin, &w["draft"])
            }
            State::F2Review => {
                let basis = self.lab.review_basis()?;
                self.context["plan"] = basis["plan"].clone();
                self.context["draft"] = basis["draft"].clone();
                let mut r = self.invoke("R2", REVIEW, saved)?;
                let mut keys = vec!["verdict", "impact", "reason", "observations"];
                if r.get("scope_changed").is_some() {
                    keys.push("scope_changed")
                }
                exact(&r, &keys)?;
                r["plan"] = basis["binding"].clone();
                r["draft"] = json!(hash(&basis["draft"])?);
                self.lab.submit_review(&pin, &r)
            }
            _ => Err("STALE"),
        }
    }
}

impl Shadow<'_> {
    fn checked_delivery(&self) -> Result<FastLab> {
        self.current()?;
        if self.lab.state() != State::Delivered || self.runs.len() != 3 {
            return Err("FAST_NOT_DELIVERED");
        }
        self.engine
            .flow
            .reviewed_fast_lab(self.actor, self.task, self.policy)
            .map_err(|e| e.code())?
            .restore(self.lab.history(), self.lab.pin())
    }

    pub fn package(&self) -> Result<Vec<u8>> {
        gex_delivery::fast::package(&self.checked_delivery()?, &self.source_pin)
    }

    pub fn verify_package(&self, bytes: &[u8]) -> Result<()> {
        gex_delivery::fast::verify(&self.checked_delivery()?, &self.source_pin, bytes)
    }

    /// The caller supplies an isolated destination for this immutable revision.
    pub fn export_package(&self, dir: &std::path::Path) -> Result<String> {
        gex_platform::local::owned(dir, true)?;
        let bytes = self.package()?;
        let path = dir.join("handoff.zip");
        match gex_platform::create_once(&path, &bytes) {
            Ok(()) | Err("ALREADY_EXISTS") => (),
            Err(e) => return Err(e),
        }
        let saved = gex_platform::read_regular(&path, 40 * 1024 * 1024, true)?;
        self.verify_package(&saved)?;
        if saved != bytes {
            return Err("READBACK_MISMATCH");
        }
        Ok(sha256(&saved))
    }
}

impl Shadow<'_> {
    /// Rehearse standard G1 only. No approval or delivery is performed.
    pub fn recheck_standard(self) -> Result<Value> {
        self.current()?;
        let flow = self
            .engine
            .flow
            .standard_trial(self.actor, self.task, self.policy, &self.lab, now()?)
            .map_err(|e| e.code())?;
        let engine = Engine {
            flow: &flow,
            client: gex_runtime::Client {
                routes: flow.routes(),
                isolated: true,
                cancel: self.engine.client.cancel,
            },
        };
        let mut status = flow.status(self.actor, self.task).map_err(|e| e.code())?;
        for state in ["WORK", "PLAN", "REVIEW"] {
            if status["state"] != state || status["gate"] != 1 {
                break;
            }
            self.current()?;
            status = engine.step(self.task)?;
        }
        self.current()?;
        let event = self.lab.history().last().ok_or("STALE")?;
        let body = &event["body"];
        let detail = body["review"].get("reason").or_else(|| body.get("reason"));
        status["fast_restart"] = json!({"simulation":true,"from":self.lab.pin(),
            "reason":event["escalation"],"detail":detail,
            "reopened":flow.restart_receipts(self.actor,self.task).map_err(|e|e.code())?});
        Ok(status)
    }
}
