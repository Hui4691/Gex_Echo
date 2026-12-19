use super::*;

impl FastLab {
    /// Host-only mapping of the checked G1 claims. Keep the original trace
    /// distinct from a new model response. This never creates a signature.
    pub fn from_reviewed(body: &Value, policy: Policy, standard: Reviews) -> Result<Self> {
        let mut lab = Self::open(body, policy, standard)?;
        let w = &body["W"];
        let r = &body["R2"];
        let analysis = &r["analysis"];
        let risk = &w["risk"];
        // Only W and R1 are asked to classify. open() already rejects an explicit R2 veto.
        if Reviews::risk(&r["risk"]) != Reviews::Final {
            return Err("STANDARD_REQUIRED");
        }
        let frozen = &body["fast_basis"]["reviewed"];
        let rules = frozen["rules"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("BAD_CHAIN")?;
        let mut scope = json!({"rules":rules});
        for key in ["decisions", "clarifications"] {
            if let Some(data) = frozen.get(key) {
                scope[key] = data.clone();
            }
        }
        for (key, other) in [("process", "need"), ("feasibility", "current")] {
            if text(&analysis[key])? != text(&analysis[other])? {
                scope[key] = analysis[key].clone();
            }
        }
        lab.reviewed_scope = Some(scope);
        let sources: BTreeSet<_> = lab
            .plan
            .as_array()
            .ok_or("PLAN")?
            .iter()
            .map(|row| ident(&row["source"]))
            .collect::<Result<_>>()?;
        let draft = json!({"current":analysis["current"],"goal":analysis["need"],"change":analysis["direction"],
            "boundary":risk["boundary"],"rollback":risk["rollback"],"risk":risk["reason"],
            "impact":"local","evidence":sources,"inherited":text(&w["evidence"])?});
        let results = r["observations"]
            .as_array()
            .ok_or("UNBOUND_REVIEW")?
            .iter()
            .map(|v| json!({"id":v["id"],"actual":v["actual"]}))
            .collect::<Vec<_>>();
        lab.freeze_draft(&lab.version.clone(), &draft)?;
        let review = json!({"verdict":r["verdict"],"reason":r["risk"]["reason"],"impact":"local",
            "observations":results,"draft":digest(&draft).map_err(|_|"BAD_SOURCE")?,
            "plan":lab.review_basis()?["binding"],"inherited":text(&r["evidence"])?});
        lab.submit_review(&lab.version.clone(), &review)?;
        Ok(lab)
    }

    /// Only the verified local scope is eligible for simulated handoff.
    /// Do not export the underlying task entries, clarifications or personal data.
    pub fn delivery_rules(&self) -> Result<&[Value]> {
        if self.state != State::Delivered {
            return Err("FAST_NOT_DELIVERED");
        }
        self.reviewed_scope
            .as_ref()
            .and_then(|scope| scope["rules"].as_array())
            .map(Vec::as_slice)
            .ok_or("UNBOUND_SOURCE")
    }

    /// F1 reuses the verified independent G1 plan. Only F2 needs a new one.
    /// Project no W draft or later review into the planning call.
    pub fn planning_basis(&self) -> Result<Value> {
        if self.state != State::F2Plan {
            return Err("STALE");
        }
        let first = &self.history.first().ok_or("STALE")?["body"];
        let mut scope = self.reviewed_scope.clone().unwrap_or_else(|| json!({}));
        for field in [
            "current", "goal", "change", "boundary", "risk", "rollback", "evidence",
        ] {
            scope[field] = first[field].clone();
        }
        Ok(json!({"scope":scope,"entries":self.entries,"previous":self.pin()}))
    }

    pub fn freeze_plan(&mut self, pin: &str, plan: &Value) -> Result<()> {
        if pin != self.pin() {
            return Err("STALE");
        }
        let basis = self.planning_basis()?;
        // A planning veto is a complete, exclusive response. Never accept
        // an incomplete plan as a veto or forward a veto to the writer.
        if plan.is_object() {
            crate::checks::exact(plan, &["stop", "reason"])?;
            text(&plan["reason"])?;
            return match text(&plan["stop"])? {
                "sensitive" => self.escalate(plan, "NON_LOCAL_IMPACT"),
                "missing_evidence" => self.escalate(plan, "NO_EVIDENCE"),
                "scope_changed" => self.record(State::ScopeDecision, plan),
                _ => Err("PLAN"),
            };
        }
        let mut entries = basis["entries"].clone();
        for source in basis["scope"]["evidence"].as_array().ok_or("NO_EVIDENCE")? {
            entries[ident(source)?] = Value::Null;
        }
        crate::checks::plan(
            plan,
            &json!({"entries":entries,"gate":2,"assured":self.reviewed_scope.is_some()}),
        )?;
        if let Some(scope) = &self.reviewed_scope {
            crate::checks::upstream_plan(&json!({"prior_rules":[scope["rules"]]}), plan)?;
        }
        self.record(State::F2, plan)?;
        self.plan = plan.clone();
        Ok(())
    }

    pub fn freeze_draft(&mut self, pin: &str, draft: &Value) -> Result<()> {
        if pin != self.pin() {
            return Err("STALE");
        }
        let next = match self.state {
            State::F1 => State::F1Review,
            State::F2 => State::F2Review,
            _ => return Err("STALE"),
        };
        if !draft.is_object() || draft.get("scope_changed").is_some_and(|v| !v.is_boolean()) {
            return Err("INVALID_SCOPE");
        }
        if draft["scope_changed"] == true {
            return self.record(State::ScopeDecision, draft);
        }
        // Reviewed F2 has a fixed, narrow payload. Never ask R2 to rescue
        // an out-of-scope draft or pass through untrusted side channels.
        if self.state == State::F2
            && self.reviewed_scope.is_some()
            && let Some(reason) = self.preflight(draft)
        {
            return self.escalate(draft, reason);
        }
        self.record(next, draft)
    }

    fn preflight(&self, draft: &Value) -> Option<&'static str> {
        if draft.get("impact").and_then(Value::as_str) != Some("local") {
            return Some("NON_LOCAL_IMPACT");
        }
        if !self.valid_evidence(draft, false) {
            return Some("NO_EVIDENCE");
        }
        for &key in F2_FIELDS {
            if text(&draft[key]).is_err() {
                return Some("INCOMPLETE_DRAFT");
            }
        }
        const ALLOWED: &[&str] = &["impact", "evidence", "scope_changed"];
        if draft.as_object().is_none_or(|obj| {
            obj.keys()
                .any(|k| !ALLOWED.contains(&k.as_str()) && !F2_FIELDS.contains(&k.as_str()))
        }) {
            return Some("UNEXPECTED_FIELD");
        }
        None
    }

    /// Only R2 receives both the pinned plan and the current frozen draft.
    pub fn review_basis(&self) -> Result<Value> {
        if !matches!(self.state, State::F1Review | State::F2Review) {
            return Err("STALE");
        }
        let draft = &self.history.last().ok_or("STALE")?["body"];
        Ok(
            json!({"draft":draft,"plan":self.plan,"binding":digest(&json!([self.pin(),self.plan])).map_err(|_|"BAD_SOURCE")?}),
        )
    }

    /// The reviewer returns only its result. Reattach the frozen draft locally.
    pub fn submit_review(&mut self, pin: &str, review: &Value) -> Result<()> {
        let draft = &self.history.last().ok_or("STALE")?["body"];
        self.submit(pin, &json!({"draft":draft,"review":review}))
    }

    pub(super) fn check_review(&self, draft: &Value, review: &Value) -> Result<()> {
        let basis = self.review_basis()?;
        if review.get("scope_changed").is_some_and(|v| !v.is_boolean())
            || text(&review["reason"]).is_err()
            || draft != &basis["draft"]
            || review["draft"] != digest(draft).map_err(|_| "BAD_SOURCE")?
            || review["plan"] != basis["binding"]
            || !observations(&self.plan, &review["observations"])
        {
            return Err("UNBOUND_REVIEW");
        }
        Ok(())
    }
}

fn observations(plan: &Value, results: &Value) -> bool {
    let Some(plan) = plan.as_array() else {
        return false;
    };
    if plan.is_empty() {
        return false;
    }

    let mut ids = BTreeSet::new();
    for step in plan {
        let Some(id) = step.get("id").and_then(Value::as_str) else {
            return false;
        };
        if !ids.insert(id) {
            return false;
        }
    }

    let Some(results) = results.as_array() else {
        return false;
    };
    if results.len() != ids.len() {
        return false;
    }

    for row in results {
        let Some(obj) = row.as_object() else {
            return false;
        };
        if obj.len() != 2 || !obj.contains_key("id") || !obj.contains_key("actual") {
            return false;
        }
        let Some(id) = obj.get("id").and_then(Value::as_str) else {
            return false;
        };
        let Some(actual) = obj.get("actual").and_then(Value::as_str) else {
            return false;
        };
        if actual.trim().is_empty() || !ids.remove(id) {
            return false;
        }
    }
    ids.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_reordered_matching_results() {
        let plan = json!([
            {"id": "a", "step": "parse", "expected": "ok"},
            {"id": "b", "step": "render", "expected": "done"}
        ]);
        let results = json!([
            {"id": "b", "actual": " done "},
            {"id": "a", "actual": "ok"}
        ]);
        assert!(observations(&plan, &results));
    }

    #[test]
    fn rejects_duplicate_and_missing_results() {
        let plan = json!([
            {"id": "a", "step": "parse", "expected": "ok"},
            {"id": "b", "step": "render", "expected": "done"}
        ]);
        let duplicate = json!([
            {"id": "a", "actual": "ok"},
            {"id": "a", "actual": "ok"}
        ]);
        let missing = json!([
            {"id": "a", "actual": "ok"}
        ]);
        assert!(!observations(&plan, &duplicate));
        assert!(!observations(&plan, &missing));
    }
}
