//! Read-only inspection of a standalone SQLite backup. This path deliberately
//! bypasses service startup (schema creation, job recovery and notifications).

use std::{fs, io::ErrorKind, path::Path};

use gex_core::{SCOPE, digest, sha256};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub struct Failure(&'static str);
pub type Checked<T> = Result<T, Failure>;

const INVALID: Failure = Failure("INVALID_SNAPSHOT");
const CHANGED: Failure = Failure("CHANGED");
const UNSAFE: Failure = Failure("UNSAFE_PATH");

// Database errors may contain private paths, schema text or snapshot contents.
impl From<rusqlite::Error> for Failure {
    fn from(_: rusqlite::Error) -> Self {
        INVALID
    }
}

/// Return current task versions and counts only. The caller must supply an
/// offline backup, never a live database. Immutable mode ignores WAL contents.
pub fn inspect(path: &Path) -> Result<Value, String> {
    read_backup(path).map_err(|e| e.0.to_owned())
}

fn snapshot_uri(path: &Path) -> Checked<String> {
    let absolute = std::path::absolute(path).map_err(|_| UNSAFE)?;
    let metadata = fs::symlink_metadata(&absolute).map_err(|_| UNSAFE)?;
    if !metadata.is_file() {
        return Err(UNSAFE);
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&metadata) != 1 {
        return Err(UNSAFE);
    }
    for parent in absolute.ancestors().skip(1) {
        if !fs::symlink_metadata(parent).map_err(|_| UNSAFE)?.is_dir() {
            return Err(UNSAFE);
        }
    }

    let canonical = absolute.canonicalize().map_err(|_| UNSAFE)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = canonical.as_os_str().to_owned();
        sidecar.push(suffix);
        match fs::symlink_metadata(sidecar) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(UNSAFE),
            Ok(_) => return Err(Failure("INCOMPLETE_SNAPSHOT")),
        }
    }

    // SQLite decodes percent escapes in file: URIs. Literal '?' or '#' in the
    // filename must never inject URI options or change which file is opened.
    let name = canonical.to_str().ok_or(UNSAFE)?;
    // std returns verbatim drive names on Windows. SQLite URI paths take
    // forward slashes, and the '?' in the verbatim prefix is not file data.
    #[cfg(windows)]
    let name = {
        let local = name.strip_prefix(r"\\?\").unwrap_or(name);
        if local.as_bytes().get(1) != Some(&b':') {
            return Err(UNSAFE);
        }
        format!("/{}", local.replace('\\', "/"))
    };
    let encoded = name
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    Ok(format!("file:{encoded}?mode=ro&immutable=1"))
}

fn read_backup(path: &Path) -> Checked<Value> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = Connection::open_with_flags(snapshot_uri(path)?, flags)?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF;
         PRAGMA temp_store=MEMORY;
         PRAGMA query_only=ON;",
    )?;
    validate(&db)
}

fn validate(db: &Connection) -> Checked<Value> {
    let integrity: String = db.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if integrity != "ok" || db.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err(INVALID);
    }
    let (version, scope, routes): (i64, String, String) = db.query_row(
        "SELECT version, scope, routes FROM deployment WHERE singleton=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if version != 1
        || scope.is_empty()
        || routes.len() != 64
        || !routes.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Failure("WRONG_DEPLOYMENT"));
    }
    let attempts = verify_attempts(db, &routes, &scope)?;
    let objects = verify_objects(db)?;
    let tasks = task_heads(db, &scope)?;
    verify_parents(db)?;
    verify_approvals(db, &scope)?;
    Ok(json!({"tasks": tasks, "attempts": attempts, "objects": objects}))
}

fn verify_objects(db: &Connection) -> Checked<u64> {
    let mut stmt = db.prepare("SELECT hash, content FROM object")?;
    let mut rows = stmt.query([])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let bytes = row.get_ref(1)?.as_blob().map_err(|_| INVALID)?;
        if sha256(bytes) != row.get::<_, String>(0)? {
            return Err(CHANGED);
        }
        count += 1;
    }
    Ok(count)
}

fn verify_attempts(db: &Connection, routes: &str, scope: &str) -> Checked<u64> {
    // Include superseded generations. A restored task may have an earlier head.
    let mut stmt = db.prepare(
        "SELECT a.task, a.gen, a.gate, a.retries, a.body, a.seal, t.id
         FROM attempt a LEFT JOIN task t ON t.id=a.task",
    )?;
    let mut rows = stmt.query([])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let task: String = row.get(0)?;
        let generation: i64 = row.get(1)?;
        let gate: i64 = row.get(2)?;
        let retries: i64 = row.get(3)?;
        if row.get::<_, Option<String>>(6)?.is_none() || generation < 1 {
            return Err(INVALID);
        }
        let body: Value = serde_json::from_str(&row.get::<_, String>(4)?).map_err(|_| CHANGED)?;
        if body["routes_hash"] != routes {
            // Only this connection's transient copy has a host-created manifest.
            // Disk snapshots, new attempts and altered seals never qualify.
            let historical=scope=="offline/review" && db.path()==Some("") &&
                db.table_exists(Some("temp"),"retired_review")? &&
                db.prepare("SELECT 1 FROM temp.retired_review r JOIN main.attempt a USING(task,gen,seal)
                  WHERE r.task=? AND r.gen=? AND r.old_route=? AND r.new_route=?
                  AND (a.valid=0 OR (a.state='APPROVED' AND a.head=0) OR (a.state IN ('CLOSED','TRIAL_ENDED') AND a.head=1 AND a.valid=1 AND a.packet IS NOT NULL))")?
                .exists(rusqlite::params![task,generation,body["routes_hash"].as_str().ok_or(CHANGED)?,routes])?;
            if !historical {
                return Err(Failure("ROUTES_CHANGED"));
            }
        }
        // The question remains part of the evidence after the owner answers.
        // verify_objects checks the bytes, but cannot detect an absent object.
        if let Some(hold) = body.get("fast_scope") {
            let archive = hold["archive"].as_str().ok_or(CHANGED)?;
            if !db
                .prepare("SELECT 1 FROM object WHERE hash=?")?
                .exists([archive])?
            {
                return Err(CHANGED);
            }
        }
        if let Some(key) = body.get("veto_archive") {
            workflow::fast_owner::check_veto(db, &task, generation, key)?;
        }
        if let Some(path) = body.get("fast_path") {
            workflow::fast_owner::check_archive(db, &task, generation, path)?;
        }
        let input = json!([SCOPE, task, generation, gate, retries, body]);
        if digest(&input).map_err(|_| CHANGED)? != row.get::<_, String>(5)? {
            return Err(CHANGED);
        }
        count += 1;
    }
    Ok(count)
}

// V1 links earlier gates by owner packet. V2 links the exact draft seal,
// including gates still waiting for a grouped review.
fn verify_parents(db: &Connection) -> Checked<()> {
    let mut stmt = db.prepare(
        "SELECT task,gate,body,seal,packet,head,state FROM attempt
         WHERE valid=1 ORDER BY task,gate",
    )?;
    let mut rows = stmt.query([])?;
    let mut current = String::new();
    let mut parents = Vec::<String>::new();
    let mut ended = false;
    while let Some(row) = rows.next()? {
        let task: String = row.get(0)?;
        if current != task {
            current = task;
            parents.clear();
            ended = false;
        }
        let gate: usize = row.get(1)?;
        let body: Value = serde_json::from_str(&row.get::<_, String>(2)?).map_err(|_| CHANGED)?;
        if ended || gate != parents.len() + 1 || body["parents"] != json!(parents) {
            return Err(CHANGED);
        }
        ended = row.get(5)?;
        if !ended {
            let state: String = row.get(6)?;
            if !matches!(state.as_str(), "BUNDLED" | "APPROVED" | "TRIAL_APPROVED") {
                return Err(CHANGED);
            }
            let field = if body["workflow"] == "v2" { 3 } else { 4 };
            parents.push(row.get::<_, Option<String>>(field)?.ok_or(CHANGED)?);
        }
    }
    Ok(())
}

// A bundled decision may cover several gates. The approval binds the last
// gate of that group, not the individual seal of each earlier draft.
fn verify_approvals(db: &Connection, scope: &str) -> Checked<()> {
    let mut stmt = db.prepare(
        "WITH decisions AS (
             SELECT nonce,packet,0 AS trial FROM decision UNION ALL
             SELECT nonce,packet,1 FROM trial_decision
         )
         SELECT DISTINCT a.task, a.packet, c.nonce, c.rev, c.picks, c.reason, c.expires,
                last.seal, last.gen, r.minimum, last.body
         FROM attempt a
         LEFT JOIN review_path r ON r.task=a.task
         LEFT JOIN decisions d ON a.packet=d.packet AND d.trial=coalesce(r.trial,0)
         LEFT JOIN challenge c ON c.task=a.task AND c.nonce=d.nonce
              AND c.packet=d.packet AND c.action='APPROVE'
         LEFT JOIN attempt last ON last.task=a.task AND last.gen=c.gen
              AND last.packet=a.packet AND last.gate>=a.gate AND last.valid=1
         WHERE a.valid=1 AND a.state IN ('APPROVED','CLOSED','TRIAL_APPROVED','TRIAL_ENDED')",
    )?;
    let mut notices = db.prepare(
        "SELECT seq FROM event WHERE task=? AND gen=? AND state='HUMAN' ORDER BY seq DESC",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let task: String = row.get(0)?;
        let packet: String = row.get(1)?;
        let nonce: String = row.get::<_, Option<String>>(2)?.ok_or(CHANGED)?;
        let rev: i64 = row.get(3)?;
        let picks: Vec<String> =
            serde_json::from_str(&row.get::<_, String>(4)?).map_err(|_| CHANGED)?;
        let reason: String = row.get(5)?;
        let expires: i64 = row.get(6)?;
        let seal: String = row.get::<_, Option<String>>(7)?.ok_or(CHANGED)?;
        let generation: i64 = row.get(8)?;
        let binding = json!([
            SCOPE, "owner", seal, rev, "APPROVE", picks, reason, nonce, expires
        ]);
        if row.get::<_, Option<i64>>(9)?.is_none() {
            if digest(&binding).map_err(|_| CHANGED)? != packet {
                return Err(CHANGED);
            }
        } else {
            let body: Value =
                serde_json::from_str(&row.get::<_, String>(10)?).map_err(|_| CHANGED)?;
            verify_group(db, &task, &packet, &body["review"]["snapshots"])?;
            // v2 adds the notification that the owner saw, identified by event.seq.
            let mut events = notices.query(rusqlite::params![task, generation])?;
            loop {
                let seq: i64 = events.next()?.ok_or(CHANGED)?.get(0)?;
                let mut with_notice = binding.as_array().ok_or(CHANGED)?.clone();
                with_notice.push(json!([scope, task, seq]));
                if digest(&Value::Array(with_notice)).map_err(|_| CHANGED)? == packet {
                    break;
                }
            }
        }
    }
    Ok(())
}

// Match Service._approval: all the original gates and candidates must still
// be present, in the same order, in an approval covering multiple drafts.
fn verify_group(db: &Connection, task: &str, packet: &str, expected: &Value) -> Checked<()> {
    let mut stmt = db.prepare(
        "SELECT gate, gen, body FROM attempt
         WHERE task=? AND valid=1 AND packet=? ORDER BY gate",
    )?;
    let mut rows = stmt.query([task, packet])?;
    let mut actual = Vec::new();
    while let Some(row) = rows.next()? {
        let body: Value = serde_json::from_str(&row.get::<_, String>(2)?).map_err(|_| CHANGED)?;
        let candidate = body["W"]["candidate"].as_str().ok_or(CHANGED)?;
        actual.push(json!([
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            candidate
        ]));
    }
    if expected.as_array() != Some(&actual) {
        return Err(CHANGED);
    }
    Ok(())
}

fn task_heads(db: &Connection, scope: &str) -> Checked<Vec<Value>> {
    // service._status uses the latest external event, not attempt.rev. LEFT
    // JOINs ensure a missing head, event or source fails instead of hiding a task.
    let mut stmt = db.prepare(
        "WITH latest AS (SELECT task, max(seq) AS seq FROM event GROUP BY task)
         SELECT t.id, a.gen, a.gate, coalesce(t.paused, a.state), e.seq,
                e.gen, e.gate, e.state, t.config, t.policy, o.hash
         FROM task t
         LEFT JOIN attempt a ON a.task=t.id AND a.head=1 AND a.valid=1
         LEFT JOIN latest l ON l.task=t.id
         LEFT JOIN event e ON e.seq=l.seq
         LEFT JOIN object o ON o.hash=t.version
         ORDER BY t.id",
    )?;
    let mut rows = stmt.query([])?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next()? {
        let task: String = row.get(0)?;
        let generation: i64 = row.get(1)?;
        let gate: i64 = row.get(2)?;
        let state: String = row.get(3)?;
        let rev: i64 = row.get(4)?;
        if generation != row.get::<_, i64>(5)?
            || gate != row.get::<_, i64>(6)?
            || state != row.get::<_, String>(7)?
            || rev < 1
            || row.get::<_, Option<String>>(10)?.is_none()
        {
            return Err(CHANGED);
        }
        let config: Value = serde_json::from_str(&row.get::<_, String>(8)?).map_err(|_| CHANGED)?;
        if config["scope"] != scope
            || digest(&config).map_err(|_| CHANGED)? != row.get::<_, String>(9)?
        {
            return Err(Failure("WRONG_DEPLOYMENT"));
        }
        tasks.push(json!({
            "task_id": task, "generation": generation, "gate": gate, "state": state, "rev": rev,
        }));
    }
    Ok(tasks)
}

mod lease;
pub use lease::claim;

pub mod shadow;
pub mod workflow;

impl Failure {
    pub fn code(&self) -> &'static str {
        self.0
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Failure {}
