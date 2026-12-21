//! Exercise a real immutable store under a disposable owner home.
#![cfg(unix)]
use gex_knowledge::{catalog::Catalog, disclosure::Scope, library};
use gex_platform::create_once;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn scope(lib: &Value, gate: u8, phase: &str) -> Scope {
    scope_with(lib, gate, phase, Value::Null)
}
fn scope_with(lib: &Value, gate: u8, phase: &str, prior: Value) -> Scope {
    let cat = Catalog::new(gate, phase, "v2").unwrap();
    let dir = cat.list();
    let methods: Vec<_> = dir
        .iter()
        .map(|v| {
            cat.read(v["id"].as_str().unwrap(), v["version"].as_str().unwrap())
                .unwrap()
        })
        .collect();
    Scope::new(&json!({"workflow":"v2","scoped_reads":true,"gate":gate,"phase":phase,"scope":"test","required":"task","contract":"contract","entries":{"row1":"Booking"},
        "clarifications":[],"effective_decisions":{},"prior_rules":[],"media":[],"references":{},"skill_directory":dir,"methods":methods,"library":lib,"prior_excerpts":prior})).unwrap()
}
fn snapshot(root: &Path) -> Value {
    library::snapshot(root, "test", &[], false, None).unwrap()
}
#[test]
fn frozen_research() {
    const GUARD: &str = "GEX_RESEARCH_TEST_CHILD";
    if std::env::var_os(GUARD).is_none() {
        let home = std::env::temp_dir().join(format!("gex-lookup-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "frozen_research"])
            .env_clear()
            .env("HOME", &home)
            .env(GUARD, "1")
            .status()
            .unwrap();
        fs::remove_dir_all(home).unwrap();
        assert!(status.success());
        return;
    }
    let root = std::env::home_dir().unwrap().join("project");
    let index = root.join(".gex/knowledge.json");
    create_once(&index,json!({"entries":[
        {"id":"Q1","type":"implementation","path":"topic.md","source":"RepoWiki","purpose":"booking wiki","roles":["W"],"gates":[1]},
        {"id":"fact","type":"fact","source":"manual","summary":"brief","detail":"details","evidence":"proof"}
    ]}).to_string().as_bytes()).unwrap();
    create_once(&root.join("topic.md"), b"Booking wiki file://app.ts").unwrap();
    let code = root.join("app.ts");
    create_once(&code, b"// booking\nfunction book() {}").unwrap();
    create_once(&root.join("other.ts"), b"unknown booking").unwrap();
    let search = json!({"verdict":"SEARCH","purpose":"where","kind":"all","queries":["booking"]});
    assert_eq!(
        scope(&snapshot(&root), 1, "W").expand(&search),
        Err("NOT_AVAILABLE")
    );
    let policy = root.join(".gex/research.json");
    create_once(
        &policy,
        br#"{"wiki":["Q1"],"code":["app.ts"],"skills":false}"#,
    )
    .unwrap();
    let lib = snapshot(&root);
    fs::write(&code, b"changed").unwrap();
    assert_ne!(lib["version"], snapshot(&root)["version"]);
    let mut w = scope(&lib, 1, "W");
    assert!(!w.render().to_string().contains("app.ts"));
    assert!(
        w.render()["directory"]
            .to_string()
            .contains("special-access")
    );
    assert!(
        w.expand(&json!({"verdict":"SEARCH","kind":"all","queries":["booking"]}))
            .is_err()
    );
    assert_eq!(w.usage()["round"], 1);
    w.expand(&search).unwrap();
    let hits = &w.render()["investigation"];
    assert_eq!(hits.as_array().unwrap().len(), 2);
    assert_eq!(hits[0]["linked_code"]["C1"], "app.ts");
    let open =
        json!({"verdict":"OPEN","items":[{"id":"C1","start":2,"end":3}],"purpose":"confirm"});
    let old = w.render().clone();
    let mut bad = open.clone();
    bad["items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"../other.ts","start":1,"end":2}));
    assert_eq!(w.expand(&bad), Err("NOT_AVAILABLE"));
    assert_eq!(w.render(), &old);
    w.expand(&open).unwrap();
    assert_eq!(w.render()["investigation"][2]["text"], "function book() {}");
    let pin = w.usage()["reads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["action"] == "OPEN")
        .unwrap()["hash"]
        .clone();
    let prior = json!([{"gate":1,"id":"C1","start":2,"end":2,"hash":pin},{"gate":1,"id":"Q1","start":1,"end":1,"hash":"stale"}]);
    let carried = scope_with(&lib, 2, "W", prior);
    assert_eq!(
        carried.render()["investigation"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        carried.render()["investigation"][0]["text"],
        "function book() {}"
    );
    assert!(
        carried.usage()["reads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["action"] == "REUSE")
    );
    let id = w.render()["directory"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["title"].as_str().unwrap().contains("brief"))
        .unwrap()["id"]
        .clone();
    w.expand(&json!({"verdict":"READ","full":true,"ids":[id]}))
        .unwrap();
    assert_eq!(w.render()["knowledge"][2]["text"], "proof");
    w.expand(&open).unwrap();
    w.expand(&open).unwrap();
    assert_eq!(w.render()["investigation"].as_array().unwrap().len(), 3);
    assert_eq!(w.expand(&search), Err("DISCLOSURE_BUDGET"));
    for (gate, role) in [(1, "R1"), (2, "W"), (3, "W"), (4, "R1")] {
        let mut s = scope(&lib, gate, role);
        s.expand(&search).unwrap();
        assert_eq!(s.render()["investigation"].as_array().unwrap().len(), 1);
        assert_eq!(s.render()["investigation"][0]["id"], "C1");
    }
    let file = std::env::home_dir()
        .unwrap()
        .join(".local/share/gex-echo-community/research")
        .join(lib["research"]["sha256"].as_str().unwrap());
    fs::write(file, b"modified").unwrap();
    assert_eq!(
        scope(&lib, 1, "W").expand(&search),
        Err("RESEARCH_SNAPSHOT_UNAVAILABLE")
    );
    fs::remove_file(&code).unwrap();
    std::os::unix::fs::symlink(root.join("other.ts"), &code).unwrap();
    assert_eq!(
        library::snapshot(&root, "test", &[], false, None),
        Err("UNSAFE_PATH")
    );
}

#[test]
fn v2_project_index_is_frozen_in_library_version() {
    let home = std::env::temp_dir().join(format!("gex-v2-home-{}", std::process::id()));
    let root = home.join("project");
    let knowledge = home.join("knowledge").join("projects").join("Demo");
    fs::create_dir_all(root.join(".gex")).unwrap();
    fs::create_dir_all(&knowledge).unwrap();
    fs::write(
        root.join(".gex/project.json"),
        r#"{"project":{"name":"Demo"}}"#,
    )
    .unwrap();
    let index = knowledge.join("index.json");
    fs::write(
        &index,
        r#"{"project":"Demo","entries":[{"id":"F1","type":"fact","source":"manual","summary":"stable fact"}]}"#,
    )
    .unwrap();
    let previous = std::env::var_os("GEX_ECHO_KNOWLEDGE_ROOT");
    unsafe {
        std::env::set_var("GEX_ECHO_KNOWLEDGE_ROOT", home.join("knowledge"));
    }
    let first = library::snapshot(&root, "project/demo-key", &[], false, None).unwrap();
    assert_eq!(
        first["knowledge_source"]["scheme"],
        "gex-echo-knowledge-memory-v2"
    );
    assert!(first["knowledge_source"]["sha256"].is_string());
    fs::write(
        &index,
        r#"{"project":"Demo","entries":[{"id":"F1","type":"fact","source":"manual","summary":"changed fact"}]}"#,
    )
    .unwrap();
    let second = library::snapshot(&root, "project/demo-key", &[], false, None).unwrap();
    assert_ne!(first["version"], second["version"]);
    if let Some(value) = previous {
        unsafe {
            std::env::set_var("GEX_ECHO_KNOWLEDGE_ROOT", value);
        }
    } else {
        unsafe {
            std::env::remove_var("GEX_ECHO_KNOWLEDGE_ROOT");
        }
    }
    fs::remove_dir_all(home).unwrap();
}
