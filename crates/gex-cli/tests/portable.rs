//! Exercise a real standalone executable with only two local, synthetic model clients on PATH.
use gex_core::sha256;
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn clients(root: &Path) -> PathBuf {
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let executable = |name: &str| bin.join(format!("{name}{}", env::consts::EXE_SUFFIX));
    let compiler = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    assert!(
        Command::new(compiler)
            .args(["--edition=2024", "tests/fixtures/client.rs", "-o"])
            .arg(executable("codex"))
            .status()
            .unwrap()
            .success()
    );
    fs::copy(executable("codex"), executable("claude")).unwrap();
    fs::copy(executable("codex"), executable("alma")).unwrap();
    let responses = root.join("responses");
    fs::create_dir(&responses).unwrap();
    let mut data: Value = serde_json::from_str(include_str!("fixtures/booking.json")).unwrap();
    let review = &mut data["claude"];
    for (n, index) in [2, 4, 6].into_iter().enumerate() {
        review[index]["plan"][0]["covers"] =
            json!((1..=n + 1).map(|g| format!("G{g}/B1")).collect::<Vec<_>>());
    }
    for index in [3, 5, 8] {
        review[index]["additional_checks"] = json!([]);
    }
    review[8]["handoff_checks"] =
        json!({"B1":{"quote":review[7]["behavior"],"status":"match","reason":"首单保留"}});
    for n in [3, 5, 8] {
        review[n]["measured"] = json!({"I1":{"value":1,"basis":"S1 保留首单"}});
    }
    let checks=["current","feasibility"].iter().enumerate().map(|(i,k)| {
        let claim=&review[1]["analysis"][*k];
        json!({"id":format!("A{i}"),"base":"T1","claim":claim,"source":"row1","quote":claim,
        "kind":"verified","step":"核对需求原文","expected":"用户有说明","actual":"原文明确描述此条件"})
    }).collect::<Vec<_>>();
    review[1]["additional_checks"] = json!(checks);
    data["codex"][1]["invariants"] = json!({"I1":{"rule":"B1","case":"S1","object":"预约","scope":"同一时段","condition":"已有预约","at":"提交后","state":"有效","expected":1,"result":1}});
    for name in ["codex", "claude"] {
        fs::write(responses.join(name), "0").unwrap();
        for (index, row) in data[name].as_array().unwrap().iter().enumerate() {
            let text = row.to_string();
            let message = if name == "codex" {
                format!(
                    "{}\n{}",
                    json!({"type":"item.completed","item":{"type":"agent_message","text":text}}),
                    json!({"type":"turn.completed"})
                )
            } else {
                json!({"type":"result","subtype":"success","num_turns":1,"is_error":false,"result":text}).to_string()
            };
            fs::write(responses.join(format!("{name}-{index}")), message).unwrap();
        }
    }
    bin
}

fn success(result: Output) -> Vec<u8> {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn booking_with_restarts_and_verified_delivery() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let bin = clients(&root);
    let project = root.join("试用 project");
    let home = root.join("empty");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&home).unwrap();
    let binary =
        env::var_os("GEX_TEST_BINARY").unwrap_or_else(|| env!("CARGO_BIN_EXE_gex-rs").into());
    #[cfg(feature = "pi-runtime")]
    let (mut gateway, route_root) = {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        let server = root.join("pair");
        gex_platform::directory(&server, true).unwrap();
        let mut child = Command::new("python3")
            .args(["-B", "../../tests/paired_cli.py", "--serve"])
            .arg(&server)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "READY");
        (child, server)
    };
    #[cfg(feature = "pi-runtime")]
    for directory in [bin.clone(), route_root.join("bin")] {
        for name in ["python", "python3"] {
            assert!(!directory.join(name).try_exists().unwrap());
        }
    }
    let call = |args: &[&str]| {
        let mut cmd = Command::new(&binary);
        cmd.current_dir(&project)
            .env_clear()
            .env("PATH", &bin)
            .env("HOME", &home);
        #[cfg(feature = "pi-runtime")]
        cmd.env("GEX_AGENT_ROUTES", route_root.join("agents.json"))
            .env(
                "PATH",
                env::join_paths([bin.as_path(), &route_root.join("bin")]).unwrap(),
            );
        #[cfg(windows)]
        cmd.env("USERPROFILE", &home)
            .env("TEMP", &root)
            .env("TMP", &root)
            .env("SystemRoot", env::var_os("SystemRoot").unwrap());
        cmd.args(args).output().unwrap()
    };
    let run = |args: &[&str]| -> Value { serde_json::from_slice(&success(call(args))).unwrap() };
    #[cfg(feature = "pi-runtime")]
    assert_eq!(
        run(&["doctor"]),
        json!({"codex":true,"pi":true,"worker":"gpt-5.5",
        "reviewer":"workbuddy/glm-5.3-flash","family":"glm","image_declared":true,
        "image_verified":false,"provider_verified":false,"transport":"paired-v1"})
    );
    #[cfg(not(feature = "pi-runtime"))]
    assert_eq!(run(&["doctor"]), json!({"codex":true,"claude":true}));
    let config = root.join("board");
    gex_platform::directory(&config, true).unwrap();
    let cfg = config.join("board.json");
    gex_platform::create_once(
        &cfg,
        &serde_json::to_vec(&json!({
            "workflow":"v2","review_count":4,"project":{"key":"room","root":project,"name":"Room"},
            "channels":{"alma":{"id":"b_booking"}}
        }))
        .unwrap(),
    )
    .unwrap();
    let board = json!({"board":{"id":"b_booking","cwd":project,"parallel":0},"cards":[]});
    fs::write(root.join("responses/alma"), board.to_string()).unwrap();
    let poll = [
        "board",
        "--config",
        cfg.to_str().unwrap(),
        "watch",
        "--once",
    ];
    assert_eq!(run(&poll)["state"], "IDLE");
    let guard = gex_platform::local::try_lock(&config.join("watch.lock")).unwrap();
    let busy = call(&poll);
    assert!(
        !busy.status.success() && String::from_utf8_lossy(&busy.stderr).contains("PROJECT_BUSY")
    );
    drop(guard);
    assert_eq!(run(&poll)["state"], "IDLE");
    success(call(&["init"]));
    assert!(!call(&["init"]).status.success());
    run(&[
        "new",
        "预约",
        "--body",
        "访客提交预约，值班员需要避免重复占用。现在各窗口分别登记，无法及时看到彼此的占用情况。已有共享日历，可在确认前统一核对时段。",
    ]);
    let mut state = run(&["run"]);
    for gate in 1..=4 {
        assert_eq!(state["state"], "HUMAN", "{state}");
        assert_eq!(state["gate"], gate);
        assert_eq!(run(&["status"]), state);
        let card = state["card"].as_str().unwrap();
        let rev = state["rev"].to_string();
        state = run(&["reply", card, &rev, "通过"]);
    }
    assert_eq!(state["state"], "CLOSED");
    #[cfg(feature = "pi-runtime")]
    {
        use std::io::Write;
        assert_eq!(
            fs::read_to_string(root.join("responses/claude")).unwrap(),
            "0"
        );
        writeln!(gateway.stdin.take().unwrap(), "finish").unwrap();
        assert!(gateway.wait().unwrap().success());
    }
    // Closed backup, offline inspection and restoration of the very same
    // approved versions, without touching a real project.
    let db = project.join(".gex/board.sqlite");
    let backup = root.join("快照 #%1.sqlite");
    let no_progress = None::<fn(rusqlite::backup::Progress)>;
    rusqlite::Connection::open(&db)
        .unwrap()
        .backup("main", &backup, no_progress)
        .unwrap();
    let inspected = run(&["inspect", backup.to_str().unwrap()]);
    assert_eq!(inspected["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(inspected["attempts"], 4);
    let before = sha256(&fs::read(&backup).unwrap());
    let copy = gex_storage::shadow::Shadow::copy(&backup).unwrap();
    assert_eq!(copy.latest("unpublished").unwrap(), None);
    assert_eq!(sha256(&fs::read(&backup).unwrap()), before);
    {
        let mut target = rusqlite::Connection::open(&db).unwrap();
        target
            .execute_batch("CREATE TABLE after_backup (id INTEGER)")
            .unwrap();
        target.restore("main", &backup, no_progress).unwrap();
        assert!(target.prepare("SELECT * FROM after_backup").is_err());
    }
    assert_eq!(run(&["status"]), state);
    let folder = Path::new(state["folder"].as_str().unwrap());
    let files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|row| row.unwrap().path())
        .filter(|file| file.extension().is_some_and(|x| x == "zip"))
        .collect();
    assert_eq!(files.len(), 1);
    let name = files[0].to_str().unwrap();
    let hash = sha256(&fs::read(name).unwrap());
    let check = run(&["verify", "--archive", name, "--sha256", &hash, "--render"]);
    assert_eq!(check["gates"], 4);
    assert_eq!(check["approvals"], 4);
    assert!(
        !call(&["verify", "--archive", name, "--sha256", &"0".repeat(64)])
            .status
            .success()
    );
}

#[test]
fn timeout_reaps_descendants() {
    use std::{sync::atomic::AtomicBool, thread, time::Duration};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let path = clients(&root).join(format!("codex{}", env::consts::EXE_SUFFIX));
    let cancel = AtomicBool::new(false);
    assert_eq!(
        gex_runtime::transport(Command::new(path).arg("tree"), b"", 1, &cancel),
        Err("RUNTIME_TIMEOUT")
    );
    assert!(root.join("responses/started").is_file());
    thread::sleep(Duration::from_millis(1150));
    assert!(!root.join("responses/escaped").exists());
}
