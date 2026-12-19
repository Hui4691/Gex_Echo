use super::*;
const MARKER: &str = "材料待补（正文或 TXT/MD/PNG） | ";
pub fn tick(boards: &mut [Board]) -> Result<Option<Value>> {
    let mut target = None;
    for (i, b) in boards.iter_mut().enumerate() {
        for d in &b.drivers {
            if let Driver::Multica(m) = d
                && let Some(agent) = &m.agent
            {
                for issue in native::tickets(&m.inbox, agent)? {
                    if i == 0 && target.is_none() {
                        target = Some(m.routes.get(&issue).cloned());
                    }
                    if m.accepts(&issue) {
                        b.flow.wake_poll(&format!("mc_{issue}"));
                    }
                }
            }
        }
    }
    for b in boards.iter_mut() {
        if b.current()?.is_some() {
            return b.tick();
        }
    }
    if let Some(Some(key)) = target {
        let b = boards
            .iter_mut()
            .find(|b| {
                b.drivers
                    .iter()
                    .any(|d| matches!(d, Driver::Multica(m) if m.project.as_ref()==Some(&key)))
            })
            .ok_or("UNKNOWN_PROJECT")?;
        return b.tick();
    }
    boards[0].tick()
}
impl Board {
    fn lock(&self) -> Result<fs::File> {
        Ok(document_lock(&self.home.join("project.lock"))?)
    }
    fn intake_one(&self, d: &Driver, rows: &[Value]) -> Result<Option<String>> {
        let ids = match d {
            Driver::Alma(a) => a.list()?,
            Driver::Multica(mc) => {
                let ids = mc.list()?;
                if !ids.is_empty() {
                    mc.check()?;
                }
                ids
            }
        };
        for cid in ids {
            let link = rows.iter().find(|v| v["card"] == cid);
            if link.is_some_and(|r| r["settled"] != true) {
                continue;
            }
            let mut card = match d.card(&cid) {
                Err(e)
                    if e == "MULTICA_SCOPE"
                        && matches!(d,Driver::Multica(mc) if mc.agent.is_some()) =>
                {
                    if let Driver::Multica(mc) = d {
                        mc.finish(&cid, "任务已改派或不在接单范围。")?;
                    }
                    continue;
                }
                r => r?,
            };
            if link.is_some() {
                d.sync(&card, &self.status(&card)?)?;
                if let Driver::Multica(mc) = d {
                    mc.finish(&cid, "本单已结束，请查看原卡交付记录。")?;
                }
                continue;
            }
            match d {
                Driver::Alma(_) => {
                    if card["column"] == "done"
                        || (absent(&card, &["chat"]) && card["column"] != "todo")
                        || (!absent(&card, &["chat"])
                            && !array(&card["history"])?
                                .iter()
                                .any(|h| h["event"] == "started"))
                    {
                        continue;
                    }
                }
                Driver::Multica(mc) => {
                    if !(card["status"] == "todo"
                        || (mc.agent.is_some() && card["status"] == "in_progress"))
                    {
                        mc.finish(&cid, "请把需求设为待办后重新指派。")?;
                        continue;
                    }
                }
            }
            let title = text(&card["title"])?;
            let original = local::plain_title(title.strip_prefix(MARKER).unwrap_or(title))?;
            let mut prepared = match input::prepare(d, &self.project.name, &card, &original) {
                Ok(v) => v,
                Err(e) => {
                    if !title.starts_with(MARKER) {
                        let name = format!("{MARKER}{title}");
                        match d {
                            Driver::Multica(mc) => {
                                mc.update(&card, &name, None)?;
                            }
                            Driver::Alma(a) => {
                                a.retitle(&card, &name)?;
                            }
                        }
                    }
                    if let Driver::Multica(mc) = d {
                        mc.finish(&cid, "请补充正文或 TXT、MD、PNG 附件后重新指派。")?;
                    }
                    eprintln!("CARD_INPUT {e}");
                    continue;
                }
            };
            if let Driver::Alma(a) = d {
                card = a.start(card, &original)?;
                prepared = input::prepare(d, &self.project.name, &card, &original)?;
            }
            local::freeze(
                &self.project,
                &self.flow,
                &self.scope,
                &mut prepared.source,
                &local::New::default(),
            )?;
            if matches!(d, Driver::Multica(_)) {
                local::freeze_fast(&self.project, &mut prepared.source);
            }
            if card != d.card(&cid)? {
                continue;
            }
            self.flow
                .intake(prepared.card(d.board_id(), &card, &original)?, now()?)
                .map_err(|e| e.code())?;
            return Ok(Some(cid));
        }
        Ok(None)
    }
    fn intake(&self) -> Result<Option<String>> {
        let rows = self.rows()?;
        let mut drivers = self.drivers.iter().collect::<Vec<_>>();
        if let Some(last) = rows.last() {
            let cid = text(&last["card"])?;
            drivers.sort_by_key(|d| d.owns(cid));
        }
        let mut error = None;
        for d in drivers {
            match self.intake_one(d, &rows) {
                Ok(Some(id)) => return Ok(Some(id)),
                Ok(None) => {}
                Err(e) => {
                    if self.current()?.is_some() {
                        return Err(e);
                    }
                    error = Some(e);
                }
            }
        }
        error.map_or(Ok(None), Err)
    }
    fn present(&self, cid: &str) -> Result<(Value, Value, bool)> {
        let _lock = self.lock()?;
        let d = self.driver(cid)?;
        if let Driver::Multica(m) = d {
            m.check()?;
        }
        let card = d.card(cid)?;
        let mut st = self.status(&card)?;
        progress::present(&self.project, &self.flow, &mut st)?;
        let mut current = d.sync(&card, &st)?;
        ensure(pane(&current)? == pane(&card)?, "WRONG_PANE")?;
        let state = text(&st["state"])?;
        if working(state) || local::auto_fast(&st) {
            return Ok((current, st, false));
        }
        let rev = number(&st["rev"])?;
        let row = self
            .rows()?
            .into_iter()
            .find(|v| v["card"] == cid)
            .ok_or("WRONG_CARD")?;
        if row["notified"] != rev {
            if !idle(&current) {
                return Ok((current, st, false));
            }
            let receipt = match d {
                Driver::Multica(m) => Some(m.publish(&st)?),
                Driver::Alma(a) => {
                    current = a.publish(&current, &st, &self.project)?;
                    None
                }
            };
            self.flow
                .delivered(
                    cid,
                    pane(&current)?,
                    rev,
                    receipt,
                    end(state) && idle(&current),
                )
                .map_err(|e| e.code())?;
        } else if end(state) && idle(&current) && row["settled"] != true {
            let receipt = if let Driver::Multica(_) = d {
                self.flow.notice(cid, rev).map_err(|e| e.code())?
            } else {
                None
            };
            self.flow
                .delivered(cid, pane(&current)?, rev, receipt, true)
                .map_err(|e| e.code())?;
        }
        let pending = !end(state);
        Ok((current, st, pending))
    }
    pub(super) fn submit(&self, c: &Value, st: &Value, decision: Decision) -> Result<()> {
        let cid = text(&c["id"])?;
        let d = self.driver(cid)?;
        let current = self.status(c)?;
        let rev = number(&st["rev"])?;
        let task = text(&st["task_id"])?;
        let generation = number(&st["generation"])?;
        ensure(
            current["task_id"] == task
                && current["rev"] == rev
                && current["generation"] == generation,
            "STALE",
        )?;
        ensure(
            self.current()?.as_deref().is_none_or(|id| id == cid),
            "ACTIVE_TASK",
        )?;
        self.flow
            .require_notice(cid, task, rev)
            .map_err(|e| e.code())?;
        let Decision {
            command,
            mut message,
        } = decision;
        if command != "split"
            && let Driver::Multica(m) = d
        {
            m.check_pending_split(st)?;
        }
        if matches!(st["state"].as_str(), Some("HUMAN" | "FAST_F1" | "FAST_F2")) {
            let mut verify = current;
            progress::present(&self.project, &self.flow, &mut verify)?;
            if let Driver::Multica(_) = d
                && st["workflow"] == "v2"
                && matches!(command, "reply" | "split")
            {
                let title = text(&st["title"])?;
                let material = self.material(c, title)?;
                ensure(*c == d.card(cid)?, "SOURCE_CHANGED")?;
                if self
                    .flow
                    .material_changed(task, &material.source)
                    .map_err(|e| e.code())?
                {
                    ensure(message == "更新材料", "SOURCE_CHANGED")?;
                    self.flow
                        .refresh_card(material.card(d.board_id(), c, title)?, task, rev, now()?)
                        .map_err(|e| e.code())?;
                    return Ok(());
                }
                ensure(message != "更新材料", "SOURCE_UNCHANGED")?;
                if command == "split"
                    && let Driver::Multica(m) = d
                {
                    message = m.split(self, st, c, &message)?;
                }
            }
        }
        if command == "retry" {
            ensure(message == "重试", "BAD_REPLY")?;
            self.flow
                .retry(task, generation, rev, now()?)
                .map_err(|e| e.code())?;
        } else {
            let id = digest(&json!([cid, rev, command, message]))?;
            self.flow
                .reply(
                    &Reply {
                        actor: "local",
                        task,
                        generation,
                        rev,
                        request_id: &id,
                        message: &message,
                        supply_input: command == "answer",
                    },
                    now()?,
                )
                .map_err(|e| e.code())?;
        }
        Ok(())
    }
    fn process(&self, cid: &str) -> Result<Value> {
        let d = self.driver(cid)?;
        let (card, st, pending) = self.present(cid)?;
        if local::auto_fast(&st) {
            ensure(
                self.current()?.as_deref() == Some(cid) && matches!(d, Driver::Multica(_)),
                "WRONG_CARD",
            )?;
            let material = self.material(&card, text(&st["title"])?)?;
            ensure(
                !self
                    .flow
                    .material_changed(text(&st["task_id"])?, &material.source)
                    .map_err(|e| e.code())?,
                "SOURCE_CHANGED",
            )?;
            if let Driver::Multica(m) = d {
                m.observe(self, &st, false)?;
            }
            local::dispatch(&self.flow, &st, &self.home, &self.stop)?;
            return self.status(&card);
        }
        if let Driver::Multica(m) = d
            && let Some(decision) = m.observe(self, &st, pending)?
        {
            ensure(pending, "NOT_NOTIFIED")?;
            {
                let _lock = self.lock()?;
                self.submit(&m.card(cid)?, &st, decision)?;
            }
            return Ok(self.present(cid)?.1);
        }
        if working(text(&st["state"])?) {
            ensure(self.current()?.as_deref() == Some(cid), "WRONG_CARD")?;
            let routes = self.flow.routes();
            let engine = gex_engine::Engine {
                flow: &self.flow,
                client: gex_runtime::Client {
                    routes,
                    isolated: false,
                    cancel: &self.stop,
                },
            };
            let task = text(&st["task_id"])?;
            let run = || engine.step(task).map_err(String::from);
            match d {
                Driver::Alma(a) => a.during(&card, &st, run)?,
                Driver::Multica(_) => run()?,
            };
            return self.status(&card);
        }
        Ok(st)
    }
    fn tick(&mut self) -> Result<Option<Value>> {
        if let Some(cid) = self.current()? {
            let result = self.process(&cid);
            if matches!(
                result.as_ref().err().map(String::as_str),
                Some("MULTICA_CLI_ISSUE_GET" | "MULTICA_SCOPE")
            ) && let Driver::Multica(m) = self.driver(&cid)?
                && let Some(agent) = &m.agent
                && !native::tickets(&m.inbox, agent)?
                    .iter()
                    .any(|id| cid.strip_prefix("mc_") == Some(id.as_str()))
            {
                self.flow.backoff_poll(&cid);
            }
            return result.map(Some);
        }
        for row in self.rows()? {
            if row["state"] == "DEFERRED" && row["settled"] == false {
                let st = self.process(text(&row["card"])?)?;
                if st["state"] != "DEFERRED" {
                    return Ok(Some(st));
                }
            }
        }
        let Some(cid) = self.intake()? else {
            return Ok(None);
        };
        self.process(&cid).map(Some)
    }
}
