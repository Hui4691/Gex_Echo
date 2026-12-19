//! Opt-in shadow replay. Never writes task state or treats a simulated stop as approval.
use super::*;
use gex_core::{
    checks::exact,
    workflow::routing::{FastLab, Policy, State},
};
use std::collections::BTreeSet;

const PLAN: &str = "仅返回 JSON {plan:[{id,source,step,expected,covers}]}。基于原始需求 entries 与第一步范围独立制定逐项验收计划，覆盖关键反例、相邻功能和回退。source 使用原文 ID。covers 按同一来源列出覆盖的 scope.rules 编号（如 [\"G1/B1\"]），全部规则须有验证。跨租户、批量部分成功涉及的权限、结果与重试要分别验证。";
const WORK: &str = "仅返回 JSON {draft:{before,after,design,verification,adjacent,prd,delivery,impact,evidence}}。给出可交付的改动前后差异、设计、验证、相邻影响、规格与交付说明。evidence 是原文 ID 数组。仅局部改动 impact 为 local。若需改变范围返回 {draft:{scope_changed:true}}。";
const REVIEW: &str = "逐项核验计划、原始需求、范围及工作稿。仅返回 JSON {verdict,impact,reason,observations:[{id,actual}]}。每项计划恰好一条观察。通过为 PASS，缺陷为 REVISE。仅局部改动 impact 为 local，否则 sensitive。扩大可见组织、改变部分成功或重试行为即使只有一句也须升档。需本人重定范围时附 scope_changed:true。";

pub struct Shadow<'a> {
    actor: &'a str,
    source_pin: String,
    task: &'a str,
    lab: FastLab,
    engine: &'a Engine<'a>,
    runs: Vec<Value>,
    ids: BTreeSet<String>,
    attempted: bool,
}
impl<'a> Shadow<'a> {
    pub fn start(engine: &'a Engine<'a>, actor: &'a str, task: &'a str) -> Result<Self> {
        if !engine.client.isolated
            || engine.client.routes != engine.flow.routes()
            || engine.client.routes["transport"] != "paired-v1"
        {
            return Err("WRONG_DEPLOYMENT");
        }
        let lab = engine
            .flow
            .reviewed_fast_lab(actor, task, Policy::FinalOnly)
            .map_err(|e| e.code())?;
        Ok(Self {
            actor,
            source_pin: lab.pin().to_owned(),
            task,
            lab,
            engine,
            runs: vec![],
            ids: BTreeSet::new(),
            attempted: false,
        })
    }
    pub fn lab(&self) -> &FastLab {
        &self.lab
    }
    pub fn runs(&self) -> &[Value] {
        &self.runs
    }
    fn current(&self) -> Result<()> {
        let source = self
            .engine
            .flow
            .reviewed_fast_lab(self.actor, self.task, Policy::FinalOnly)
            .map_err(|e| e.code())?;
        if source.pin() != self.source_pin {
            return Err("STALE");
        }
        Ok(())
    }
    fn invoke(&mut self, phase: &str, contract: &str, context: &Value) -> Result<Value> {
        self.current()?;
        let payload = json!({"phase":phase,"step":"F2","contract":contract,"context":context});
        let prompt = encode(&payload, Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
        let prompt_hash = sha256(prompt.as_bytes());
        let binding = hash(&json!([
            "fast-shadow-v1",
            self.task,
            phase,
            self.lab.pin(),
            prompt_hash
        ]))?;
        let answer =
            self.engine
                .client
                .run(phase, &prompt, &binding, Duration::from_secs(90), &[])?;
        self.runs.push(answer.evidence);
        self.current()?;
        let proof = self.runs.last_mut().ok_or("MISSING_RECEIPT")?;
        proof["meter"]["prompt_bytes"] = json!(prompt.len());
        if proof["phase"] != phase
            || proof["binding"] != binding
            || proof["harness"] != if phase == "W" { "codex" } else { "pi" }
            || proof["prompt_sha256"] != prompt_hash
            || proof["text_sha256"] != sha256(answer.text.as_bytes())
            || proof["image_sha256"] != json!([])
            || proof["isolation"]["isolated"] != true
        {
            return Err("UNBOUND_SOURCE");
        }
        for field in ["profile_sha256", "run_id"] {
            if !self.ids.insert(text(&proof[field])?.to_owned()) {
                return Err("REUSED_RUN");
            }
        }
        if phase != "W" {
            let [id] = proof["meter"]["requests"]
                .as_array()
                .ok_or("PI_RECEIPT")?
                .as_slice()
            else {
                return Err("PI_RECEIPT");
            };
            let id = text(id)?;
            self.engine
                .flow
                .check_shadow_response(id)
                .map_err(|e| e.code())?;
            if !self.ids.insert(id.to_owned()) {
                return Err("PI_RESPONSE_REUSED");
            }
        }
        response::parse(&answer.text, proof)
    }
    pub fn run(&mut self) -> Result<State> {
        if std::mem::replace(&mut self.attempted, true) {
            return Err("STALE");
        }
        let basis = self.lab.planning_basis()?;
        let mut context = json!({"entries":basis["entries"],"scope":basis["scope"]});
        let pin = self.lab.pin().to_owned();
        let plan = self.invoke("R1", PLAN, &context)?;
        exact(&plan, &["plan"])?;
        self.lab.freeze_plan(&pin, &plan["plan"])?;
        let pin = self.lab.pin().to_owned();
        let w = self.invoke("W", WORK, &context)?;
        exact(&w, &["draft"])?;
        self.lab.freeze_draft(&pin, &w["draft"])?;
        if self.lab.state() == State::ScopeDecision {
            return Ok(self.lab.state());
        }
        let basis = self.lab.review_basis()?;
        context["plan"] = basis["plan"].clone();
        context["draft"] = basis["draft"].clone();
        let pin = self.lab.pin().to_owned();
        let mut r = self.invoke("R2", REVIEW, &context)?;
        let mut keys = vec!["verdict", "impact", "reason", "observations"];
        if r.get("scope_changed").is_some() {
            keys.push("scope_changed")
        }
        exact(&r, &keys)?;
        r["plan"] = basis["binding"].clone();
        r["draft"] = json!(hash(&basis["draft"])?);
        self.lab.submit_review(&pin, &r)?;
        Ok(self.lab.state())
    }
}
