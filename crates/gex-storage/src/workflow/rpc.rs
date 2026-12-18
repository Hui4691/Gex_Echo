//! Owner-facing task reads. Results are selected under one database snapshot.
use super::*;

impl Workflow {
    pub fn linked_card(&self, actor: &str, task: &str) -> Checked<Option<String>> {
        self.access(actor, task)?;
        Ok(self
            .db
            .query_row("SELECT card FROM board_link WHERE task=?", [task], |r| {
                r.get(0)
            })
            .optional()?)
    }
    pub fn lookup(&self, actor: &str, external: &str) -> Checked<Value> {
        ident(external)?;
        self.actor(actor)?;
        let task: String = self
            .db
            .query_row(
                "SELECT task FROM binding WHERE actor=? AND external_id=?",
                params![actor, external],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Failure("NOT_AVAILABLE"))?;
        self.status(actor, &task)
    }
    pub fn events(&self, actor: &str, task: &str, cursor: i64) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        self.access(actor, task)?;
        ensure(cursor >= 0, "BAD_CURSOR")?;
        validate(&tx)?;
        let mut stmt=tx.prepare("SELECT seq,gen,gate,state,created,detail FROM event WHERE task=? AND seq>? ORDER BY seq LIMIT 100")?;
        let mut rows = stmt.query(params![task, cursor])?;
        let mut result = vec![];
        while let Some(r) = rows.next()? {
            result.push(json!({"seq":r.get::<_,i64>(0)?,"gen":r.get::<_,i64>(1)?,"gate":r.get::<_,i64>(2)?,
                "state":r.get::<_,String>(3)?,"created":r.get::<_,i64>(4)?,"detail":r.get::<_,String>(5)?}));
        }
        Ok(Value::Array(result))
    }
    fn visible(&self, task: &str) -> Checked<Vec<Value>> {
        let attempts = self.chain(task)?;
        let mut rows = vec![];
        for a in &attempts {
            if !matches!(
                a.state.as_str(),
                "BUNDLED" | "HUMAN" | "APPROVED" | "CLOSED" | "TRIAL_APPROVED" | "TRIAL_ENDED"
            ) {
                continue;
            }
            let b = &a.body;
            let mut row = json!({"gate":a.gate,"generation":a.generation,"candidate":b["W"]["candidate"],
                "review":b["R2"]["report"],"packet":a.packet});
            if let Some(v) = b
                .get("unchanged")
                .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
            {
                row["unchanged"] = v.clone();
            }
            if let Some(review) = b.get("review") {
                let gates = attempts
                    .iter()
                    .filter(|r| r.packet.is_some() && r.packet == a.packet)
                    .map(|r| r.gate)
                    .collect::<Vec<_>>();
                row["approval_gates"] = json!(gates);
                let reasons = review["opinions"]
                    .as_object()
                    .ok_or(CHANGED)?
                    .values()
                    .filter_map(|v| v["reason"].as_str().filter(|s| !s.trim().is_empty()))
                    .collect::<Vec<_>>()
                    .join(" / ");
                row["approval_reason"] = json!(if reasons.is_empty() {
                    "完整审阅"
                } else {
                    &reasons
                });
            }
            rows.push(row);
        }
        Ok(rows)
    }
    pub fn manifest(&self, actor: &str, task: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        self.access(actor, task)?;
        validate(&tx)?;
        Ok(Value::Array(self.visible(task)?))
    }
    pub fn artifact(&self, actor: &str, task: &str, generation: i64, key: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        self.access(actor, task)?;
        validate(&tx)?;
        let revision = self.retained(task, self.head(task)?.gate, Phase::Plan)?;
        let eligible = self.visible(task)?;
        ensure(
            eligible
                .iter()
                .chain(revision["baseline"].as_array().into_iter().flatten())
                .any(|r| r["generation"] == generation && r["candidate"] == key),
            "NOT_AVAILABLE",
        )?;
        object(&tx, key)
    }
    pub fn resume(&self, actor: &str, args: &Value) -> Checked<Value> {
        let task = text(&args["task_id"])?;
        let key = text(&args["request_id"])?;
        let signature = hash(&json!(["resume", args]))?;
        self.write(|| {
            self.access(actor, task)?;
            if let Some(response) = self.replay(actor, key, &signature)? {
                return Ok(response);
            }
            let status = self.status_inner(task)?;
            ensure(
                status["generation"] == args["generation"] && status["rev"] == args["rev"],
                "STALE",
            )?;
            self.remember(actor, key, &signature, &status)?;
            Ok(status)
        })
    }
}
