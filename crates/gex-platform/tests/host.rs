#![cfg(any(target_os = "macos", target_os = "linux", windows))]

use gex_platform::local::{boot, lock_project, owner};
use gex_platform::{create_once, directory, read_regular};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn boot_is_stable_during_a_session() {
    assert_eq!(boot().unwrap(), boot().unwrap());
    #[cfg(unix)]
    assert_eq!(owner().unwrap(), rustix::process::getuid().as_raw());
}

#[test]
fn reopening_a_private_project_respects_locks_and_permissions() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap().join("project");
    directory(&home, true).unwrap();
    create_once(&home.join("project.json"), b"{}").unwrap();
    let first = lock_project(&home).unwrap();
    assert_eq!(lock_project(&home).unwrap_err(), "PROJECT_BUSY");
    drop(first);
    drop(lock_project(&home).unwrap());
    #[cfg(unix)]
    fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
    #[cfg(unix)]
    assert_eq!(lock_project(&home).unwrap_err(), "FORBIDDEN");
}

#[test]
#[cfg(unix)]
fn private_files_reject_links_and_permissions_that_expose_data() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap();
    let data = dir.join("secret");
    create_once(&data, b"private").unwrap();
    let link = dir.join("link");
    symlink(&data, &link).unwrap();
    assert_eq!(read_regular(&link, 32, true).unwrap_err(), "UNSAFE_PATH");
    let second = dir.join("second");
    fs::hard_link(&data, &second).unwrap();
    assert_eq!(read_regular(&data, 32, true).unwrap_err(), "UNSAFE_MEMORY");
    fs::remove_file(&second).unwrap();
    fs::set_permissions(&data, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(read_regular(&data, 32, true).unwrap_err(), "UNSAFE_MEMORY");
}

#[cfg(windows)]
#[test]
fn token_and_hardlinks() {
    let sid = owner().unwrap();
    assert!(sid.starts_with("S-1-"));
    assert_eq!(owner().unwrap(), sid);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("memory");
    create_once(&path, b"hello").unwrap();
    fs::hard_link(&path, tmp.path().join("other")).unwrap();
    assert!(read_regular(&path, 10, true).is_err());
}
