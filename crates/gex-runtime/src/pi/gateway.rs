//! Inside the private network namespace, Pi can reach only the owner-provided
//! gateway socket. No user credentials, agent files or external TCP access.
use std::{
    io,
    net::{Shutdown, TcpListener},
    os::unix::net::UnixStream,
    process::Command,
    thread,
};
pub fn gateway() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:17773")?;
    thread::spawn(move || {
        for mut local in listener.incoming().take(16).flatten() {
            thread::spawn(move || -> io::Result<()> {
                let mut gateway = UnixStream::connect("/endpoint")?;
                let mut rx = local.try_clone()?;
                let mut tx = gateway.try_clone()?;
                thread::spawn(move || {
                    let _ = io::copy(&mut rx, &mut tx);
                    let _ = tx.shutdown(Shutdown::Write);
                });
                io::copy(&mut gateway, &mut local)?;
                local.shutdown(Shutdown::Write)
            });
        }
    });
    let program =
        if std::env::var_os("GEX_WORKER_GATEWAY").as_deref() == Some(std::ffi::OsStr::new("1")) {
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
