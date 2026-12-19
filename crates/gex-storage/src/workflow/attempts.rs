use super::*;

pub(super) struct Attempt {
    pub generation: i64,
    pub gate: u8,
    pub state: String,
    pub retries: u8,
    pub body: Value,
    pub seal: String,
    pub rev: i64,
    pub packet: Option<String>,
}
impl Attempt {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let raw: String = row.get("body")?;
        let body = serde_json::from_str(&raw).map_err(|_| rusqlite::Error::InvalidQuery)?;
        Ok(Self {
            generation: row.get("gen")?,
            gate: row.get("gate")?,
            state: row.get("state")?,
            retries: row.get("retries")?,
            body,
            seal: row.get("seal")?,
            rev: row.get("rev")?,
            packet: row.get("packet")?,
        })
    }
    pub fn input(&self) -> Checked<&str> {
        text(&self.body["input"])
    }
    pub fn directions(&self) -> Option<Value> {
        use gex_core::replies::{CURRENT, OTHER};
        let review = &self.body["R2"];
        if self.state != "ARBITRATION"
            || !self.v2()
            || !matches!(self.gate, 1 | 2)
            || review["verdict"] != "ARBITRATION"
            || review["reason"] != self.body["feedback"]
            || text(&review["basis"]["version"]).is_err()
        {
            return None;
        }
        let current = text(&review["claim"]).ok()?;
        let other = text(&review["alternative"]).ok()?;
        (current.trim() != other.trim()).then(|| json!({(CURRENT):current,(OTHER):other}))
    }
    pub fn v2(&self) -> bool {
        self.body["workflow"] == "v2"
    }
}

impl Workflow {
    pub(super) fn head(&self, task: &str) -> Checked<Attempt> {
        self.db
            .query_row(
                "SELECT * FROM attempt WHERE task=? AND head=1",
                [task],
                Attempt::read,
            )
            .optional()?
            .ok_or(Failure("NOT_FOUND"))
    }
    pub(super) fn chain(&self, task: &str) -> Checked<Vec<Attempt>> {
        let mut query = self
            .db
            .prepare("SELECT * FROM attempt WHERE task=? AND valid=1 ORDER BY gate")?;
        Ok(query
            .query_map([task], Attempt::read)?
            .collect::<Result<Vec<_>, _>>()?)
    }
    pub(super) fn pending(&self, task: &str) -> Checked<Vec<Attempt>> {
        Ok(self
            .chain(task)?
            .into_iter()
            .filter(|a| matches!(a.state.as_str(), "BUNDLED" | "HUMAN"))
            .collect())
    }
    pub(super) fn path(&self, task: &str) -> Checked<Option<(u8, Reviews, bool)>> {
        let route: Option<(u8, u64, bool)> = self
            .db
            .query_row(
                "SELECT minimum,required,trial FROM review_path WHERE task=?",
                [task],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        route
            .map(|(min, n, trial)| Ok((min, Reviews::from_count(n).ok_or(INVALID)?, trial)))
            .transpose()
    }
    fn queue(&self, task: &str, generation: i64, state: &str) -> Checked<()> {
        if let Some(p) = Phase::for_state(state) {
            self.db.execute(
                "INSERT INTO job(task,gen,phase) VALUES(?,?,?)",
                params![task, generation, p.id()],
            )?;
        }
        Ok(())
    }
    pub(super) fn begin(
        &self,
        task: &str,
        gate: u8,
        input: &str,
        retries: u8,
        feedback: Option<&str>,
    ) -> Checked<()> {
        self.begin_with_selection(task, gate, input, retries, feedback, None)
    }
    pub(super) fn begin_with_selection(
        &self,
        task: &str,
        gate: u8,
        input: &str,
        retries: u8,
        feedback: Option<&str>,
        selection: Option<&selection::Selection>,
    ) -> Checked<()> {
        ensure(
            (1..=4).contains(&gate) && !input.trim().is_empty(),
            "MISSING_INPUT",
        )?;
        let v2 = self.path(task)?.is_some();
        let mut parents = vec![];
        for prior in self.chain(task)? {
            ensure(
                prior.gate < gate
                    && matches!(
                        prior.state.as_str(),
                        "APPROVED" | "BUNDLED" | "TRIAL_APPROVED"
                    ),
                "BAD_CHAIN",
            )?;
            parents.push(if v2 {
                prior.seal
            } else {
                prior.packet.ok_or(CHANGED)?
            });
        }
        ensure(parents.len() + 1 == gate as usize, "BAD_CHAIN")?;
        let generation: i64 = self.db.query_row(
            "SELECT coalesce(max(gen),0)+1 FROM attempt WHERE task=?",
            [task],
            |r| r.get(0),
        )?;
        let mut body = json!({"input":input,"parents":parents,"routes_hash":self.fingerprint});
        let mut state = "WORK";
        if v2 {
            body["workflow"] = json!("v2");
            let revision: Option<String> = self
                .db
                .query_row("SELECT detail FROM amendment WHERE task=?", [task], |r| {
                    r.get(0)
                })
                .optional()?;
            if let Some(raw) = revision {
                let detail = parse(&raw)?;
                let unchanged = detail["unchanged"].get(gate.to_string());
                body["unchanged"] = unchanged.cloned().unwrap_or(json!({}));
                if unchanged.is_some()
                    && u64::from(gate) < detail["changed_from"].as_u64().ok_or(CHANGED)?
                {
                    let prior = self.db.query_row(
                        "SELECT a.* FROM retained_attempt r JOIN attempt a USING(task,gen)
                        WHERE r.task=? AND a.gate=? AND a.packet IS NOT NULL",
                        params![task, gate],
                        Attempt::read,
                    )?;
                    body["reused_from"] = json!(prior.generation);
                    for k in ["W", "proof_W", "base"] {
                        body[k] = prior.body[k].clone();
                    }
                    state = "PLAN";
                }
            }
        }
        if let Some(selection) = selection {
            ensure(v2 && gate <= 2 && state == "WORK", "BAD_ACTION")?;
            body["owner_selection"] = json!(selection.binding(feedback.ok_or(CHANGED)?)?);
            if let Some(key) = &selection.draft {
                body["selected_draft"] = json!(key);
            }
        }
        if let Some(message) = feedback {
            body["feedback"] = json!(message);
        }
        let seal = hash(&json!([SCOPE, task, generation, gate, retries, body]))?;
        self.db.execute(
            "INSERT INTO attempt(task,gen,gate,state,retries,body,seal) VALUES(?,?,?,?,?,?,?)",
            params![task, generation, gate, state, retries, wire(&body)?, seal],
        )?;
        self.queue(task, generation, state)
    }
    pub(super) fn update(&self, task: &str, a: &Attempt, state: &str) -> Checked<()> {
        self.reseal(task, a, state)?;
        self.queue(task, a.generation, state)
    }

    // Persist metadata inside the caller's transaction without issuing a second job.
    pub(super) fn reseal(&self, task: &str, a: &Attempt, state: &str) -> Checked<()> {
        let seal = hash(&json!([
            SCOPE,
            task,
            a.generation,
            a.gate,
            a.retries,
            a.body
        ]))?;
        self.db.execute(
            "UPDATE attempt SET state=?,body=?,seal=? WHERE task=? AND gen=?",
            params![state, wire(&a.body)?, seal, task, a.generation],
        )?;
        Ok(())
    }
    pub(super) fn revise(&self, task: &str, mut a: Attempt, reason: &str) -> Checked<()> {
        ensure(!reason.trim().is_empty(), "REASON_REQUIRED")?;
        if a.retries == 2 {
            a.body["feedback"] = json!(reason);
            return self.update(task, &a, "ARBITRATION");
        }
        self.update(task, &a, "RETURNED")?;
        self.db.execute(
            "UPDATE attempt SET head=0,valid=0 WHERE task=? AND gen=?",
            params![task, a.generation],
        )?;
        self.begin(task, a.gate, a.input()?, a.retries + 1, Some(reason))
    }
    pub(super) fn group_start(&self, task: &str, gate: u8) -> Checked<u8> {
        let first:Option<u8>=self.db.query_row("SELECT min(gate) FROM attempt WHERE task=? AND valid=1 AND packet=(
          SELECT packet FROM attempt WHERE task=? AND valid=1 AND gate=? AND state IN ('APPROVED','CLOSED'))",
            params![task,task,gate],|r|r.get(0))?;
        Ok(first.unwrap_or(gate))
    }
    pub(super) fn reopen(
        &self,
        task: &str,
        gate: u8,
        input: &str,
        feedback: Option<&str>,
    ) -> Checked<()> {
        let a = self.head(task)?;
        ensure((1..=a.gate).contains(&gate), "BAD_GATE")?;
        ensure(input != a.input()?, "NEW_INPUT_REQUIRED")?;
        let first = self.group_start(task, gate)?;
        self.db.execute(
            "UPDATE job SET status='VOID' WHERE task=? AND status='OPEN'",
            [task],
        )?;
        self.db.execute(
            "UPDATE attempt SET valid=0,head=0 WHERE task=? AND gate>=?",
            params![task, first],
        )?;
        self.begin(
            task,
            first,
            input,
            if first == a.gate { a.retries } else { 0 },
            feedback,
        )
    }
    pub(super) fn route_review(&self, task: &str, mut a: Attempt) -> Checked<()> {
        let Some((minimum, current, trial)) = self.path(task)? else {
            return self.update(task, &a, "HUMAN");
        };
        let mut required = current.required(a.gate, &a.body);
        if a.gate == 2 && required == Reviews::Final && portfolio::needs_joint(&self.db, task)? {
            // A dependent design needs an actual owner packet before the
            // upstream boundary can be consumed. Pair G1/G2 at this point.
            required = Reviews::Pairs;
        }
        let mut opinions = json!({"W":a.body["W"]["risk"],"R1":a.body["R1"]["risk"]});
        if !a.body["R2"]["risk"].is_null() {
            opinions["R2"] = a.body["R2"]["risk"].clone();
        }
        let pending = self.pending(task)?;
        let snapshots: Vec<_> = pending
            .iter()
            .chain([&a])
            .map(|row| json!([row.gate, row.generation, row.body["W"]["candidate"]]))
            .collect();
        a.body["review"] = json!({"count":required.count(),"opinions":opinions,"minimum":minimum,"snapshots":snapshots});
        // Keep the existing review floor for the remaining gates. Ordinary
        // grouping must not consume a pending decision to split this request.
        let mut scope_stop = false;
        if a.gate == 1
            && !trial
            && self.routes["transport"] == "paired-v1"
            && a.body["W"]["disposition"] == "proceed"
            && ["W", "R1"].iter().any(|role| {
                matches!(
                    a.body[role]["risk"]["track"].as_str(),
                    Some("mixed" | "coupled")
                )
            })
        {
            let source = object(&self.db, &self.version(task)?)?;
            if source.get("family").is_none()
                && !self.amending(task)?
                && let Some(route) =
                    gex_core::workflow::routing::intake_route(&a.body, &source["entries"])
            {
                a.body["review"]["intake_track"] = route["track"].clone();
                scope_stop = true;
            }
        }
        if required > current {
            self.db.execute(
                "UPDATE review_path SET required=? WHERE task=?",
                params![required.count(), task],
            )?;
            if let Some(missed) = pending.iter().find(|p| required.stops_at(p.gate)) {
                self.update(task, &a, "ESCALATED")?;
                let input = hash(&json!([a.input()?, a.body["review"]]))?;
                return self.reopen(
                    task,
                    missed.gate,
                    &input,
                    Some("风险升档，补审尚未确认的内容"),
                );
            }
        }
        if a.gate == 1 && !scope_stop && !trial && self.routes["transport"] == "paired-v1" {
            use gex_core::workflow::routing::{Policy, shadow};
            let source = object(&self.db, &self.version(task)?)?;
            if matches!(source["fast_review"].as_str(), Some("final" | "both"))
                && source["require_all_gates"] != true
                && source["revision"] != true
                && source.get("family").is_none()
                && !self.amending(task)?
            {
                let mut projection = a.body.clone();
                projection["entries"] = source["entries"].clone();
                if shadow(&projection, Policy::Legacy)["route"]["track"] == "fast" {
                    return self.update(task, &a, "FAST_READY");
                }
            }
        }
        if scope_stop || required.stops_at(a.gate) {
            return self.update(task, &a, "HUMAN");
        }
        self.update(task, &a, "BUNDLED")?;
        self.db.execute(
            "UPDATE attempt SET head=0 WHERE task=? AND gen=?",
            params![task, a.generation],
        )?;
        self.begin(task, a.gate + 1, a.input()?, 0, None)
    }
}
