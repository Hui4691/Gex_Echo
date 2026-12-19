//! Side-by-side selection on a verified *copy*. No runtime schema or write switch.
use super::*;
mod impact;
mod register;
use rusqlite::{OptionalExtension, TransactionBehavior, backup::Backup, params};
use std::{collections::BTreeSet, time::Duration};

pub struct Shadow {
    db: Connection,
}
pub struct Schedule<'a> {
    pub key: &'a str,
    pub expected: Option<i64>,
    pub request: &'a str,
    pub reason: &'a str,
    pub owner_packet: &'a str,
    pub at: i64,
    // Complete timeline from the earliest known instant. None explicitly disables.
    pub starts: &'a [(i64, Option<i64>)],
}
#[derive(Debug, PartialEq)]
pub enum Effective {
    Unknown,
    BeforeCoverage,
    Disabled,
    Active(i64),
}

fn eligible(db: &Connection, k: &str, v: i64) -> Checked<()> {
    let ok=db.prepare("SELECT 1 FROM published_memory p JOIN memory_identity i USING(version)
        JOIN attempt a ON p.task=a.task AND a.gen=coalesce((SELECT gen FROM memory_carry WHERE version=p.version),p.gen)
        JOIN decision d ON d.packet=a.packet
        WHERE p.k=? AND p.version=? AND i.business_key=p.k")?.exists(params![k,v])?;
    if !ok {
        return Err(Failure("SOURCE_INVALID"));
    }
    Ok(())
}

impl Shadow {
    pub fn copy(path: &Path) -> Checked<Self> {
        let src = Connection::open_with_flags(
            snapshot_uri(path)?,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        src.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA query_only=ON")?;
        let mut db = Connection::open_in_memory()?;
        Backup::new(&src, &mut db)?.run_to_completion(128, Duration::from_millis(1), None)?;
        db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA foreign_keys=ON")?;
        validate(&db)?;
        Self::init(db)
    }
    fn init(db: Connection) -> Checked<Self> {
        db.execute_batch(include_str!("schema.sql"))?;
        for table in [
            "rule_set",
            "rule_period",
            "basis_pin",
            "impact_node",
            "impact_edge",
            "impact_end",
            "split_reservation",
            "split_child",
        ] {
            for op in ["UPDATE", "DELETE"] {
                db.execute_batch(&format!("CREATE TRIGGER block_{op}_{table} BEFORE {op} ON {table} BEGIN SELECT RAISE(ABORT,'SEALED'); END;"))?;
            }
        }
        Ok(Self { db })
    }
    pub fn latest(&self, key: &str) -> Checked<Option<i64>> {
        Ok(self.db.query_row(
            "SELECT max(version) FROM published_memory WHERE k=?",
            [key],
            |r| r.get(0),
        )?)
    }
    /// Model what would happen after owner confirmation, never publish a decision.
    pub fn simulate(&mut self, s: &Schedule<'_>) -> Checked<i64> {
        if s.request.trim().is_empty()
            || s.reason.trim().is_empty()
            || s.starts.is_empty()
            || s.starts.windows(2).any(|a| a[0].0 >= a[1].0)
        {
            return Err(Failure("INVALID_PERIOD"));
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seal = digest(&json!([
            s.key,
            s.expected,
            s.owner_packet,
            s.starts,
            s.reason,
            s.at
        ]))
        .map_err(|_| INVALID)?;
        let prior: Option<(String, i64)> = tx
            .query_row(
                "SELECT seal,seq FROM rule_set WHERE command=?",
                [s.request],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((old, seq)) = prior {
            return if old == seal {
                Ok(seq)
            } else {
                Err(Failure("REPLAY_CONFLICT"))
            };
        }
        let head: Option<i64> =
            tx.query_row("SELECT max(seq) FROM rule_set WHERE k=?", [s.key], |r| {
                r.get(0)
            })?;
        if head != s.expected {
            return Err(Failure("MEMORY_CONFLICT"));
        }
        let (task,generation,gate):(String,i64,i64)=tx.query_row("SELECT a.task,a.gen,a.gate FROM attempt a JOIN decision d USING(packet)
            JOIN challenge c ON c.nonce=d.nonce AND c.packet=d.packet AND c.task=a.task AND c.gen=a.gen
            WHERE d.packet=? AND c.action='APPROVE' AND a.state='APPROVED' AND a.valid=1",
            [s.owner_packet],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.ok_or(Failure("MISSING_APPROVAL"))?;
        tx.execute(
            "INSERT INTO event(task,gen,gate,state,created,detail) VALUES(?,?,?,'SHADOW',?,?)",
            params![task, generation, gate, s.at, seal],
        )?;
        let seq = tx.last_insert_rowid();
        for (n, (start, v)) in s.starts.iter().enumerate() {
            if let Some(v) = v {
                eligible(&tx, s.key, *v)?;
            }
            tx.execute(
                "INSERT INTO rule_period VALUES(?,?,?,?,?)",
                params![s.key, seq, start, s.starts.get(n + 1).map(|i| i.0), v],
            )?;
        }
        tx.execute(
            "INSERT INTO rule_set VALUES(?,?,?,?,?)",
            params![s.key, seq, s.reason, s.request, seal],
        )?;
        tx.commit()?;
        Ok(seq)
    }
    pub fn select(
        &self,
        key: &str,
        seq: i64,
        when: i64,
        authorized: &BTreeSet<String>,
    ) -> Checked<Effective> {
        if !authorized.contains(key) {
            return Err(Failure("ACCESS_REVOKED"));
        }
        let head: Option<i64> = self.db.query_row(
            "SELECT max(seq) FROM rule_set WHERE k=? AND seq<=?",
            params![key, seq],
            |r| r.get(0),
        )?;
        let Some(h) = head else {
            return Ok(Effective::Unknown);
        };
        let row:Option<Option<i64>>=self.db.query_row("SELECT version FROM rule_period WHERE k=? AND seq=? AND start_at<=? AND (end_at IS NULL OR end_at>?)",params![key,h,when,when],|r|r.get(0)).optional()?;
        match row {
            Some(Some(v)) => {
                eligible(&self.db, key, v)?;
                Ok(Effective::Active(v))
            }
            Some(None) => Ok(Effective::Disabled),
            None => {
                let first: i64 = self.db.query_row(
                    "SELECT min(start_at) FROM rule_period WHERE k=? AND seq=?",
                    params![key, h],
                    |r| r.get(0),
                )?;
                if when < first {
                    Ok(Effective::BeforeCoverage)
                } else {
                    Err(Failure("TEMPORAL_GAP"))
                }
            }
        }
    }
    pub fn freeze(
        &mut self,
        task: &str,
        generation: i64,
        at: i64,
        zone: &str,
        keys: &BTreeSet<String>,
    ) -> Checked<String> {
        if zone.trim().is_empty() || keys.is_empty() {
            return Err(INVALID);
        }
        let seq: i64 = self
            .db
            .query_row("SELECT max(seq) FROM event", [], |r| r.get(0))?;
        let mut versions = json!({});
        for k in keys {
            versions[k] = match self.select(k, seq, at, keys)? {
                Effective::Active(v) => json!(v),
                Effective::Disabled => Value::Null,
                _ => return Err(Failure("BASIS_UNKNOWN")),
            };
        }
        let pin =
            digest(&json!([task, generation, seq, at, zone, versions])).map_err(|_| INVALID)?;
        self.db.execute(
            "INSERT INTO basis_pin VALUES(?,?,?,?,?,?,?)",
            params![task, generation, seq, at, zone, pin, versions.to_string()],
        )?;
        Ok(pin)
    }
    pub fn replay(
        &self,
        task: &str,
        generation: i64,
        allowed: &BTreeSet<String>,
    ) -> Checked<Value> {
        let (seq,when,zone,pin,raw):(i64,i64,String,String,String)=self.db.query_row("SELECT as_of_seq,effective_at,zone,digest,versions FROM basis_pin WHERE task=? AND gen=?",params![task,generation],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        let versions: Value = serde_json::from_str(&raw).map_err(|_| CHANGED)?;
        if digest(&json!([task, generation, seq, when, zone, versions])).map_err(|_| CHANGED)?
            != pin
        {
            return Err(CHANGED);
        }
        for (k, v) in versions.as_object().ok_or(CHANGED)? {
            if !allowed.contains(k) {
                return Err(Failure("ACCESS_REVOKED"));
            }
            if !v.is_null() {
                eligible(&self.db, k, v.as_i64().ok_or(CHANGED)?)?;
            }
        }
        Ok(versions)
    }
}
#[cfg(test)]
mod tests;
