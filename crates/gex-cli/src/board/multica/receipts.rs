use super::*;
use report::Attachment;
impl Multica {
    fn comments(&self, issue: &str) -> Result<Vec<Value>> {
        let cs = self.call(&["issue", "comment", "list", issue, "--full"])?;
        let rows = cs.as_array().ok_or("MULTICA_COMMENTS")?;
        // Neither the first notice nor the earliest reply is authoritative
        // when the same comment ID has conflicting representations.
        let mut seen = std::collections::BTreeMap::new();
        for row in rows {
            if let Some(id) = row["id"].as_str()
                && let Some(previous) = seen.insert(id, row)
            {
                ensure(previous == row, "MULTICA_COMMENTS")?;
            }
        }
        Ok(rows.clone())
    }
    fn post(
        &self,
        issue: &str,
        key: &str,
        content: &str,
        paths: &[Attachment],
        st: &Value,
    ) -> Result<(String, Value)> {
        if let Some(agent) = &self.agent {
            let runs = self.call(&["issue", "runs", issue, "--active"])?;
            let parent = array(&runs)?
                .iter()
                .find(|v| {
                    v["agent_id"] == *agent && v["status"] == "running" && v["issue_id"] == issue
                })
                .map(|v| v["trigger_comment_id"].clone())
                .unwrap_or_default();
            if !parent.is_null() {
                uuid(&parent)?;
            }
            let msg = json!({"action":"post","key":key,"content":content,"parent":parent,
                "paths":paths.iter().map(|a|&a.path).collect::<Vec<_>>()});
            if let Some(response) = native::send(&self.inbox, issue, &msg)? {
                return Ok((uuid(&response["id"])?.into(), parent));
            }
        }
        let mut args = vec![
            "issue",
            "comment",
            "add",
            issue,
            "--content-stdin",
            "--idempotency-key",
            key,
        ];
        let mut cwd = paths.first().and_then(|p| p.path.parent());
        if paths.iter().any(|p| p.path.parent() != cwd) {
            cwd = Some(Path::new(text(&st["folder"])?));
        }
        for item in paths {
            let relative = item
                .path
                .strip_prefix(cwd.ok_or("UNSAFE_PATH")?)
                .map_err(|_| "UNSAFE_PATH")?;
            args.extend(["--attachment", relative.to_str().ok_or("UNSAFE_PATH")?]);
        }
        let response = self.run(&args, content, cwd, false)?;
        Ok((uuid(&response["id"])?.into(), Value::Null))
    }
    pub fn publish(&self, st: &Value) -> Result<(String, String)> {
        self.check()?;
        let cid = text(&st["card"])?;
        let mut content = report::render(st)?;
        if let Some((_, offer)) = self.split_offer(st)
            && array(&self.card(cid)?["attachments"])?.is_empty()
            && content.encode_utf16().count() + offer.encode_utf16().count() + 2 <= 64000
        {
            content.push_str("\n\n");
            content.push_str(&offer);
        }
        let paths = report::attachments(st)?;
        let current = self.card(cid)?;
        let issue = uuid(&current["issue_id"])?;
        let key = digest(&json!([self.source, cid, st["rev"], content]))?;
        let (id, parent) = self.post(issue, &key, &content, &paths, st)?;
        let comments = self.comments(issue)?;
        let found = comments
            .iter()
            .find(|c| c["id"] == id)
            .ok_or("MULTICA_RECEIPT")?;
        ensure(
            reply::notice(found, self, issue)
                && found["parent_id"] == parent
                && found["content"] == content,
            "MULTICA_RECEIPT",
        )?;
        let mut expected = paths;
        let mut ids = BTreeSet::new();
        for f in array(&found["attachments"])? {
            let uid = uuid(&f["id"])?;
            ensure(
                ids.insert(uid)
                    && f["workspace_id"] == self.workspace
                    && f["issue_id"] == issue
                    && f["comment_id"] == id
                    && (f["uploader_id"] == self.owner
                        || self.agent.as_ref().is_some_and(|a| f["uploader_id"] == *a)),
                "MULTICA_FILES",
            )?;
            let name = text(&f["filename"])?;
            let size = f["size_bytes"].as_u64().ok_or("MULTICA_FILES")? as usize;
            let matches = |p: &Attachment| {
                p.len == size && p.path.file_name().and_then(|s| s.to_str()) == Some(name)
            };
            ensure(expected.iter().any(matches), "MULTICA_FILES")?;
            let hash = if st["workflow"] == "v2" {
                Some(sha256(&self.download(uid, size)?))
            } else {
                None
            };
            let i = expected
                .iter()
                .position(|p| matches(p) && hash.as_ref().is_none_or(|h| *h == p.digest))
                .ok_or("MULTICA_BYTES")?;
            expected.swap_remove(i);
        }
        ensure(expected.is_empty(), "MULTICA_FILES")?;
        Ok((id, reply::signature(found)?))
    }
    pub fn observe(&self, board: &Board, st: &Value, pending: bool) -> Result<Option<Decision>> {
        let cid = text(&st["card"])?;
        let issue = cid.strip_prefix("mc_").ok_or("MULTICA_ID")?;
        let state = text(&st["state"])?;
        let title = match state {
            "FAST_READY" => "准备快速验收",
            "WORK" => "工作端正在处理",
            "PLAN" => "独立验收端制定检查计划",
            "REVIEW" => "独立验收端核对交付物",
            "HUMAN" => "验收已通过，等待本人确认",
            "CLOSED" => "已结单，完整交付包见原卡",
            "CANCELLED" => "已终止",
            "DEFERRED" => "暂缓，待恢复",
            "TRIAL_ENDED" => "试验结束，未正式交付",
            "NEEDS_INPUT" => "等待补充材料",
            _ => "处理暂停，请查看本卡最新通知",
        };
        let message = if let Some(stage) = crate::progress::fast_stage(state) {
            format!("{stage} · V{}", st["generation"])
        } else {
            format!("第{}关 · V{} · {title}", st["gate"], st["generation"])
        };
        if !pending {
            if self.agent.is_some() && (working(state) || local::auto_fast(st)) {
                native::send(
                    &self.inbox,
                    issue,
                    &json!({"action":"progress","text":message}),
                )?;
            } else if end(state) {
                self.finish(cid, &message)?;
            }
            return Ok(None);
        }
        let decision = self.pending_decision(board, st)?;
        if decision.is_some() {
            self.check()?;
        } else {
            self.finish(cid, &message)?;
        }
        Ok(decision)
    }

    pub(crate) fn pending_decision(&self, board: &Board, st: &Value) -> Result<Option<Decision>> {
        let cid = text(&st["card"])?;
        let issue = cid.strip_prefix("mc_").ok_or("MULTICA_ID")?;
        let (id, hash) = board
            .flow
            .notice(cid, number(&st["rev"])?)
            .map_err(|e| e.code())?
            .ok_or("MULTICA_VERSION")?;
        let cs = self.comments(issue)?;
        let root = cs
            .iter()
            .find(|c| c["id"] == id)
            .ok_or("MULTICA_NOTICE_CHANGED")?;
        ensure(
            reply::notice(root, self, issue)
                && reply::signature(root)? == hash
                && (root["parent_id"].is_null() || root["author_type"] == "agent"),
            "MULTICA_NOTICE_CHANGED",
        )?;
        let mut decision = reply::pick(&cs, root, self, st, true)?;
        if decision.as_ref().is_some_and(|d| d.message == "更新材料") {
            let card = self.card(cid)?;
            let material = board.material(&card, text(&st["title"])?)?;
            if !board
                .flow
                .material_changed(text(&st["task_id"])?, &material.source)
                .map_err(|e| e.code())?
            {
                decision = reply::pick(&cs, root, self, st, false)?;
            }
        }
        Ok(decision)
    }
}
