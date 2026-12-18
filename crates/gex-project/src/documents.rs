use super::*;

fn collect(
    base: &Path,
    root: &Path,
    checkpoint: bool,
    items: &mut BTreeMap<String, PathBuf>,
) -> Result<()> {
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for path in entries(&dir)? {
            if path.is_dir() {
                stack.push(path);
            } else if checkpoint && filename(&path)? == CHECKPOINT {
                let key = relative(base, &dir)?;
                items.insert(if key.is_empty() { ".".to_string() } else { key }, path);
            } else if !checkpoint && path.extension().is_some_and(|e| e == "md") {
                items.insert(relative(base, &path)?, path);
            }
        }
    }
    Ok(())
}
fn title(p: &Path) -> Result<String> {
    Ok(contents(p)?
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(1200)
        .collect::<String>()
        .trim()
        .trim_start_matches(['#', ' '])
        .trim()
        .to_owned())
}
fn checkpoints(base: &Path) -> Result<BTreeMap<String, String>> {
    check(base.is_dir(), "NO_DEMANDS_DIRECTORY")?;
    let mut paths = BTreeMap::new();
    collect(base, base, true, &mut paths)?;
    paths
        .into_iter()
        .map(|(name, p)| {
            let heading = title(&p)?;
            let value = heading
                .strip_prefix("进度与决策")
                .unwrap_or(&heading)
                .trim_start_matches([' ', '·', '—', '-', '：', ':']);
            Ok((name, value.to_owned()))
        })
        .collect()
}
fn plugin_data(entry: &Entry) -> Result<Value> {
    let spec = &entry.spec["ui_plugin"];
    if spec.is_null() || map(spec)?.is_empty() {
        return Ok(Value::Null);
    }
    let mut assets = json!({});
    if let Some(paths) = spec.get("assets") {
        for (key, path) in map(paths)? {
            let target = scoped(&entry.root, string(path)?)?;
            if target.is_file() {
                assets[key] = json!(target);
            }
        }
    }
    let mut roots = vec![];
    for item in array(&spec["source_roots"])? {
        let dir = scoped(&entry.root, string(item)?)?;
        if dir.is_dir() {
            roots.push(dir);
        }
    }
    Ok(
        json!({"summary":default(spec,"summary",json!("")),"skills":default(spec,"skills",json!([])),
        "assets":assets,"source_roots":roots}),
    )
}

impl Projects {
    fn skills(&self, cfg: &Value, spec: Option<&Value>) -> Result<Vec<(String, PathBuf)>> {
        let standard = registered(&self.here, string(&cfg["workflow_skills"])?)?;
        let mut paths = vec![];
        for dir in entries(&standard)? {
            if !dir.is_dir() {
                continue;
            }
            let file = dir.join("SKILL.md");
            check_path(&file)?;
            if file.is_file() {
                paths.push((filename(&dir)?.to_string(), file));
            }
        }
        let library = registered(&self.here, string(&cfg["magpie_skills"])?)?;
        let mut names = array(cfg.get("global_skills").unwrap_or(&cfg["library_names"]))?.to_vec();
        if let Some(spec) = spec {
            names.extend_from_slice(array(&spec["ui_plugin"]["skills"])?);
        }
        for item in names {
            let name = string(&item)?;
            let file = scoped(&library, name)?.join("SKILL.md");
            check_path(&file)?;
            if file.is_file() && !paths.iter().any(|(k, _)| k == name) {
                paths.push((name.to_owned(), file));
            }
        }
        Ok(paths)
    }
    pub(super) fn skill(&self, args: &Value) -> Result<Value> {
        let cfg = self.config()?;
        let project = string(&args["project"])?.trim();
        let entry = if project.is_empty() {
            None
        } else {
            Some(self.project(&cfg, project)?)
        };
        let path = self
            .skills(&cfg, entry.as_ref().map(|e| &e.spec))?
            .into_iter()
            .find(|(key, _)| args["name"] == *key)
            .ok_or("UNKNOWN_SKILL")?
            .1;
        let root = path.parent().ok_or(PATH)?;
        let mut refs = BTreeMap::new();
        collect(root, &root.join("references"), false, &mut refs)?;
        let key = string(&args["reference"])?;
        if let Some(batch) = args.get("references") {
            let names = array(batch)?;
            if !names.is_empty() {
                check(
                    self.workflow_v2 && key.is_empty() && names.len() <= 8,
                    "BAD_REQUEST",
                )?;
                let mut documents = BTreeMap::new();
                let mut bytes = 0;
                for name in names {
                    let id = string(name)?;
                    check(!documents.contains_key(id), "DUPLICATE_REFERENCE")?;
                    let body = contents(refs.get(id).ok_or("UNKNOWN_REFERENCE")?)?;
                    bytes += body.len();
                    check(bytes <= MAX, "REFERENCE_BUDGET")?;
                    documents.insert(id, body);
                }
                return Ok(json!({"documents":documents}));
            }
        }
        let mut result = doc(if key.is_empty() {
            &path
        } else {
            refs.get(key).ok_or("UNKNOWN_REFERENCE")?
        })?;
        result["references"] = json!(refs.keys().collect::<Vec<_>>());
        Ok(result)
    }
    fn standards(&self) -> Result<Value> {
        let mut items = json!({});
        for path in entries(&self.root.join("standards"))? {
            let name = filename(&path)?;
            if path.is_file()
                && !name.eq_ignore_ascii_case("readme.md")
                && let Some(stem) = name.strip_suffix(".md")
            {
                items[stem] = json!(title(&path)?);
            }
        }
        Ok(items)
    }
    pub(super) fn standard(&self, args: &Value) -> Result<Value> {
        let items = self.standards()?;
        let name = string(&args["name"])?.trim();
        if name.is_empty() {
            return Ok(json!({"standards":items}));
        }
        let key = Path::new(name)
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(PATH)?;
        check(items.get(key).is_some(), "UNKNOWN_STANDARD")?;
        let mut result = doc(&self.root.join("standards").join(format!("{key}.md")))?;
        result["name"] = json!(key);
        result["title"] = items[key].clone();
        Ok(result)
    }
    pub(super) fn plugin(&self, args: &Value) -> Result<Value> {
        let entry = self.project(&self.config()?, string(&args["project"])?)?;
        let spec = plugin_data(&entry)?;
        if spec.is_null() {
            return Ok(json!({"project":entry.key,"configured":false,
                "fallback":"该项目尚未挂载专属 UI 插件，请按 read_standard 的泛用 UI/UE 思路生成干净中性的交互原型。",
                "template":doc(&self.root.join("templates/项目UI插件.template.md"))?}));
        }
        let name = string(&args["asset"])?.trim();
        if !name.is_empty() {
            let path = spec["assets"][name].as_str().ok_or("UNKNOWN_ASSET")?;
            let mut result = doc(Path::new(path))?;
            result["project"] = json!(entry.key);
            result["asset"] = json!(name);
            return Ok(result);
        }
        let mut result = json!({"project":entry.key,"configured":true,"summary":spec["summary"],"skills":spec["skills"],
            "available_assets":spec["assets"],"source_roots":spec["source_roots"]});
        if let Some(path) = spec["assets"]["plugin-spec"].as_str() {
            result["plugin_spec"] = doc(Path::new(path))?;
        }
        Ok(result)
    }

    pub(super) fn open_work(&self, args: &Value) -> Result<Value> {
        let cfg = self.config()?;
        let project = string(&args["project"])?.trim();
        if project.is_empty() {
            return Ok(
                json!({"projects":map(&cfg["projects"])?.keys().collect::<Vec<_>>(),
                "next":"已有项目请传入项目名和需求名调用 open_work；接入新项目请先调用 read_skill('project-onboarding') 与 init_project(commit=False)。"}),
            );
        }
        let entry = self.project(&cfg, project)?;
        let known = checkpoints(&entry.demands)?;
        let card = entry.root.join(CARD);
        let mut plugin = plugin_data(&entry)?;
        if plugin.is_null() {
            plugin = json!({"summary":"未配置项目 UI 插件，原型阶段默认采用泛用中性 B 端样式（后续可随时通过 init_project 懒挂载 ui_plugin）。",
                "template":self.root.join("templates/项目UI插件.template.md")});
        } else {
            plugin["assets"] = json!(map(&plugin["assets"])?.keys().collect::<Vec<_>>());
        }
        let core = self.root.join("core");
        let mut result = json!({"project":entry.key,"core":[doc(&core.join("主控工作模式规范.md"))?,doc(&core.join("产品分析框架.md"))?],
            "project_card":null,"ui_plugin":plugin,"available_skills":self.skills(&cfg,Some(&entry.spec))?.into_iter().map(|(k,_)|k).collect::<Vec<_>>(),
            "available_standards":self.standards()?});
        if card.is_file() {
            result["project_card"] = doc(&card)?;
        } else {
            result["project_card_template"] =
                doc(&self.root.join("templates/项目认知卡.template.md"))?;
        }
        let task = string(&args["task"])?.trim();
        if task.is_empty() {
            result["tasks"] = json!(known);
            return Ok(result);
        }
        let query = id(task)?;
        let q = query.to_lowercase();
        let mut exact = vec![];
        let mut matches = vec![];
        for (k, title) in &known {
            if k.to_lowercase() == q || title.to_lowercase() == q {
                exact.push(k);
            }
            if format!("{k} {title}").to_lowercase().contains(&q) {
                matches.push(k);
            }
        }
        if !exact.is_empty() {
            matches = exact;
        }
        if matches.len() > 1 {
            result["choose_task"] = json!(matches);
            return Ok(result);
        }
        let key = matches.first().copied().unwrap_or(&query);
        let path = entry.demands.join(key).join(CHECKPOINT);
        let data = old(&path)?;
        let raw = data.as_deref().map(utf8).transpose()?;
        let state = raw.map(gate::parse).transpose()?.unwrap_or_default();
        result["task"] = json!({"id":key,"path":path,"revision":rev(data.as_deref()),"checkpoint":raw,
            "workflow_gate":gate::workflow(&state,self.workflow_v2)?});
        if data.is_none() {
            result["new_task_template"] = doc(&self.root.join("templates/进度与决策.template.md"))?;
            result["existing_tasks"] = json!(known);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod skill_tests {
    use super::*;
    #[test]
    fn registered_only_and_bounded_batch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for dir in ["mcp", "skills", "library/only/references", "project"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join("mcp/workflow-v2.json"), r#"{"workflow":"v2"}"#).unwrap();
        let cfg = json!({"workflow_skills":"../skills","magpie_skills":"../library","global_skills":[],
            "projects":{"A":{"root":"../project","demands":"work","ui_plugin":{"skills":["only"]}},"B":{"root":"../project","demands":"work","ui_plugin":{"skills":[]}}}});
        fs::write(root.join("mcp/workspaces.json"), cfg.to_string()).unwrap();
        for file in ["SKILL.md", "references/a.md", "references/b.md"] {
            fs::write(root.join("library/only").join(file), file).unwrap();
        }
        let app = Projects::open(root).unwrap();
        let mut args = json!({"name":"only","project":"","reference":"","references":["references/a.md","references/b.md"]});
        for p in ["", "B"] {
            args["project"] = json!(p);
            assert_eq!(app.skill(&args).unwrap_err(), "UNKNOWN_SKILL");
        }
        args["project"] = json!("A");
        assert_eq!(
            app.skill(&args).unwrap()["documents"]
                .as_object()
                .unwrap()
                .len(),
            2
        );
        for list in [
            json!(["../SKILL.md"]),
            json!(["references/a.md", "references/a.md"]),
            json!(vec!["a"; 9]),
        ] {
            args["references"] = list;
            assert!(app.skill(&args).is_err());
        }
    }
}
