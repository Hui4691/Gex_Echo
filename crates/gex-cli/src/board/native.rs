//! The task process alone inherits the daemon token. Only allow local, scoped
//! delivery messages on a per-issue socket under the owner's private inbox.
use super::*;
mod quick;
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::{
    fs::FileTypeExt,
    net::{UnixListener, UnixStream},
};
use std::time::Instant;
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

// A concurrent fork may briefly hold a duplicate until exec. Explicitly
// release this ticket when its server exits, including early error returns.
struct TicketLock(fs::File);
impl Drop for TicketLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub fn tickets(dir: &Path, agent: &str) -> Result<Vec<String>> {
    check_path(dir)?;
    if !dir.exists() {
        return Ok(vec![]);
    }
    owned(dir, true)?;
    let mut rows = vec![];
    for entry in dir.read_dir().map_err(|_| "NATIVE_INBOX")? {
        let path = entry.map_err(|_| "NATIVE_INBOX")?.path();
        if path.extension().is_none_or(|e| e != "ready") {
            continue;
        }
        owned(&path, false)?;
        let id = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("MULTICA_ID")?;
        valid_uuid(id)?;
        if read_regular(&path, 128, false)? == agent.as_bytes() {
            // A daemon crash can leave both the ticket and socket on disk.
            // serve holds this lock for the entire lifetime of a real request.
            let lock = path.with_extension("lock");
            if !lock.try_exists().map_err(|_| "UNSAFE_PATH")? {
                continue;
            }
            owned(&lock, false)?;
            match fs::OpenOptions::new()
                .write(true)
                .open(&lock)
                .map_err(|_| "UNSAFE_PATH")?
                .try_lock()
            {
                Ok(()) => continue,
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(_) => return Err("NATIVE_LOCK".into()),
            }
            let time = path
                .metadata()
                .and_then(|m| m.modified())
                .map_err(|_| "NATIVE_INBOX")?;
            rows.push((time, id.to_owned()));
        }
    }
    rows.sort();
    Ok(rows.into_iter().map(|(_, id)| id).collect())
}
pub fn finish(dir: &Path, id: &str, msg: &str) -> Result<()> {
    valid_uuid(id)?;
    check_path(dir)?;
    if !dir.exists() {
        return Ok(());
    }
    owned(dir, true)?;
    let ticket = dir.join(format!("{id}.ready"));
    if ticket.try_exists().map_err(|_| "NATIVE_INBOX")? {
        owned(&ticket, false)?;
        fs::remove_file(ticket).map_err(|_| "NATIVE_INBOX")?;
    }
    send(dir, id, &json!({"action":"finish","text":msg}))?;
    Ok(())
}

fn read(input: &mut impl BufRead) -> Result<Value> {
    let mut buf = vec![];
    input
        .take(1024 * 1024)
        .read_until(b'\n', &mut buf)
        .map_err(|_| "NATIVE_IO")?;
    ensure(buf.last() == Some(&b'\n'), "NATIVE_MESSAGE")?;
    Ok(decode(&buf)?)
}
fn write(output: &mut impl Write, v: &Value) -> Result<()> {
    writeln!(output, "{v}")
        .and_then(|_| output.flush())
        .map_err(|_| "NATIVE_IO".into())
}

#[cfg(any(unix, windows))]
fn timeouts(conn: &UnixStream, seconds: u64) -> Result<()> {
    let limit = Some(Duration::from_secs(seconds));
    conn.set_read_timeout(limit)
        .and_then(|_| conn.set_write_timeout(limit))
        .map_err(|_| "NATIVE_IO".into())
}
// Linux sockaddr_un limits the encoded pathname, even when the filename
// fits. Keep the socket inside the already checked owner-only directory.
// The pinned directory must stay open through the bind/connect system call.
#[cfg(any(unix, windows))]
fn socket_op<T>(path: &Path, op: impl FnOnce(&Path) -> std::io::Result<T>) -> std::io::Result<T> {
    #[cfg(target_os = "linux")]
    if path.as_os_str().as_encoded_bytes().len() >= 108 {
        use std::os::fd::AsRawFd;
        let bad = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
        let parent = path.parent().ok_or_else(bad)?;
        let dir = fs::File::open(parent)?;
        let short = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
            .join(path.file_name().ok_or_else(bad)?);
        return op(&short);
    }
    op(path)
}

#[cfg(any(unix, windows))]
pub fn send(dir: &Path, id: &str, msg: &Value) -> Result<Option<Value>> {
    valid_uuid(id)?;
    check_path(dir)?;
    if !dir.exists() {
        return Ok(None);
    }
    owned(dir, true)?;
    let path = dir.join(format!("{id}.sock"));
    #[cfg(unix)]
    check_path(&path)?;
    #[cfg(windows)]
    gex_platform::check_socket(&path)?;
    let mut conn = match socket_op(&path, |p| UnixStream::connect(p)) {
        Ok(c) => c,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(_) => return Err("NATIVE_CONNECT".into()),
    };
    timeouts(&conn, if msg["action"] == "post" { 85 } else { 4 })?;
    write(&mut conn, msg)?;
    let reply = read(&mut BufReader::new(conn))?;
    ensure(reply["ok"] == true, "NATIVE_REJECTED")?;
    Ok(Some(reply))
}
#[cfg(not(any(unix, windows)))]
pub fn send(_: &Path, _: &str, _: &Value) -> Result<Option<Value>> {
    Err("NATIVE_UNAVAILABLE".into())
}

fn notice(msg: &str) -> Result<()> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "NO_ENTROPY")?;
    bytes[6] = bytes[6] & 15 | 64;
    bytes[8] = bytes[8] & 63 | 128;
    let hex = format!("{:032x}", u128::from_be_bytes(bytes));
    let id = format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    );
    write(
        &mut std::io::stdout(),
        &json!({"type":"assistant","message":{"role":"assistant","id":id,"content":[{"type":"text","text":msg}]}}),
    )
}
fn cli(args: &[&str], stdin: &str, stop: &AtomicBool) -> Result<Value> {
    let mut cmd = Command::new("multica");
    cmd.args(args).args(["--output", "json"]);
    let raw =
        gex_runtime::transport(&mut cmd, stdin.as_bytes(), 75, stop).map_err(|_| "NATIVE_CLI")?;
    Ok(decode(&raw)?)
}
#[cfg(any(unix, windows))]
fn post(cfg: &config::Config, id: &str, msg: &Value, stop: &AtomicBool) -> Result<Value> {
    let key = text(&msg["key"])?;
    ensure(
        key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()),
        "NATIVE_KEY",
    )?;
    let mut args = vec![
        "issue",
        "comment",
        "add",
        id,
        "--content-stdin",
        "--idempotency-key",
        key,
    ];
    if !msg["parent"].is_null() {
        args.extend(["--parent", uuid(&msg["parent"])?]);
    }
    let (project, _) = cfg.project(cfg.routes.get(id).map(String::as_str))?;
    let paths = array(&msg["paths"])?;
    for raw in paths {
        let name = text(raw)?;
        let path = Path::new(name);
        owned(path, false)?;
        let rel = path
            .strip_prefix(&project.output)
            .map_err(|_| "BAD_DELIVERY_PATH")?;
        let folder = rel
            .iter()
            .next()
            .and_then(|s| s.to_str())
            .ok_or("BAD_DELIVERY_PATH")?;
        ensure(
            folder.ends_with(&format!(" [mc_{id}]")) && matches!(rel.iter().count(), 2 | 3),
            "BAD_DELIVERY_PATH",
        )?;
        args.extend(["--attachment", name]);
    }
    if !paths.is_empty() {
        args.push("--allow-external-file");
    }
    let sent = cli(&args, text(&msg["content"])?, stop)?;
    Ok(json!({"ok":true,"id":uuid(&sent["id"])?}))
}
#[cfg(any(unix, windows))]
fn serve(cfg: &config::Config, id: &str, agent: &str, stop: &AtomicBool) -> Result<String> {
    let dir = cfg.base.join("inbox");
    directory(&dir, false)?;
    owned(&dir, true)?;
    let _lock = match try_lock(&dir.join(format!("{id}.lock"))) {
        Ok(lock) => TicketLock(lock),
        Err("PROJECT_BUSY") => {
            return Ok("本卡已有运行中的四关任务，新增评论将按当前版本核对。".into());
        }
        Err(e) => return Err(e.into()),
    };
    let path = dir.join(format!("{id}.sock"));
    if path.symlink_metadata().is_ok() {
        #[cfg(unix)]
        ensure(
            path.symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket()),
            "NATIVE_SOCKET",
        )?;
        #[cfg(windows)]
        gex_platform::check_socket(&path)?;
        fs::remove_file(&path).map_err(|_| "NATIVE_SOCKET")?;
    }
    let server = socket_op(&path, |p| UnixListener::bind(p)).map_err(|_| "NATIVE_SOCKET")?;
    let run = || -> Result<String> {
        server.set_nonblocking(true).map_err(|_| "NATIVE_SOCKET")?;
        let ticket = dir.join(format!("{id}.ready"));
        if ticket.exists() {
            ensure(
                read_regular(&ticket, 128, false)? == agent.as_bytes(),
                "WRONG_RUN",
            )?;
        } else {
            gex_platform::create_once(&ticket, agent.as_bytes())?;
        }
        let start = Instant::now();
        let mut status = "已提交给四关服务，等待接单。".to_string();
        notice(&status)?;
        while start.elapsed().as_secs() < 2400 && !stop.load(Ordering::Relaxed) {
            let (mut conn, _) = match server.accept() {
                Ok(x) => x,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(80));
                    continue;
                }
                Err(_) => return Err("NATIVE_SOCKET".into()),
            };
            timeouts(&conn, 8)?;
            let req = read(&mut BufReader::new(&conn))?;
            let mut answer = json!({"ok":true});
            match text(&req["action"])? {
                "post" => {
                    answer = post(cfg, id, &req, stop).unwrap_or_else(|_| json!({"ok":false}))
                }
                "progress" => {
                    if req["text"] != status {
                        status = text(&req["text"])?.into();
                        notice(&status)?;
                    }
                }
                "finish" => {
                    write(&mut conn, &answer)?;
                    return Ok(text(&req["text"])?.into());
                }
                _ => answer = json!({"ok":false}),
            }
            write(&mut conn, &answer)?;
        }
        Err("RUN_LIMIT".into())
    };
    let result = run();
    drop(server);
    fs::remove_file(path).map_err(|_| "NATIVE_SOCKET")?;
    result
}
#[cfg(not(any(unix, windows)))]
fn serve(_: &config::Config, _: &str, _: &str, _: &AtomicBool) -> Result<String> {
    Err("NATIVE_UNAVAILABLE".into())
}
fn task(cfg: &config::Config, stop: &AtomicBool) -> Result<String> {
    let mut input = std::io::stdin().lock();
    let frame = loop {
        let msg = read(&mut input)?;
        if msg["type"] == "control_request" {
            write(
                &mut std::io::stdout(),
                &json!({"type":"control_response","response":{"subtype":"success","request_id":msg["request_id"],"response":{"commands":[],"models":[],"agents":[]}}}),
            )?;
        }
        if msg["type"] == "user" {
            break msg;
        }
    };
    let spec = &cfg.channels["multica"];
    let agent = uuid(&spec["agent"])?;
    let path = std::env::current_dir()
        .map_err(|_| "WRONG_RUN")?
        .join(".multica/daemon_task_context.json");
    let marker = decode(&read_regular(&path, 1024 * 1024, false)?)?;
    ensure(
        marker["managed_by"] == "multica-daemon-task"
            && marker["agent_id"] == agent
            && std::env::var("MULTICA_WORKSPACE_ID").ok().as_deref()
                == Some(uuid(&spec["workspace"])?)
            && std::env::var_os("MULTICA_TOKEN").is_some_and(|s| !s.is_empty()),
        "WRONG_RUN",
    )?;
    let channel = Multica::new(
        spec,
        cfg.base.join("inbox"),
        Arc::new(AtomicBool::new(false)),
    )?;
    if marker["issue_id"].is_null() || marker["issue_id"] == "" {
        return quick::create(&channel, agent, &marker, &frame, stop);
    }
    let id = uuid(&marker["issue_id"])?;
    if channel.archived.contains(id) {
        return Ok("此单保留在原账本中，未重新接单。".into());
    }
    let info = cli(&["issue", "get", id], "", stop)?;
    ensure(info["id"] == id, "WRONG_ISSUE")?;
    if let Err(why) = channel.startable(&info) {
        return Ok(why);
    }
    serve(cfg, id, agent, stop)
}
pub fn execute(cfg: &config::Config, stop: &AtomicBool) -> Result<()> {
    let start = Instant::now();
    let result = task(cfg, stop);
    let msg = match &result {
        Ok(msg) => msg.clone(),
        Err(e) if std::env::var_os("MULTICA_QUICK_CREATE_TASK_ID").is_some() => {
            format!("快速建单未确认（{e}）。请先核对看板，避免重复建单。")
        }
        Err(e) => format!("四关服务连接异常（{e}）。请检查服务并在原任务重试。"),
    };
    notice(&msg)?;
    write(
        &mut std::io::stdout(),
        &json!({"type":"result","subtype":if result.is_ok(){"success"}else{"error_during_execution"},
        "is_error":result.is_err(),"result":msg,"num_turns":1,"duration_ms":start.elapsed().as_millis()}),
    )?;
    result.map(|_| ())
}

#[test]
fn abandoned_ready_files_cannot_block_a_live_ticket() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let old = "11111111-1234-1234-1234-123456789abc";
    let live = "22222222-1234-1234-1234-123456789abc";
    for id in [old, live] {
        fs::write(dir.path().join(format!("{id}.ready")), "agent").unwrap();
    }
    let lock = try_lock(&dir.path().join(format!("{live}.lock"))).unwrap();
    assert_eq!(tickets(dir.path(), "agent").unwrap(), [live]);
    // A parallel process launch can retain the shared file description until exec.
    #[cfg(unix)]
    let _inherited = lock.try_clone().unwrap();
    drop(TicketLock(lock));
    assert!(tickets(dir.path(), "agent").unwrap().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn native_long_socket() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("x".repeat(110));
    directory(&dir, false).unwrap();
    let id = "11111111-1234-1234-1234-123456789abc";
    let path = dir.join(format!("{id}.sock"));
    let listener = socket_op(&path, |p| UnixListener::bind(p)).unwrap();
    assert!(path.symlink_metadata().unwrap().file_type().is_socket());
    let peer = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        timeouts(&conn, 3).unwrap();
        assert_eq!(
            read(&mut BufReader::new(&conn)).unwrap()["action"],
            "progress"
        );
        write(&mut conn, &json!({"ok":true})).unwrap();
    });
    assert!(
        send(&dir, id, &json!({"action":"progress"}))
            .unwrap()
            .is_some()
    );
    peer.join().unwrap();
    fs::remove_file(&path).unwrap();
    assert!(send(&dir, id, &json!({})).unwrap().is_none());
}
