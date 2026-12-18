use crate::{Result, check_path};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    time::SystemTime,
};

pub fn now() -> Result<i64> {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .map_err(|_| "CLOCK_ERROR")
}

pub fn boot() -> Result<String> {
    #[cfg(target_os = "linux")]
    {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map_err(|_| "BOOT_ID_UNAVAILABLE")?;
        boot_uuid(&id)
    }
    #[cfg(target_os = "macos")]
    {
        // A wall-clock estimate would invalidate leases across independent invocations.
        let output = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "kern.bootsessionuuid"])
            .env_clear()
            .output()
            .map_err(|_| "BOOT_ID_UNAVAILABLE")?;
        if !output.status.success() {
            return Err("BOOT_ID_UNAVAILABLE");
        }
        boot_uuid(std::str::from_utf8(&output.stdout).map_err(|_| "BOOT_ID_UNAVAILABLE")?)
    }
    #[cfg(windows)]
    {
        crate::windows::boot()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    Err("BOOT_ID_UNAVAILABLE")
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn boot_uuid(raw: &str) -> Result<String> {
    let id = raw.trim();
    if id.len() != 36
        || !id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
        || id == "00000000-0000-0000-0000-000000000000"
    {
        return Err("BOOT_ID_UNAVAILABLE");
    }
    Ok(id.to_ascii_lowercase())
}

pub fn owned(path: &Path, directory: bool) -> Result<()> {
    check_path(path)?;
    let meta = path.symlink_metadata().map_err(|_| "UNSAFE_PATH")?;
    if !(if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    }) {
        return Err("UNSAFE_PATH");
    }
    #[cfg(unix)]
    {
        use rustix::process::{geteuid, getuid};
        use std::os::unix::fs::MetadataExt;
        if getuid() != geteuid()
            || meta.uid() != getuid().as_raw()
            // Legacy clients use the process umask for files inside a 0700 project.
            // The containing directory must be private, and no hard links are allowed.
            || (directory && meta.mode() & 0o077 != 0)
            || (!directory && meta.nlink() != 1)
        {
            return Err("FORBIDDEN");
        }
    }
    #[cfg(windows)]
    {
        crate::windows::check(path, true)?;
        if !directory {
            crate::windows::single(&File::open(path).map_err(|_| "UNSAFE_PATH")?)?;
        }
    }
    Ok(())
}

fn private_open(path: &Path, exclusive: bool) -> Result<File> {
    check_path(path)?;
    let exists = path.try_exists().map_err(|_| "UNSAFE_PATH")?;
    if exists {
        owned(path, false)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(exclusive || !exists);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.open(path).map_err(|_| "UNSAFE_PATH")?;
    #[cfg(windows)]
    if !exists {
        crate::windows::restrict_new(path, false)?;
    }
    owned(path, false)?;
    Ok(file)
}

/// Held by the host until after SQLite closes. Compatible with the original
/// local launcher, including its nonblocking lock and existing ledgers.
pub fn lock_project(home: &Path) -> Result<File> {
    owned(home, true)?;
    owned(&home.join("project.json"), false)?;
    let lock = try_lock(&home.join("watch.lock"))?;
    prepare_db(home)?;
    Ok(lock)
}
pub fn try_lock(path: &Path) -> Result<File> {
    let lock = private_open(path, false)?;
    lock.try_lock().map_err(|_| "PROJECT_BUSY")?;
    Ok(lock)
}
pub fn prepare_db(home: &Path) -> Result<()> {
    owned(home, true)?;
    let db = home.join("board.sqlite");
    check_path(&db)?;
    let exists = db.try_exists().map_err(|_| "UNSAFE_PATH")?;
    for name in [
        "board.sqlite-shm",
        "board.sqlite-wal",
        "board.sqlite-journal",
    ] {
        let path = home.join(name);
        check_path(&path)?;
        if path.try_exists().map_err(|_| "UNSAFE_PATH")? {
            if !exists {
                return Err("INVALID_SNAPSHOT");
            }
            owned(&path, false)?;
        }
    }
    if !exists {
        private_open(&db, true)?;
    }
    owned(&db, false)
}

#[cfg(windows)]
pub fn owner() -> Result<String> {
    crate::windows::owner()
}

#[cfg(not(windows))]
pub fn owner() -> Result<u32> {
    #[cfg(unix)]
    if rustix::process::getuid() == rustix::process::geteuid() {
        return Ok(rustix::process::getuid().as_raw());
    }
    Err("FORBIDDEN")
}

/// FileLock-compatible exclusive lock for the project's existing lock files.
pub fn document_lock(path: &Path) -> Result<File> {
    let lock = private_open(path, false)?;
    let start = std::time::Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed().as_secs() < 8 => {
                std::thread::sleep(std::time::Duration::from_millis(30))
            }
            _ => return Err("DOCUMENT_BUSY"),
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[test]
fn require_a_single_boot_identity() {
    let id = "01234567-1234-4ABC-B123-0123456789AB";
    assert_eq!(boot_uuid(&format!("{id}\n")).unwrap(), id.to_lowercase());
    for invalid in [
        "",
        "sysctl: unknown oid",
        "00000000-0000-0000-0000-000000000000",
        &format!("{id}\n{id}"),
    ] {
        assert_eq!(boot_uuid(invalid), Err("BOOT_ID_UNAVAILABLE"));
    }
}
