use super::*;

impl Workflow {
    /// A live job is necessary but insufficient. A response can outlive
    /// the invocation or permission under which it was requested.
    pub(super) fn check_invocation(
        &self,
        call: &Invocation,
        now: i64,
    ) -> Checked<(Attempt, Phase)> {
        let lease = call.lease();
        let task = text(&lease["task"])?;
        let (head, phase) = self.live(lease, now)?;
        if self.scope == "offline/g1"
            || self.routes["reviewer"]["investigation"] == "g1-mcp-v1"
            || self.routes["worker"]["investigation"] == "g1-mcp-v1"
        {
            self.access("local", task)?;
        }
        let original: Option<String> = self
            .db
            .query_row(
                "SELECT manifest FROM invocation WHERE id=? AND task=? AND gen=? AND phase=?
             AND fence=? AND context=? AND feedback IS NULL",
                params![
                    text(&call.manifest["invocation"])?,
                    task,
                    head.generation,
                    phase.id(),
                    lease["fence"].as_i64().ok_or(CHANGED)?,
                    hash(&call.manifest)?
                ],
                |r| r.get(0),
            )
            .optional()?;
        ensure(
            parse(&original.ok_or(Failure("STALE"))?)? == call.manifest
                && call.manifest["source"] == self.version(task)?,
            "STALE",
        )?;
        Ok((head, phase))
    }

    /// Check and renew together before dispatch. No database lock crosses a client call.
    pub fn renew_call(&self, call: &Invocation, now: i64, ttl: i64) -> Checked<()> {
        self.write(|| {
            let (head, phase) = self.check_invocation(call, now)?;
            self.extend_deadline(call.lease(), &head, phase, now, ttl)
        })
    }

    /// Check again after producing a tool reply, including a cached reply.
    /// The in-memory context is immutably borrowed and checked in full at commit.
    pub fn check_trial_reply(&self, call: &Invocation, now: i64) -> Checked<()> {
        self.trial_routes()?;
        self.recheck_reply(call, now)
    }

    /// The same eligibility decision is used before dispatch, before
    /// returning each result, and in the atomic commit of the final draft.
    pub fn uses_snapshot(&self, call: &Invocation) -> bool {
        let ctx = &call.context;
        let role = match ctx["phase"].as_str() {
            Some("W") => "worker",
            Some("R1" | "R2") => "reviewer",
            _ => return false,
        };
        cfg!(feature = "pi-runtime")
            && !self.scope.starts_with("offline/")
            && self.routes["transport"] == "paired-v1"
            && self.routes[role]["investigation"] == "g1-mcp-v1"
            && ctx["gate"] == 1
            && ctx["assured"] == true
            && ctx["library"]["research"].is_object()
            && ctx["library"]["frame_trial"] == false
    }

    pub fn check_snapshot_reply(&self, call: &Invocation, now: i64) -> Checked<()> {
        ensure(self.uses_snapshot(call), "WRONG_DEPLOYMENT")?;
        self.recheck_reply(call, now)
    }

    fn recheck_reply(&self, call: &Invocation, now: i64) -> Checked<()> {
        let tx = self.db.unchecked_transaction()?;
        self.check_invocation(call, now)?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> Checked<(Workflow, Invocation)> {
        let flow = Workflow::open(
            Connection::open_in_memory()?,
            json!({"scope":"offline/g1","actors":["local"],"skills":{"1W":"demo"}}),
            json!({"worker":{"binary":"","harness":"codex"},"reviewer":{"binary":"","harness":"pi"}}),
            "test",
        )?;
        let st = flow.create(
            "local",
            "sample",
            "sample",
            "sample",
            &json!({"entries":{"A":"example"}}),
            0,
        )?;
        let Started::Ready(call) = flow.begin_call(text(&st["task_id"])?, 1, "", |_| {
            Ok((json!({"media":[]}), "demo".into()))
        })?
        else {
            panic!("fixture must start")
        };
        Ok((flow, call))
    }

    #[test]
    fn revoked_before_commit_cannot_finish() -> Checked<()> {
        let (flow, call) = setup()?;
        flow.db.execute("DELETE FROM binding", [])?;
        assert_eq!(
            flow.finish_call(&call, Value::Null, Value::Null, &[], 2),
            Err(Failure("NOT_AVAILABLE"))
        );
        Ok(())
    }

    #[test]
    fn withdrawn_during_tool_rejects_reply_and_renewal() -> Checked<()> {
        for (sql, reason) in [
            ("DELETE FROM binding", "NOT_AVAILABLE"),
            ("UPDATE invocation SET feedback='VOID'", "STALE"),
            ("UPDATE invocation SET manifest='{}'", "STALE"),
            ("UPDATE job SET fence=fence+1", "EXPIRED"),
            ("UPDATE task SET paused='BLOCKED_RUNTIME'", "PAUSED"),
        ] {
            let (flow, call) = setup()?;
            flow.renew_call(&call, 2, 600)?;
            flow.check_trial_reply(&call, 2)?;
            assert_eq!(flow.db.execute(sql, [])?, 1);
            if reason == "PAUSED" {
                flow.event(text(&call.lease()["task"])?, 3, "PAUSED")?;
            }
            assert_eq!(flow.check_trial_reply(&call, 3), Err(Failure(reason)));
            assert_eq!(flow.renew_call(&call, 3, 600), Err(Failure(reason)));
            let until: i64 = flow
                .db
                .query_row("SELECT deadline FROM job", [], |r| r.get(0))?;
            assert_eq!(until, 602);
        }
        Ok(())
    }

    #[test]
    fn new_source_invalidates_old_invocation_while_lease_is_live() -> Checked<()> {
        let (flow, call) = setup()?;
        let key = store(&flow.db, &json!({"entries":{"A":"replacement"}}))?;
        flow.db.execute("UPDATE task SET version=?", [key])?;
        flow.live(call.lease(), 2)?;
        assert_eq!(flow.check_trial_reply(&call, 2), Err(Failure("STALE")));
        assert_eq!(flow.renew_call(&call, 2, 600), Err(Failure("STALE")));
        Ok(())
    }
}
