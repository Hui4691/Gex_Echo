use super::*;
use gex_core::records::{Dependencies, index};

impl Workflow {
    pub(super) fn start_amendment(
        &self,
        task: &str,
        status: &Value,
        args: &Value,
        now: i64,
    ) -> Checked<()> {
        ensure(!self.amending(task)?, "AMENDMENT_ACTIVE")?;
        ensure(
            status["workflow"] == "v2"
                && status["trial_g2"] == false
                && matches!(
                    status["state"].as_str(),
                    Some("HUMAN" | "CLOSED" | "NEEDS_INPUT")
                ),
            "NOT_READY",
        )?;
        let kind = text(&args["kind"])?;
        let items: Vec<String> =
            serde_json::from_value(args["items"].clone()).map_err(|_| Failure("BAD_CHANGE"))?;
        let rows = self.chain(task)?;
        let mut dependencies = Dependencies::default();
        let mut records = BTreeMap::new();
        let mut baseline = Vec::new();
        for row in &rows {
            let draft = &row.body["W"];
            let Some(key) = draft["candidate"].as_str() else {
                continue;
            };
            let candidate = object(&self.db, key)?;
            records.insert(
                row.gate,
                dependencies
                    .add(row.gate, &candidate, draft)
                    .map_err(Failure)?,
            );
            if let Some(packet) = &row.packet
                && matches!(row.state.as_str(), "CLOSED" | "APPROVED")
            {
                let gates: Vec<_> = rows
                    .iter()
                    .filter(|r| r.packet.as_ref() == Some(packet))
                    .map(|r| r.gate)
                    .collect();
                baseline.push(
                    json!({"gate":row.gate,"generation":row.generation,"candidate":key,
                                      "packet":packet,"approval_gates":gates}),
                );
            }
        }
        let mut detail = dependencies
            .impact(kind, &items, self.head(task)?.gate)
            .map_err(Failure)?;
        let changed = detail["earliest"].as_u64().ok_or(CHANGED)? as u8;
        let mut first = self.group_start(task, changed)?;
        if detail["expanded"] == true {
            self.db
                .execute("UPDATE review_path SET required=4 WHERE task=?", [task])?;
            if let Some(g) = status["review_gates"][0].as_u64() {
                first = first.min(g as u8);
            }
        }
        let preserved = detail["preserved"].as_array().ok_or(CHANGED)?;
        let mut unchanged = json!({});
        for version in &baseline {
            let gate = version["gate"].as_u64().ok_or(CHANGED)? as u8;
            if gate < first {
                continue;
            }
            let mut fixed = json!({});
            for (k, v) in records.get(&gate).ok_or(CHANGED)? {
                if gate < changed || preserved.iter().any(|x| x == k) {
                    fixed[k] = json!(hash(v)?);
                }
            }
            unchanged[gate.to_string()] = fixed;
        }
        detail["changed_from"] = json!(changed);
        detail["earliest"] = json!(first);
        detail["baseline"] = json!(baseline);
        detail["unchanged"] = unchanged;
        detail["reason"] = args["reason"].clone();
        detail["previous_count"] = status["review_count"].clone();
        let version = text(&status["version"])?;
        self.db.execute(
            "INSERT INTO amendment VALUES(?,?,?,?)",
            params![
                task,
                version,
                status["generation"].as_i64().ok_or(CHANGED)?,
                wire(&detail)?
            ],
        )?;
        self.db.execute("INSERT INTO retained_attempt SELECT task,gen FROM attempt WHERE task=? AND valid=1 AND gate>=?",params![task,first])?;
        let mut source = object(&self.db, version)?;
        source["revision"] = json!(true);
        if source.get("clarifications").is_none() {
            source["clarifications"] = json!([]);
        }
        source["clarifications"]
            .as_array_mut()
            .ok_or(CHANGED)?
            .push(json!({"question":format!("复核 {}",items.join("、")),"answer":args["reason"]}));
        self.replace(task, first, &source, now)
    }

    pub(super) fn retained(&self, task: &str, gate: u8, phase: Phase) -> Checked<Value> {
        let row:Option<(String,String,Option<String>)>=self.db.query_row(
            "SELECT b.detail,a.body,a.packet FROM amendment b JOIN retained_attempt r USING(task)
             JOIN attempt a USING(task,gen) WHERE b.task=? AND a.gate=?",params![task,gate],
             |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((raw, prior, packet)) = row else {
            return Ok(Value::Null);
        };
        let mut detail = parse(&raw)?;
        let body = parse(&prior)?;
        if phase != Phase::Plan
            && let Some(key) = body["W"]["candidate"].as_str()
        {
            detail["previous"] = object(&self.db, key)?;
            detail["changes"] = body["W"]["changes"].clone();
            detail["approval"] = json!(packet);
        }
        Ok(detail)
    }

    pub(super) fn check_amendment(
        &self,
        task: &str,
        gate: u8,
        candidate: &Value,
        changes: &Value,
    ) -> Checked<()> {
        let detail = self.retained(task, gate, Phase::Work)?;
        if detail.get("previous").is_none() {
            return Ok(());
        }
        let old = index(&detail["previous"], &detail["changes"]).map_err(Failure)?;
        let new = index(candidate, changes).map_err(Failure)?;
        for entry in detail["preserved"].as_array().ok_or(CHANGED)? {
            let key = text(entry)?;
            if let Some(value) = old.get(key) {
                ensure(new.get(key) == Some(value), "OUTSIDE_AMENDMENT")?;
            }
        }
        Ok(())
    }

    pub(super) fn restore(&self, task: &str) -> Checked<()> {
        let (prior, version, raw): (i64, String, String) = self
            .db
            .query_row(
                "SELECT prior_gen,source,detail FROM amendment WHERE task=?",
                [task],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Failure("NOT_AVAILABLE"))?;
        let count = parse(&raw)?["previous_count"].as_i64().ok_or(CHANGED)?;
        self.db.execute(
            "UPDATE job SET status='VOID' WHERE task=? AND status='OPEN'",
            [task],
        )?;
        self.db.execute(
            "UPDATE attempt SET valid=0,head=0 WHERE task=? AND gen>?",
            params![task, prior],
        )?;
        self.db.execute(
            "UPDATE attempt SET valid=1,head=(gen=?),rev=rev+1 WHERE task=? AND gen IN
            (SELECT gen FROM retained_attempt WHERE task=?)",
            params![prior, task, task],
        )?;
        self.db.execute(
            "UPDATE task SET version=?,paused=NULL WHERE id=?",
            params![version, task],
        )?;
        self.db.execute(
            "UPDATE review_path SET required=? WHERE task=?",
            params![count, task],
        )?;
        self.db
            .execute("DELETE FROM amendment WHERE task=?", [task])?;
        ensure(self.head(task)?.generation == prior, "CHANGED")
    }

    pub(super) fn finish_amendment(&self, task: &str, generation: i64, now: i64) -> Checked<()> {
        let raw:Option<String>=self.db.query_row(
            "SELECT b.detail FROM amendment b JOIN attempt a ON b.task=a.task AND b.prior_gen=a.gen
             JOIN attempt n ON n.task=b.task AND n.gen=? WHERE b.task=? AND n.gate>=a.gate",
            params![generation,task],|r|r.get(0)).optional()?;
        let Some(raw) = raw else { return Ok(()) };
        let detail = parse(&raw)?;
        let preserved = detail["preserved"].as_array().ok_or(CHANGED)?;
        let conflict: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory m JOIN memory_identity i USING(version)
             JOIN attempt a USING(task,gen) JOIN amendment b USING(task)
             WHERE m.task=? AND a.valid=1 AND m.gen>b.prior_gen AND i.replaces IS NOT
             (SELECT max(version) FROM published_memory p WHERE p.k=i.business_key))",
            [task],
            |r| r.get(0),
        )?;
        ensure(!conflict, "MEMORY_CONFLICT")?;
        let mut stmt = self.db.prepare(
            "SELECT m.version,m.k,n.gen FROM published_memory p JOIN memory m USING(version)
             JOIN attempt old ON old.task=m.task AND old.gen=m.gen
             JOIN attempt n ON n.task=old.task AND n.gate=old.gate AND n.valid=1
             WHERE m.task=? AND old.valid=0",
        )?;
        let carry = stmt
            .query_map([task], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (version, k, g) in carry {
            if preserved.iter().any(|v| v == &k) {
                self.db.execute(
                    "INSERT OR REPLACE INTO memory_carry VALUES(?,?,?)",
                    params![version, task, g],
                )?;
            }
        }
        self.db
            .execute("DELETE FROM amendment WHERE task=?", [task])?;
        self.invalidate_dependents(now)
    }
}
