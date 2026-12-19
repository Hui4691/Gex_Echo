//! Mark external notifications only after the transport has read them back.
//! No network call is run under a SQLite write transaction.
use super::*;

impl Workflow {
    pub fn bind_multica(&self, binding: &str) -> Checked<()> {
        self.write(|| {
            self.db
                .execute_batch(include_str!("../../../../gex_echo/multica.sql"))?;
            self.db
                .execute("INSERT OR IGNORE INTO mc_info VALUES(1,?)", [binding])?;
            let source: String =
                self.db
                    .query_row("SELECT source FROM mc_info WHERE singleton=1", [], |r| {
                        r.get(0)
                    })?;
            ensure(source == binding, "MULTICA_CHANGED")
        })
    }
    pub fn board_rows(&self) -> Checked<Vec<Value>> {
        let mut q = self.db.prepare(
            "SELECT b.card,b.pane,b.rendered,b.notified,b.settled,a.state
            FROM board_link b JOIN attempt a USING(task) WHERE a.head=1 ORDER BY b.rowid",
        )?;
        let rows = q
            .query_map([], |r| {
                Ok(
                    json!({"card":r.get::<_,String>(0)?,"pane":r.get::<_,String>(1)?,
                "rendered":r.get::<_,Option<i64>>(2)?,"notified":r.get::<_,Option<i64>>(3)?,
                "settled":r.get::<_,bool>(4)?,"state":r.get::<_,String>(5)?}),
                )
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
    pub fn notice(&self, cid: &str, rev: i64) -> Checked<Option<(String, String)>> {
        Ok(self
            .db
            .query_row(
                "SELECT comment,signature FROM mc_notice WHERE card=? AND rev=?",
                params![cid, rev],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    pub fn delivered(
        &self,
        cid: &str,
        pane: &str,
        rev: i64,
        receipt: Option<(String, String)>,
        settle: bool,
    ) -> Checked<()> {
        self.write(|| {
            let task: String = self
                .db
                .query_row(
                    "SELECT task FROM board_link WHERE card=? AND pane=? AND rendered=?",
                    params![cid, pane, rev],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or(Failure("STALE"))?;
            self.access("local", &task)?;
            let status = self.status_inner(&task)?;
            let state = text(&status["state"])?;
            ensure(
                status["rev"] == rev && Phase::for_state(state).is_none(),
                "STALE",
            )?;
            if cid.starts_with("mc_") {
                let (id, signature) = receipt.ok_or(Failure("MULTICA_RECEIPT"))?;
                self.db.execute(
                    "INSERT OR IGNORE INTO mc_notice VALUES(?,?,?,?)",
                    params![cid, rev, id, signature],
                )?;
                ensure(
                    self.notice(cid, rev)? == Some((id, signature)),
                    "MULTICA_VERSION",
                )?;
            } else {
                ensure(cid.starts_with("c_") && receipt.is_none(), "WRONG_CHANNEL")?;
            }
            ensure(
                !settle || matches!(state, "CLOSED" | "CANCELLED" | "TRIAL_ENDED" | "FAST_DONE"),
                "NOT_CLOSED",
            )?;
            self.db.execute(
                "UPDATE board_link SET notified=?,settled=? WHERE card=?",
                params![rev, settle, cid],
            )?;
            Ok(())
        })
    }
    pub fn material_changed(&self, task: &str, source: &Value) -> Checked<bool> {
        self.access("local", task)?;
        let old = object(&self.db, &self.version(task)?)?;
        Ok(old["entries"] != source["entries"] || old["media"] != source["media"])
    }
    pub fn refresh_card(&self, card: Card<'_>, task: &str, rev: i64, now: i64) -> Checked<()> {
        self.write(|| {
            ensure(
                card.id.starts_with("mc_") && card.pane == format!("multica:{}", &card.id[3..]),
                "WRONG_CHANNEL",
            )?;
            self.require_notice(card.id, task, rev)?;
            let s = self.status_inner(task)?;
            ensure(
                s["workflow"] == "v2" && s["state"] == "HUMAN" && s["rev"] == rev,
                "STALE",
            )?;
            ensure(!self.amending(task)?, "FINISH_AMENDMENT_FIRST")?;
            ensure(
                self.material_changed(task, card.source)?,
                "SOURCE_UNCHANGED",
            )?;
            let mut updated = object(&self.db, text(&s["version"])?)?;
            for field in ["entries", "media", "scope"] {
                updated[field] = card.source.get(field).ok_or(CHANGED)?.clone();
            }
            self.add_media(card.media)?;
            self.replace(task, 1, &updated, now)
        })
    }
    /// An operator may refresh the method and evidence snapshot of a pending
    /// first review. Never import replacements for the request or its answers.
    pub fn reanalyze(
        &self,
        card: Card<'_>,
        task: &str,
        generation: i64,
        rev: i64,
        now: i64,
    ) -> Checked<()> {
        self.write(|| {
            ensure(
                card.id.starts_with("mc_") && card.pane == format!("multica:{}", &card.id[3..]),
                "WRONG_CHANNEL",
            )?;
            self.require_notice(card.id, task, rev)?;
            let s = self.status_inner(task)?;
            ensure(
                s["workflow"] == "v2"
                    && s["gate"] == 1
                    && s["state"] == "HUMAN"
                    && s["generation"] == generation
                    && s["rev"] == rev,
                "STALE",
            )?;
            ensure(!self.amending(task)?, "FINISH_AMENDMENT_FIRST")?;
            ensure(!self.material_changed(task, card.source)?, "SOURCE_CHANGED")?;
            let mut updated = object(&self.db, text(&s["version"])?)?;
            ensure(
                updated["library"]["project"] == card.source["library"]["project"]
                    && updated["library"]["frame_trial"] == card.source["library"]["frame_trial"]
                    && !updated["library"]["entries"]
                        .as_object()
                        .is_some_and(|m| m.values().any(|r| r["type"] == "implementation")),
                "SCOPE_CHANGED",
            )?;
            for key in ["library", "method_versions", "product_version"] {
                updated[key] = card.source.get(key).ok_or(CHANGED)?.clone();
            }
            self.replace(task, 1, &updated, now)
        })
    }
    pub(super) fn add_media(&self, media: &BTreeMap<String, Vec<u8>>) -> Checked<()> {
        for (key, data) in media {
            ensure(sha256(data) == *key, "MEDIA_UNAVAILABLE")?;
            self.db.execute(
                "INSERT OR IGNORE INTO media_store VALUES(?,?)",
                params![key, data],
            )?;
        }
        Ok(())
    }
}
