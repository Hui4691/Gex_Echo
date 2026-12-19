//! SQLite-backed workflow. Only a trusted host may construct a session or
//! submit verified execution receipts. Models receive projections, never this API.
mod amendments;
mod attempts;
mod board;
pub use board::Card;
mod changes;
mod channel;
mod decisions;
mod execution;
pub(crate) mod fast_owner;
mod fast_scope;
pub mod history;
mod invocation;
pub use invocation::{Invocation, Started};
mod maintenance;
pub(crate) mod portfolio;
pub use portfolio::{RevisionRequest, SplitConsent};
mod memory;
mod recovery;
mod rpc;
mod selection;
mod status;
mod usage;
pub use decisions::Reply;

use crate::{CHANGED, Checked, Failure, INVALID, validate};
use attempts::Attempt;
use gex_core::{
    Encoding, SCOPE, digest, encode, sha256,
    workflow::{Phase, Reviews},
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn ensure(ok: bool, code: &'static str) -> Checked<()> {
    if ok { Ok(()) } else { Err(Failure(code)) }
}
fn text(v: &Value) -> Checked<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Failure("MISSING_EVIDENCE"))
}
fn ident(id: &str) -> Checked<()> {
    ensure(
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:@-".contains(&b)),
        "BAD_ID",
    )
}
fn token<const N: usize>() -> Checked<String> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| Failure("NO_ENTROPY"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn hash(v: &Value) -> Checked<String> {
    digest(v).map_err(|_| CHANGED)
}
fn wire(v: &Value) -> Checked<String> {
    encode(v, Encoding::Ledger).map_err(|_| CHANGED)
}
fn parse(s: &str) -> Checked<Value> {
    serde_json::from_str(s).map_err(|_| CHANGED)
}
fn object(db: &Connection, key: &str) -> Checked<Value> {
    let data: Vec<u8> = db
        .query_row("SELECT content FROM object WHERE hash=?", [key], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(CHANGED)?;
    ensure(sha256(&data) == key, "CHANGED")?;
    serde_json::from_slice(&data).map_err(|_| CHANGED)
}
fn store(db: &Connection, data: &Value) -> Checked<String> {
    let bytes = wire(data)?.into_bytes();
    let key = sha256(&bytes);
    db.execute(
        "INSERT OR IGNORE INTO object(hash,content) VALUES(?,?)",
        params![key, bytes],
    )?;
    ensure(object(db, &key)? == *data, "READBACK_MISMATCH")?;
    Ok(key)
}

pub struct Workflow {
    restart: Option<invocation::fallback::Restart>,
    db: Connection,
    profile: Value,
    pin: String,
    scope: String,
    routes: Value,
    fingerprint: String,
    poll_after: BTreeMap<String, std::time::Instant>,
}

impl Workflow {
    /// The client and ledger must use the exact same deployment, including on retry.
    pub fn routes(&self) -> &Value {
        &self.routes
    }

    /// The G1 lab is deliberately unavailable on local and board deployments.
    pub fn trial_routes(&self) -> Checked<&Value> {
        ensure(
            self.scope == "offline/g1" && self.routes["reviewer"]["harness"] == "pi",
            "WRONG_DEPLOYMENT",
        )?;
        Ok(&self.routes)
    }

    /// The caller authorizes the database path and supplies the platform boot identity.
    pub fn open(db: Connection, profile: Value, routes: Value, boot: &str) -> Checked<Self> {
        let scope = text(&profile["scope"])?.to_owned();
        ensure(!boot.trim().is_empty(), "WRONG_DEPLOYMENT")?;
        let actors = profile["actors"].as_array().ok_or(Failure("BAD_ID"))?;
        ensure(!actors.is_empty(), "BAD_ID")?;
        for actor in actors {
            ident(text(actor)?)?;
        }
        let paired = cfg!(all(feature = "pi-runtime", target_os = "linux"))
            && routes["transport"] == "paired-v1"
            && routes["worker"]["harness"] == "codex"
            && routes["reviewer"]["harness"] == "pi"
            && routes["reviewer"].get("fixture").is_none()
            && routes["worker"].get("fixture").is_none();
        if cfg!(feature = "pi-runtime") && !scope.starts_with("offline/") {
            ensure(paired, "PI_ROUTE_REQUIRED")?;
        }
        for key in ["worker", "reviewer"] {
            ensure(
                paired
                    || matches!(
                        routes[key]["harness"].as_str(),
                        Some("codex" | "claude-code")
                    )
                    || ((scope == "offline/g1"
                        || scope == "offline/review" && routes[key]["fixture"] == true)
                        && key == "reviewer"
                        && routes[key]["harness"] == "pi"
                        && routes["worker"]["harness"] == "codex"),
                "UNKNOWN_HARNESS",
            )?;
            let path = routes[key]["binary"]
                .as_str()
                .ok_or(Failure("BINARY_PATH"))?;
            ensure(
                path.is_empty() || std::path::Path::new(path).is_absolute(),
                "BINARY_PATH",
            )?;
        }
        ensure(
            routes["worker"]["harness"] != routes["reviewer"]["harness"],
            "HARNESS_CONFLICT",
        )?;
        if routes["worker"]["binary"] != "" && routes["reviewer"]["binary"] != "" {
            let resolve = |s: &str| std::fs::canonicalize(s).unwrap_or_else(|_| s.into());
            ensure(
                resolve(text(&routes["worker"]["binary"])?)
                    != resolve(text(&routes["reviewer"]["binary"])?),
                "HARNESS_CONFLICT",
            )?;
        }
        let fingerprint = sha256(
            encode(&routes, Encoding::Routes)
                .map_err(|_| CHANGED)?
                .as_bytes(),
        );
        let pin = hash(&profile)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
        )?;
        let fresh: bool = db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM sqlite_master WHERE name NOT LIKE 'sqlite_%')",
            [],
            |r| r.get(0),
        )?;
        if !fresh {
            let snapshot = db.unchecked_transaction()?;
            validate(&snapshot)?;
            let yes: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM deployment WHERE scope=? AND routes=?)",
                params![scope, fingerprint],
                |r| r.get(0),
            )?;
            ensure(yes, "WRONG_DEPLOYMENT")?;
            snapshot.commit()?;
        }
        db.execute_batch("PRAGMA journal_mode=WAL")?;
        let tx = Transaction::new_unchecked(&db, TransactionBehavior::Immediate)?;
        if fresh {
            tx.execute_batch(include_str!("../../../../gex_echo/flow.sql"))?;
            tx.execute_batch(include_str!("../../../../gex_echo/schema.sql"))?;
            tx.execute(
                "INSERT INTO deployment VALUES(1,1,?,?,?)",
                params![scope, boot, fingerprint],
            )?;
        }
        let old:String=tx.query_row("SELECT boot FROM deployment WHERE singleton=1 AND version=1 AND scope=? AND routes=?",params![scope,fingerprint],|r|r.get(0)).optional()?.ok_or(Failure("WRONG_DEPLOYMENT"))?;
        if old != boot {
            tx.execute(
                "UPDATE job SET fence=fence+1,deadline=0 WHERE status='OPEN'",
                [],
            )?;
            tx.execute("UPDATE attempt SET rev=rev+1 WHERE head=1 AND state NOT IN ('CLOSED','TRIAL_ENDED')", [])?;
            tx.execute("UPDATE deployment SET boot=?", [boot])?;
        }
        tx.commit()?;
        Ok(Self {
            db,
            profile,
            pin,
            scope,
            routes,
            fingerprint,
            poll_after: BTreeMap::new(),
            restart: None,
        })
    }
    fn write<T>(&self, run: impl FnOnce() -> Checked<T>) -> Checked<T> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)?;
        validate(&tx)?;
        let result = run()?;
        tx.commit()?;
        Ok(result)
    }
    fn actor(&self, actor: &str) -> Checked<()> {
        ident(actor)?;
        ensure(
            self.profile["actors"]
                .as_array()
                .is_some_and(|items| items.iter().any(|a| a == actor)),
            "NOT_AVAILABLE",
        )
    }
    fn access(&self, actor: &str, task: &str) -> Checked<()> {
        self.actor(actor)?;
        ident(task)?;
        ensure(
            self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM binding WHERE actor=? AND task=?)",
                params![actor, task],
                |r| r.get(0),
            )?,
            "NOT_AVAILABLE",
        )
    }
    fn event(&self, task: &str, now: i64, detail: &str) -> Checked<()> {
        let inserted=self.db.execute("INSERT INTO event(task,gen,gate,state,created,detail)
            SELECT a.task,a.gen,a.gate,coalesce(t.paused,a.state),?,? FROM attempt a JOIN task t ON t.id=a.task
            WHERE a.task=? AND a.head=1", params![now,detail,task])?;
        ensure(inserted == 1, "NOT_FOUND")?;
        self.db.execute("INSERT INTO outbox(event,destination,due) SELECT DISTINCT ?,actor,? FROM binding WHERE task=?",
            params![self.db.last_insert_rowid(),now,task])?;
        Ok(())
    }
    fn active(&self, task: &str) -> Checked<Attempt> {
        let (policy, paused): (String, Option<String>) = self
            .db
            .query_row("SELECT policy,paused FROM task WHERE id=?", [task], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or(Failure("NOT_FOUND"))?;
        ensure(policy == self.pin, "STALE_BINDING")?;
        ensure(paused.is_none(), "PAUSED")?;
        portfolio::check_dispatch(&self.db, task, 1)?;
        self.head(task)
    }
    fn replay(&self, actor: &str, id: &str, signature: &str) -> Checked<Option<Value>> {
        ident(id)?;
        let prior: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT digest,response FROM request WHERE actor=? AND id=?",
                params![actor, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((old, result)) = prior {
            ensure(old == signature, "CONFLICT")?;
            Ok(Some(parse(&result)?))
        } else {
            Ok(None)
        }
    }
    fn remember(&self, actor: &str, id: &str, signature: &str, result: &Value) -> Checked<()> {
        self.db.execute(
            "INSERT INTO request VALUES(?,?,?,?)",
            params![actor, id, signature, wire(result)?],
        )?;
        Ok(())
    }
    pub fn create(
        &self,
        actor: &str,
        external: &str,
        origin: &str,
        id: &str,
        source: &Value,
        now: i64,
    ) -> Checked<Value> {
        self.write(|| self.create_inner(actor, external, origin, id, source, now))
    }
    fn create_inner(
        &self,
        actor: &str,
        external: &str,
        origin: &str,
        id: &str,
        source: &Value,
        now: i64,
    ) -> Checked<Value> {
        self.actor(actor)?;
        ident(external)?;
        ident(origin)?;
        let signature = hash(
            &json!(["create_task",{"external_id":external,"source_ref":origin,"request_id":id}]),
        )?;
        if let Some(result) = self.replay(actor, id, &signature)? {
            return Ok(result);
        }
        ensure(
            !self.db.query_row::<bool, _, _>(
                "SELECT EXISTS(SELECT 1 FROM binding WHERE actor=? AND external_id=?)",
                params![actor, external],
                |r| r.get(0),
            )?,
            "ALREADY_BOUND",
        )?;
        if let Some(flag) = source.get("require_all_gates") {
            ensure(
                flag.is_boolean()
                    && (flag == false
                        || (source["workflow"] == "v2"
                            && source.get("review_count").is_none_or(|count| count == 4))),
                "BAD_REVIEW_POLICY",
            )?;
        }
        let task = token::<16>()?;
        let snapshot = store(&self.db, source)?;
        self.db.execute(
            "INSERT INTO task VALUES(?,?,?,?,NULL,?,?)",
            params![task, origin, snapshot, self.pin, wire(&self.profile)?, now],
        )?;
        self.db.execute(
            "INSERT INTO binding VALUES(?,?,?)",
            params![actor, external, task],
        )?;
        if source["workflow"] == "v2" {
            let count = source
                .get("review_count")
                .map_or(Some(4), Value::as_u64)
                .and_then(Reviews::from_count)
                .ok_or(Failure("BAD_PATH"))?;
            let trial = source
                .get("trial_g2")
                .map_or(Some(false), Value::as_bool)
                .ok_or(Failure("BAD_TRIAL"))?;
            self.db.execute(
                "INSERT INTO review_path VALUES(?,?,?,?)",
                params![
                    task,
                    count.count(),
                    if trial { 4 } else { count.count() },
                    trial
                ],
            )?;
        } else {
            ensure(
                source.get("workflow").is_none() || source["workflow"] == "v1",
                "BAD_WORKFLOW",
            )?;
        }
        self.begin(&task, 1, &self.definition(&snapshot)?, 0, None)?;
        self.event(&task, now, "")?;
        let result = self.status_inner(&task)?;
        self.remember(actor, id, &signature, &result)?;
        Ok(result)
    }
    fn definition(&self, version: &str) -> Checked<String> {
        hash(&json!({"snapshot":version,"profile":self.pin}))
    }
}
