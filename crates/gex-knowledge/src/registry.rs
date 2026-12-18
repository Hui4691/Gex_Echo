//! Local method installation. Read both blobs from one revision. Publish the
//! reviewed tree with one compare-and-swap, preserving unrelated prior changes.
use super::*;
use gex_platform::directory;
use std::{
    io::Write,
    process::{Command, Stdio},
};
const BAD: &str = "METHODS_UNAVAILABLE";

fn location() -> Result<PathBuf> {
    let repo = home()?.join(".local/share/gex-echo-community/methods/active.git");
    check_path(&repo)?;
    for name in [
        "config",
        "HEAD",
        "refs/heads/main",
        "packed-refs",
        "objects",
        "objects/info/alternates",
    ] {
        check_path(&repo.join(name))?;
    }
    Ok(repo)
}
pub fn valid_id(key: &str) -> bool {
    matches!(key.len(), 40 | 64)
        && key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn git(args: &[&str], input: &str) -> Result<String> {
    let mut child = Command::new("git")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").ok_or(BAD)?)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args([
            "-c",
            "user.name=Gex Echo",
            "-c",
            "user.email=local@localhost",
            "-c",
            "core.hooksPath=",
            "-c",
            "commit.gpgsign=false",
            "--git-dir",
        ])
        .arg(location()?)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| BAD)?;
    let sent = child.stdin.take().ok_or(BAD)?.write_all(input.as_bytes());
    let result = child.wait_with_output().map_err(|_| BAD)?;
    if sent.is_err() || !result.status.success() || result.stdout.len() > 2 * 1024 * 1024 {
        return Err(if args.first() == Some(&"update-ref") {
            "STALE_BINDING"
        } else {
            BAD
        });
    }
    Ok(String::from_utf8(result.stdout)
        .map_err(|_| BAD)?
        .trim()
        .to_string())
}
pub fn read(commit: &str, change: bool) -> Result<Value> {
    if !valid_id(commit) {
        return Err("BAD_ID");
    }
    let name = if change {
        "change.json"
    } else {
        "methods.json"
    };
    decode(git(&["cat-file", "blob", &format!("{commit}:{name}")], "")?.as_bytes())
}
pub fn current() -> Result<(String, Value)> {
    let repo = location()?;
    if !repo.join("refs/heads/main").try_exists().map_err(|_| BAD)?
        && !repo.join("packed-refs").try_exists().map_err(|_| BAD)?
    {
        return Ok((String::new(), json!({})));
    }
    let head = git(&["rev-parse", "--verify", "refs/heads/main"], "")?;
    let records = read(&head, false)?;
    Ok((head, records))
}

pub fn install(head: &str, records: &Value, mut change: Value) -> Result<Value> {
    let repo = location()?;
    let scope = change["scope"].as_str().ok_or(BAD)?;
    let name = change["name"].as_str().ok_or(BAD)?;
    let action = change["action"].as_str().ok_or(BAD)?;
    let expected = catalog::package(records, scope)?;
    let parent = repo.parent().ok_or(BAD)?;
    if head.is_empty() {
        if !parent.exists() {
            directory(parent, false)?;
        }
        gex_platform::local::owned(parent, true)?;
        if !repo.exists() {
            directory(&repo, true)?;
        }
        git(
            &["init", "--bare", "--initial-branch=main", "--template="],
            "",
        )?;
    } else if !valid_id(head) {
        return Err("BAD_ID");
    }
    gex_platform::local::owned(parent, true)?;
    let mut entries = String::new();
    for (key, value) in [("methods.json", records), ("change.json", &change)] {
        let data = format!("{value:#}\n");
        if data.len() > 2 * 1024 * 1024 {
            return Err("FILE_SIZE");
        }
        let hash = git(&["hash-object", "-w", "--stdin"], &data)?;
        entries.push_str(&format!("100644 blob {hash}\t{key}\n"));
    }
    let tree = git(&["mktree"], &entries)?;
    let msg = format!("{action} {name}");
    let mut args = vec!["commit-tree", &tree, "-m", &msg];
    if !head.is_empty() {
        args.extend(["-p", head]);
    }
    let commit = git(&args, "")?;
    if read(&commit, false)? != *records || read(&commit, true)? != change {
        return Err("INSTALL_MISMATCH");
    }
    let empty = "0".repeat(commit.len());
    let old = if head.is_empty() { &empty } else { head };
    git(&["update-ref", "refs/heads/main", &commit, old], "")?;
    let (installed, check) = current()?;
    if installed != commit || check != *records || catalog::package(&check, scope)? != expected {
        return Err("INSTALL_MISMATCH");
    }
    change["version"] = expected["version"].clone();
    change["commit"] = json!(commit);
    Ok(change)
}
