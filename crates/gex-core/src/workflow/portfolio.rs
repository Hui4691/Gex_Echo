//! Shadow-only review of parent/child scope. Inputs are frozen ledger projections.
//! Never creates tasks, grants approval, or infers a decision from prose.
use crate::{
    checks::{ident, text},
    digest,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
type Result<T> = std::result::Result<T, &'static str>;
type Set = BTreeSet<String>;
mod design;
pub mod family;
mod handoff;
pub use design::design;
pub use handoff::handoffs;
const CONDITIONS: [&str; 5] = ["goal", "scope", "direction", "evidence", "acceptance"];

fn ids(list: &Value) -> Result<Set> {
    let items = list.as_array().ok_or("MISSING_LIST")?;
    let unique = items
        .iter()
        .map(|v| ident(v).map(str::to_owned))
        .collect::<Result<Set>>()?;
    if items.len() != unique.len() {
        return Err("DUPLICATE_ID");
    }
    Ok(unique)
}
fn pin(data: &Value) -> Result<String> {
    digest(data).map_err(|_| "INVALID_SOURCE")
}
fn index(list: &Value) -> Result<BTreeMap<String, &Value>> {
    let mut m = BTreeMap::new();
    for item in list.as_array().ok_or("MISSING_LIST")? {
        if m.insert(ident(&item["id"])?.into(), item).is_some() {
            return Err("DUPLICATE_ID");
        }
    }
    Ok(m)
}
/// The host supplies an already verified G1 packet and its independently
/// confirmed split selection. Matching an ID alone does not transfer coverage.
pub fn split(parent: &Value, children: &Value, approved: &Value) -> Result<Value> {
    if parent["gate"] != 1
        || parent["state"] != "APPROVED"
        || text(&parent["packet"]).is_err()
        || approved["parent"] != pin(parent)?
        || approved["children"] != pin(children)?
        || approved["action"] != "SPLIT"
    {
        return Err("SPLIT_NOT_CONFIRMED");
    }
    let mut records = preview_split(parent, children)?;
    records["simulation"] = json!(true);
    records["selection"] = json!(pin(approved)?);
    Ok(records)
}
/// Resolve a proposed set for display only. This projection carries no
/// selection, reservation or authority to launch children.
pub fn preview_split(parent: &Value, children: &Value) -> Result<Value> {
    let root = ident(&parent["task"])?;
    let decisions = index(&parent["decisions"])?;
    let entries = index(children)?;
    if entries.len() < 2
        || entries.contains_key(root)
        || entries.values().all(|v| v["track"] == "fast")
    {
        return Err("RECONSIDER_SPLIT");
    }
    let mut prior = BTreeMap::new();
    let mut records = json!({});
    let mut outcomes = Set::new();
    for (id, child) in &entries {
        let result = text(&child["result"])?;
        text(&child["owner"])?;
        text(&child["success"])?;
        if !outcomes.insert(result.trim().to_owned()) || child["independent"] != true {
            return Err("NOT_INDEPENDENT");
        }
        let dependencies = ids(&child["requires"])?;
        if dependencies.iter().any(|key| !entries.contains_key(key)) {
            return Err("ORPHAN");
        }
        prior.insert(id.clone(), dependencies);
        let requested = index(&child["inherits"])?;
        if requested.is_empty() {
            return Err("MISSING_PARENT_REFERENCE");
        }
        for (key, rule) in &decisions {
            if rule["status"] == "active"
                && ids(&rule["applies_to"])?.contains(id)
                && !requested.contains_key(key)
            {
                return Err("MISSING_PARENT_REFERENCE");
            }
        }
        let mut refs = vec![];
        for (key, request) in requested {
            let source = decisions.get(&key).ok_or("MISSING_PARENT_REFERENCE")?;
            if request["version"] != text(&source["version"])?
                || request["digest"] != pin(source)?
                || source["status"] != "active"
                || !ids(&source["applies_to"])?.contains(id)
            {
                return Err("STALE_PARENT");
            }
            refs.push(json!({"key":key,"mapping":source["mapping"],"version":request["version"],"digest":request["digest"]}));
        }
        let covered = &parent["coverage"][id];
        if CONDITIONS.iter().any(|k| {
            text(&child[*k]).is_ok() && text(&covered[*k]).is_ok() && child[*k] != covered[*k]
        }) {
            return Err("PARENT_CONFLICT");
        }
        let missing = CONDITIONS
            .into_iter()
            .filter(|k| text(&child[*k]).is_err() || child[*k] != covered[*k])
            .collect::<Vec<_>>();
        records[id] = json!({"start":if missing.is_empty(){2}else{1},"check":missing,"inherits":refs,"parent":parent["packet"],"requires":child["requires"]});
    }
    let mut waves = vec![];
    while !prior.is_empty() {
        let ready = prior
            .iter()
            .filter(|(_, v)| v.is_empty())
            .map(|(k, _)| k.clone())
            .collect::<Set>();
        if ready.is_empty() {
            return Err("CYCLE");
        }
        for id in &ready {
            prior.remove(id);
        }
        for deps in prior.values_mut() {
            deps.retain(|s| !ready.contains(s));
        }
        waves.push(ready);
    }
    Ok(json!({"children":records,"waves":waves}))
}

pub const CONTRACT: [&str; 8] = [
    "object",
    "key",
    "role",
    "state",
    "effective",
    "exception",
    "idempotence",
    "owner",
];
/// Lock the independent plan against the parent and boundary IDs before the
/// producer/consumer descriptions arrive. One review never covers a second edge.
pub struct Joint {
    parent: String,
    edge: Value,
    risks: Set,
    plan: String,
    mechanism: Option<(String, [String; 2])>,
}
impl Joint {
    pub fn freeze(parent: &Value, edge: &Value, plan: &Value) -> Result<Self> {
        let from = ident(&edge["from"])?;
        let to = ident(&edge["to"])?;
        if from == to
            || !ids(&parent["children"][to]["requires"])?.contains(from)
            || parent["children"][from].is_null()
        {
            return Err("BAD_EDGE");
        }
        let risks = ids(&plan["checks"])?;
        if risks.is_empty() || plan["edge"] != pin(edge)? || plan["parent"] != pin(parent)? {
            return Err("MISSING_PLAN");
        }
        Ok(Self {
            parent: pin(parent)?,
            edge: edge.clone(),
            risks,
            plan: pin(plan)?,
            mechanism: None,
        })
    }
    fn approved_mapping(&self, scope: &Value, field: &str, m: &Value) -> bool {
        ["from", "to"].iter().all(|side| {
            scope["children"][text(&self.edge[*side]).unwrap_or_default()]["inherits"]
                .as_array()
                .is_some_and(|refs| {
                    refs.iter().any(|r| {
                        r["digest"] == m["authority"]
                            && r["mapping"][field]
                                == json!({"from":m["from"],"to":m["to"],"trigger":m["trigger"]})
                    })
                })
        })
    }
    fn validate(
        &self,
        scope: &Value,
        left: &Value,
        right: &Value,
        review: &Value,
        gate: u8,
    ) -> Result<Vec<String>> {
        if pin(scope)? != self.parent
            || review["plan"] != self.plan
            || review["from"] != pin(left)?
            || review["to"] != pin(right)?
            || left["id"] != self.edge["from"]
            || right["id"] != self.edge["to"]
            || left["gate"] != gate
            || right["gate"] != gate
        {
            return Err("STALE_PAIR");
        }
        let checks = index(&review["observations"])?;
        if checks.keys().ne(self.risks.iter())
            || checks.values().any(|v| {
                text(&v["actual"]).is_err()
                    || !matches!(v["status"].as_str(), Some("match" | "unknown" | "conflict"))
            })
        {
            return Err("UNRESOLVED_RISK");
        }
        Ok(checks
            .into_iter()
            .filter(|(_, v)| v["status"] != "match")
            .map(|(id, _)| id)
            .collect())
    }
    pub fn before_prototype(
        &mut self,
        scope: &Value,
        left: &Value,
        right: &Value,
        review: &Value,
    ) -> Result<Value> {
        self.mechanism = None;
        let unresolved = self.validate(scope, left, right, review, 2)?;
        let mut conflicts = vec![];
        for field in CONTRACT {
            let out = text(&left["output"][field])?;
            let input = text(&right["input"][field])?;
            if out != input {
                let m = &right["mapping"][field];
                if m["from"] != out
                    || m["to"] != input
                    || text(&m["trigger"]).is_err()
                    || !self.approved_mapping(scope, field, m)
                {
                    conflicts.push(field);
                }
            }
        }
        if !conflicts.is_empty() {
            // Surface concrete contract failures even when a reviewer lacks evidence.
            // They direct repair only and never create a release seal.
            let mut repair = json!({"return_gate":2,"pair":self.edge,"conflicts":conflicts});
            if !unresolved.is_empty() {
                repair["unresolved"] = json!(unresolved);
            }
            return Ok(repair);
        }
        if !unresolved.is_empty() {
            return Err("UNRESOLVED_RISK");
        }
        let designs = [
            text(&left["design"])?.to_owned(),
            text(&right["design"])?.to_owned(),
        ];
        let seal = pin(&json!([self.parent, self.plan, left, right, review]))?;
        self.mechanism = Some((seal.clone(), designs));
        Ok(json!({"ready":seal}))
    }
    pub fn check_packages(&self, scope: &Value, left: &Value, right: &Value) -> Result<()> {
        let (seal, designs) = self.mechanism.as_ref().ok_or("MECHANISM_REQUIRED")?;
        if pin(scope)? != self.parent
            || left["id"] != self.edge["from"]
            || right["id"] != self.edge["to"]
            || left["gate"] != 4
            || right["gate"] != 4
        {
            return Err("STALE_PAIR");
        }
        for (item, design) in [left, right].into_iter().zip(designs) {
            if item["design"].as_str() != Some(design.as_str()) {
                return Err("STALE_DESIGN");
            }
            if !ids(&item["joints"])?.contains(seal)
                || item["state"] != "CLOSED"
                || text(&item["package"]).is_err()
            {
                return Err("NO_DELIVERY");
            }
        }
        Ok(())
    }
    pub fn delivery(
        &self,
        scope: &Value,
        left: &Value,
        right: &Value,
        review: &Value,
    ) -> Result<Value> {
        let (seal, _) = self.mechanism.as_ref().ok_or("MECHANISM_REQUIRED")?;
        if !self.validate(scope, left, right, review, 4)?.is_empty() {
            return Err("UNRESOLVED_RISK");
        }
        self.check_packages(scope, left, right)?;
        let route = &review["journey"];
        for key in [
            "create",
            "handoff",
            "consume",
            "change",
            "recover",
            "order",
            "compatibility",
        ] {
            text(&route[key])?;
        }
        if review["resolved"] != true {
            return Err("OPEN_GOAL");
        }
        Ok(
            json!({"parent":self.parent,"edge":self.edge,"seal":seal,"delivery":pin(&json!([seal,left,right,review]))?}),
        )
    }
}
/// Re-evaluate every edge against current G4 packages. Caller cannot replace
/// live checks with a collection of previously passing receipts.
pub fn journey(
    scope: &Value,
    packages: &Value,
    checks: &[(&Joint, &Value)],
    goals: &Value,
) -> Result<Value> {
    let children = scope["children"].as_object().ok_or("EMPTY_SPLIT")?;
    let by_id = index(packages)?;
    if children.is_empty() || by_id.len() != children.len() {
        return Err("INCOMPLETE_SET");
    }
    let mut pending = BTreeSet::new();
    for (key, child) in children {
        let part = by_id.get(key).ok_or("INCOMPLETE_SET")?;
        if part["gate"] != 4 || part["state"] != "CLOSED" || part["selection"] != scope["selection"]
        {
            return Err("NO_DELIVERY");
        }
        text(&part["package"])?;
        for source in ids(&child["requires"])? {
            pending.insert((source, key.clone()));
        }
    }
    let mut evidence = Vec::new();
    for (joint, review) in checks {
        let from = ident(&joint.edge["from"])?;
        let to = ident(&joint.edge["to"])?;
        if !pending.remove(&(from.to_owned(), to.to_owned())) {
            return Err("BAD_EDGE");
        }
        evidence.push(joint.delivery(
            scope,
            by_id.get(from).ok_or("ORPHAN")?,
            by_id[to],
            review,
        )?);
    }
    if !pending.is_empty() {
        return Err("INCOMPLETE_SET");
    }
    if goals["scope"] != pin(scope)?
        || goals["packages"] != pin(packages)?
        || goals["resolved"] != true
    {
        return Err("OPEN_GOAL");
    }
    text(&goals["result"])?;
    Ok(json!({"simulation":true,"observations":evidence,"result":pin(goals)?}))
}
#[cfg(test)]
mod tests;
