use super::*;

pub struct Card<'a> {
    pub board: &'a str,
    pub id: &'a str,
    pub pane: &'a str,
    pub title: &'a str,
    pub source: &'a Value,
    pub media: &'a BTreeMap<String, Vec<u8>>,
}

fn hashes(candidate: &Value) -> Checked<Value> {
    let mut files = json!({});
    for (path, data) in candidate["files"].as_object().ok_or(CHANGED)? {
        files[path] = json!(sha256(data.as_str().ok_or(CHANGED)?.as_bytes()));
    }
    Ok(files)
}

impl Workflow {
    pub fn bind_board(&self, binding: &str) -> Checked<()> {
        self.write(|| {
            self.db
                .execute_batch(include_str!("../../../../gex_echo/board.sql"))?;
            self.db
                .execute("INSERT OR IGNORE INTO board_info VALUES(1,?)", [binding])?;
            let stored: String =
                self.db
                    .query_row("SELECT source FROM board_info WHERE singleton=1", [], |r| {
                        r.get(0)
                    })?;
            ensure(stored == binding, "BOARD_CHANGED")
        })
    }

    pub fn previous_library(&self) -> Checked<Option<Value>> {
        let key: Option<String> = self
            .db
            .query_row(
                "SELECT version FROM task ORDER BY rowid DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(key) = key {
            return Ok(object(&self.db, &key)?.get("library").cloned());
        }
        Ok(None)
    }
    /// A failed read of a disconnected native card must not occupy the
    /// whole worker. This is a polling delay, never a workflow decision.
    pub fn backoff_poll(&mut self, cid: &str) {
        self.poll_after.insert(
            cid.to_owned(),
            std::time::Instant::now() + std::time::Duration::from_secs(300),
        );
    }
    pub fn wake_poll(&mut self, cid: &str) {
        self.poll_after.remove(cid);
    }
    pub fn current_card(&self) -> Checked<Option<String>> {
        // Standalone cards normally run one at a time. Coordinated reviews
        // reopen several at once: finish the oldest before polling consumers.
        // Remote boards continue to prefer executable work.
        let mut q=self.db.prepare("SELECT b.card,a.state,b.notified=b.rendered AND b.notified IS NOT NULL
            FROM board_link b JOIN attempt a USING(task) JOIN task t ON t.id=b.task
            WHERE t.paused IS NOT 'WAIT_RELATED' AND a.head=1 AND a.state!='DEFERRED' AND (NOT b.settled OR a.state IN ('WORK','PLAN','REVIEW'))
            ORDER BY CASE WHEN b.card GLOB 'local_*' THEN b.rowid END,
                     a.state IN ('WORK','PLAN','REVIEW','FAST_READY','FAST_RUN') DESC,b.rowid")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            let cid: String = row.get(0)?;
            let state: String = row.get(1)?;
            if cid.starts_with("mc_")
                && matches!(
                    state.as_str(),
                    "NEEDS_INPUT" | "HUMAN" | "ARBITRATION" | "FAST_F1" | "FAST_F2"
                )
                && row.get::<_, Option<bool>>(2)? == Some(true)
                && self
                    .poll_after
                    .get(&cid)
                    .is_some_and(|t| *t > std::time::Instant::now())
            {
                continue;
            }
            return Ok(Some(cid));
        }
        Ok(None)
    }
    pub fn latest_card(&self) -> Checked<Option<String>> {
        if let Some(cid) = self.current_card()? {
            return Ok(Some(cid));
        }
        Ok(self
            .db
            .query_row(
                "SELECT card FROM board_link ORDER BY rowid DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Register the task, card, media, and idempotency record atomically.
    pub fn intake(&self, card: Card<'_>, now: i64) -> Checked<Value> {
        self.write(|| {
            ensure(self.current_card()?.is_none(), "ACTIVE_TASK")?;
            let id = hash(&json!(["intake", card.board, card.id]))?;
            let result = self.create_inner(
                "local",
                card.id,
                &format!("card-{}", card.id),
                &id,
                card.source,
                now,
            )?;
            let task = text(&result["task_id"])?;
            self.db.execute(
                "INSERT INTO board_link(card,task,pane,original) VALUES(?,?,?,?)",
                params![card.id, task, card.pane, card.title],
            )?;
            self.add_media(card.media)?;
            Ok(result)
        })
    }
    pub fn card_status(&self, cid: &str, pane: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let (task, title, folder): (String, String, Option<String>) = self
            .db
            .query_row(
                "SELECT task,original,output FROM board_link WHERE card=? AND pane=?",
                params![cid, pane],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Failure("WRONG_PANE"))?;
        self.access("local", &task)?;
        let external: String = self
            .db
            .query_row(
                "SELECT external_id FROM binding WHERE actor='local' AND task=? AND external_id=?",
                params![task, cid],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(CHANGED)?;
        let mut st = self.status_inner(&task)?;
        st["card"] = json!(external);
        st["title"] = json!(title);
        st["folder"] = json!(folder);
        if st["state"] == "HUMAN" {
            let body = self.head(&task)?.body;
            let candidate = object(&self.db, text(&body["W"]["candidate"])?)?;
            st["summary"] = candidate["summary"].clone();
            st["self_check"] = body["W"]["report"].clone();
            st["file_hashes"] = hashes(&candidate)?;
            st["files"] = json!(
                st["file_hashes"]
                    .as_object()
                    .ok_or(CHANGED)?
                    .keys()
                    .collect::<Vec<_>>()
            );
            let mut included = vec![];
            for a in self.pending(&task)? {
                if st["gate"] == a.gate {
                    continue;
                }
                let draft = object(&self.db, text(&a.body["W"]["candidate"])?)?;
                included.push(json!({"gate":a.gate,"generation":a.generation,"review":a.body["R2"]["report"],"hashes":hashes(&draft)?}));
            }
            st["included"] = json!(included);
        }
        tx.commit()?;
        Ok(st)
    }

    pub fn documents(&self, task: &str, rev: i64) -> Checked<Vec<Value>> {
        let tx = self.db.unchecked_transaction()?;
        self.access("local", task)?;
        validate(&tx)?;
        ensure(self.status_inner(task)?["rev"] == rev, "STALE")?;
        let mut rows = vec![];
        for a in self.chain(task)? {
            if !matches!(
                a.state.as_str(),
                "BUNDLED" | "HUMAN" | "APPROVED" | "CLOSED" | "TRIAL_APPROVED" | "TRIAL_ENDED"
            ) {
                continue;
            }
            let key = text(&a.body["W"]["candidate"])?;
            let candidate = object(&self.db, key)?;
            ensure(hash(&candidate)? == key, "ARTIFACT_CHANGED")?;
            let mut shared = self.db.prepare(
                "SELECT m.k FROM published_memory p JOIN memory m USING(version)
                LEFT JOIN memory_carry c USING(version) WHERE m.task=? AND coalesce(c.gen,m.gen)=?",
            )?;
            let shared = shared
                .query_map(params![task, a.generation], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            rows.push(json!({"gate":a.gate,"generation":a.generation,"original":candidate,"candidate":key,"packet":a.packet,"review":a.body["R2"]["report"],
                "approved":a.packet.is_some(),"changes":a.body["W"]["changes"],"shared":shared}));
        }
        tx.commit()?;
        Ok(rows)
    }

    pub fn require_notice(&self, card: &str, task: &str, rev: i64) -> Checked<()> {
        let row: Option<(Option<i64>, Option<i64>)> = self
            .db
            .query_row(
                "SELECT rendered,notified FROM board_link WHERE card=? AND task=? AND settled=0",
                params![card, task],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (rendered, notified) = row.ok_or(Failure("WRONG_CARD"))?;
        ensure(rendered == Some(rev), "STALE")?;
        ensure(notified == Some(rev), "NOT_NOTIFIED")
    }
    pub fn rendered(
        &self,
        card: &str,
        task: &str,
        rev: i64,
        folder: &str,
        publish: impl FnOnce() -> Result<(), &'static str>,
    ) -> Checked<()> {
        self.write(|| {
            let status = self.status_inner(task)?;
            ensure(status["rev"] == rev, "STALE")?;
            let state = text(&status["state"])?;
            let local = card.starts_with("local_");
            ensure(
                local || card.starts_with("mc_") || card.starts_with("c_"),
                "WRONG_CHANNEL",
            )?;
            let notify = local && Phase::for_state(state).is_none();
            let settled = local
                && (matches!(state, "CANCELLED" | "TRIAL_ENDED" | "CLOSED" | "FAST_DONE")
                    || status["family"]["state"] == "CLOSED");
            let n = self.db.execute(
                "UPDATE board_link SET output=?, rendered=?,
                 notified=CASE WHEN ? THEN ? ELSE notified END, settled=?
                 WHERE task=? AND card=? AND (NOT ? OR pane=card)",
                params![folder, rev, notify, rev, settled, task, card, local],
            )?;
            ensure(n == 1, "WRONG_CARD")?;
            publish().map_err(Failure)
        })
    }
}

#[test]
fn backoff_only_skips_notified_idle_native_cards() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE board_link(card TEXT,task TEXT,notified INTEGER,rendered INTEGER,settled INTEGER);
    CREATE TABLE attempt(task TEXT,head INTEGER,state TEXT);
    CREATE TABLE task(id TEXT,paused TEXT);
    INSERT INTO task VALUES('a',NULL),('b',NULL);
    INSERT INTO board_link VALUES('mc_old','a',13,13,0);
    INSERT INTO attempt VALUES('a',1,'NEEDS_INPUT');").unwrap();
    let mut w = Workflow {
        db,
        profile: Value::Null,
        pin: String::new(),
        scope: String::new(),
        routes: Value::Null,
        fingerprint: String::new(),
        poll_after: BTreeMap::new(),
        restart: None,
    };
    let old = Some("mc_old".to_string());
    assert_eq!(w.current_card().unwrap(), old);
    w.backoff_poll("mc_old");
    assert_eq!(w.current_card().unwrap(), None);
    w.db.execute_batch("UPDATE board_link SET rendered=14;")
        .unwrap();
    assert_eq!(w.current_card().unwrap(), old);
    w.db.execute_batch(
        "UPDATE board_link SET notified=14;
       INSERT INTO board_link VALUES('mc_new','b',NULL,NULL,0);
       INSERT INTO attempt VALUES('b',1,'WORK');",
    )
    .unwrap();
    w.wake_poll("mc_old");
    w.backoff_poll("mc_new");
    assert_eq!(w.current_card().unwrap().as_deref(), Some("mc_new"));
    w.db.execute_batch("UPDATE attempt SET state='HUMAN' WHERE task='b';")
        .unwrap();
    assert_eq!(w.current_card().unwrap(), old);
}
