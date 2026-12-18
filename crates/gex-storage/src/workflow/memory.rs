use super::*;

pub(super) struct Item {
    pub generation: i64,
    pub display: String,
    pub key: Option<String>,
    pub value: String,
    pub previous: Value,
    pub check: Value,
}

fn identity(a: &Attempt, display: &str) -> Option<String> {
    if !a.v2() {
        return Some(display.into());
    }
    business_key(&a.body["W"]["business_keys"][display])
}

pub(super) fn business_key(fields: &Value) -> Option<String> {
    let object = text(&fields["object"]).ok()?.trim();
    let meaning = text(&fields["meaning"]).ok()?.trim();
    Some(format!("[{}, {}]", json!(object), json!(meaning)))
}

impl Workflow {
    pub(super) fn base(&self, task: &str, a: &Attempt) -> Checked<Value> {
        let mut base = json!({});
        let mut stmt = self.db.prepare(
            "SELECT p.version,m.v FROM projection p JOIN memory m USING(version)
            WHERE p.task=? AND p.gen=? AND p.k=?",
        )?;
        for display in a.body["W"]["changes"].as_object().ok_or(CHANGED)?.keys() {
            let prior = stmt
                .query_row(params![task, a.generation, identity(a, display)], |r| {
                    Ok(json!([r.get::<_, i64>(0)?, r.get::<_, String>(1)?]))
                })
                .optional()?;
            base[display] = prior.unwrap_or(json!([0, null]));
        }
        Ok(base)
    }
    pub(super) fn proposed(&self, task: &str) -> Checked<BTreeMap<String, Item>> {
        let rows = self.pending(task)?;
        let mut counts = BTreeMap::new();
        for a in &rows {
            for display in a.body["W"]["changes"].as_object().ok_or(CHANGED)?.keys() {
                *counts.entry(display).or_insert(0) += 1;
            }
        }
        let mut items = BTreeMap::new();
        for a in &rows {
            for (display, value) in a.body["W"]["changes"].as_object().ok_or(CHANGED)? {
                if a.body["unchanged"].get(display).is_some() {
                    continue;
                }
                let name = if counts[display] > 1 {
                    format!("G{}.{display}", a.gate)
                } else {
                    display.clone()
                };
                let item = Item {
                    generation: a.generation,
                    display: display.clone(),
                    key: identity(a, display),
                    value: text(value)?.to_owned(),
                    previous: a.body["base"][display].clone(),
                    check: a.body["R2"]["decision_checks"][display].clone(),
                };
                ensure(items.insert(name, item).is_none(), "AMBIGUOUS_DECISION")?;
            }
        }
        Ok(items)
    }
    pub(super) fn latest(&self, key: Option<&str>) -> Checked<Value> {
        let latest = self
            .db
            .query_row(
                "SELECT version,v FROM published_memory WHERE k=? ORDER BY version DESC LIMIT 1",
                [key],
                |r| Ok(json!([r.get::<_, i64>(0)?, r.get::<_, String>(1)?])),
            )
            .optional()?;
        Ok(latest.unwrap_or(json!([0, null])))
    }
    pub(super) fn reuse(&self, item: &Item) -> Checked<Value> {
        let current = self.latest(item.key.as_deref())?;
        let version = current[0].as_i64().ok_or(CHANGED)?;
        let source = self
            .db
            .query_row(
                "SELECT task,gen FROM memory WHERE version=?",
                [version],
                |r| Ok(json!({"task":r.get::<_,String>(0)?,"gen":r.get::<_,i64>(1)?})),
            )
            .optional()?;
        let dependents: i64 = self.db.query_row(
            "SELECT count(DISTINCT task) FROM projection WHERE version=?",
            [version],
            |r| r.get(0),
        )?;
        Ok(
            json!({"business_key":item.key,"generation":item.generation,"value":item.value,
            "previous":item.previous,"current":current,"source":source,"conflict":current!=item.previous,
            "dependents":dependents}),
        )
    }
    pub(super) fn publish(
        &self,
        task: &str,
        picks: &[String],
        items: &BTreeMap<String, Item>,
    ) -> Checked<()> {
        if picks.is_empty() {
            return Ok(());
        }
        let path = self.path(task)?;
        ensure(!path.is_some_and(|(_, _, trial)| trial), "TRIAL_ONLY")?;
        let mut seen = BTreeSet::new();
        for name in picks {
            let item = items.get(name).ok_or(Failure("BAD_PICK"))?;
            let key = item.key.as_deref().ok_or(Failure("MISSING_BUSINESS_KEY"))?;
            ensure(
                seen.insert(key) && self.latest(Some(key))? == item.previous,
                "MEMORY_CONFLICT",
            )?;
            self.db.execute(
                "INSERT INTO memory(task,gen,k,v) VALUES(?,?,?,?)",
                params![task, item.generation, item.display, item.value],
            )?;
            if path.is_some() {
                let replaces = item.previous[0].as_i64().filter(|&v| v != 0);
                self.db.execute(
                    "INSERT INTO memory_identity VALUES(?,?,?)",
                    params![self.db.last_insert_rowid(), key, replaces],
                )?;
            }
        }
        Ok(())
    }
}
