//! Test-only process. The real application can only communicate with it via standard I/O.
use std::{
    env, fs,
    io::{self, Read},
};
fn main() {
    if env::args().nth(1).as_deref() == Some("mcp") {
        return;
    }
    let mut bytes = Vec::new();
    io::stdin().read_to_end(&mut bytes).unwrap();
    assert!(!bytes.is_empty());
    let exe = env::current_exe().unwrap();
    let name = exe.file_stem().unwrap().to_str().unwrap();
    let dir = exe.parent().unwrap().parent().unwrap().join("responses");
    let cursor = dir.join(name);
    let i = fs::read_to_string(&cursor)
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let body = fs::read_to_string(dir.join(format!("{name}-{i}"))).unwrap();
    fs::write(cursor, (i + 1).to_string()).unwrap();
    println!("{body}");
}
