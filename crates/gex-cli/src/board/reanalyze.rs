use super::*;

impl Board {
    pub(super) fn reanalyze(&self, cid: &str, generation: i64, rev: i64) -> Result<Value> {
        let _lock = document_lock(&self.home.join("project.lock"))?;
        let Driver::Multica(m) = self.driver(cid)? else {
            return Err("WRONG_CHANNEL".into());
        };
        m.check()?;
        let c = m.card(cid)?;
        let st = self.status(&c)?;
        ensure(
            st["workflow"] == "v2"
                && st["gate"] == 1
                && st["state"] == "HUMAN"
                && st["generation"] == generation
                && st["rev"] == rev,
            "STALE",
        )?;
        let title = text(&st["title"])?;
        ensure(
            c["status"] == "in_review" && c["title"] == report::display(&st, title)?.0,
            "SOURCE_CHANGED",
        )?;
        let mut material = self.material(&c, title)?;
        local::freeze(
            &self.project,
            &self.flow,
            &self.scope,
            &mut material.source,
            &local::New::default(),
        )?;
        ensure(m.pending_decision(self, &st)?.is_none(), "REPLY_PENDING")?;
        ensure(c == m.card(cid)?, "SOURCE_CHANGED")?;
        self.flow
            .reanalyze(
                material.card(&m.id, &c, title)?,
                text(&st["task_id"])?,
                generation,
                rev,
                now()?,
            )
            .map_err(|e| e.code())?;
        Ok(local::describe(&self.status(&c)?))
    }
}
