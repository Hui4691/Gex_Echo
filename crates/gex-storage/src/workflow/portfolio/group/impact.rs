//! Compare signed parent dependencies with a conservative all-child review.
//! Preview only. No proposal can mutate an approval or dispatch work.
use super::*;
use gex_core::records::Dependencies;

pub(super) fn reach(
    members: &Value,
    direct: &BTreeSet<String>,
    complete: bool,
    projected: &BTreeMap<String, u8>,
) -> Checked<Value> {
    let rows = members.as_object().ok_or(CHANGED)?;
    let mut targets = projected.clone();
    let mut links = vec![];
    for (id, row) in rows {
        if !complete || direct.contains(id) {
            targets.insert(id.clone(), 1u8);
        }
        for item in row["requires"].as_array().ok_or(CHANGED)? {
            let source = text(item)?;
            ensure(rows.contains_key(source), "ORPHAN")?;
            links.push((source, id.as_str()));
        }
    }
    loop {
        let n = targets.len();
        for &(source, id) in &links {
            if targets.contains_key(source) {
                let gate = rows[id]["gate"].as_u64().ok_or(CHANGED)?;
                targets
                    .entry(id.to_owned())
                    .or_insert(if gate == 1 { 1 } else { 2 });
            }
        }
        if targets.len() == n {
            break;
        }
    }
    let mut recheck = vec![];
    let mut affected = json!({});
    let mut outside = json!({});
    for (id, row) in rows {
        if let Some(first) = targets.get(id) {
            let causes: Vec<_> = links
                .iter()
                .filter(|(from, to)| *to == id && targets.contains_key(*from))
                .map(|e| e.0)
                .collect();
            let why = if !complete {
                "missing_evidence"
            } else if direct.contains(id) {
                "inherited"
            } else if projected.contains_key(id) {
                "projected_memory"
            } else {
                "handoff"
            };
            affected[id] = json!({"earliest":first,"via":causes,"basis":why,
                "action":if row["state"]=="CLOSED"{"review_revision_keep_archive"}else{"review_in_flight"}});
        } else {
            outside[id] = json!("签认范围未继承此决定，也没有从受影响子单到本单的交接路径。");
        }
    }
    for (from, to) in links {
        if targets.contains_key(from) || targets.contains_key(to) {
            recheck.push(json!({"from":from,"to":to,"gates":[2,4]}));
        }
    }
    Ok(
        json!({"affected":affected,"outside":outside,"handoffs":recheck,
        "conservative":rows.keys().collect::<Vec<_>>(),"expanded":!complete}),
    )
}

fn inherits(child: &Value, boundary: &Value, rule: &Value) -> Checked<bool> {
    let applies = rule["applies_to"]
        .as_array()
        .ok_or(CHANGED)?
        .contains(&child["id"]);
    let references: Vec<_> = child["inherits"]
        .as_array()
        .ok_or(CHANGED)?
        .iter()
        .filter(|r| r["id"] == rule["id"])
        .collect();
    let Some(local) = boundary["rules"].as_array() else {
        return Ok(false);
    };
    if local.is_empty() || child["inherits"].as_array().ok_or(CHANGED)?.len() != local.len() {
        return Ok(false);
    }
    let actual: Vec<_> = local.iter().filter(|r| r["id"] == rule["id"]).collect();
    if !applies {
        return Ok(references.is_empty() && actual.is_empty());
    }
    let ([reference], [item]) = (references.as_slice(), actual.as_slice()) else {
        return Ok(false);
    };
    Ok(reference["version"] == rule["version"]
        && reference["digest"] == hash(rule)?
        && ["decision", "test", "source"]
            .iter()
            .all(|k| item[*k] == rule[*k]))
}

impl Workflow {
    pub fn family_impact(&self, actor: &str, root: &str, rule_id: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let result = self.impact_inner(root, rule_id, &self.split_manifest(actor, root)?)?;
        tx.commit()?;
        Ok(result)
    }
    pub(super) fn impact_inner(
        &self,
        root: &str,
        rule_id: &str,
        manifest: &Value,
    ) -> Checked<Value> {
        let tx = &self.db;
        let parent = &manifest["parent"];
        let rule = parent["decisions"]
            .as_array()
            .ok_or(CHANGED)?
            .iter()
            .find(|r| r["id"] == rule_id && r["status"] == "active")
            .ok_or(Failure("UNKNOWN_CONTENT"))?;
        ensure(rule["version"] == parent["candidate"], "STALE_PARENT")?;
        let members = &manifest["members"];
        let mut direct = BTreeSet::new();
        let mut gaps = vec![];
        let mut files = json!({});
        let mut evidence = json!({});
        for child in manifest["children"].as_array().ok_or(CHANGED)? {
            let id = text(&child["id"])?;
            let member = &members[id];
            let task = text(&member["task"])?;
            let src = object(tx, text(&member["version"])?)?;
            let family = &src["family"];
            if !inherits(child, &family["boundary"], rule)?
                || family["requires"] != child["requires"]
            {
                gaps.push(id);
            }
            if rule["applies_to"]
                .as_array()
                .ok_or(CHANGED)?
                .contains(&child["id"])
            {
                direct.insert(id.to_owned());
            }
            let mut dependencies = Dependencies::default();
            let mut pins = vec![];
            let mut indexed = true;
            let mut inherited = false;
            for row in self.chain(task)? {
                let work = &row.body["W"];
                if row.gate == 1
                    && row.body["inheritance"]["selection"] == manifest["selection"]
                    && row.body["inheritance"]["packet"] == parent["packet"]
                    && work["candidate"] == parent["candidate"]
                {
                    inherited = true;
                }
                pins.push(
                    json!({"gate":row.gate,"generation":row.generation,"packet":row.packet,
                    "candidate":work["candidate"],"joint":row.body["joint"]}),
                );
                if let Some(key) = work["candidate"].as_str() {
                    let original = object(tx, key)?;
                    if dependencies.add(row.gate, &original, work).is_err() {
                        indexed = false;
                    }
                }
            }
            evidence[id] = json!(pins);
            if direct.contains(id)
                && inherited
                && indexed
                && let Ok(impact) = dependencies.impact(
                    "rule",
                    &[rule_id.to_owned()],
                    member["gate"].as_u64().ok_or(CHANGED)? as u8,
                )
            {
                files[id] = impact["affected"].clone();
            }
        }
        let coverage = rule["applies_to"].as_array().ok_or(CHANGED)?;
        let complete = gaps.is_empty() && !direct.is_empty() && direct.len() == coverage.len();
        let mut preview = self.include_publications(manifest, &direct, complete)?;
        for (id, info) in preview["affected"].as_object_mut().ok_or(CHANGED)? {
            if complete && files[id].is_array() {
                info["linked_items"] = files[id].clone();
            } else {
                info["scope"] = json!("整单核对，不根据同名编号推断可保留项");
            }
            info["chain"] = evidence[id].clone();
        }
        let signed = self.signed_family(root, text(&parent["packet"])?)?;
        preview["state"] = json!("PREVIEW");
        preview["rule"] = rule.clone();
        preview["selection"] = manifest["selection"].clone();
        preview["parent"] = json!({"task":root,"gate":1,"packet":parent["packet"],"version":parent["version"],
            "generation":parent["generation"],"recheck_delivery":true,"existing_seal":signed.as_ref().map(|v|&v["seal"])});
        preview["gaps"] = json!(gaps);
        preview["review_order"] = self.related_order(&preview["related_groups"])?;
        preview["binding"] = json!(hash(&json!([
            "parent-impact/1",
            self.scope,
            manifest,
            preview
        ]))?);
        let mut confirmations = json!({});
        for (card, group) in preview["related_groups"].as_object().ok_or(CHANGED)? {
            confirmations[card] = json!(hash(&json!([
                "confirm-related/1",
                self.scope,
                preview["binding"],
                card,
                group
            ]))?);
        }
        preview["confirmations"] = confirmations;
        Ok(preview)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rule_impact_traces_handoffs_and_keeps_other_branches() {
        let members = json!({
            "one":{"requires":[],"gate":4,"state":"CLOSED"},
            "two":{"requires":["one"],"gate":3},
            "three":{"requires":["two"],"gate":1},
            "independent":{"requires":[],"gate":3}});
        let start = BTreeSet::from(["one".to_owned()]);
        let checked = reach(&members, &start, true, &BTreeMap::new()).unwrap();
        assert_eq!(
            checked["affected"]["one"]["action"],
            "review_revision_keep_archive"
        );
        assert_eq!(checked["affected"]["two"]["earliest"], 2);
        assert_eq!(checked["affected"]["three"]["earliest"], 1);
        assert_eq!(checked["affected"]["three"]["via"], json!(["two"]));
        assert_eq!(checked["handoffs"].as_array().unwrap().len(), 2);
        assert!(checked["outside"]["independent"].is_string());
        let narrowed = reach(
            &members,
            &BTreeSet::from(["two".into()]),
            true,
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(narrowed["outside"]["one"].is_string());
        assert_eq!(narrowed["handoffs"].as_array().unwrap().len(), 2);
        let fallback = reach(&members, &start, false, &BTreeMap::new()).unwrap();
        assert_eq!(fallback["affected"].as_object().unwrap().len(), 4);
        assert_eq!(fallback["affected"]["independent"]["earliest"], 1);
        assert_eq!(fallback["outside"], json!({}));
    }
    #[test]
    fn rule_source_must_match_version_and_local_boundary() {
        let rule = json!({"id":"B1","applies_to":["one"],"version":"v1","source":"s","decision":"ok","test":"t"});
        let mut child = json!({"id":"one","inherits":[{"id":"B1","digest":hash(&rule).unwrap(),"version":"v1"}]});
        let local = json!({"rules":[{"id":"B1","source":"s","decision":"ok","test":"t"}]});
        assert!(inherits(&child, &local, &rule).unwrap());
        assert!(!inherits(&child, &json!({}), &rule).unwrap());
        child["inherits"][0]["version"] = json!("v2");
        assert!(!inherits(&child, &local, &rule).unwrap());
    }
}
