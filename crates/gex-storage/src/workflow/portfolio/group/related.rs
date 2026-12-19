//! Reconstruct each independently signed local group from live receipts.
//! Derived handoffs are not themselves evidence of reading a publication.
use super::*;

type Targets = BTreeMap<String, u8>;

impl Workflow {
    pub(super) fn related_root(&self, task: &str) -> Checked<Option<String>> {
        if let Some(f) = dispatch::current(&self.db, task)? {
            return Ok(Some(text(&f["task"])?.to_owned()));
        }
        let a = self.head(task)?;
        Ok((a.gate == 1 && a.state == "APPROVED").then(|| task.to_owned()))
    }

    pub(super) fn expand_groups(
        &self,
        actor: &str,
        projected: &Targets,
        versions: &BTreeMap<String, BTreeSet<i64>>,
        next: &mut Targets,
    ) -> Checked<Value> {
        let mut groups = json!({});
        let mut seen = BTreeSet::new();
        for task in projected.keys() {
            let Some(root) = self.related_root(task)? else {
                continue;
            };
            if !seen.insert(root.clone()) {
                continue;
            }
            let before = self.split_manifest(actor, &root)?;
            let card: String = self
                .db
                .query_row(
                    "SELECT card FROM board_link WHERE pane=card AND task=?",
                    [&root],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(Failure("RELATED_REVIEW_REQUIRED"))?;
            ensure(
                actor == "local" && card.starts_with("local_"),
                "RELATED_REVIEW_REQUIRED",
            )?;
            let members = &before["members"];
            let parent_read = projected.contains_key(&root);
            let mut seeds = Targets::new();
            for (id, row) in members.as_object().ok_or(CHANGED)? {
                if let Some(gate) = projected.get(text(&row["task"])?) {
                    seeds.insert(id.clone(), (*gate).min(2));
                }
            }
            ensure(parent_read || !seeds.is_empty(), "STALE_PARENT")?;
            let mut view = impact::reach(members, &BTreeSet::new(), !parent_read, &seeds)?;
            next.insert(root.clone(), 1);
            for (id, info) in view["affected"].as_object_mut().ok_or(CHANGED)? {
                let child = text(&members[id]["task"])?;
                let gate =
                    self.group_start(child, info["earliest"].as_u64().ok_or(CHANGED)? as u8)?;
                info["earliest"] = json!(gate);
                next.insert(child.to_owned(), gate);
                if parent_read {
                    info["basis"] = json!("parent_projection");
                }
                if let Some(v) = versions.get(child) {
                    info["projected_versions"] = json!(v);
                }
            }
            let parent = &before["parent"];
            let seal = self.signed_family(&root, text(&parent["packet"])?)?;
            view["parent"] = json!({"task":root,"packet":parent["packet"],"generation":parent["generation"],"version":parent["version"],"projected_versions":versions.get(&root),"existing_seal":seal.as_ref().map(|s|&s["seal"])});
            view["members"] = members.clone();
            view["selection"] = before["selection"].clone();
            view["manifest"] = json!(hash(&before)?);
            view["other_tasks"] = json!({});
            groups[card] = view;
        }
        Ok(groups)
    }

    pub(super) fn check_upstream(&self, root: &str, current: &str, preview: &Value) -> Checked<()> {
        ensure(current.starts_with("local_") && self.latest_card()?.as_deref()==Some(current)
            && preview["related_groups"].get(current).is_some()
            && self.db.prepare("SELECT 1 FROM board_link WHERE task=? AND pane=card AND settled=1 AND card GLOB 'local_*'")?.exists([root])?,
            "WRONG_CARD")
    }

    pub fn upstream_impact(&self, root: &str, rule: &str, current: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let preview = self.impact_inner(root, rule, &self.split_manifest("local", root)?)?;
        self.check_upstream(root, current, &preview)?;
        tx.commit()?;
        Ok(preview)
    }
}
