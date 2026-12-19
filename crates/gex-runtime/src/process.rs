//! A single deadline covers discovery, any client preflight, stdin, stdout,
//! process exit, and any descendants holding the pipes open.
use super::*;
use std::process::{Command, Stdio};

#[cfg(unix)]
pub(super) fn invoke(
    cmd: &mut Command,
    payload: &[u8],
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    stream(cmd, payload, deadline, cancel, None)
}

#[cfg(unix)]
type LineHandler<'a> = &'a mut dyn FnMut(&[u8]) -> Result<bool>;

#[cfg(unix)]
pub(super) fn stream(
    cmd: &mut Command,
    payload: &[u8],
    deadline: Instant,
    cancel: &AtomicBool,
    line: Option<LineHandler<'_>>,
) -> Result<Vec<u8>> {
    pump(cmd, payload, deadline, cancel, line, false)
}

// Codex exec waits for EOF on stdin before producing its first event.
// Pi RPC keeps stdin open until its terminal event.
#[cfg(unix)]
pub(super) fn pump(
    cmd: &mut Command,
    payload: &[u8],
    deadline: Instant,
    cancel: &AtomicBool,
    mut line: Option<LineHandler<'_>>,
    close_after_send: bool,
) -> Result<Vec<u8>> {
    let mut offset = 0;
    use rustix::{
        fs::{OFlags, fcntl_getfl, fcntl_setfl},
        process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid},
    };
    use std::{
        io::{ErrorKind, Read, Write},
        os::unix::process::CommandExt,
        process::Child,
    };
    struct Group(Child);
    impl Drop for Group {
        fn drop(&mut self) {
            let id = Pid::from_child(&self.0);
            // A group may still have a descendant even after the leader exited.
            let _ = kill_process_group(id, Signal::KILL);
            let _ = self.0.wait();
        }
    }
    let ready = || {
        if cancel.load(Ordering::Relaxed) {
            Err("INTERRUPTED")
        } else if Instant::now() >= deadline {
            Err("RUNTIME_TIMEOUT")
        } else {
            Ok(())
        }
    };
    ready()?;
    let mut group = Group(
        cmd.process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| BLOCKED)?,
    );
    let input = group.0.stdin.take().ok_or(BLOCKED)?;
    let mut output = group.0.stdout.take().ok_or(BLOCKED)?;
    fn nonblocking(fd: impl std::os::fd::AsFd) -> Result<()> {
        let flags = fcntl_getfl(&fd).map_err(|_| BLOCKED)?;
        fcntl_setfl(fd, flags | OFlags::NONBLOCK).map_err(|_| BLOCKED)
    }
    nonblocking(&input)?;
    nonblocking(&output)?;
    let mut buf = [0u8; 65536];
    let mut bytes = vec![];
    let mut stdin = Some(input);
    let mut sent = 0;
    let mut eof = false;
    let mut exit = None;
    loop {
        ready()?;
        let mut advanced = false;
        if let Some(pipe) = stdin.as_mut() {
            if sent < payload.len() {
                match pipe.write(&payload[sent..]) {
                    Ok(0) => return Err(BLOCKED),
                    Ok(n) => {
                        sent += n;
                        advanced = true;
                    }
                    Err(e)
                        if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
                    Err(_) => return Err(BLOCKED),
                }
            }
            if sent >= payload.len() && (line.is_none() || close_after_send) {
                stdin.take();
            }
        }
        if !eof {
            match output.read(&mut buf) {
                Ok(0) => eof = true,
                Ok(n) => {
                    check(bytes.len() + n <= 16 * 1024 * 1024)?;
                    let old = bytes.len();
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(handle) = line.as_mut() {
                        for (i, b) in bytes[old..].iter().enumerate() {
                            if *b == b'\n' {
                                if handle(&bytes[offset..old + i])? {
                                    stdin.take();
                                }
                                offset = old + i + 1;
                            }
                        }
                    }
                    advanced = true;
                }
                Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
                Err(_) => return Err(BLOCKED),
            }
        }
        if exit.is_none() {
            exit = waitid(
                WaitId::Pid(Pid::from_child(&group.0)),
                WaitIdOptions::NOHANG | WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            )
            .map_err(|_| BLOCKED)?;
        }
        if let Some(status) = &exit {
            check(status.exit_status() == Some(0) && sent == payload.len())?;
            if eof {
                check(line.is_none() || offset == bytes.len())?;
                return Ok(bytes);
            }
        }
        if !advanced {
            std::thread::sleep(Duration::from_millis(4));
        }
    }
}
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::invoke;
#[cfg(not(any(unix, windows)))]
pub(super) fn invoke(_: &mut Command, _: &[u8], _: Instant, _: &AtomicBool) -> Result<Vec<u8>> {
    Err("UNSUPPORTED_PLATFORM")
}
