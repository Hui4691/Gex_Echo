use super::*;
const LEGACY_SCOPE: &str = "board/generic";
pub struct Config {
    pub base: PathBuf,
    pub channels: Value,
    config: Value,
    projects: BTreeMap<String, Value>,
    pub routes: BTreeMap<String, String>,
}
impl Config {
    pub fn load(path: Option<PathBuf>) -> Result<Self> {
        let file = std::path::absolute(
            path.unwrap_or(home()?.join(".local/share/gex-echo-community/board/board.json")),
        )
        .map_err(|_| "BAD_CONFIG")?;
        let base = file.parent().ok_or("BAD_CONFIG")?.to_owned();
        owned(&base, true)?;
        owned(&file, false)?;
        let config = decode(&read_regular(&file, 1024 * 1024, false)?)?;
        let mut channels = json!({});
        if let Some(c) = config.get("channels") {
            ensure(
                config.get("id").is_none() && config.get("multica").is_none(),
                "MIXED_CONFIG",
            )?;
            channels = c.clone();
        } else {
            if let Some(v) = config.get("id") {
                channels["alma"] = json!({"id":v});
            }
            if let Some(v) = config.get("multica") {
                channels["multica"] = v.clone();
            }
        }
        let targets = map(&channels)?;
        ensure(
            !targets.is_empty()
                && targets
                    .iter()
                    .all(|(k, v)| matches!(k.as_str(), "alma" | "multica") && v.is_object()),
            "BAD_CHANNELS",
        )?;
        let mut projects = BTreeMap::new();
        let mut routes = BTreeMap::new();
        for p in array(&config["issue_projects"])? {
            let key = text(&p["key"])?;
            ensure(
                token(key)
                    && key.len() <= 64
                    && key != config["project"]["key"]
                    && !projects.contains_key(key),
                "DUPLICATE_PROJECT",
            )?;
            ensure(channels["multica"]["agent"].is_string(), "NATIVE_ONLY")?;
            let ids = array(&p["issues"])?;
            ensure(!ids.is_empty(), "BAD_PROJECT")?;
            for v in ids {
                ensure(
                    routes.insert(uuid(v)?.to_owned(), key.to_owned()).is_none(),
                    "DUPLICATE_ISSUE",
                )?;
            }
            projects.insert(key.to_owned(), p.clone());
        }
        Ok(Self {
            base,
            channels,
            config,
            projects,
            routes,
        })
    }
    pub fn project(&self, key: Option<&str>) -> Result<(Project, bool)> {
        let mut cfg = self.config.clone();
        let spec = if let Some(k) = key {
            self.projects.get(k).ok_or("UNKNOWN_PROJECT")?
        } else {
            &cfg["project"]
        };
        let legacy = spec.is_string();
        let declared = if legacy {
            text(spec)?
        } else {
            text(&spec["root"])?
        };
        let root = self
            .base
            .join(declared)
            .canonicalize()
            .map_err(|_| "BAD_PROJECT_ROOT")?;
        ensure(root.is_dir(), "BAD_PROJECT_ROOT")?;
        cfg["project"] = if legacy {
            json!({"name":root.file_name().and_then(|s|s.to_str()).ok_or("BAD_PROJECT_NAME")?,"key":"generic"})
        } else {
            spec.clone()
        };
        let project = Project::from_settings(&root, &cfg)?;
        Ok((project, legacy))
    }
    // Reports must not initialize a board, bind a driver or poll a channel.
    pub fn usage(&self, key: Option<&str>, task: &str) -> Result<Value> {
        use gex_storage::workflow::history::{History, history};
        let (project, legacy) = self.project(key)?;
        let scope = if legacy {
            LEGACY_SCOPE.to_owned()
        } else {
            project.scope()
        };
        let dir = key.map_or_else(|| self.base.clone(), |k| self.base.join("projects").join(k));
        owned(&dir, true)?;
        let db = dir.join("board.sqlite");
        owned(&db, false)?;
        for suffix in ["-wal", "-shm", "-journal"] {
            let path = dir.join(format!("board.sqlite{suffix}"));
            check_path(&path)?;
            if path.exists() {
                owned(&path, false)?;
            }
        }
        history(&db, &scope, History::Usage(task)).map_err(|e| e.code().into())
    }
    pub fn open(&self, key: Option<&str>, stop: Arc<AtomicBool>) -> Result<Board> {
        let (project, legacy) = self.project(key)?;
        let mut drivers = vec![];
        let mut names = vec![];
        let mut alma = Value::Null;
        if key.is_none()
            && let Some(spec) = self.channels.get("alma")
        {
            let id = text(&spec["id"])?;
            drivers.push(Driver::Alma(Alma::new(id, &project.root, stop.clone())?));
            names.push("alma");
            alma = json!(id);
        }
        if let Some(spec) = self.channels.get("multica") {
            ensure(
                legacy || key.is_some() || spec["profile"].is_string(),
                "MULTICA_PROFILE",
            )?;
            let mut driver = Multica::new(spec, self.base.join("inbox"), stop.clone())?;
            driver.routes = self.routes.clone();
            driver.project = key.map(str::to_string);
            drivers.push(Driver::Multica(Box::new(driver)));
            names.push("multica");
        }
        let (scope, binding) = if legacy {
            (
                LEGACY_SCOPE.to_owned(),
                digest(&json!([project.root, alma]))?,
            )
        } else {
            (
                project.scope(),
                digest(&json!([
                    project.root,
                    project.name,
                    project.output,
                    project.key,
                    names,
                    alma
                ]))?,
            )
        };
        let home = if let Some(k) = key {
            let dir = self.base.join("projects").join(k);
            directory(&dir, false)?;
            dir
        } else {
            self.base.clone()
        };
        prepare_db(&home)?;
        let flow = local::open_flow(&home, &scope, &binding)?;
        for d in &drivers {
            if let Driver::Multica(m) = d {
                flow.bind_multica(&m.source).map_err(|e| e.code())?;
                for row in flow.board_rows().map_err(|e| e.code())? {
                    if let Some(id) = text(&row["card"])?.strip_prefix("mc_") {
                        ensure(m.accepts(id), "PROJECT_CHANGED")?;
                    }
                }
            }
        }
        Ok(Board {
            home,
            project,
            scope,
            flow,
            drivers,
            stop,
        })
    }
    pub fn boards(&self, stop: Arc<AtomicBool>) -> Result<Vec<Board>> {
        let mut boards = vec![self.open(None, stop.clone())?];
        for k in self.projects.keys() {
            boards.push(self.open(Some(k), stop.clone())?);
        }
        Ok(boards)
    }
}
