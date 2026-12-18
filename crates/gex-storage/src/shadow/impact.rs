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
    fn current(&self, seq: i64) -> Checked<()> {
        if self
            .db
            .query_row("SELECT max(seq) FROM event", [], |r| r.get::<_, i64>(0))?
            != seq
        {
            return Err(Failure("STALE_EVENT"));
        }
        Ok(())
    }
    pub fn link(&mut self, src: &str, dst: &str, reason: &str, seq: i64) -> Checked<()> {
        self.current(seq)?;
        if !matches!(
            reason,
            "inherits" | "requires" | "references" | "handoff" | "confirmed"
        ) {
            return Err(Failure("UNCONFIRMED_EDGE"));
        }
        let exists:Option<String>=self.db.query_row("SELECT reason FROM impact_edge LEFT JOIN impact_end USING(src,dst,since_seq) WHERE src=? AND dst=? AND until_seq IS NULL",params![src,dst],|r|r.get(0)).optional()?;
        if let Some(old) = exists {
            return if old == reason {
                Ok(())
            } else {
                Err(Failure("EDGE_CONFLICT"))
            };
        }
        if self.db.prepare("WITH RECURSIVE reach(node) AS (SELECT ?1 UNION SELECT e.dst FROM reach r JOIN impact_edge e ON e.src=r.node LEFT JOIN impact_end USING(src,dst,since_seq) WHERE until_seq IS NULL) SELECT 1 FROM reach WHERE node=?2")?.exists(params![dst,src])?{
            return Err(Failure("CYCLE"))
        }
        self.db.execute(
            "INSERT INTO impact_edge VALUES(?,?,?,?)",
            params![src, dst, reason, seq],
        )?;
        Ok(())
    }
    pub fn end(&mut self, src: &str, dst: &str, since: i64, until: i64) -> Checked<()> {
        self.current(until)?;
        self.db.execute(
            "INSERT INTO impact_end VALUES(?,?,?,?)",
            params![src, dst, since, until],
        )?;
        Ok(())
    }
    pub fn affected(&self, src: &str, seq: i64) -> Checked<BTreeMap<String, u8>> {
        if !self
            .db
            .prepare("SELECT 1 FROM impact_node,event WHERE node=? AND seq=?")?
            .exists(params![src, seq])?
        {
            return Err(Failure("UNKNOWN_BASIS"));
        }
        let mut stmt = self.db.prepare(REACH)?;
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
        self.current(seq)?;
        let mut affected = self.affected(src, seq)?;
        for (task, gate) in legacy {
            if !(1..=4).contains(gate) {
                return Err(INVALID);
            }
            let prior = affected.entry(task.clone()).or_insert(*gate);
            *prior = (*prior).min(*gate);
        }
        let tx = self.db.transaction()?;
        let mut count = 0;
        for (task, g) in affected {
            count+=tx.execute("INSERT INTO impact_notice VALUES(?,?,?,?) ON CONFLICT(cause,seq,task) DO UPDATE SET earliest=excluded.earliest WHERE excluded.earliest<earliest",params![src,seq,task,g])?;
        }
        tx.commit()?;
        Ok(count)
    }
}
