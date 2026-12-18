use super::*;

#[derive(Default)]
struct Scan {
    frameworks: BTreeSet<String>,
    ui: BTreeSet<String>,
    backend: BTreeSet<String>,
    tokens: Vec<String>,
    roots: Vec<String>,
    docs: Vec<String>,
    visited: usize,
}
impl Scan {
    fn walk(&mut self, root: &Path, dir: &Path, depth: usize) -> Result<()> {
        let rel = relative(root, dir)?;
        if matches!(rel.as_str(), "components" | "views" | "pages")
            || ["src/views", "src/pages", "src/components"]
                .iter()
                .any(|s| rel.ends_with(s))
        {
            self.roots.push(rel);
        }
        let files = entries(dir)?;
        for path in files.iter().filter(|p| p.is_file()) {
            self.visited += 1;
            if self.visited > 600 {
                return Ok(());
            }
            let name = filename(path)?;
            if depth <= 3 && name == "package.json" {
                if let Ok(data) = bytes(path).and_then(|b| decode(utf8(&b)?.as_bytes())) {
                    for (kind, set) in [("frontend", &mut self.frameworks), ("ui", &mut self.ui)] {
                        for (key, v) in map(&RULES[kind])? {
                            if ["dependencies", "devDependencies"]
                                .iter()
                                .any(|field| data[*field].get(key).is_some())
                            {
                                set.insert(string(v)?.into());
                            }
                        }
                    }
                }
            } else if depth <= 3
                && let Some(stack) = RULES["backend"][name].as_str()
            {
                self.backend.insert(stack.into());
            }
            if PATTERNS["TOKEN_FILE_RE"].is_match(name) && self.tokens.len() < 8 {
                self.tokens.push(relative(root, path)?);
            }
            if depth <= 2
                && self.docs.len() < 15
                && (name.to_lowercase().ends_with(".md") || name.to_lowercase().ends_with(".mdx"))
            {
                self.docs.push(relative(root, path)?);
            }
        }
        if depth < 4 {
            for path in files.iter().filter(|p| p.is_dir()) {
                if self.visited > 600 {
                    break;
                }
                let name = filename(path)?;
                if !name.starts_with('.') && !array(&RULES["skip"])?.iter().any(|v| v == name) {
                    self.walk(root, path, depth + 1)?;
                }
            }
        }
        Ok(())
    }
    fn inspect(root: &Path) -> Result<(Value, Value)> {
        let mut s = Self::default();
        s.walk(root, root, 0)?;
        let stack = s
            .frameworks
            .iter()
            .chain(&s.ui)
            .cloned()
            .collect::<Vec<_>>()
            .join(" + ");
        let frontend = !stack.is_empty() || !s.roots.is_empty();
        let tier = match (frontend || !s.backend.is_empty(), !s.docs.is_empty()) {
            (true, true) => "source_and_docs",
            (true, false) => "source_only",
            (false, true) => "docs_only",
            _ => "zero_material",
        };
        let mut plugin = Value::Null;
        if frontend || !s.tokens.is_empty() {
            let label = if stack.is_empty() {
                "本地前端工程"
            } else {
                &stack
            };
            plugin = json!({"summary":format!("{label}，结合项目专属令牌与组件源码输出原型"),"skills":[],
                "assets":{"plugin-spec":"UI插件说明.md"},"source_roots":s.roots.iter().take(4).collect::<Vec<_>>()});
            if let Some(token) = s.tokens.first() {
                plugin["assets"]["design-tokens"] = json!(token);
            }
        }
        s.roots.truncate(6);
        let detected = json!({"tier":tier,"frameworks":s.frameworks,"ui_libraries":s.ui,"backend_stacks":s.backend,
            "token_files":s.tokens,"source_roots":s.roots,"doc_entrypoints":s.docs,"existing_project_card":root.join(CARD).is_file()});
        Ok((detected, plugin))
    }
}

fn key(name: &str) -> Result<String> {
    let name = name.trim();
    piece(name)?;
    check(name.chars().count() <= 64, BAD)?;
    Ok(name.to_owned())
}
fn normalize(raw: &Value) -> Result<Value> {
    if raw.is_null() || map(raw)?.is_empty() {
        return Ok(raw.clone());
    }
    check(
        map(raw)?.keys().all(|key| {
            matches!(
                key.as_str(),
                "summary" | "skills" | "source_roots" | "assets"
            )
        }),
        "BAD_PLUGIN",
    )?;
    let mut assets = json!({});
    let mut skills = vec![];
    let mut roots = vec![];
    if let Some(values) = raw.get("assets") {
        for (name, path) in map(values)? {
            check(!name.trim().is_empty(), "BAD_PLUGIN")?;
            assets[name.trim()] = json!(id(string(path)?)?);
        }
    }
    for name in array(&raw["skills"])? {
        let name = string(name)?.trim();
        if !name.is_empty() {
            skills.push(key(name)?);
        }
    }
    for path in array(&raw["source_roots"])? {
        roots.push(id(string(path)?)?);
    }
    Ok(
        json!({"summary":raw["summary"].as_str().unwrap_or("").trim(),"skills":skills,"assets":assets,"source_roots":roots}),
    )
}
fn portable(base: &Path, root: &Path) -> Result<String> {
    for (levels, p) in base.ancestors().enumerate() {
        if let Ok(rel) = root.strip_prefix(p) {
            let mut buf = PathBuf::new();
            for _ in 0..levels {
                buf.push("..");
            }
            buf.push(rel);
            return Ok(buf.to_str().ok_or(PATH)?.replace('\\', "/"));
        }
    }
    Ok(root.to_str().ok_or(PATH)?.replace('\\', "/"))
}

type Update = (PathBuf, Option<Vec<u8>>, String);

// The registry is published last. Restore only files whose bytes still match this attempt.
fn publish(batch: &[Update]) -> Result<()> {
    for (path, prior, _) in batch {
        if prior.is_some() {
            gex_platform::local::owned(path, false)?;
        }
    }
    for (i, (path, prior, body)) in batch.iter().enumerate() {
        if let Err(err) = write(path, prior.as_deref(), body.as_bytes()) {
            if old(path)? != *prior {
                return Err("CHECK_REGISTRATION_RECOVERY");
            }
            for (changed, original, ours) in batch[..i].iter().rev() {
                if let Some(raw) = original {
                    replace_owned(changed, ours.as_bytes(), raw)
                        .map_err(|_| "CHECK_REGISTRATION_RECOVERY")?;
                } else {
                    check(
                        bytes(changed)? == ours.as_bytes(),
                        "CHECK_REGISTRATION_RECOVERY",
                    )?;
                    fs::remove_file(changed).map_err(|_| "CHECK_REGISTRATION_RECOVERY")?;
                }
            }
            return Err(err);
        }
    }
    Ok(())
}

impl Projects {
    pub(super) fn init(&self, args: &Value) -> Result<Value> {
        let commit = args["commit"] == true;
        let overwrite = args["overwrite_existing"] == true;
        let _lock = if commit {
            Some(self.lock("workspaces")?)
        } else {
            None
        };
        let path = self.here.join("workspaces.json");
        let prior = old(&path)?;
        let mut cfg = self.config()?;
        let req = key(string(&args["project"])?)?;
        let mut canonical = req.clone();
        let mut previous = Value::Null;
        let mut aliases = vec![];
        for name in array(&args["aliases"])? {
            if !string(name)?.trim().is_empty() {
                aliases.push(key(string(name)?)?);
            }
        }
        for (k, spec) in map(&cfg["projects"])? {
            if k.to_lowercase() == req.to_lowercase() {
                previous = spec.clone();
                canonical = k.clone();
                continue;
            }
            let mut names = BTreeSet::from([k.to_lowercase()]);
            for name in array(&spec["aliases"])? {
                names.insert(string(name)?.to_lowercase());
            }
            check(
                !names.contains(&req.to_lowercase())
                    && !aliases.iter().any(|a| names.contains(&a.to_lowercase())),
                "ALIAS_CONFLICT",
            )?;
        }
        let exists = !previous.is_null();
        let mut root = string(&args["root"])?.trim();
        if root.is_empty() {
            root = previous["root"].as_str().ok_or("PROJECT_ROOT_REQUIRED")?;
        }
        let root = registered(&self.here, root)?;
        check(
            root.parent().is_some() && !root.starts_with(&self.root),
            PATH,
        )?;
        let stored = portable(&self.here, &root)?;
        let demands = if exists && !overwrite && args["demands"] == "需求文档" {
            string(&previous["demands"])?
        } else {
            string(&args["demands"])?
        };
        let rel = id(demands)?;
        let dir = scoped(&root, &rel)?;
        let card = string(&args["project_card_markdown"])?;
        let help = string(&args["ui_plugin_markdown"])?;
        check(card.len() <= MAX && help.len() <= MAX, "BAD_MARKDOWN")?;
        let mut plugin = normalize(&args["ui_plugin"])?;
        let template = self.root.join("templates/项目认知卡.template.md");
        if !commit {
            let (detected, suggested) = Scan::inspect(&root)?;
            return Ok(
                json!({"committed":false,"already_registered":exists,"project":canonical,
                "resolved_root":root,"registry_root":stored,"demands":rel,"demands_dir":dir,"root_exists":root.is_dir(),
                "detected":detected,"suggested_ui_plugin":suggested,
                "templates":{"project_card":doc(&template)?,"ui_plugin":doc(&self.root.join("templates/项目UI插件.template.md"))?},
                "next":"请结合 read_skill('project-onboarding') 按 detected.tier 整理《项目认知卡》与可选《项目UI插件》草稿，展示给用户确认后，传入 commit=True（更新已有项目时加传 overwrite_existing=True）正式落盘。"}),
            );
        }
        check(!exists || overwrite, "ALREADY_REGISTERED")?;
        let target = root.join(CARD);
        let base = old(&target)?;
        let mut batch = vec![];
        if !card.trim().is_empty() {
            check(base.is_none() || overwrite, "CARD_EXISTS")?;
            batch.push((target.clone(), base, card.to_owned()));
        } else if base.is_none() {
            batch.push((
                target.clone(),
                None,
                contents(&template)?.replace("〈项目名称〉", &canonical),
            ));
        }
        if !help.trim().is_empty() {
            if plugin.is_null() || plugin == json!({}) {
                plugin = json!({"summary":"","skills":[],"assets":{},"source_roots":[]});
            }
            if plugin["assets"].get("plugin-spec").is_none() {
                plugin["assets"]["plugin-spec"] = json!("UI插件说明.md");
            }
            let p = scoped(&root, string(&plugin["assets"]["plugin-spec"])?)?;
            check(
                p != target && p.extension().is_some_and(|ext| ext == "md"),
                PATH,
            )?;
            let old = old(&p)?;
            check(old.is_none() || overwrite, "PLUGIN_EXISTS")?;
            batch.push((p, old, help.into()));
        }
        let mut spec = json!({"root":stored,"demands":rel,"aliases":if args["aliases"].is_null(){default(&previous,"aliases",json!([]))}else{json!(aliases)}});
        if plugin.is_null() {
            plugin = previous["ui_plugin"].clone();
        }
        if !plugin.is_null() && plugin != json!({}) {
            spec["ui_plugin"] = plugin;
        }
        cfg["projects"][&canonical] = spec.clone();
        let written: Vec<_> = batch.iter().map(|(p, _, _)| p.clone()).collect();
        batch.push((path, prior, format!("{cfg:#}\n")));
        directory(&dir, false)?;
        publish(&batch)?;
        Ok(
            json!({"committed":true,"project":canonical,"root":root,"demands_dir":dir,"project_card":target,
          "ui_plugin_configured":spec.get("ui_plugin").is_some(),"written_files":written,
          "next":format!("项目「{canonical}」已登记并热生效，可直接调用 open_work('{canonical}', '<需求名>') 开展需求工作。")}),
        )
    }
}
