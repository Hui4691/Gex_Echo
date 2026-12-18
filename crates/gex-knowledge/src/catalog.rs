use super::*;
use std::process::Command;

pub(crate) fn hash(data: &Value) -> Result<String> {
    gex_core::digest(data).map_err(|_| "INVALID_JSON")
}
static DATA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../gex_echo/skills/methods.json"))
        .expect("bundled method definitions")
});
static INDEX: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../gex_echo/skills/index.json"))
        .expect("bundled skill index")
});

fn grants(gate: u8, phase: &str) -> Result<Vec<&'static str>> {
    let (work, check) = match gate {
        1 => ("pm-scope", "pm-check-scope"),
        2 => ("pm-structure", "pm-check-structure"),
        3 => ("pm-interaction", "pm-check-interaction"),
        4 => ("pm-prd", "pm-check-prd"),
        _ => return Err("INVALID_SCOPE"),
    };
    Ok(match phase {
        "W" if gate == 4 => vec![work, "pm-diagram", "pm-delivery", "pm-handoff"],
        "W" => vec![work, "pm-handoff"],
        "R1" => vec!["pm-review-plan", check],
        "R2" => vec!["pm-review-replay", check],
        _ => return Err("INVALID_SCOPE"),
    })
}
fn legacy(id: &str) -> Result<&'static str> {
    macro_rules! files { ($($name:literal),*)=>{match id {
        $($name=>Ok(include_str!(concat!("../../../gex_echo/skills/",$name,"/SKILL.md")))),*,
        _=>Err("NOT_AVAILABLE")
    }}}
    files!(
        "pm-scope",
        "pm-structure",
        "pm-interaction",
        "pm-prd",
        "pm-handoff",
        "pm-diagram",
        "pm-delivery",
        "pm-check-scope",
        "pm-check-structure",
        "pm-check-interaction",
        "pm-check-prd",
        "pm-review-plan",
        "pm-review-replay"
    )
}
fn gate_method(gate: u8, phase: &str) -> Result<(&'static str, String)> {
    let row = &DATA["gates"][gate.to_string()];
    let title = row[0].as_str().ok_or("SKILL_INTEGRITY")?;
    let guidance = row[if phase == "W" { 1 } else { 2 }]
        .as_str()
        .ok_or("SKILL_INTEGRITY")?;
    let prompt = match phase {
        "W" => format!(
            r#"{guidance} changes 有决定时，顶层附 business_keys={{"D1":{{"object":"业务对象","meaning":"决定含义"}}}}，键与决定对应。"#
        ),
        "R1" => format!("独立拟定可证伪的检查计划，保留合理替代方案。{guidance}"),
        "R2" => format!("按冻结计划逐项核对实际证据。指出具体偏差、影响与复验条件。{guidance}"),
        _ => return Err("INVALID_SCOPE"),
    };
    let condition = if (gate, phase) == (1, "R2") {
        "仅发现额外风险需要升档时，"
    } else {
        ""
    };
    let risk = DATA["risk"]
        .as_str()
        .ok_or("SKILL_INTEGRITY")?
        .replace("%s", condition);
    Ok((title, format!("{title}｜{prompt}{risk}")))
}
pub fn guidance() -> &'static str {
    DATA["knowledge"].as_str().expect("bundled guidance")
}

pub struct Catalog {
    items: Vec<(Value, String)>,
    pub fingerprint: String,
}
impl Catalog {
    pub fn new(gate: u8, phase: &str, workflow: &str) -> Result<Self> {
        let names = grants(gate, phase)?;
        let mut items = vec![];
        let mut pins = vec![];
        let mut add = |id: &str, title: &str, body: String| {
            let pin = sha256(body.as_bytes());
            pins.push(json!([id, title, pin]));
            items.push((json!({"id":id,"title":title,"version":pin}), body));
        };
        match workflow {
            "v2" => {
                let (title, body) = gate_method(gate, phase)?;
                add(names[0], title, body);
            }
            "v1" => {
                for name in names {
                    let spec = &INDEX["entries"][name];
                    let body = legacy(name)?;
                    if INDEX["format"] != "pm-skills@1"
                        || spec["version"] != sha256(body.as_bytes())
                    {
                        return Err("SKILL_INTEGRITY");
                    }
                    add(
                        name,
                        spec["title"].as_str().ok_or("SKILL_INTEGRITY")?,
                        body.into(),
                    );
                }
            }
            _ => return Err("INVALID_WORKFLOW"),
        }
        let fingerprint = hash(&json!([
            format!("pm-skills@{}", &workflow[1..]),
            gate,
            phase,
            pins
        ]))?;
        Ok(Self { items, fingerprint })
    }
    pub fn list(&self) -> Vec<Value> {
        self.items.iter().map(|(row, _)| row.clone()).collect()
    }
    pub fn read(&self, id: &str, version: &str) -> Result<&str> {
        self.items
            .iter()
            .find(|(row, _)| row["id"] == id && row["version"] == version)
            .map(|(_, text)| text.as_str())
            .ok_or("NOT_AVAILABLE")
    }
}
pub fn policy_versions(workflow: &str) -> Result<Value> {
    let mut result = json!({});
    for gate in 1..=4 {
        for phase in ["W", "R1", "R2"] {
            result[format!("{gate}{phase}")] =
                json!(Catalog::new(gate, phase, workflow)?.fingerprint);
        }
    }
    Ok(result)
}
pub fn builtins() -> Result<Value> {
    let mut methods = json!({});
    for (key, row) in DATA["seeds"].as_object().ok_or("SKILL_INTEGRITY")? {
        for (role, i) in [("W", 3), ("R", 4)] {
            methods[format!("{role}/{key}")] =
                json!({"title":row[0],"trigger":row[1],"exclude":row[2],"detail":row[i]});
        }
    }
    Ok(methods)
}

// Git resolves the ref and the tree in a single invocation. Do not pull methods
// from the current checkout, a working tree, or inherited Git object overrides.
pub fn active() -> Result<Value> {
    let repo = home()?.join(".local/share/gex-echo-community/methods/active.git");
    check_path(&repo)?;
    if !repo.join("refs/heads/main").exists() && !repo.join("packed-refs").exists() {
        return Ok(json!({}));
    }
    let output = Command::new("git")
        .env_clear()
        .env(
            "PATH",
            std::env::var_os("PATH").ok_or("METHODS_UNAVAILABLE")?,
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .arg("--git-dir")
        .arg(repo)
        .args(["cat-file", "blob", "refs/heads/main:methods.json"])
        .output()
        .map_err(|_| "METHODS_UNAVAILABLE")?;
    if !output.status.success() || output.stdout.len() > 2 * 1024 * 1024 {
        return Err("METHODS_UNAVAILABLE");
    }
    decode(&output.stdout)
}
pub fn specialties(project: &str) -> Result<Value> {
    let records = active()?;
    if !records.is_object() {
        return Err("SKILL_INTEGRITY");
    }
    let mut methods = builtins()?;
    for scope in ["*", project] {
        if let Some(rows) = records.get(scope) {
            for (name, change) in rows.as_object().ok_or("SKILL_INTEGRITY")? {
                let method = change.get("method").ok_or("SKILL_INTEGRITY")?;
                if method.is_null() {
                    methods
                        .as_object_mut()
                        .ok_or("SKILL_INTEGRITY")?
                        .remove(name);
                } else if ["title", "trigger", "exclude", "detail"]
                    .iter()
                    .all(|k| method[k].is_string())
                    && (name.starts_with("W/") || name.starts_with("R/"))
                {
                    methods[name] = method.clone();
                } else {
                    return Err("SKILL_INTEGRITY");
                }
            }
        }
    }
    Ok(json!({"methods":methods,"version":hash(&methods)?}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_grants() {
        for v in ["v1", "v2"] {
            let check = Catalog::new(1, "R1", v).unwrap();
            let work = Catalog::new(1, "W", v).unwrap();
            let pin = &work.list()[0]["version"];
            assert_eq!(
                check.read("pm-scope", pin.as_str().unwrap()),
                Err("NOT_AVAILABLE")
            );
            assert_eq!(work.read("pm-scope", "old"), Err("NOT_AVAILABLE"));
            assert_eq!(policy_versions(v).unwrap().as_object().unwrap().len(), 12);
        }
    }
}
