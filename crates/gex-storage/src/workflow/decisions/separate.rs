//! An owner replaces one mixed local request with independent G1 tasks.
//! Neither the G1 draft nor any proposed decisions are signed or published.
use super::*;

impl Workflow {
    /// Preview and confirm the same fully bound offer. The caller is the
    /// authenticated local owner CLI, never a tool available to the agent.
    pub fn separate_local(
        &self,
        card: &str,
        rev: i64,
        project: &str,
        confirm: Option<&str>,
        scope_for: impl Fn(&str) -> Result<String, &'static str>,
        now: i64,
    ) -> Checked<Value> {
        self.write(|| self.separate_inner(card, rev, project, confirm, scope_for, now))
    }

    fn separate_inner(
        &self,
        card: &str,
        rev: i64,
        project: &str,
        confirm: Option<&str>,
        scope_for: impl Fn(&str) -> Result<String, &'static str>,
        now: i64,
    ) -> Checked<Value> {
        ensure(
            self.routes["transport"] == "paired-v1"
                && self.profile["owner_actor"].as_str().unwrap_or("local") == "local"
                && card.starts_with("local_"),
            "WRONG_CHANNEL",
        )?;
        let task: String = self
            .db
            .query_row(
                "SELECT task FROM board_link WHERE card=? AND pane=card",
                [card],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Failure("WRONG_CARD"))?;
        self.access("local", &task)?;
        let request = format!("separate-{}", hash(&json!([&self.scope, card, task, rev]))?);
        let signature = hash(&json!([&request, project, confirm]))?;
        if confirm.is_some()
            && let Some(result) = self.replay("local", &request, &signature)?
        {
            return Ok(result);
        }
        ensure(self.current_card()?.as_deref() == Some(card), "WRONG_CARD")?;
        self.require_notice(card, &task, rev)?;
        let a = self.active(&task)?;
        let st = self.status_inner(&task)?;
        ensure(
            st["rev"] == rev
                && a.gate == 1
                && a.state == "HUMAN"
                && st["risk"]["intake_track"] == "separate"
                && st["route_preview"]["route"]["track"] == "separate"
                && st["trial_g2"] == false
                && !self.amending(&task)?,
            "SPLIT_NOT_READY",
        )?;
        self.inspect_for_owner(&task, &a)?;
        let version = text(&st["version"])?;
        let mut source = object(&self.db, version)?;
        ensure(
            source["entries"].as_object().is_some_and(|e| e.len() == 1)
                && source["media"] == json!([])
                && source.get("family").is_none()
                && source.get("clarifications").is_none()
                && source["revision"] == false,
            "UNRESOLVED_SCOPE",
        )?;
        let original = text(&source["entries"]["row1"])?;
        let items = st["route_preview"]["route"]["items"]
            .as_array()
            .ok_or(CHANGED)?;
        let mut remainder = original;
        let mut omitted = vec![];
        let mut scopes = vec![];
        for item in items {
            let quote = text(item)?;
            scopes.push(scope_for(quote).map_err(Failure)?);
            let (before, after) = remainder.split_once(quote).ok_or(CHANGED)?;
            if !before.trim().is_empty() {
                omitted.push(before);
            }
            remainder = after;
        }
        if !remainder.trim().is_empty() {
            omitted.push(remainder);
        }
        let mut offer = json!({"card":card,"rev":rev,"source":version,"generation":a.generation,
                "scopes":scopes,"candidate":st["candidate"],"original":original,"items":items,"unassigned":omitted,
                "effect":"终止原单，按所列原文分别建单，从第一关重新分析。未分配文字不进入新单。"});
        let binding = hash(&json!([
            "separate-local/1",
            self.scope,
            project,
            task,
            a.seal,
            offer
        ]))?;
        offer["binding"] = json!(binding);
        let Some(approval) = confirm else {
            return Ok(offer);
        };
        ensure(approval == binding, "STALE")?;
        let reference = store(&self.db, &offer)?;
        let mut choice = Choice {
            action: "CANCEL".into(),
            picks: vec![],
            reason: format!("本人确认分列 {reference}"),
            selection: None,
        };
        choice.check(&a)?;
        self.decide(&task, a, &choice, &request, now, false)?;
        self.event(&task, now, "SEPARATED")?;
        ensure(
            self.db.execute(
                "UPDATE board_link SET settled=1 WHERE task=? AND settled=0",
                [&task],
            )? == 1,
            "STALE",
        )?;
        let mut created = Vec::new();
        for (position, item) in items.iter().enumerate() {
            let title = text(item)?;
            let cid = format!("local_{}", token::<8>()?);
            source["scope"] = json!(scopes[position]);
            source["entries"] = json!({"row1":title});
            source["separated_from"] = json!({"task":task,"offer":reference,"index":position});
            let intake = hash(&json!(["intake", "local", cid]))?;
            let result =
                self.create_inner("local", &cid, &format!("card-{cid}"), &intake, &source, now)?;
            let new_task = text(&result["task_id"])?;
            self.db.execute(
                "INSERT INTO board_link(card,task,pane,original) VALUES(?,?,?,?)",
                params![cid, new_task, cid, title],
            )?;
            created.push(json!({"card":cid,"title":title}));
        }
        let result = json!({"original":card,"binding":binding,"created":created});
        self.remember("local", &request, &signature, &result)?;
        Ok(result)
    }
}
