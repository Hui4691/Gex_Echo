//! One owner decision, one private receipt per remote issue. Never infer
//! success from a similar title, or re-send an uncertain create.
use super::*;

fn remember(path: &Path, bytes: &[u8]) -> Result<()> {
    if gex_platform::create_once(path, bytes).is_err() {
        ensure(
            read_regular(path, 1024, true)? == bytes,
            "MULTICA_SPLIT_CONFLICT",
        )?;
    }
    Ok(())
}

impl Multica {
    pub(crate) fn split_offer(&self, st: &Value) -> Option<(String, String)> {
        let route = &st["route_preview"]["route"];
        if st["workflow"] != "v2"
            || st["gate"] != 1
            || st["state"] != "HUMAN"
            || st["trial_g2"] != false
            || st["risk"]["intake_track"] != "separate"
            || st["disposition"] != "proceed"
            || route["track"] != "separate"
            || route["requires_owner"] != true
            || self.project.is_some()
            || st["source_ids"] != json!(["row1"])
        {
            return None;
        }
        let items = route["items"].as_array()?;
        let mut lines = vec!["分单后仅保留以下原文。其余文字不进入新单，原单终止。".to_owned()];
        if items.len() < 2 {
            return None;
        }
        for (i, item) in items.iter().enumerate() {
            let quote = text(item).ok()?;
            if report::clean(quote) != quote || quote.chars().any(char::is_control) {
                return None;
            }
            lines.push(format!("{}. {}", i + 1, quote));
        }
        let key = digest(&json!([
            "mc-split/1",
            self.source,
            st["task_id"],
            st["card"],
            st["version"],
            st["candidate"],
            st["generation"],
            st["rev"],
            items
        ]))
        .ok()?;
        lines.push(format!(
            "确认逐项建单并从第一关开始，请直接回复「确认分单 {}」。",
            &key[..12]
        ));
        Some((key, lines.join("\n\n")))
    }

    fn intent(&self, st: &Value) -> Result<PathBuf> {
        Ok(self.inbox.join(format!(
            "{}.split",
            digest(&json!([self.source, st["task_id"], st["rev"]]))?
        )))
    }

    pub(crate) fn check_pending_split(&self, st: &Value) -> Result<()> {
        if st["risk"]["intake_track"] == "separate" {
            ensure(
                !self.intent(st)?.try_exists().map_err(|_| "UNSAFE_PATH")?,
                "MULTICA_SPLIT_PENDING",
            )?;
        }
        Ok(())
    }

    fn find_staged(&self, title: &str) -> Result<String> {
        let mut seen = BTreeSet::new();
        let mut found = None;
        loop {
            let page = self.call(&[
                "issue",
                "list",
                "--project",
                &self.id,
                "--include-closed",
                "--limit",
                "100",
                "--offset",
                &seen.len().to_string(),
            ])?;
            let rows = page["issues"].as_array().ok_or("MULTICA_PAGING")?;
            for row in rows {
                let id = uuid(&row["id"])?;
                ensure(seen.insert(id.to_owned()), "MULTICA_PAGING")?;
                if row["title"] == title {
                    ensure(found.is_none(), "MULTICA_SPLIT_CONFLICT")?;
                    found = Some(id.to_owned());
                }
            }
            if page["has_more"] == false {
                break;
            }
            ensure(
                page["has_more"] == true && !rows.is_empty() && seen.len() < 100000,
                "MULTICA_PAGING",
            )?;
        }
        found.ok_or_else(|| "MULTICA_SPLIT_UNCERTAIN".into())
    }

    fn stage(&self, title: &str, quote: &str, key: &str) -> Result<String> {
        let attempt = self.inbox.join(format!("{key}.try"));
        let receipt = self.inbox.join(format!("{key}.issue"));
        let id = if receipt.try_exists().map_err(|_| "UNSAFE_PATH")? {
            String::from_utf8(read_regular(&receipt, 64, true)?).map_err(|_| "MULTICA_ID")?
        } else if gex_platform::create_once(&attempt, key.as_bytes()).is_ok() {
            let res = self.run(
                &[
                    "issue",
                    "create",
                    "--project",
                    &self.id,
                    "--status",
                    "backlog",
                    "--title",
                    title,
                    "--description-stdin",
                ],
                quote,
                None,
                false,
            );
            match res.as_ref().ok().and_then(|r| uuid(&r["id"]).ok()) {
                Some(s) => s.to_owned(),
                None => self.find_staged(title)?,
            }
        } else {
            ensure(
                read_regular(&attempt, 128, true)? == key.as_bytes(),
                "MULTICA_SPLIT_CONFLICT",
            )?;
            self.find_staged(title)?
        };
        valid_uuid(&id)?;
        remember(&receipt, id.as_bytes())?;
        Ok(id)
    }

    fn activated(&self, id: &str, title: &str, quote: &str, final_title: &str) -> Result<bool> {
        let row = self.call(&["issue", "get", id])?;
        ensure(
            row["id"] == id
                && row["workspace_id"] == self.workspace
                && row["creator_type"] == "member"
                && row["creator_id"] == self.owner
                && row["project_id"] == self.id
                && row["description"] == quote
                && array(&row["attachments"])?.is_empty(),
            "MULTICA_SPLIT_CHANGED",
        )?;
        if row["status"] == "backlog" {
            ensure(
                row["title"] == title
                    && row["assignee_id"].is_null()
                    && row["assignee_type"].is_null(),
                "MULTICA_SPLIT_CHANGED",
            )?;
            self.origin(&row)?;
            Ok(false)
        } else {
            ensure(row["title"] == final_title, "MULTICA_SPLIT_CHANGED")?;
            self.startable(&row)?;
            Ok(true)
        }
    }

    pub(crate) fn split(
        &self,
        board: &Board,
        st: &Value,
        card: &Value,
        message: &str,
    ) -> Result<String> {
        let (key, _) = self.split_offer(st).ok_or("MULTICA_SPLIT_SCOPE")?;
        ensure(
            message == format!("确认分单 {}", &key[..12])
                && array(&card["attachments"])?.is_empty(),
            "MULTICA_SPLIT_SCOPE",
        )?;
        let verify = || -> Result<()> {
            self.check()?;
            ensure(self.card(text(&st["card"])?)? == *card, "SOURCE_CHANGED")?;
            ensure(
                self.pending_decision(board, st)?
                    .is_some_and(|d| d.command == "split" && d.message == message),
                "MULTICA_NOTICE_CHANGED",
            )
        };
        verify()?;
        directory(&self.inbox, false)?;
        owned(&self.inbox, true)?;
        remember(&self.intent(st)?, key.as_bytes())?;
        let mut staged = vec![];
        let mut ids = BTreeSet::new();
        for (i, item) in array(&st["route_preview"]["route"]["items"])?
            .iter()
            .enumerate()
        {
            let quote = text(item)?;
            let slot = digest(&json!([key, i]))?;
            let title = format!("待核对分单 {}", &slot[..32]);
            let final_title = format!("独立需求 {} · {}", i + 1, &key[..8]);
            verify()?;
            let id = self.stage(&title, quote, &slot)?;
            ensure(
                self.accepts(&id) && ids.insert(id.clone()) && card["issue_id"] != id,
                "MULTICA_SPLIT_CONFLICT",
            )?;
            self.activated(&id, &title, quote, &final_title)?;
            staged.push((id, title, quote, final_title));
        }
        for (id, title, quote, final_title) in &staged {
            verify()?;
            if !self.activated(id, title, quote, final_title)? {
                let mut args = vec![
                    "issue",
                    "update",
                    id.as_str(),
                    "--title",
                    final_title.as_str(),
                    "--status",
                    "todo",
                ];
                if let Some(agent) = &self.agent {
                    args.extend(["--assignee-id", agent]);
                }
                self.call(&args)?;
                ensure(
                    self.activated(id, title, quote, final_title)?,
                    "MULTICA_SPLIT_PENDING",
                )?;
            }
        }
        for (id, title, quote, final_title) in &staged {
            ensure(
                self.activated(id, title, quote, final_title)?,
                "MULTICA_SPLIT_PENDING",
            )?;
        }
        verify()?;
        Ok(format!(
            "终止：本人确认分单 {key}，新卡 {}",
            ids.into_iter().collect::<Vec<_>>().join("、")
        ))
    }
}
