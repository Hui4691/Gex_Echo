//! Only standalone, operator-pinned backups enter this path. No writes to the
//! source. A separate host pin authenticates the immutable migration map.
use super::*;

fn rows(db: &Connection, sql: &str) -> Checked<Vec<Value>> {
    let mut stmt = db.prepare(sql)?;
    let mut result = vec![];
    let mut cursor = stmt.query([])?;
    while let Some(r) = cursor.next()? {
        result.push(json!([
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?
        ]));
    }
    Ok(result)
}

fn manifest(db: &Connection) -> Checked<String> {
    let (scope,old,new,source):(String,String,String,String)=db.query_row(
 "SELECT d.scope,m.old_route,d.routes,m.source FROM main.deployment d JOIN main.review_origin m ON m.singleton=d.singleton WHERE d.singleton=1",
 [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let retired = rows(
        db,
        "SELECT task,gen,seal,gate FROM main.review_history ORDER BY task,gen",
    )?;
    let restarts = rows(
        db,
        "SELECT task,old_gen,old_seal,new_gen FROM main.reviewer_restart ORDER BY task,old_gen",
    )?;
    ensure(!retired.is_empty() && old != new, "BAD_CHAIN")?;
    hash(&json!([
        "review-migration-v1",
        scope,
        old,
        new,
        source,
        retired,
        restarts
    ]))
}

fn install(db: &Connection, expected: &str) -> Checked<()> {
    db.execute_batch("PRAGMA trusted_schema=OFF;")?;
    let tx = db.unchecked_transaction()?;
    ensure(manifest(&tx)? == expected, "CHECKPOINT_MISMATCH")?;
    tx.execute_batch(RETIRED)?;
    tx.execute_batch(
        "INSERT INTO temp.retired_review
 SELECT h.task,h.gen,h.seal,m.old_route,d.routes FROM main.review_history h
 JOIN main.attempt a USING(task,gen,seal,gate)
 CROSS JOIN main.review_origin m CROSS JOIN main.deployment d;
 CREATE TEMP TABLE pinned_restart AS SELECT * FROM main.reviewer_restart;",
    )?;
    ensure(!tx.prepare("SELECT 1 FROM main.review_history h LEFT JOIN temp.retired_review r USING(task,gen,seal) WHERE r.task IS NULL")?.exists([])?,"CHANGED")?;
    validate(&tx)?;
    tx.commit()?;
    Ok(())
}

impl Workflow {
    pub(crate) fn restore_manifest(db: &Connection, scope: &str) -> Checked<()> {
        db.execute_batch("PRAGMA trusted_schema=OFF;")?;
        if db.table_exists(Some("main"), "review_origin")? {
            let map = std::env::var("GEX_REVIEW_MANIFESTS")
                .map_err(|_| Failure("CHECKPOINT_MISMATCH"))?;
            let pins: BTreeMap<String, String> =
                serde_json::from_str(&map).map_err(|_| Failure("CHECKPOINT_MISMATCH"))?;
            install(db, pins.get(scope).ok_or(Failure("CHECKPOINT_MISMATCH"))?)?;
        }
        Ok(())
    }
    pub fn inspect_migrated(path: &std::path::Path, expected: &str) -> Checked<Value> {
        use rusqlite::OpenFlags;
        let db = Connection::open_with_flags(
            crate::snapshot_uri(path)?,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("PRAGMA temp_store=MEMORY;")?;
        install(&db, expected)?;
        validate(&db)
    }
    pub fn open_migrated(
        db: Connection,
        profile: Value,
        routes: Value,
        boot: &str,
        expected: &str,
    ) -> Checked<Self> {
        ensure(
            routes["transport"] == "paired-v1" && routes["reviewer"]["harness"] == "pi",
            "WRONG_DEPLOYMENT",
        )?;
        install(&db, expected)?;
        Self::open(db, profile, routes, boot)
    }

    pub fn migrate_backup(
        bytes: &[u8],
        expected: &str,
        profile: Value,
        routes: Value,
        now: i64,
    ) -> Checked<(Vec<u8>, Value)> {
        ensure(
            sha256(bytes) == expected
                && bytes.starts_with(b"SQLite format 3\0")
                && bytes.len() >= 100,
            "CHECKPOINT_MISMATCH",
        )?;
        let scope = text(&profile["scope"])?;
        ensure(
            scope.starts_with("project/") || scope == "board/generic",
            "WRONG_DEPLOYMENT",
        )?;
        // An isolated SQLite backup can retain WAL header flags without sidecars.
        let mut input = bytes.to_vec();
        if input[18..20] == [2, 2] {
            input[18..20].copy_from_slice(&[1, 1]);
        }
        let mut source = Connection::open_in_memory()?;
        source.deserialize_read_exact(rusqlite::MAIN_DB, &input[..], input.len(), true)?;
        source.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
        validate(&source)?;
        let legacy = json!({"worker":{"binary":"","harness":"codex"},"reviewer":{"binary":"","harness":"claude-code"}});
        let old = sha256(
            encode(&legacy, Encoding::Routes)
                .map_err(|_| CHANGED)?
                .as_bytes(),
        );
        ensure(
            source
                .prepare("SELECT 1 FROM deployment WHERE scope=? AND routes=?")?
                .exists(params![scope, old])?,
            "WRONG_DEPLOYMENT",
        )?;
        let mut flow = Self::open(
            Connection::open_in_memory()?,
            profile,
            routes,
            "migration-copy",
        )?;
        rusqlite::backup::Backup::new(&source, &mut flow.db)?.run_to_completion(
            128,
            std::time::Duration::from_millis(1),
            None,
        )?;
        let pending = rows(
            &flow.db,
            "SELECT task,gen,seal,gate FROM attempt WHERE head=1 AND state NOT IN ('CLOSED','TRIAL_ENDED') ORDER BY task",
        )?;
        let binding = flow.write(|| flow.transfer_history(&pending, &old, expected, now))?;
        let output = flow.db.serialize(rusqlite::MAIN_DB)?.to_vec();
        let receipt = json!({"source":expected,"output":sha256(&output),"manifest":binding,"restarted":pending.len(),"routes":flow.fingerprint});
        Ok((output, receipt))
    }

    fn transfer_history(
        &self,
        pending: &[Value],
        old: &str,
        source: &str,
        now: i64,
    ) -> Checked<String> {
        self.db.execute_batch(
            "CREATE TABLE review_origin(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                old_route TEXT NOT NULL,source TEXT NOT NULL);
             CREATE TABLE review_history AS SELECT task,gen,seal,gate FROM attempt;
             CREATE UNIQUE INDEX review_key ON review_history(task,gen);",
        )?;
        self.db.execute_batch(RESTART)?;
        self.db.execute_batch(RETIRED)?;
        self.db.execute(
            "INSERT INTO review_origin VALUES(1,?,?)",
            params![old, source],
        )?;
        self.db.execute(
            "INSERT INTO temp.retired_review SELECT task,gen,seal,?,? FROM attempt",
            params![old, self.fingerprint],
        )?;
        let updated = self.db.execute(
            "UPDATE deployment SET routes=? WHERE singleton=1 AND routes=?",
            params![self.fingerprint, old],
        )?;
        ensure(updated == 1, "ROUTES_CHANGED")?;
        for row in pending {
            let id = text(&row[0])?;
            self.access("local", id)?;
            let status = self.restart_inner(id, row[1].as_i64().ok_or(CHANGED)?, now)?;
            ensure(status["state"] == "PLAN", "BAD_CHAIN")?;
        }
        self.db.execute_batch(
            "CREATE TEMP TABLE pinned_restart AS SELECT * FROM main.reviewer_restart;",
        )?;
        validate(&self.db)?;
        manifest(&self.db)
    }
}
