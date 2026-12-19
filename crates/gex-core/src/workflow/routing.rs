//! Shared by both entrances. No workflow writes, notifications or owner decisions.
//! Shadow results are derived from evidence and never reduce a live review floor.
use super::*;
use crate::{
    checks::{ident, text},
    digest,
};
use std::collections::BTreeSet;
mod review;
const F2_FIELDS: &[&str] = &[
    "before",
    "after",
    "design",
    "verification",
    "adjacent",
    "prd",
    "delivery",
];
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Legacy,
    FinalOnly,
    Both,
    RequireAllGates,
}

fn split(r: &Value) -> Option<BTreeSet<&str>> {
    let ids = r["items"].as_array()?;
    let unique = ids
        .iter()
        .map(|v| text(v).ok().map(str::trim))
        .collect::<Option<BTreeSet<_>>>()?;
    (unique.len() == ids.len() && unique.len() > 1).then_some(unique)
}
// Compare independent quotes, then derive their order from the original request.
// An attachment, an ambiguous occurrence or overlapping spans cannot establish
// two separate owner requests.
fn separate_items<'a>(body: &Value, entries: &'a Value) -> Option<Vec<&'a str>> {
    let requested = split(&body["W"]["risk"])?;
    if requested != split(&body["R1"]["risk"])? {
        return None;
    }
    let request = text(&entries["row1"]).ok()?;
    let mut spans = Vec::new();
    for item in requested {
        let start = request.find(item)?;
        if request.rfind(item)? != start {
            return None;
        }
        spans.push((start, start + item.len()));
    }
    spans.sort_unstable();
    if spans.windows(2).any(|w| w[0].1 > w[1].0) {
        return None;
    }
    Some(spans.into_iter().map(|(i, j)| &request[i..j]).collect())
}

fn veto(check: &Value) -> bool {
    !check.is_null()
        && (Reviews::risk(check) != Reviews::Final
            || !matches!(check.get("track"), None | Some(Value::String(_)))
            || check.get("track").is_some_and(|v| v != "local"))
}

/// A scope decision precedes detailed design. It never approves a split.
pub fn intake_route(body: &Value, entries: &Value) -> Option<Value> {
    let w = &body["W"]["risk"]["track"];
    let plan = &body["R1"]["risk"]["track"];
    if w == "coupled" || plan == "coupled" {
        return Some(json!({"track":"parent","split_after":"approved_G1"}));
    }
    if w == "mixed" && plan == "mixed" && !veto(&body["R2"]["risk"]) {
        let items = separate_items(body, entries)?;
        return Some(json!({"track":"separate","items":items,"requires_owner":true}));
    }
    None
}

/// The plan and draft come from independently frozen calls, never a W vote
/// copied into the review prompt. Uncertain or conflicting opinions are costly.
pub fn shadow(body: &Value, policy: Policy) -> Value {
    let w = &body["W"]["risk"];
    let plan = &body["R1"]["risk"];
    let check = &body["R2"]["risk"];
    let veto = veto(check);
    let high = Reviews::Final.required(1, body) == Reviews::Each
        || [w, plan, check].iter().any(|r| r["track"] == "sensitive");
    let result = if let Some(route) = intake_route(body, &body["entries"]) {
        route
    } else if policy != Policy::RequireAllGates
        && !veto
        && body["W"]["disposition"] == "proceed"
        && body["R2"]["disposition"] == "proceed"
        && ["W", "R1", "R2"]
            .iter()
            .all(|p| body[p]["verdict"] == "PASS")
        && [w, plan].iter().all(|r| {
            Reviews::risk(r) == Reviews::Final
                && r["track"] == "local"
                && text(&r["boundary"]).is_ok()
                && text(&r["rollback"]).is_ok()
        })
        && body["W"]["changes"]
            .as_object()
            .is_some_and(|m| m.is_empty())
        && body["W"]
            .get("qualifications")
            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
    {
        json!({"track":"fast","stops":if policy==Policy::Both {json!(["F1","F2"])} else {json!(["F2"])},"requires_opt_in":policy==Policy::Legacy})
    } else {
        json!({"track":"standard","review_veto":veto,"force_each":high || policy==Policy::RequireAllGates})
    };
    json!({"simulation":true,"route":result})
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum State {
    F1,
    F1Review,
    F1Confirmation,
    F2Plan,
    F2Review,
    F2,
    F2Confirmation,
    Delivered,
    Standard(u8),
    ScopeDecision,
}
pub struct FastLab {
    state: State,
    policy: Policy,
    standard: Reviews,
    version: String,
    plan: Value,
    entries: Value,
    history: Vec<Value>,
    reviewed_scope: Option<Value>,
    disclosed: BTreeSet<String>,
    owner_receipts: BTreeSet<String>,
}

impl FastLab {
    pub fn open(body: &Value, policy: Policy, standard: Reviews) -> Result<Self> {
        if !matches!(policy, Policy::FinalOnly | Policy::Both)
            || shadow(body, policy)["route"]["track"] != "fast"
        {
            return Err("STANDARD_REQUIRED");
        }
        // Host-only projection, reconstructed from the completed W invocation.
        let basis = &body["fast_basis"];
        if ["task", "source", "trace"]
            .iter()
            .any(|key| ident(&basis[key]).is_err())
            || basis["generation"].as_i64().is_none_or(|n| n < 1)
        {
            return Err("UNBOUND_SOURCE");
        }
        let disclosed: BTreeSet<_> = basis["originals"]
            .as_object()
            .ok_or("UNBOUND_SOURCE")?
            .iter()
            .filter_map(|(id, pin)| {
                pin.as_str()
                    .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                    .map(|_| id.clone())
            })
            .collect();
        if disclosed.is_empty() {
            return Err("UNBOUND_SOURCE");
        }
        let plan = &body["R1"]["plan"];
        crate::checks::plan(
            plan,
            &json!({"gate":1,"assured":true,"entries":body["entries"]}),
        )?;
        Ok(Self {
            plan: plan.clone(),
            entries: body["entries"].clone(),
            reviewed_scope: None,
            disclosed,
            state: State::F1,
            policy,
            standard,
            version: digest(&json!([body, policy == Policy::Both, standard.count()]))
                .map_err(|_| "BAD_SOURCE")?,
            history: vec![],
            owner_receipts: BTreeSet::new(),
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    /// Frozen transitions for review and handoff. These are not standard gate approvals.
    pub fn history(&self) -> &[Value] {
        &self.history
    }
    pub fn policy(&self) -> Policy {
        self.policy
    }
    pub fn pin(&self) -> &str {
        &self.version
    }
    pub fn standard(&self) -> Reviews {
        self.standard
    }
    /// Each record includes the full immutable output and the previous revision.
    fn record(&mut self, next: State, body: &Value) -> Result<()> {
        self.append(next, body, None)
    }
    fn escalate(&mut self, packet: &Value, reason: &'static str) -> Result<()> {
        self.append(State::Standard(1), packet, Some(reason))?;
        self.standard = Reviews::Each;
        Ok(())
    }
    fn append(&mut self, next: State, body: &Value, reason: Option<&str>) -> Result<()> {
        let mut event = json!({"from":format!("{:?}",self.state),"to":format!("{next:?}"),"previous":self.version,"body":body});
        if let Some(reason) = reason {
            event["escalation"] = json!(reason);
        }
        self.version = digest(&event).map_err(|_| "BAD_SOURCE")?;
        self.history.push(event);
        self.state = next;
        Ok(())
    }
    fn valid_evidence(&self, w: &Value, first: bool) -> bool {
        let mut used = BTreeSet::new();
        w["evidence"].as_array().is_some_and(|a| {
            !a.is_empty()
                && a.iter().all(|v| {
                    ident(v).is_ok_and(|id| {
                        self.disclosed.contains(id)
                            && (first
                                || self.reviewed_scope.is_none()
                                || self.entries.get(id).is_some())
                            && used.insert(id)
                    })
                })
        })
    }
    pub fn submit(&mut self, pin: &str, packet: &Value) -> Result<()> {
        if pin != self.pin() || !matches!(self.state, State::F1Review | State::F2Review) {
            return Err("STALE");
        }
        let first = self.state == State::F1Review;
        let w = &packet["draft"];
        let r = &packet["review"];
        self.check_review(w, r)?;
        if r["scope_changed"] == true {
            return self.record(State::ScopeDecision, packet);
        }
        if w["impact"] != "local" || r["impact"] != "local" || r["verdict"] != "PASS" {
            // Only a separately signed standard G1 can ever move the restart past G1.
            return self.escalate(
                packet,
                if r["verdict"] != "PASS" {
                    "REVIEW_VETO"
                } else {
                    "NON_LOCAL_IMPACT"
                },
            );
        }
        if !self.valid_evidence(w, first) {
            return self.escalate(packet, "NO_EVIDENCE");
        }
        let fields: &[&str] = if first {
            &["current", "goal", "change", "boundary", "risk", "rollback"]
        } else {
            F2_FIELDS
        };
        for key in fields {
            text(&w[key])?;
        }
        self.record(
            match (first, self.policy) {
                (true, Policy::Both) => State::F1Confirmation,
                (true, _) => State::F2Plan,
                _ => State::F2Confirmation,
            },
            packet,
        )
    }
    /// Resume only machine steps. Owner events must already be in the
    /// verified prefix, never supplied by a candidate or shadow transcript.
    pub fn resume_verified(mut self, events: &[Value], expected: &str) -> Result<Self> {
        let n = self.history.len();
        if n < 2 || events.len() > 7 || !events.starts_with(&self.history) {
            return Err("STALE");
        }
        for event in &events[n..] {
            let pin = text(&event["previous"])?;
            let body = &event["body"];
            match self.state {
                State::F2Plan => self.freeze_plan(pin, body)?,
                State::F2 => self.freeze_draft(pin, body)?,
                State::F2Review => self.submit(pin, body)?,
                _ => return Err("STALE"),
            }
            if self.history.last() != Some(event) {
                return Err("STALE");
            }
        }
        if self.pin() != expected {
            return Err("STALE");
        }
        Ok(self)
    }

    /// Only the host can validate the authenticated request and its notice.
    pub fn confirm_bound(&mut self, key: &str) -> Result<()> {
        let next = match self.state {
            State::F1Confirmation => State::F2Plan,
            State::F2Confirmation => State::Delivered,
            _ => return Err("NO_CONFIRMATION"),
        };
        if key.len() != 64
            || !key.bytes().all(|b| b.is_ascii_hexdigit())
            || !self.owner_receipts.insert(key.to_owned())
        {
            return Err("STALE");
        }
        self.record(next, &json!({"owner_receipt":key}))
    }
    /// Replay a saved shadow history against a fresh host projection.
    /// The expected head must come from the host, never from the history.
    pub fn restore(mut self, events: &[Value], expected: &str) -> Result<Self> {
        // Recompute inherited F1 from the verified ledger before replaying F2.
        let prefix = if self.reviewed_scope.is_some() { 2 } else { 0 };
        if self.history.len() != prefix || events.len() > 7 || !events.starts_with(&self.history) {
            return Err("STALE");
        }
        for event in &events[prefix..] {
            let previous = text(&event["previous"])?;
            let body = &event["body"];
            match self.state {
                State::F1 | State::F2 => self.freeze_draft(previous, body)?,
                State::F2Plan => self.freeze_plan(previous, body)?,
                State::F1Review | State::F2Review => self.submit(previous, body)?,
                State::ScopeDecision | State::F1Confirmation | State::F2Confirmation => {
                    self.owner(previous, text(&body["simulation_owner_receipt"])?)?;
                }
                _ => return Err("STALE"),
            }
            if self.history.last() != Some(event) {
                return Err("STALE");
            }
        }
        if self.pin() != expected {
            return Err("STALE");
        }
        Ok(self)
    }
    /// Owner-only projection. Read the reason from the actual stopping phase.
    pub fn scope_notice(&self) -> Result<Value> {
        if self.state() != State::ScopeDecision {
            return Err("NO_SCOPE_DECISION");
        }
        let event = self.history().last().ok_or("STALE")?;
        let body = &event["body"];
        let (phase, reason) = match event["from"].as_str() {
            Some("F2Plan") => ("R1", &body["reason"]),
            Some("F2") => ("W", &body["reason"]),
            Some("F2Review") => ("R2", &body["review"]["reason"]),
            _ => return Err("STALE"),
        };
        let detail = reason
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("工作稿提出范围变化，尚缺具体差异。请先明确允许变更的对象和边界。");
        Ok(
            json!({"simulation":true,"state":"ScopeDecision","phase":phase,
            "detail":detail,"head":self.pin(),"requires_owner":true}),
        )
    }

    pub fn owner(&mut self, pin: &str, record: &str) -> Result<()> {
        // Only host-generated confirmation events consume a receipt. A draft
        // cannot reserve an identifier by injecting a similarly named field.
        if pin != self.pin()
            || record.trim().is_empty()
            || self.owner_receipts.contains(record.trim())
        {
            return Err("STALE");
        }
        let next = match self.state {
            State::F1Confirmation => State::F2Plan,
            State::F2Confirmation => State::Delivered,
            State::ScopeDecision => State::Standard(1),
            _ => return Err("NO_CONFIRMATION"),
        };
        self.record(next, &json!({"simulation_owner_receipt":record}))?;
        self.owner_receipts.insert(record.trim().to_owned());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
