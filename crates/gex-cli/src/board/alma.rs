use super::*;

pub struct Alma {
    pub id: String,
    cwd: PathBuf,
    stop: Arc<AtomicBool>,
}
impl Alma {
    pub fn new(id: &str, cwd: &Path, stop: Arc<AtomicBool>) -> Result<Self> {
        ensure(id.strip_prefix("b_").is_some_and(token), "ALMA_BOARD_ID")?;
        Ok(Self {
            id: id.into(),
            cwd: cwd.into(),
            stop,
        })
    }
    fn call(&self, args: &[&str]) -> Result<Vec<u8>> {
        let mut cmd = Command::new("alma");
        cmd.current_dir(&self.cwd).arg("board").args(args);
        let timeout = if matches!(args[0], "run" | "send") {
            90
        } else {
            20
        };
        gex_runtime::transport(&mut cmd, &[], timeout, &self.stop)
            .map_err(|_| format!("ALMA_FAILED_{}", args[0].to_uppercase()))
    }
    fn same(&self, v: &Value) -> bool {
        v.as_str().is_some_and(|s| {
            Path::new(s).is_absolute()
                && Path::new(s).canonicalize().as_ref().ok() == Some(&self.cwd)
        })
    }
    fn read(&self, args: &[&str]) -> Result<Value> {
        let result = decode(&self.call(args)?)?;
        let board = &result["board"];
        ensure(
            board["id"] == self.id
                && self.same(&board["cwd"])
                && (absent(board, &["projectDir"]) || self.same(&board["projectDir"])),
            "ALMA_BOARD_MISMATCH",
        )?;
        ensure(board["parallel"] == 0, "ALMA_AUTO_RUN")?;
        Ok(result)
    }
    fn eligible(&self, c: &Value, b: &Value) -> bool {
        let chat = &c["chat"];
        let agent = [&c["agent"], &b["agent"], &chat["agent"]]
            .into_iter()
            .find_map(|v| v.as_str().filter(|s| !s.is_empty()));
        c["boardId"] == self.id
            && absent(c, &["tracked"])
            && (absent(c, &["cwd"]) || self.same(&c["cwd"]))
            && (chat.is_null() || chat.is_object())
            && (absent(chat, &["cwd"]) || self.same(&chat["cwd"]))
            && (absent(c, &["workspace"])
                || c["workspace"] == b["workspace"]
                || c["workspace"].as_str() == self.cwd.file_name().and_then(|s| s.to_str()))
            && agent == Some("codex")
            && chat.get("agent").is_none_or(|v| v == "codex")
            && c["id"]
                .as_str()
                .and_then(|s| s.strip_prefix("c_"))
                .is_some_and(token)
            && matches!(
                c["column"].as_str(),
                Some("todo" | "doing" | "review" | "done")
            )
    }
    pub fn list(&self) -> Result<Vec<String>> {
        let data = self.read(&["show", &self.id, "--json"])?;
        let mut cards = data["cards"]
            .as_array()
            .ok_or("ALMA_RESPONSE")?
            .iter()
            .filter(|c| self.eligible(c, &data["board"]))
            .collect::<Vec<_>>();
        cards.sort_by_key(|c| (absent(c, &["chat"]), c["order"].as_i64().unwrap_or(0)));
        cards
            .into_iter()
            .map(|c| text(&c["id"]).map(str::to_owned))
            .collect()
    }
    pub fn card(&self, cid: Option<&str>) -> Result<Value> {
        let data = if let Some(id) = cid {
            ensure(id.strip_prefix("c_").is_some_and(token), "ALMA_CARD_ID")?;
            self.read(&["card", id, "--json"])?
        } else {
            self.read(&["card", "--json"])?
        };
        let c = &data["card"];
        ensure(
            self.eligible(c, &data["board"]) && cid.is_none_or(|id| c["id"] == id),
            "ALMA_CARD_MISMATCH",
        )?;
        if cid.is_none() {
            pane(c)?;
        }
        Ok(c.clone())
    }
    pub fn retitle(&self, c: &Value, title: &str) -> Result<Value> {
        let id = text(&c["id"])?;
        self.call(&["edit", id, "--title", title])?;
        let out = self.card(Some(id))?;
        ensure(
            out["chat"]["paneId"] == c["chat"]["paneId"] && out["title"] == title,
            "ALMA_READBACK",
        )?;
        Ok(out)
    }
    pub fn start(&self, mut card: Value, title: &str) -> Result<Value> {
        if card["title"] != title {
            card = self.retitle(&card, title)?;
        }
        if pane(&card).is_ok() {
            return Ok(card);
        }
        ensure(
            card["column"] == "todo"
                && absent(&card, &["startedAt", "chat"])
                && !array(&card["history"])?
                    .iter()
                    .any(|v| v["event"] == "started"),
            "ALMA_ALREADY_STARTED",
        )?;
        let id = text(&card["id"])?;
        self.call(&["run", id])?;
        let started = self.card(Some(id))?;
        pane(&started)?;
        Ok(started)
    }
    pub fn sync(&self, c: &Value, st: &Value) -> Result<Value> {
        let (label, column) = report::display(st, text(&st["title"])?)?;
        let mut current = if c["title"] != label {
            self.retitle(c, &label)?
        } else {
            c.clone()
        };
        if current["column"] != column {
            let id = text(&c["id"])?;
            self.call(&["move", id, column])?;
            current = self.card(Some(id))?;
        }
        ensure(
            pane(&current)? == pane(c)? && current["title"] == label && current["column"] == column,
            "ALMA_READBACK",
        )?;
        Ok(current)
    }
    pub fn publish(&self, card: &Value, st: &Value, project: &Project) -> Result<Value> {
        let cid = text(&card["id"])?;
        let msg = format!(
            "【系统通知，仅查询进度，禁止当作本人回复】{} 进度更新 {cid} G{} V{} R{}。请执行 gex-rs board status，按结果向本人汇报，随后等待。不要执行其他命令，不可转交任何决定。",
            project.name, st["gate"], st["generation"], st["rev"]
        );
        self.call(&["send", cid, &msg])?;
        let after = self.card(Some(cid))?;
        ensure(pane(&after)? == pane(card)?, "ALMA_READBACK")?;
        Ok(after)
    }
    pub fn during(
        &self,
        c: &Value,
        st: &Value,
        run: impl FnOnce() -> Result<Value>,
    ) -> Result<Value> {
        let cid = text(&c["id"])?;
        let id = pane(c)?;
        std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            s.spawn(move || {
                while rx.recv_timeout(Duration::from_secs(8))
                    == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                {
                    match self.card(Some(cid)) {
                        Ok(now) if pane(&now).ok() == Some(id) => {
                            if now["column"] != "doing"
                                && let Err(e) = self.sync(&now, st)
                            {
                                eprintln!("{e}");
                            }
                        }
                        Ok(_) => return,
                        Err(e) => eprintln!("{e}"),
                    }
                }
            });
            let result = run();
            drop(tx);
            result
        })
    }
}
