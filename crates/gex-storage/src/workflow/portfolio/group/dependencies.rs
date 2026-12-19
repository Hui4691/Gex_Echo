//! Published memory can cross split boundaries. A projection establishes
//! exposure only. Until adoption is proved, include it in conservative review.
use super::*;
type Targets = BTreeMap<String, u8>;

fn lower(targets: &mut Targets, task: &str, gate: u8) -> bool {
    if targets.get(task).is_some_and(|g| *g <= gate) {
        return false;
    }
    targets.insert(task.to_owned(), gate);
    true
}

impl Workflow {
    pub(super) fn include_publications(
        &self,
        manifest: &Value,
        direct: &BTreeSet<String>,
        complete: bool,
    ) -> Checked<Value> {
        let members = &manifest["members"];
        let root = text(&manifest["parent"]["task"])?;
        let actor = text(&manifest["owner"])?;
        let ids = members
            .as_object()
            .ok_or(CHANGED)?
            .iter()
            .map(|(id, m)| Ok((text(&m["task"])?, id.as_str())))
            .collect::<Checked<BTreeMap<_, _>>>()?;
        let mut local = Targets::new();
        let mut external = Targets::new();
        let mut scanned = Targets::new();
        let mut published = BTreeMap::new();
        let mut consumers: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
        let mut refs = self.db.prepare(
            "SELECT v.version,a.gate FROM published_memory v
             LEFT JOIN memory_carry c USING(version)
             JOIN attempt a ON a.task=v.task AND a.gen=coalesce(c.gen,v.gen)
             WHERE v.task=? AND a.gate>=? ORDER BY v.version",
        )?;
        let mut reads=self.db.prepare(
            "SELECT p.task,min(a.gate) FROM projection p JOIN attempt a ON a.task=p.task AND a.gen=p.gen
             LEFT JOIN retained_attempt b ON b.task=a.task AND b.gen=a.gen
             JOIN attempt h ON h.task=p.task AND h.head=1
             WHERE p.version=? AND p.task<>? AND (a.valid=1 OR b.task IS NOT NULL)
               AND h.state NOT IN ('TRIAL_ENDED','CANCELLED') GROUP BY p.task ORDER BY p.task")?;
        let mut preview = loop {
            let mut view = impact::reach(members, direct, complete, &local)?;
            let mut next = external.clone();
            view["related_groups"] = self.expand_groups(actor, &external, &consumers, &mut next)?;
            next.insert(root.to_owned(), 1);
            for (id, info) in view["affected"].as_object_mut().ok_or(CHANGED)? {
                let task = text(&members[id]["task"])?;
                let mut gate = info["earliest"].as_u64().ok_or(CHANGED)? as u8;
                if gate == 2 && self.group_start(task, 2)? == 1 {
                    info["grouped_approval"] = json!(true);
                    info["earliest"] = json!(1);
                    gate = 1;
                }
                next.insert(task.to_owned(), gate);
            }
            let mut changed = false;
            for (task, gate) in next {
                if !lower(&mut scanned, &task, gate) {
                    continue;
                }
                let mut sources = refs.query(params![task, gate])?;
                while let Some(row) = sources.next()? {
                    let version: i64 = row.get(0)?;
                    let from_gate: u8 = row.get(1)?;
                    published.insert(
                        version,
                        json!({"version":version,"task":task,"gate":from_gate}),
                    );
                    let mut links = reads.query(params![version, task])?;
                    while let Some(link) = links.next()? {
                        let target: String = link.get(0)?;
                        if target == root {
                            continue;
                        }
                        self.split_owner(actor, &target)?;
                        // A second edge may add evidence to an existing
                        // consumer without lowering its earliest review gate.
                        // Refresh the group snapshot before signing it.
                        changed |= consumers.entry(target.clone()).or_default().insert(version);
                        let first = self.group_start(&target, link.get(1)?)?;
                        if let Some(id) = ids.get(target.as_str()) {
                            changed |= lower(&mut local, id, first.min(2));
                        } else {
                            changed |= lower(&mut external, &target, first);
                        }
                    }
                }
            }
            if !changed {
                break view;
            }
        };
        for (task, id) in ids {
            if let Some(versions) = consumers.get(task) {
                preview["affected"][id]["projected_versions"] = json!(versions);
            }
        }
        let mut other = json!({});
        for (task, gate) in external {
            if self.related_root(&task)?.is_some() {
                continue;
            }
            let head = self.head(&task)?;
            let rev: i64 =
                self.db
                    .query_row("SELECT max(seq) FROM event WHERE task=?", [&task], |r| {
                        r.get(0)
                    })?;
            other[&task] = json!({"earliest":gate,"version":self.version(&task)?,"generation":head.generation,
                "packet":head.packet,"rev":rev,"projected_versions":consumers[&task]});
        }
        preview["published_versions"] = json!(published.into_values().collect::<Vec<_>>());
        preview["other_tasks"] = other;
        preview["reuse_notice"] = json!(
            "确认重审后，列出的旧版本退出跨单复用。投影仅表示资料曾提供给该任务，未能排除影响时保守复核。"
        );
        Ok(preview)
    }
}

impl Workflow {
    // Retire old approval generations together, before the parent is
    // reopened. Otherwise published_memory could feed them into the new G1.
    pub(super) fn stop_affected(&self, before: &Value, impact: &Value, now: i64) -> Checked<Value> {
        let mut pending = json!({});
        for (id, row) in impact["affected"].as_object().ok_or(CHANGED)? {
            let task = text(&before["members"][id]["task"])?;
            ensure(!self.amending(task)?, "FINISH_AMENDMENT_FIRST")?;
            let first = row["earliest"].as_u64().ok_or(CHANGED)? as u8;
            let mut source = object(&self.db, &self.version(task)?)?;
            source["revision"] = json!(true);
            source["handoff_revision"] = impact["binding"].clone();
            let version = store(&self.db, &source)?;
            self.db.execute(
                "UPDATE task SET version=? WHERE id=?",
                params![version, task],
            )?;
            self.db
                .execute("UPDATE review_path SET required=4 WHERE task=?", [task])?;
            self.reopen(task, first, &self.definition(&version)?, None)?;
            if first == 1 {
                // A new split creates a fresh task for this branch. Keep
                // the original ledger, without a runnable orphan job.
                self.db
                    .execute("UPDATE task SET paused='PARENT_REVISED' WHERE id=?", [task])?;
                self.db.execute(
                    "UPDATE job SET status='VOID' WHERE task=? AND status='OPEN'",
                    [task],
                )?;
            } else {
                pending[id] = json!({"version":version,"generation":self.head(task)?.generation});
            }
            self.event(task, now, "PARENT_RULE_REVIEW")?;
        }
        for (task, row) in impact["other_tasks"].as_object().ok_or(CHANGED)? {
            // A second signed split has its own owner confirmation. Do not
            // silently reparent or orphan its children through an exposure.
            let source = object(&self.db, &self.version(task)?)?;
            let head = self.active(task)?;
            ensure(
                source.get("family").is_none()
                    && !(head.gate == 1 && head.state == "APPROVED")
                    && !self.amending(task)?,
                "RELATED_REVIEW_REQUIRED",
            )?;
            let gate = row["earliest"].as_u64().ok_or(CHANGED)? as u8;
            let input = hash(&json!([
                "projected-revision/1",
                self.pin,
                task,
                row,
                impact["binding"]
            ]))?;
            self.reopen(task, gate, &input, None)?;
            self.event(task, now, "DEPENDENCY_REVOKED")?;
        }
        Ok(pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projected_versions_propagate_and_rollback_as_one_unit() -> Checked<()> {
        let flow = Workflow::open(
            Connection::open_in_memory()?,
            json!({"scope":"offline/g1","actors":["local"]}),
            json!({"transport":"paired-v1","worker":{"binary":"","harness":"codex"},
                   "reviewer":{"binary":"","harness":"pi"}}),
            "fixture",
        )?;
        let create = |id: &str| -> Checked<String> {
            let v = flow.create(
                "local",
                id,
                "sample",
                id,
                &json!({"entries":{"A":"example"}}),
                0,
            )?;
            Ok(text(&v["task_id"])?.to_owned())
        };
        let root = create("root")?;
        let child = create("source")?;
        let reader = create("reader")?;
        let last = create("last")?;
        let unrelated = create("unrelated")?;
        let db = &flow.db;
        // Seed publication rows only. The CLI test separately exercises real
        // split, owner decision, approved publication and idempotent retry.
        let seed = |task: &str, key: &str| -> Checked<i64> {
            db.execute(
                "INSERT INTO memory(task,gen,k,v) VALUES(?,?,?,'fixture')",
                params![task, flow.head(task)?.generation, key],
            )?;
            Ok(db.last_insert_rowid())
        };
        let first = seed(&child, "one")?;
        let lease = flow.issue(&reader, 1, 120)?;
        let second = seed(&reader, "two")?;
        let later = flow.issue(&last, 2, 120)?;
        let manifest = json!({"owner":"local","parent":{"task":root},
            "members":{"a":{"task":child,"gate":1,"requires":[]}}});
        let mut view =
            flow.include_publications(&manifest, &BTreeSet::from(["a".to_owned()]), true)?;
        view["binding"] = json!("fixture");
        assert_eq!(
            view["other_tasks"][&reader]["projected_versions"],
            json!([first])
        );
        assert_eq!(
            view["other_tasks"][&last]["projected_versions"],
            json!([first, second])
        );
        assert_eq!(view["other_tasks"].as_object().ok_or(CHANGED)?.len(), 2);
        let count = || {
            db.query_row(
                "SELECT count(*) FROM event e JOIN outbox o ON o.event=e.seq
            WHERE e.detail IN ('PARENT_RULE_REVIEW','DEPENDENCY_REVOKED')",
                [],
                |r| r.get::<_, i64>(0),
            )
        };
        let result: Checked<()> = flow.write(|| {
            flow.stop_affected(&manifest, &view, 3)?;
            Err(Failure("INJECTED"))
        });
        assert_eq!(result, Err(Failure("INJECTED")));
        assert_eq!(count()?, 0);
        flow.renew(&lease["lease"], 4, 120)?;
        flow.write(|| flow.stop_affected(&manifest, &view, 5))?;
        validate(db)?;
        assert_eq!(count()?, 3);
        for (task, old) in [(&reader, lease), (&last, later)] {
            assert!(flow.renew(&old["lease"], 6, 120).is_err());
            assert_eq!(flow.head(task)?.generation, 2);
        }
        assert_eq!(flow.head(&unrelated)?.generation, 1);
        assert!(!db.prepare("SELECT 1 FROM published_memory")?.exists([])?);
        assert_eq!(
            db.query_row("SELECT count(*) FROM memory", [], |r| r.get::<_, usize>(0))?,
            2
        );
        Ok(())
    }
}
