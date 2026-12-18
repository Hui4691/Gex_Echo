use super::*;
mod receipts;

pub struct Multica {
    pub workspace: String,
    pub id: String,
    pub owner: String,
    pub agent: Option<String>,
    pub source: String,
    pub inbox: PathBuf,
    pub routes: BTreeMap<String, String>,
    pub project: Option<String>,
    profile: String,
    api: &'static str,
    app: &'static str,
    stop: Arc<AtomicBool>,
}

impl Multica {
    pub fn new(v: &Value, inbox: PathBuf, stop: Arc<AtomicBool>) -> Result<Self> {
        let instance = v
            .get("instance")
            .map(string)
            .transpose()?
            .unwrap_or("local");
        let (api, app) = match instance {
            "cloud" => ("https://api.multica.ai", "https://multica.ai"),
            "local" => ("http://127.0.0.1:3432", "http://127.0.0.1:3431"),
            _ => return Err("MULTICA_INSTANCE".into()),
        };
        let workspace = uuid(&v["workspace"])?.to_owned();
        let id = uuid(&v["project"])?.to_owned();
        let owner = uuid(&v["owner"])?.to_owned();
        let agent = v.get("agent").map(uuid).transpose()?.map(str::to_owned);
        let mut source = digest(&json!([api, workspace, id, owner]))?;
        if agent.is_some() {
            source = digest(&json!([source, agent]))?;
        }
        let profile = v
            .get("profile")
            .map(text)
            .transpose()?
            .unwrap_or(instance)
            .to_owned();
        ensure(token(&profile), "MULTICA_PROFILE")?;
        if profile != instance {
            source = digest(&json!([source, profile]))?;
        }
        Ok(Self {
            api,
            app,
            workspace,
            id,
            owner,
            agent,
            profile,
            source,
            inbox,
            stop,
            routes: BTreeMap::new(),
            project: None,
        })
    }
    fn run(
        &self,
        args: &[&str],
        content: &str,
        cwd: Option<&Path>,
        download: bool,
    ) -> Result<Value> {
        let mut cmd = Command::new(home()?.join(".local/bin/multica"));
        for (k, _) in std::env::vars_os() {
            if k.as_encoded_bytes().starts_with(b"MULTICA_") {
                cmd.env_remove(k);
            }
        }
        cmd.env("MULTICA_SERVER_URL", self.api)
            .env("MULTICA_APP_URL", self.app)
            .env("NO_PROXY", "localhost,127.0.0.1")
            .env("no_proxy", "localhost,127.0.0.1")
            .args([
                "--profile",
                &self.profile,
                "--server-url",
                self.api,
                "--workspace-id",
                &self.workspace,
            ])
            .args(args);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        if !download {
            cmd.args(["--output", "json"]);
        }
        let raw = gex_runtime::transport(&mut cmd, content.as_bytes(), 30, &self.stop)
            .map_err(|_| format!("MULTICA_CLI_{}", args[..2].join("_").to_uppercase()))?;
        if download {
            return Ok(Value::Null);
        }
        let result = decode(&raw)?;
        ensure(result.is_object() || result.is_array(), "MULTICA_RESPONSE")?;
        Ok(result)
    }
    fn call(&self, args: &[&str]) -> Result<Value> {
        self.run(args, "", None, false)
    }
    pub fn check(&self) -> Result<()> {
        let p = self.call(&["project", "get", &self.id])?;
        ensure(
            p["id"] == self.id
                && p["workspace_id"] == self.workspace
                && p["visibility"] == "private"
                && p["creator_id"] == self.owner
                && absent(&p, &["archived_at", "workflow_id"]),
            "MULTICA_PROJECT",
        )?;
        ensure(
            self.call(&["user", "profile", "get"])?["id"] == self.owner,
            "MULTICA_OWNER",
        )
    }
    fn eligible(&self, row: &Value) -> bool {
        let assign = match &self.agent {
            Some(agent) => row["assignee_type"] == "agent" && row["assignee_id"] == *agent,
            None => {
                (row["assignee_type"].is_null() && row["assignee_id"].is_null())
                    || (row["assignee_type"] == "member" && row["assignee_id"] == self.owner)
            }
        };
        assign
            && row["workspace_id"] == self.workspace
            && (row["project_id"] == self.id
                || (self.agent.is_some() && row["project_id"].is_null()))
            && row["creator_type"] == "member"
            && row["creator_id"] == self.owner
            && absent(
                row,
                &[
                    "parent_issue_id",
                    "blocked_count",
                    "blocked_by",
                    "duplicate_of",
                    "archived_at",
                    "deleted_at",
                    "stage",
                    "source_task_id",
                ],
            )
    }
    pub fn accepts(&self, id: &str) -> bool {
        self.routes.get(id) == self.project.as_ref()
    }
    pub fn list(&self) -> Result<Vec<String>> {
        if let Some(agent) = &self.agent {
            return Ok(native::tickets(&self.inbox, agent)?
                .into_iter()
                .filter(|i| self.accepts(i))
                .map(|id| format!("mc_{id}"))
                .collect());
        }
        let mut page_items = vec![];
        let mut seen = BTreeSet::new();
        loop {
            let page = self.call(&[
                "issue",
                "list",
                "--project",
                &self.id,
                "--limit",
                "100",
                "--offset",
                &seen.len().to_string(),
            ])?;
            let items = page["issues"].as_array().ok_or("MULTICA_PAGING")?;
            for row in items {
                let id = uuid(&row["id"])?;
                ensure(seen.insert(id.to_owned()), "MULTICA_PAGING")?;
                if self.eligible(row)
                    && !matches!(
                        row["status"].as_str(),
                        Some("backlog" | "done" | "cancelled")
                    )
                {
                    page_items.push((number(&row["number"])?, format!("mc_{id}")));
                }
            }
            if page["has_more"] != true {
                break;
            }
            ensure(!items.is_empty() && seen.len() < 100000, "MULTICA_PAGING")?;
        }
        page_items.sort();
        Ok(page_items.into_iter().map(|(_, id)| id).collect())
    }
    pub fn card(&self, cid: &str) -> Result<Value> {
        let id = cid.strip_prefix("mc_").ok_or("MULTICA_ID")?;
        valid_uuid(id)?;
        ensure(self.accepts(id), "PROJECT_CHANGED")?;
        let row = self.call(&["issue", "get", id])?;
        ensure(row["id"] == id && self.eligible(&row), "MULTICA_SCOPE")?;
        let items = array(&row["attachments"])?
            .iter()
            .filter(|x| x["comment_id"].is_null())
            .collect::<Vec<_>>();
        Ok(
            json!({"id":cid,"issue_id":id,"workspace_id":self.workspace,"creator_id":self.owner,"title":row["title"],
            "body":row["description"],"attachments":items,"status":row["status"],"chat":{"paneId":format!("multica:{id}"),"status":"idle"}}),
        )
    }
    pub fn download(&self, id: &str, max: usize) -> Result<Vec<u8>> {
        valid_uuid(id)?;
        let tmp = tempfile::tempdir().map_err(|_| "ATTACHMENT_UNAVAILABLE")?;
        self.run(
            &["attachment", "download", id, "--output-dir", "."],
            "",
            Some(tmp.path()),
            true,
        )?;
        let mut files = tmp
            .path()
            .read_dir()
            .map_err(|_| "ATTACHMENT_UNAVAILABLE")?;
        let path = files
            .next()
            .and_then(|r| r.ok())
            .ok_or("ATTACHMENT_UNAVAILABLE")?
            .path();
        ensure(files.next().is_none(), "ATTACHMENT_UNAVAILABLE")?;
        owned(&path, false)?;
        Ok(read_regular(&path, max, false)?)
    }
    pub fn update(&self, card: &Value, title: &str, status: Option<&str>) -> Result<Value> {
        let cid = text(&card["id"])?;
        if card["title"] == title && status.is_none_or(|s| card["status"] == s) {
            return Ok(card.clone());
        }
        let mut args = vec![
            "issue",
            "update",
            uuid(&card["issue_id"])?,
            "--no-start",
            "--title",
            title,
        ];
        if let Some(s) = status {
            args.extend(["--status", s]);
        }
        self.call(&args)?;
        let new = self.card(cid)?;
        ensure(
            new["title"] == title && status.is_none_or(|s| new["status"] == s),
            "MULTICA_SYNC",
        )?;
        Ok(new)
    }
    pub fn sync(&self, card: &Value, st: &Value) -> Result<Value> {
        let (title, column) = report::display(st, text(&st["title"])?)?;
        let status = match column {
            "doing" => "in_progress",
            "review" if st["state"] == "HUMAN" => "in_review",
            "review" => "blocked",
            _ if st["state"] == "CANCELLED" => "cancelled",
            _ => "done",
        };
        self.update(card, &title, Some(status))
    }
    pub fn finish(&self, cid: &str, msg: &str) -> Result<()> {
        if self.agent.is_some() {
            native::finish(
                &self.inbox,
                cid.strip_prefix("mc_").ok_or("MULTICA_ID")?,
                msg,
            )?;
        }
        Ok(())
    }
}
