//! Each Scope is created by a trusted host for one validated lease. The client
//! may request items from the current directory, never a new path, role or source.
mod coverage;
pub use coverage::grouped as review_groups;
mod handoff;
mod index;
pub mod investigation;
mod lookup;
mod prefetch;
mod read;
mod render;

use super::*;
use crate::catalog::{Catalog, hash};
use std::collections::BTreeMap;

const MAX_BYTES: usize = 2 * 1024 * 1024;
const EXPANSIONS: usize = 3;
const BATCH: usize = 8;
type Set = BTreeSet<String>;
type Available = BTreeMap<String, String>;

fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("MISSING_CONTENT")
}
fn present(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
fn fields(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == keys.len() && keys.iter().all(|k| o.contains_key(*k)))
}
fn select(v: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for k in keys {
        if let Some(val) = v.get(k) {
            out[k] = val.clone()
        }
    }
    out
}
fn append(v: &mut Value, key: &str, data: Value) -> Result<()> {
    if v[key].is_null() {
        v[key] = json!([])
    }
    v[key].as_array_mut().ok_or("INVALID_SCOPE")?.push(data);
    Ok(())
}

struct Resource {
    id: String,
    name: String,
    kind: &'static str,
    title: String,
    body: String,
    pin: String,
    version: String,
    mandatory: bool,
    delayed: bool,
    implementation: bool,
    previous: Option<String>,
    source: Option<Value>,
}

pub struct Scope {
    base: Value,
    v2: bool,
    pin: String,
    pins: Value,
    index: Vec<Resource>,
    delayed: bool,
    table: bool,
    available: Available,
    granted: Set,
    prefetched: Set,
    reads: usize,
    payload: Value,
    trace: Vec<Value>,
    metrics: Value,
    awaiting: bool,
    compare_handoff: bool,
    max_turns: usize,
    research: Option<lookup::Research>,
    originals: Vec<Value>,
}

impl Scope {
    /// Context is projected by the host, including checked candidate and plan
    /// for R2. Additional host keys cannot implicitly enter a client prompt.
    pub fn new(ctx: &Value) -> Result<Self> {
        let gate = ctx["gate"]
            .as_u64()
            .filter(|v| (1..=4).contains(v))
            .ok_or("INVALID_SCOPE")? as u8;
        let phase = text(&ctx["phase"])?;
        let workflow = ctx
            .get("workflow")
            .map_or(Some("v1"), Value::as_str)
            .ok_or("INVALID_WORKFLOW")?;
        let cat = Catalog::new(gate, phase, workflow)?;
        let v2 = workflow == "v2";
        let common = [
            "gate",
            "phase",
            "scope",
            "required",
            "contract",
            "entries",
            "clarifications",
            "effective_decisions",
            "prior_rules",
            "media",
        ];
        if !common.iter().all(|k| ctx.get(k).is_some())
            || !present(&ctx["entries"])
            || !present(&ctx["contract"])
            || !present(&ctx["required"])
        {
            return Err("MISSING_CONTEXT");
        }
        let mut base = select(ctx, &common);
        if ctx["assured"] == true && gate > 1 {
            if phase == "R1" {
                base["prior_rules"] = coverage::grouped(ctx)?;
            } else {
                base["prior_approved"] = ctx["prior_approved"].clone();
            }
        }
        if present(&ctx["amendment"]) {
            let a = &ctx["amendment"];
            base["amendment"] = if phase == "R1" {
                select(
                    a,
                    &[
                        "kind", "items", "reason", "earliest", "affected", "expanded",
                    ],
                )
            } else {
                a.clone()
            };
        }
        if v2 && ctx.get("scope_context").is_some() {
            base["scope_context"] = ctx["scope_context"].clone();
        }
        if !v2 && phase == "R1" {
            let answers = ctx["clarifications"]
                .as_array()
                .ok_or("MISSING_CONTEXT")?
                .iter()
                .map(|q| json!({"answer":q["answer"]}))
                .collect();
            base["clarifications"] = Value::Array(answers);
        }
        if phase == "W" {
            base["preferences"] = ctx.get("preferences").cloned().unwrap_or(json!([]));
            base["feedback"] = ctx["feedback"].clone();
        }
        if phase == "R2" {
            if ctx.get("plan").is_none() || ctx.get("candidate").is_none() {
                return Err("MISSING_EVIDENCE");
            }
            gex_core::checks::plan(&ctx["plan"], ctx)?;
            gex_core::checks::candidate(&ctx["candidate"], ctx)?;
            if v2 && gate == 4 {
                gex_core::checks::compose::verify(&ctx["prior"], &ctx["candidate"])?;
            }
            if let Some(rows) = ctx.get("qualifications") {
                base["qualifications"] = rows.clone();
            }
            base["plan"] = ctx["plan"].clone();
            base["candidate"] = ctx["candidate"].clone();
            base["proposed_changes"] = ctx.get("proposed_changes").cloned().unwrap_or(json!({}));
            if present(&ctx["findings"]) {
                base["findings"] = ctx["findings"].clone();
            }
            if gate == 3 {
                if v2 && ctx.get("exercise").is_some() {
                    if ctx["candidate"]["files"].get("demo.md").is_none() {
                        return Err("INVALID_FILES");
                    }
                    base["exercise"] = ctx["exercise"].clone();
                } else {
                    if !ctx["interaction"].is_object() {
                        return Err("PREVIEW_UNAVAILABLE");
                    }
                    gex_core::checks::preview::interaction(ctx)?;
                    base["interaction"] = ctx["interaction"].clone();
                }
            }
        }
        if let Some(rows) = ctx.get("invariants") {
            base["invariants"] = rows.clone();
        }
        let pin = hash(&base)?;
        base["media"] = Value::Array(
            ctx["media"]
                .as_array()
                .ok_or("MISSING_CONTEXT")?
                .iter()
                .enumerate()
                .map(|(i, m)| json!({"image":i+1,"row":m["row"]}))
                .collect(),
        );
        for key in ["feedback", "preferences", "prior_rules", "clarifications"] {
            if !present(&base[key]) {
                base.as_object_mut().ok_or("INVALID_SCOPE")?.remove(key);
            }
        }
        let awaiting = v2 && gate == 4 && phase == "R2";
        let mut scope = Self {
            base,
            v2,
            pin,
            pins: json!({}),
            index: vec![],
            delayed: false,
            table: false,
            available: Available::new(),
            granted: Set::new(),
            prefetched: Set::new(),
            reads: 0,
            payload: Value::Null,
            trace: vec![],
            metrics: json!({}),
            awaiting,
            compare_handoff: awaiting && ctx["assured"] == true,
            max_turns: 1 + EXPANSIONS,
            research: None,
            originals: vec![],
        };
        scope.register_all(ctx, cat, gate, phase)?;
        scope.table = !v2 && scope.index.iter().filter(|r| !r.mandatory).count() > BATCH;
        scope.delayed = scope.index.iter().any(|r| r.delayed);
        if v2 && ctx["scoped_reads"] == true {
            scope.prepare(ctx);
            if !scope.delayed
                && ctx["library"]["frame_trial"] == false
                && let Some(rows) = ctx["prior_excerpts"].as_array()
            {
                scope.reuse(rows)?;
            }
        }
        scope.max_turns += usize::from(scope.delayed) + usize::from(awaiting);
        if awaiting {
            let payload = json!({"gate":4,"phase":"R2","files":ctx["candidate"]["files"],
                "contract":r#"只依据这些交付件，以接手者身份复述关键行为、失败恢复及不明确之处。只回 {"verdict":"RESTATE","behavior":"...","open_questions":[]}。"#});
            scope.save(payload, Available::new(), Set::new())?;
        } else {
            scope.commit(Set::new(), "必读", json!({}))?;
        }
        Ok(scope)
    }

    pub fn awaiting_restatement(&self) -> bool {
        self.awaiting
    }
    pub fn max_turns(&self) -> usize {
        self.max_turns
    }
    /// Only explicit disclosures, never the archive or candidate.
    pub fn originals(&self) -> Vec<Value> {
        let mut rows = self.originals.clone();
        for group in ["implementation_facts", "knowledge"] {
            for r in self.payload[group].as_array().into_iter().flatten() {
                if r["status"] == "valid"
                    && r["level"] == "evidence"
                    && matches!(
                        r["type"].as_str(),
                        Some("fact" | "constraint" | "implementation")
                    )
                    && let Some(body) = r["text"].as_str()
                {
                    rows.push(json!({"id":r["id"],"text":body,"kind":r["type"],"sha256":sha256(body.as_bytes())}));
                }
            }
        }
        rows
    }
    pub fn render(&self) -> &Value {
        &self.payload
    }
    pub fn usage(&self) -> Value {
        let mut usage = self.metrics.clone();
        if self.v2 {
            usage["versions"] = self.pins.clone();
            usage["reads"] = json!(self.trace);
            usage["unread"] = self.payload.get("directory").cloned().unwrap_or(json!([]));
            for k in ["frame", "restatement"] {
                if let Some(v) = self.base.get(k) {
                    usage[k] = v.clone();
                }
            }
        }
        usage
    }
    pub fn expand(&mut self, request: &Value) -> Result<()> {
        if !request.is_object() {
            return Err("BAD_READ");
        }
        if self.awaiting {
            if !fields(request, &["verdict", "behavior", "open_questions"]) {
                return Err("BAD_FORMAT");
            }
            if request["verdict"] != "RESTATE" {
                return Err("BAD_RESTATEMENT");
            }
            let questions = request["open_questions"]
                .as_array()
                .ok_or("BAD_RESTATEMENT")?;
            text(&request["behavior"])?;
            for q in questions {
                text(q)?;
            }
            let mut submission = json!({"restatement":request});
            if !questions.is_empty() {
                if self.compare_handoff {
                    let resolved = r#"{"status":"resolved","file":"交付文件名","quote":"此文件内的一段连续原文","reason":"如何解决此问题"}。quote 只逐字复制，不加书名、引号或解释"#;
                    submission["contract"] = json!(format!(
                        r#"{}逐项核对 restatement.open_questions。影响交付的缺口 REVISE 或 NEEDS_INPUT。PASS 顶层增加 question_checks，按顺序使用 Q1、Q2 等作为键。非阻断项填 {{"status":"minor","reason":"不影响实现和验收的具体理由"}}。已解决项填 {resolved}。"#,
                        text(&self.base["contract"])?
                    ));
                } else {
                    submission["contract"] = json!(format!(
                        r#"{}逐项核对 restatement.open_questions。影响交付的缺口 REVISE 或 NEEDS_INPUT。PASS 顶层增加 question_checks，按顺序使用 Q1、Q2 等作为键。每项填 {{"status":"resolved","reason":"交付件原文引句"}} 或{{"status":"minor","reason":"不影响实现和验收的具体理由"}}。"#,
                        text(&self.base["contract"])?
                    ));
                }
            }
            self.commit(self.granted.clone(), "必读", submission)?;
            self.awaiting = false;
            return Ok(());
        }
        if matches!(request["verdict"].as_str(), Some("SEARCH" | "OPEN")) {
            return self.lookup(request);
        }
        if self.delayed && request["verdict"] == "FRAME" {
            if !fields(request, &["verdict", "frame"]) {
                return Err("BAD_FORMAT");
            }
            if self.base.get("frame").is_some() || self.reads >= self.limit() {
                return Err("FRAME_CLOSED");
            }
            return self.commit(
                self.granted.clone(),
                "必读",
                json!({"frame":text(&request["frame"])?}),
            );
        }
        self.read_request(request)
    }
    pub fn finish(&mut self, answer: &mut Value) -> Result<()> {
        if self.awaiting {
            return Err("RESTATE_REQUIRED");
        }
        let count = self.base["restatement"]["open_questions"]
            .as_array()
            .map_or(0, Vec::len);
        if self.compare_handoff && answer["verdict"] == "PASS" {
            handoff::verify(&self.base, answer, &mut self.metrics)?;
        }
        if count == 0 || answer["verdict"] != "PASS" {
            return Ok(());
        }
        let results = answer["question_checks"]
            .as_object()
            .filter(|m| m.len() == count)
            .ok_or("UNCHECKED_RESTATEMENT")?;
        let files = self.base["candidate"]["files"]
            .as_object()
            .ok_or("INVALID_FILES")?;
        for i in 1..=count {
            let row = results
                .get(&format!("Q{i}"))
                .ok_or("UNCHECKED_RESTATEMENT")?;
            handoff::question(row, files, self.compare_handoff)?;
        }
        self.metrics["question_checks"] = answer
            .as_object_mut()
            .and_then(|m| m.remove("question_checks"))
            .ok_or("UNCHECKED_RESTATEMENT")?;
        Ok(())
    }
}
