use super::*;
use serde_json::json;

pub struct Project {
    pub root: PathBuf,
    pub name: String,
    pub key: String,
    pub workflow: String,
    pub reviews: u8,
    pub output: PathBuf,
}
impl Project {
    pub fn scope(&self) -> String {
        format!("project/{}", self.key)
    }
    fn from_config(root: &Path, cfg: &Value) -> Result<Self> {
        if cfg["channels"] != json!({"local":{}})
            || cfg.get("id").is_some()
            || cfg.get("multica").is_some()
        {
            return Err("LOCAL_ONLY");
        }
        Self::from_settings(root, cfg)
    }

    pub fn from_settings(root: &Path, cfg: &Value) -> Result<Self> {
        let p = &cfg["project"];
        let name = p["name"].as_str().ok_or("BAD_PROJECT_NAME")?;
        if name.trim().is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control)
        {
            return Err("BAD_PROJECT_NAME");
        }
        let key = p["key"].as_str().ok_or("BAD_PROJECT_KEY")?;
        if !(1..=64).contains(&key.len())
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err("BAD_PROJECT_KEY");
        }
        let output = p
            .get("output")
            .map_or(Some("deliveries"), Value::as_str)
            .map(Path::new)
            .ok_or("BAD_OUTPUT")?;
        if output.is_absolute()
            || output
                .components()
                .any(|c| c == Component::ParentDir || c.as_os_str() == ".gex")
            || root.join(output) == root
        {
            return Err("BAD_OUTPUT");
        }
        let output = root.join(output);
        check_path(&output).map_err(|_| "BAD_OUTPUT")?;
        let workflow = cfg
            .get("workflow")
            .map_or(Some("v1"), Value::as_str)
            .ok_or("BAD_WORKFLOW")?;
        let reviews = cfg
            .get("review_count")
            .map_or(Some(4), Value::as_u64)
            .ok_or("BAD_PATH")?;
        if !matches!(reviews, 1 | 2 | 4) || !matches!(workflow, "v1" | "v2") {
            return Err("BAD_WORKFLOW");
        }
        if workflow == "v1" && reviews != 4 {
            return Err("V2_REQUIRED");
        }
        Ok(Self {
            root: root.into(),
            name: name.into(),
            key: key.into(),
            output,
            workflow: workflow.into(),
            reviews: reviews as u8,
        })
    }

    pub fn load(root: &Path) -> Result<Self> {
        let cfg = root.join(".gex/project.json");
        check_path(&cfg)?;
        if !cfg.exists() {
            return Err("RUN_GEX_INIT_FIRST");
        }
        let obj = decode(&read_regular(&cfg, 65536, false)?)?;
        let declared = obj["project"]["root"].as_str().ok_or("BAD_PROJECT_ROOT")?;
        #[cfg(windows)]
        let canonical_root = root.canonicalize().map_err(|_| "BAD_PROJECT_ROOT")?;
        #[cfg(windows)]
        let root = canonical_root.as_path();
        if root
            .join(".gex")
            .join(declared)
            .canonicalize()
            .map_err(|_| "BAD_PROJECT_ROOT")?
            != root
        {
            return Err("WRONG_PROJECT");
        }
        Self::from_config(root, &obj)
    }

    pub fn init(
        root: &Path,
        name: Option<&str>,
        workflow: &str,
        reviews: u8,
        output: &str,
    ) -> Result<PathBuf> {
        let dir = root.join(".gex");
        if dir.symlink_metadata().is_ok() {
            return Err("ALREADY_INITIALIZED");
        }
        let name = name
            .filter(|v| !v.is_empty())
            .or_else(|| root.file_name()?.to_str())
            .ok_or("BAD_PROJECT_NAME")?;
        let mut raw = [0u8; 16];
        getrandom::fill(&mut raw).map_err(|_| "NO_ENTROPY")?;
        let key: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let mut cfg = json!({"project":{"root":"..","name":name,"key":key,"output":output},
            "channels":{"local":{}},"workflow":workflow,"review_count":reviews});
        Self::from_config(root, &cfg)?;
        if workflow == "v1" {
            let obj = cfg.as_object_mut().ok_or("BAD_PROJECT")?;
            obj.remove("workflow");
            obj.remove("review_count");
        }
        let bytes = format!("{cfg:#}\n");
        directory(root, false)?;
        directory(&dir, true)?;
        create_once(&dir.join(".gitignore"), b"*\n")?;
        let path = dir.join("project.json");
        create_once(&path, bytes.as_bytes())?;
        Ok(path)
    }
}
