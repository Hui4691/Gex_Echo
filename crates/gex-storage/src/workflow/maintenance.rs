use super::*;

impl Workflow {
    /// Dispatch only commands authenticated by the owner channel.
    pub fn maintain(&self, actor: &str, command: &str, args: &Value, now: i64) -> Checked<Value> {
        let extra: &[&str] = match command {
            "reopen_content" => &["kind", "items", "reason"],
            "reject_change" => &["reason"],
            "revoke_memory" => &["memory_version", "reason"],
            "classify_memory" => &["memory_version", "object", "meaning"],
            _ => return Err(Failure("BAD_REQUEST")),
        };
        let keys = ["task_id", "request_id", "generation", "rev"];
        ensure(
            args.as_object().is_some_and(|map| {
                map.len() == keys.len() + extra.len()
                    && keys.iter().chain(extra).all(|k| map.contains_key(*k))
            }),
            "BAD_REQUEST",
        )?;
        let id = text(&args["request_id"])?;
        let task = text(&args["task_id"])?;
        let signature = hash(&json!([command, args]))?;
        self.write(|| {
            self.access(actor, task)?;
            ensure(
                actor == self.profile["owner_actor"].as_str().unwrap_or("local"),
                "FORBIDDEN",
            )?;
            if self.replay(actor, id, &signature)?.is_some() {
                return self.status_inner(task);
            }
            let status = self.status_inner(task)?;
            ensure(
                args["generation"] == status["generation"] && args["rev"] == status["rev"],
                "STALE",
            )?;
            if extra.contains(&"reason") {
                ensure(text(&args["reason"]).is_ok(), "REASON_REQUIRED")?;
            }
            match command {
                "reopen_content" => self.start_amendment(task, &status, args, now)?,
                "reject_change" => self.restore(task)?,
                _ => self.edit_memory(task, command, args)?,
            }
            self.event(task, now, &command.to_ascii_uppercase())?;
            self.invalidate_dependents(now)?;
            let result = self.status_inner(task)?;
            self.remember(actor, id, &signature, &result)?;
            Ok(result)
        })
    }
    fn edit_memory(&self, task: &str, command: &str, args: &Value) -> Checked<()> {
        let version = args["memory_version"]
            .as_i64()
            .ok_or(Failure("BAD_VERSION"))?;
        let (display, key): (String, Option<String>) = self
            .db
            .query_row(
                "SELECT m.k,i.business_key FROM memory m LEFT JOIN memory_carry c USING(version)
             JOIN attempt a ON a.task=m.task AND a.gen=coalesce(c.gen,m.gen)
             LEFT JOIN memory_identity i USING(version) LEFT JOIN memory_revocation r USING(version)
             WHERE m.task=? AND a.valid=1 AND m.version=? AND r.version IS NULL",
                params![task, version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Failure("NOT_AVAILABLE"))?;
        if command == "revoke_memory" {
            self.db.execute(
                "INSERT INTO memory_revocation VALUES(?,?)",
                params![version, text(&args["reason"])?],
            )?;
        } else {
            ensure(
                key.is_none()
                    && display
                        .strip_prefix('D')
                        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())),
                "BAD_KEY",
            )?;
            let identity = memory::business_key(args).ok_or(Failure("BAD_KEY"))?;
            ensure(self.latest(Some(&identity))?[0] == 0, "MEMORY_CONFLICT")?;
            self.db.execute(
                "INSERT INTO memory_identity VALUES(?,?,NULL)",
                params![version, identity],
            )?;
        }
        Ok(())
    }
}
