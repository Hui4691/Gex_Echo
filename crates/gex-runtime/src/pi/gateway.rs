//! Inside the private network namespace, Pi can reach only the owner-provided
//! gateway socket. No user credentials, agent files or external TCP access.
mod permit;
mod reviewer;
use std::{
    io,
    net::{Shutdown, TcpListener},
    os::unix::net::UnixStream,
    process::Command,
    sync::Arc,
    thread,
};
pub fn gateway() -> io::Result<()> {
    let worker = std::env::var_os("GEX_WORKER_GATEWAY");
    let permits = if worker.as_deref() == Some(std::ffi::OsStr::new("snapshot")) {
        Some(Arc::new(permit::Permits::new(UnixStream::connect(
            "/agent/permit",
        )?)))
    } else {
        None
    };
    let pi = worker.is_none();
    let native = worker.as_deref() == Some(std::ffi::OsStr::new("chatgpt"));
    let listener = TcpListener::bind("127.0.0.1:17773")?;
    thread::spawn(move || {
        for mut local in listener.incoming().take(16).flatten() {
            let grants = permits.clone();
            thread::spawn(move || -> io::Result<()> {
                if native {
                    connect_request(&mut local)?;
                }
                let mut gateway = UnixStream::connect("/endpoint")?;
                if native {
                    use io::Write;
                    local.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
                }
                let mut rx = local.try_clone()?;
                let mut tx = gateway.try_clone()?;
                thread::spawn(move || {
                    if let Some(g) = grants {
                        let _ = g.forward(rx, &mut tx);
                    } else if pi {
                        let _ = reviewer::forward(rx, &mut tx);
                    } else {
                        let _ = io::copy(&mut rx, &mut tx);
                    }
                    let _ = tx.shutdown(Shutdown::Write);
                });
                io::copy(&mut gateway, &mut local)?;
                local.shutdown(Shutdown::Write)
            });
        }
    });
    let program = if matches!(
        worker.as_deref().and_then(|s| s.to_str()),
        Some("1" | "snapshot" | "chatgpt")
    ) {
        "/opt/codex"
    } else {
        "/opt/pi/pi"
    };
    let status = Command::new(program)
        .args(std::env::args_os().skip(2))
        .status()?;
    if !status.success() {
        return Err(io::Error::other("PI_EXIT"));
    }
    Ok(())
}

/// A paired client re-execs the invoking binary as /trial in its own namespace.
/// Do not expose the forwarding mode as a normal command on the host.
pub fn gateway_entry() -> Option<std::process::ExitCode> {
    use std::{env, ffi::OsStr, path::Path, process::ExitCode};
    if env::args_os().nth(1).as_deref() != Some(OsStr::new("gateway")) {
        return None;
    }
    Some(
        if env::current_exe().ok().as_deref() == Some(Path::new("/trial")) && gateway().is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

// The owner socket points to the TLS endpoint itself. Never forward proxy
// headers or resolve a caller-provided destination. Leave TLS bytes intact.
fn connect_request(input: impl io::Read) -> io::Result<()> {
    use io::Read;
    let mut request = Vec::new();
    let mut input = input.take(8192);
    while !request.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        input.read_exact(&mut b)?;
        request.push(b[0]);
    }
    if !request.starts_with(b"CONNECT chatgpt.com:443 HTTP/1.1\r\n") {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}
#[test]
fn pinned_connect_only() {
    let mut valid = &b"CONNECT chatgpt.com:443 HTTP/1.1\r\nHost: chatgpt.com\r\n\r\ntls"[..];
    connect_request(&mut valid).unwrap();
    assert_eq!(valid, b"tls");
    assert!(connect_request(&b"CONNECT elsewhere:443 HTTP/1.1\r\n\r\n"[..]).is_err());
    assert!(connect_request(&b"GET / HTTP/1.1\r\n\r\n"[..]).is_err());
}
