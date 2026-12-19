//! Only confirmed dependencies are edges. Directory visibility is not a dependency.
use super::*;
use std::collections::BTreeMap;
const REACH:&str="WITH RECURSIVE reach(node) AS (
 SELECT ?1 UNION SELECT e.dst FROM reach r JOIN impact_edge e ON e.src=r.node
 LEFT JOIN impact_end x USING(src,dst,since_seq)
 WHERE e.since_seq<=?2 AND (x.until_seq IS NULL OR ?2<x.until_seq))
 SELECT task,min(gate) FROM reach JOIN impact_node USING(node) WHERE node<>?1 GROUP BY task ORDER BY task";

impl Shadow {
    pub fn node(
        &mut self,
        task: &str,
        generation: i64,
        kind: &str,
        id: &str,
        version: &str,
    ) -> Checked<String> {
        let (scope, gate): (String, i64) = self.db.query_row(
            "SELECT scope,gate FROM deployment,attempt WHERE singleton=1 AND task=? AND gen=?",
            params![task, generation],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if [kind, id, version].iter().any(|s| s.trim().is_empty()) {
            return Err(INVALID);
        }
        let key = json!([SCOPE, scope, task, generation, gate, kind, id, version]).to_string();
        self.db.execute(
            "INSERT INTO impact_node VALUES(?,?,?,?) ON CONFLICT(node) DO NOTHING",
            params![key, task, generation, gate],
        )?;
        Ok(key)
    }
    fn at_event(&mut self, seq: i64) -> Checked<rusqlite::Transaction<'_>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT max(seq) FROM event", [], |r| r.get::<_, i64>(0))? != seq {
            return Err(Failure("STALE_EVENT"));
        }
        Ok(tx)
    }
    pub fn link(&mut self, src: &str, dst: &str, reason: &str, seq: i64) -> Checked<()> {
        self.link_all(&[(src, dst, reason)], seq)
    }
    /// Freeze all dependencies of one proposed change or none. Each reverse
    /// walk sees earlier inserts in this transaction, including a closing edge.
    pub fn link_all(&mut self, edges: &[(&str, &str, &str)], seq: i64) -> Checked<()> {
        let tx = self.at_event(seq)?;
        for &(src, dst, reason) in edges {
            Self::insert_edge(&tx, src, dst, reason, seq)?;
        }
        tx.commit()?;
        Ok(())
    }
    fn insert_edge(db: &Connection, src: &str, dst: &str, reason: &str, seq: i64) -> Checked<()> {
        if !matches!(
            reason,
            "inherits" | "requires" | "references" | "handoff" | "confirmed"
        ) {
            return Err(Failure("UNCONFIRMED_EDGE"));
        }
        let exists:Option<String>=db.query_row("SELECT reason FROM impact_edge LEFT JOIN impact_end USING(src,dst,since_seq) WHERE src=? AND dst=? AND until_seq IS NULL",params![src,dst],|r|r.get(0)).optional()?;
        if let Some(old) = exists {
            return if old == reason {
                Ok(())
            } else {
                Err(Failure("EDGE_CONFLICT"))
            };
        }
        if db.prepare("WITH RECURSIVE reach(node) AS (SELECT ?1 UNION SELECT e.dst FROM reach r JOIN impact_edge e ON e.src=r.node LEFT JOIN impact_end USING(src,dst,since_seq) WHERE until_seq IS NULL) SELECT 1 FROM reach WHERE node=?2")?.exists(params![dst,src])?{
            return Err(Failure("CYCLE"))
        }
        db.execute(
            "INSERT INTO impact_edge VALUES(?,?,?,?)",
            params![src, dst, reason, seq],
        )?;
        Ok(())
    }
    pub fn end(&mut self, src: &str, dst: &str, since: i64, until: i64) -> Checked<()> {
        let tx = self.at_event(until)?;
        tx.execute(
            "INSERT INTO impact_end VALUES(?,?,?,?)",
            params![src, dst, since, until],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn affected(&self, src: &str, seq: i64) -> Checked<BTreeMap<String, u8>> {
        Self::reachable(&self.db, src, seq)
    }
    fn reachable(db: &Connection, src: &str, seq: i64) -> Checked<BTreeMap<String, u8>> {
        if !db
            .prepare("SELECT 1 FROM impact_node,event WHERE node=? AND seq=?")?
            .exists(params![src, seq])?
        {
            return Err(Failure("UNKNOWN_BASIS"));
        }
        let mut stmt = db.prepare(REACH)?;
        Ok(stmt
            .query_map(params![src, seq], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
    /// Never narrow existing impact results when the graph is incomplete.
    pub fn notify_shadow(
        &mut self,
        src: &str,
        seq: i64,
        legacy: &BTreeMap<String, u8>,
    ) -> Checked<usize> {
        let tx = self.at_event(seq)?;
        let mut affected = Self::reachable(&tx, src, seq)?;
        for (task, gate) in legacy {
            if !(1..=4).contains(gate) {
                return Err(INVALID);
            }
            let prior = affected.entry(task.clone()).or_insert(*gate);
            *prior = (*prior).min(*gate);
        }
        let mut count = 0;
        for (task, g) in affected {
            count+=tx.execute("INSERT INTO impact_notice VALUES(?,?,?,?) ON CONFLICT(cause,seq,task) DO UPDATE SET earliest=excluded.earliest WHERE excluded.earliest<earliest",params![src,seq,task,g])?;
        }
        tx.commit()?;
        Ok(count)
    }
}
