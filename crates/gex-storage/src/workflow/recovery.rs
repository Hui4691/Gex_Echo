//! Exercise a reviewer cutover on an isolated copy only. Historical receipts and
//! approved seals remain untouched. A new generation invalidates pending replies.
use super::*;
mod checkpoint;
mod copy;
const RESTART: &str = "CREATE TABLE reviewer_restart(task TEXT NOT NULL,old_gen INTEGER NOT NULL,old_seal TEXT NOT NULL,new_gen INTEGER NOT NULL, PRIMARY KEY(task,old_gen), UNIQUE(task,new_gen), FOREIGN KEY(task,old_gen) REFERENCES attempt(task,gen), FOREIGN KEY(task,new_gen) REFERENCES attempt(task,gen))";
mod restart;
const RETIRED: &str = "CREATE TEMP TABLE retired_review(task TEXT NOT NULL,gen INTEGER NOT NULL,seal TEXT NOT NULL,old_route TEXT NOT NULL,new_route TEXT NOT NULL,PRIMARY KEY(task,gen))";
impl Workflow {
    pub fn recovery_lab(&self) -> Checked<Self> {
        ensure(
            self.scope == "offline/review"
                && self.routes["reviewer"]["fixture"] == true
                && self.routes["reviewer"]["harness"] == "pi",
            "WRONG_DEPLOYMENT",
        )?;
        self.lab_copy()
    }

    /// Transition a synthetic legacy deployment to a new reviewer on a disposable
    /// single-task clone. No capability to modify an installed ledger.
    pub fn cutover_lab(
        &self,
        task: &str,
        generation: i64,
        routes: Value,
        now: i64,
    ) -> Checked<Self> {
        self.cutover_batch_lab(
            &BTreeMap::from([(task.to_owned(), generation)]),
            routes,
            now,
        )
    }

    /// Require an explicit generation for every task, including archives.
    /// Fail closed on partial input; never change the source connection.
    pub fn cutover_batch_lab(
        &self,
        expected: &BTreeMap<String, i64>,
        routes: Value,
        now: i64,
    ) -> Checked<Self> {
        ensure(
            self.scope == "offline/review"
                && self.db.path() == Some("")
                && self.routes["reviewer"]["harness"] == "claude-code"
                && self.routes["reviewer"]["fixture"] == true
                && routes["worker"] == self.routes["worker"]
                && routes["reviewer"]["harness"] == "pi"
                && routes["reviewer"]["fixture"] == true
                && routes["reviewer"].get("sample_gate").is_none()
                && !expected.is_empty()
                && self
                    .db
                    .query_row("SELECT count(*) FROM task", [], |r| r.get::<_, usize>(0))?
                    == expected.len(),
            "WRONG_DEPLOYMENT",
        )?;
        let mut pending = vec![];
        for (task, &generation) in expected {
            let head = self.head(task)?;
            ensure(head.generation == generation, "STALE")?;
            if !matches!(head.state.as_str(), "CLOSED" | "TRIAL_ENDED") {
                pending.push((task, generation));
            }
        }
        ensure(!pending.is_empty(), "ARCHIVE_ONLY")?;
        let mut next = self.lab_copy()?;
        let target = Self::open(
            Connection::open_in_memory()?,
            self.profile.clone(),
            routes,
            "cutover-test",
        )?;
        next.db.execute_batch(RETIRED)?;
        next.db.execute(
            "INSERT INTO temp.retired_review SELECT task,gen,seal,?,? FROM attempt",
            params![self.fingerprint, target.fingerprint],
        )?;
        next.routes = target.routes;
        next.fingerprint = target.fingerprint;
        next.write(|| {
            let changed = next.db.execute(
                "UPDATE deployment SET routes=? WHERE singleton=1 AND routes=?",
                params![next.fingerprint, self.fingerprint],
            )?;
            ensure(changed == 1, "ROUTES_CHANGED")?;
            for (task, generation) in pending {
                let status = next.restart_inner(task, generation, now)?;
                ensure(status["state"] == "PLAN", "BAD_CHAIN")?;
            }
            validate(&next.db)?;
            Ok(())
        })?;
        Ok(next)
    }
    fn lab_copy(&self) -> Checked<Self> {
        let mut db = Connection::open_in_memory()?;
        rusqlite::backup::Backup::new(&self.db, &mut db)?.run_to_completion(
            128,
            std::time::Duration::from_millis(1),
            None,
        )?;
        validate(&db)?;
        db.execute_batch(RESTART)?;
        let boot: String = db.query_row("SELECT boot FROM deployment", [], |r| r.get(0))?;
        Self::open(db, self.profile.clone(), self.routes.clone(), &boot)
    }
    pub fn restart_review_lab(&self, task: &str, old_gen: i64, now: i64) -> Checked<Value> {
        ensure(
            self.scope == "offline/review"
                && self.routes["reviewer"]["fixture"] == true
                && self.db.path() == Some("")
                && self.db.table_exists(None, "reviewer_restart")?,
            "WRONG_DEPLOYMENT",
        )?;
        self.write(|| {
            let status = self.restart_inner(task, old_gen, now)?;
            validate(&self.db)?;
            Ok(status)
        })
    }
    fn restart_inner(&self, task: &str, old_gen: i64, now: i64) -> Checked<Value> {
        let head = self.head(task)?;
        let mapped: Option<i64> = self
            .db
            .query_row(
                "SELECT new_gen FROM reviewer_restart WHERE task=? AND old_gen=?",
                params![task, old_gen],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(new) = mapped {
            ensure(head.generation == new, "STALE")?;
            return self.status_inner(task);
        }
        ensure(head.generation == old_gen, "STALE")?;
        if matches!(head.state.as_str(), "CLOSED" | "TRIAL_ENDED") {
            return self.status_inner(task);
        }
        ensure(
            head.v2() && matches!(head.state.as_str(), "PLAN" | "REVIEW" | "HUMAN"),
            "UNSUPPORTED_RESTART",
        )?;
        ensure(
            !self
                .db
                .prepare("SELECT 1 FROM amendment WHERE task=?")?
                .exists([task])?,
            "OPEN_AMENDMENT",
        )?;
        let old = self
            .chain(task)?
            .into_iter()
            .find(|a| !matches!(a.state.as_str(), "APPROVED" | "TRIAL_APPROVED"))
            .ok_or(CHANGED)?;
        let draft = text(&old.body["W"]["candidate"])?;
        let candidate = object(&self.db, draft)?;
        // Only restart a missing browser capture for this exact pending prototype.
        // The next reviewer must plan again and obtain a new capture before R2.
        let resume_preview = old.gate == 3
            && old.state == "REVIEW"
            && old.generation == head.generation
            && candidate["files"].get("prototype.html").is_some();
        let trace = text(&old.body["W"]["evidence"])?;
        ensure(
            hash(&object(&self.db, trace)?)? == old.body["proof_W"]["trace"]
                && (self.scope.starts_with("offline/")
                    || object(&self.db, trace)?["fixture_only"] != true),
            "STALE_BINDING",
        )?;
        if old.gate == 3 {
            for field in ["interaction", "files"] {
                if let Some(id) = old.body["R2"]["check_evidence"][field].as_str() {
                    object(&self.db, id)?;
                }
            }
        }
        self.db.execute(
            "UPDATE job SET status='VOID',fence=fence+1 WHERE task=? AND status='OPEN'",
            [task],
        )?;
        self.db.execute(
            "UPDATE attempt SET valid=0,head=0 WHERE task=? AND gate>=?",
            params![task, old.gate],
        )?;
        self.db.execute(
            "UPDATE task SET paused=NULL WHERE id=? AND
                (paused='BLOCKED_RUNTIME' OR (paused='PREVIEW_UNAVAILABLE' AND ?))",
            params![task, resume_preview],
        )?;
        // Invalidate the channel's active acknowledgement in the same transaction
        // as the old generation. Keep mc_notice and signed history for audit.
        if self.db.table_exists(Some("main"), "board_link")? {
            ensure(
                !self
                    .db
                    .prepare("SELECT 1 FROM board_link WHERE task=? AND settled<>0")?
                    .exists([task])?,
                "STALE",
            )?;
            self.db.execute(
                "UPDATE board_link SET rendered=NULL,notified=NULL WHERE task=?",
                [task],
            )?;
        }
        self.begin(task, old.gate, old.input()?, old.retries, None)?;
        let mut fresh = self.active(task)?;
        ensure(fresh.state == "WORK", "BAD_CHAIN")?;
        self.db.execute(
            "UPDATE job SET status='VOID' WHERE task=? AND gen=? AND phase='W'",
            params![task, fresh.generation],
        )?;
        for k in ["W", "proof_W", "base"] {
            fresh.body[k] = old.body[k].clone();
        }
        fresh.body["reused_from"] = json!(old.generation);
        self.db.execute(
            "INSERT INTO projection SELECT task,?,k,version FROM projection WHERE task=? AND gen=?",
            params![fresh.generation, task, old.generation],
        )?;
        self.update(task, &fresh, "PLAN")?;
        self.db.execute(
            "INSERT INTO reviewer_restart VALUES(?,?,?,?)",
            params![task, old_gen, head.seal, fresh.generation],
        )?;
        self.event(task, now, "独立验收重新制定计划")?;
        self.status_inner(task)
    }
}
