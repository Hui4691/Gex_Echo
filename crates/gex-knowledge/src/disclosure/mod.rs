//! Each Scope is created by a trusted host for one validated lease. The client
//! may request items from the current directory, never a new path, role or source.
mod index;
mod prefetch;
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
    max_turns: usize,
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
            max_turns: 1 + EXPANSIONS,
        };
        scope.register_all(ctx, cat, gate, phase)?;
        scope.table = !v2 && scope.index.iter().filter(|r| !r.mandatory).count() > BATCH;
        scope.delayed = scope.index.iter().any(|r| r.delayed);
        if v2 && ctx["scoped_reads"] == true {
            scope.prepare(ctx);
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
                submission["contract"] = json!(format!(
                    r#"{}逐项核对 restatement.open_questions。影响交付的缺口 REVISE 或 NEEDS_INPUT。PASS 顶层增加 question_checks，按顺序使用 Q1、Q2 等作为键。每项填 {{"status":"resolved","reason":"交付件原文引句"}} 或{{"status":"minor","reason":"不影响实现和验收的具体理由"}}。"#,
                    text(&self.base["contract"])?
                ));
            }
            self.commit(self.granted.clone(), "必读", submission)?;
            self.awaiting = false;
            return Ok(());
        }
        if self.delayed && request["verdict"] == "FRAME" {
            if !fields(request, &["verdict", "frame"]) {
                return Err("BAD_FORMAT");
            }
            if self.base.get("frame").is_some() || self.reads >= EXPANSIONS {
                return Err("FRAME_CLOSED");
            }
            return self.commit(
                self.granted.clone(),
                "必读",
                json!({"frame":text(&request["frame"])?}),
            );
        }
        let mut request = request.clone();
        let purpose = if self.v2
            && let Some(value) = request.as_object_mut().and_then(|m| m.remove("purpose"))
        {
            Some(text(&value)?.to_string())
        } else {
            None
        };
        let short = fields(&request, &["verdict", "ids"]);
        if request["verdict"] != "READ" || !(short || fields(&request, &["verdict", "items"])) {
            return Err("BAD_READ");
        }
        let selection = request[if short { "ids" } else { "items" }]
            .as_array()
            .filter(|a| (1..=BATCH).contains(&a.len()))
            .ok_or("BAD_READ")?;
        if self.reads >= EXPANSIONS {
            return Err("DISCLOSURE_BUDGET");
        }
        let mut extra = self.granted.clone();
        for item in selection {
            if !short && !fields(item, &["id", "version"]) {
                return Err("BAD_READ");
            }
            let id = if short { item } else { &item["id"] }
                .as_str()
                .ok_or("NOT_AVAILABLE")?;
            let version = self.available.get(id).ok_or("NOT_AVAILABLE")?;
            if !short && item["version"] != *version || !extra.insert(id.into()) {
                return Err("NOT_AVAILABLE");
            }
        }
        if purpose.is_none()
            && self
                .index
                .iter()
                .any(|r| r.implementation && extra.contains(&r.id) && !self.granted.contains(&r.id))
        {
            return Err("IMPLEMENTATION_QUESTION_REQUIRED");
        }
        self.commit(extra, purpose.as_deref().unwrap_or("按需补读"), json!({}))
    }

    pub fn finish(&mut self, answer: &mut Value) -> Result<()> {
        if self.awaiting {
            return Err("RESTATE_REQUIRED");
        }
        let count = self.base["restatement"]["open_questions"]
            .as_array()
            .map_or(0, Vec::len);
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
            if !fields(row, &["status", "reason"]) {
                return Err("BAD_FORMAT");
            }
            let reason = text(&row["reason"])?.trim();
            match row["status"].as_str() {
                Some("resolved")
                    if !files
                        .values()
                        .any(|v| v.as_str().is_some_and(|s| s.contains(reason))) =>
                {
                    return Err("RESTATE_QUOTE_MISMATCH");
                }
                Some("resolved" | "minor") => {}
                _ => return Err("OPEN_DELIVERY_GAP"),
            }
        }
        self.metrics["question_checks"] = answer
            .as_object_mut()
            .and_then(|m| m.remove("question_checks"))
            .ok_or("UNCHECKED_RESTATEMENT")?;
        Ok(())
    }
}
