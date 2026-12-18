use super::*;

impl Workflow {
    pub(super) fn version(&self, task: &str) -> Checked<String> {
        Ok(self
            .db
            .query_row("SELECT version FROM task WHERE id=?", [task], |r| r.get(0))?)
    }

    pub fn status(&self, actor: &str, task: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        self.access(actor, task)?;
        validate(&tx)?;
        let result = self.status_inner(task)?;
        tx.commit()?;
        Ok(result)
    }

    pub(super) fn status_inner(&self, task: &str) -> Checked<Value> {
        let a = self.head(task)?;
        let (origin, version, paused): (String, String, Option<String>) = self.db.query_row(
            "SELECT origin,version,paused FROM task WHERE id=?",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let source = object(&self.db, &version)?;
        let source_ids: Vec<_> = source["entries"]
            .as_object()
            .ok_or(INVALID)?
            .keys()
            .collect();
        let (rev, detail): (i64, String) = self.db.query_row(
            "SELECT seq,detail FROM event WHERE task=? ORDER BY seq DESC LIMIT 1",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let state = paused.as_deref().unwrap_or(&a.state);
        let action = match state {
            "HUMAN" | "ARBITRATION" => "AWAIT_CHAT_REPLY",
            "NEEDS_INPUT" => "SUPPLY_INPUT",
            "DEFERRED" => "RESUME",
            "CLOSED" => "READ_DELIVERY",
            "TRIAL_ENDED" => "END_TRIAL",
            s if Phase::for_state(s).is_some() => "WAIT",
            _ => "CHECK_RUNTIME",
        };
        let body = &a.body;
        let question = ["R2", "R1", "W"]
            .into_iter()
            .find_map(|p| body[p].get("question"));
        let mut result = json!({
            "task_id":task,"generation":a.generation,"gate":a.gate,"rev":rev,"deployment_scope":self.scope,
            "source_ids":source_ids,"state":state,"source":origin,"version":version,"revisions":a.retries,
            "question":question,"feedback":body["feedback"],"report":body["R2"]["report"],
            "changes":{},"decision_checks":null,"detail":paused.as_ref().map(|_|detail),
            "candidate":body["W"]["candidate"],"packet":a.packet,"action":action,"workflow":"v1"
        });
        if state == "CLOSED" {
            let delivery_rev: i64 = self.db.query_row(
                "SELECT min(seq) FROM event WHERE task=? AND gen=? AND state='CLOSED'",
                params![task, a.generation],
                |r| r.get(0),
            )?;
            result["delivery_rev"] = json!(delivery_rev);
        }
        if state == "HUMAN" {
            result["changes"] = body["W"]["changes"].clone();
            result["decision_checks"] = body["R2"]["decision_checks"].clone();
        }
        if let Some((_, required, trial)) = self.path(task)? {
            result["workflow"] = json!("v2");
            result["review_count"] = json!(required.count());
            result["trial_g2"] = json!(trial);
            result["review_gates"] = json!([]);
            result["risk"] = body["review"].clone();
            if a.gate == 1
                && state == "HUMAN"
                && !trial
                && ["W", "R1", "R2"]
                    .iter()
                    .any(|role| body[role]["risk"].get("track").is_some())
            {
                use gex_core::workflow::routing::{Policy, shadow};
                let mut projection = body.clone();
                projection["entries"] = object(&self.db, &self.version(task)?)?["entries"].clone();
                result["route_preview"] = shadow(&projection, Policy::Legacy);
            }
            let revision: Option<String> = self
                .db
                .query_row(
                    "SELECT b.detail FROM amendment b JOIN retained_attempt r USING(task)
                JOIN attempt a USING(task,gen) WHERE b.task=? AND a.gate=?",
                    params![task, a.gate],
                    |r| r.get(0),
                )
                .optional()?;
            result["revision"] = revision
                .map(|r| parse(&r))
                .transpose()?
                .unwrap_or(Value::Null);
            if state == "HUMAN" {
                result["review_gates"] = json!(
                    self.pending(task)?
                        .iter()
                        .map(|x| x.gate)
                        .collect::<Vec<_>>()
                );
                for field in ["changes", "decision_checks", "reuse"] {
                    result[field] = json!({});
                }
                for (name, item) in self.proposed(task)? {
                    result["changes"][&name] = json!(item.value);
                    result["decision_checks"][&name] = item.check.clone();
                    result["reuse"][&name] = self.reuse(&item)?;
                }
                if a.gate == 1 {
                    result["disposition"] = body["W"]["disposition"].clone();
                }
            }
            if state == "NEEDS_INPUT"
                && let Some(target) = ["R2", "R1", "W"]
                    .into_iter()
                    .find_map(|p| body[p]["reopen_gate"].as_u64())
            {
                result["reopen_gate"] = json!(target);
                result["question"] = json!(format!(
                    "{}（答复后从 G{target} 重新确认）",
                    text(&result["question"])?
                ));
            }
        }
        if matches!(state, "DEFERRED" | "CANCELLED")
            && let Some(packet) = a.packet
        {
            result["detail"] = json!(self.db.query_row(
                "SELECT reason FROM challenge WHERE packet=?",
                [packet],
                |r| r.get::<_, String>(0)
            )?);
        }
        if state == "TRIAL_ENDED" {
            result["detail"] = json!("试验结束，未正式交付");
        }
        let mut stmt=self.db.prepare("SELECT m.version,m.gen,m.k,m.v,i.business_key,i.replaces,r.reason
            FROM memory m LEFT JOIN memory_identity i USING(version) LEFT JOIN memory_revocation r USING(version)
            WHERE m.task=? ORDER BY m.version")?;
        let history = stmt
            .query_map([task], |r| {
                Ok(json!({
                    "version":r.get::<_,i64>(0)?,"gen":r.get::<_,i64>(1)?,"k":r.get::<_,String>(2)?,
                    "v":r.get::<_,String>(3)?,"business_key":r.get::<_,Option<String>>(4)?,
                    "replaces":r.get::<_,Option<i64>>(5)?,"reason":r.get::<_,Option<String>>(6)?
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if !history.is_empty() {
            result["memory_history"] = Value::Array(history);
        }
        Ok(result)
    }
}
