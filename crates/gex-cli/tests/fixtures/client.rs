//! Test-only process. The real application can only communicate with it via standard I/O.
use std::{
    env, fs,
    io::{self, Read},
};
fn main() {
    let exe = env::current_exe().unwrap();
    let name = exe.file_stem().unwrap().to_str().unwrap();
    let dir = exe.parent().unwrap().parent().unwrap().join("responses");
    if name == "claude" {
        fs::write(dir.join(name), "called").unwrap();
        std::process::exit(1);
    }
    if name == "alma" {
        assert_eq!(env::args().nth(1).as_deref(), Some("board"));
        println!("{}", fs::read_to_string(dir.join("alma")).unwrap());
        return;
    }
    match env::args().nth(1).as_deref() {
        Some("child") => {
            fs::write(dir.join("started"), b"started").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1700));
            fs::write(dir.join("escaped"), b"unexpected").unwrap();
            return;
        }
        Some("tree") => {
            std::process::Command::new(&exe)
                .arg("child")
                .spawn()
                .unwrap()
                .wait()
                .unwrap();
            return;
        }
        _ => {}
    }
    if env::args().nth(1).as_deref() == Some("mcp") {
        return;
    }
    let mut bytes = Vec::new();
    io::stdin().read_to_end(&mut bytes).unwrap();
    assert!(!bytes.is_empty());
    let cursor = dir.join(name);
    let i = fs::read_to_string(&cursor)
        .unwrap()
        .parse::<usize>()
        .unwrap();
    if name == "codex" && dir.join("inspect-choice").is_file() {
        fs::write(dir.join(format!("prompt-{i}")),bytes).unwrap();
    }
    let body = fs::read_to_string(dir.join(format!("{name}-{i}"))).unwrap();
    fs::write(cursor, (i + 1).to_string()).unwrap();
    println!("{body}");
}
