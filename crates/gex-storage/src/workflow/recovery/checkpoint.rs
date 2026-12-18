//! Host-owned recovery images for an offline fixture. The trust anchor must
//! arrive separately from the image. No live ledger or file handles are opened.
use super::*;

fn isolated(profile: &Value, routes: &Value) -> Checked<()> {
    ensure(
        profile["scope"] == "offline/review"
            && routes["reviewer"]["fixture"] == true
            && routes["reviewer"].get("sample_gate").is_none()
            && routes["worker"]["harness"] == "codex"
            && matches!(
                routes["reviewer"]["harness"].as_str(),
                Some("pi" | "claude-code")
            ),
        "WRONG_DEPLOYMENT",
    )
}

impl Workflow {
    /// Copy main plus the retired seals. SQLite backup alone omits temp tables.
    pub fn checkpoint_lab(&self) -> Checked<(Vec<u8>, Value)> {
        isolated(&self.profile, &self.routes)?;
        ensure(self.db.path() == Some(""), "WRONG_DEPLOYMENT")?;
        validate(&self.db)?;
        let mut retired = vec![];
        if self.db.table_exists(Some("temp"), "retired_review")? {
            let mut stmt=self.db.prepare("SELECT task,gen,seal,old_route,new_route FROM temp.retired_review ORDER BY task,gen")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                retired.push(json!([
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?
                ]));
            }
        }
        let mut db = Connection::open_in_memory()?;
        rusqlite::backup::Backup::new(&self.db, &mut db)?.run_to_completion(
            128,
            std::time::Duration::from_millis(1),
            None,
        )?;
        let bytes = db.serialize(rusqlite::MAIN_DB)?.to_vec();
        let receipt = json!({"format":"review-copy-1","profile":self.pin,"routes":self.fingerprint,
            "image":sha256(&bytes),"retired":retired});
        Ok((bytes, receipt))
    }

    /// The caller supplies the separately pinned receipt digest. Verify bytes
    /// before SQLite sees them, and install retired seals only on a memory copy.
    pub fn restore_lab(
        bytes: &[u8],
        receipt: &Value,
        expected: &str,
        profile: Value,
        routes: Value,
        boot: &str,
    ) -> Checked<Self> {
        isolated(&profile, &routes)?;
        ensure(
            hash(receipt)? == expected
                && receipt["format"] == "review-copy-1"
                && receipt["profile"] == hash(&profile)?
                && receipt["routes"]
                    == sha256(
                        encode(&routes, Encoding::Routes)
                            .map_err(|_| CHANGED)?
                            .as_bytes(),
                    )
                && receipt["image"] == sha256(bytes),
            "CHECKPOINT_MISMATCH",
        )?;
        let mut image = Connection::open_in_memory()?;
        image.deserialize_read_exact(rusqlite::MAIN_DB, bytes, bytes.len(), true)?;
        image.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
        let mut db = Connection::open_in_memory()?;
        rusqlite::backup::Backup::new(&image, &mut db)?.run_to_completion(
            128,
            std::time::Duration::from_millis(1),
            None,
        )?;
        db.execute_batch("PRAGMA trusted_schema=OFF;")?;
        let retired = receipt["retired"].as_array().ok_or(CHANGED)?;
        if !retired.is_empty() {
            ensure(routes["reviewer"]["harness"] == "pi", "WRONG_DEPLOYMENT")?;
            db.execute_batch(RETIRED)?;
            for row in retired {
                ensure(
                    row[4] == receipt["routes"] && row[3] != row[4],
                    "ROUTES_CHANGED",
                )?;
                let n=db.execute("INSERT INTO temp.retired_review SELECT task,gen,seal,?,? FROM main.attempt
                    WHERE task=? AND gen=? AND seal=? AND (valid=0 OR (state='APPROVED' AND head=0) OR (state IN ('CLOSED','TRIAL_ENDED') AND head=1 AND valid=1 AND packet IS NOT NULL))",
                    params![text(&row[3])?, text(&row[4])?,text(&row[0])?,row[1].as_i64().ok_or(CHANGED)?,text(&row[2])?])?;
                ensure(n == 1, "CHANGED")?;
            }
        }
        validate(&db)?;
        Self::open(db, profile, routes, boot)
    }
}
