//! Filesystem boundary for configuration, project resources and private memory.
use serde_json::Value;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
pub type Result<T> = std::result::Result<T, &'static str>;
pub mod local;
pub mod project;
#[cfg(windows)]
mod windows;

pub fn home() -> Result<PathBuf> {
    let path = std::env::home_dir().ok_or("HOME_NOT_SET")?;
    if !path.is_absolute() {
        return Err("UNSAFE_PATH");
    }
    Ok(path)
}

/// Resolve from the nearest existing ancestor. Missing paths are fine for previews,
/// but symlinks (including dangling links) must never be accepted as future files.
pub fn check_path(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("UNSAFE_PATH");
    }
    for part in path.ancestors() {
        match part.symlink_metadata() {
            #[cfg(windows)]
            Ok(meta) if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 => {
                return Err("UNSAFE_PATH");
            }
            Ok(meta) if meta.is_symlink() || (part != path && !meta.is_dir()) => {
                return Err("UNSAFE_PATH");
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("UNSAFE_PATH"),
        }
    }
    Ok(())
}

pub fn directory(path: &Path, exclusive: bool) -> Result<()> {
    check_path(path)?;
    #[cfg(windows)]
    {
        if !exclusive && path.try_exists().map_err(|_| "UNSAFE_PATH")? {
            return if path.is_dir() {
                Ok(())
            } else {
                Err("UNSAFE_PATH")
            };
        }
        if !exclusive {
            directory(path.parent().ok_or("UNSAFE_PATH")?, false)?;
        }
        fs::create_dir(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                "ALREADY_INITIALIZED"
            } else {
                "CREATE_DIRECTORY_FAILED"
            }
        })?;
        check_path(path)?;
        windows::restrict_new(path, true)?;
        windows::check(path, true)
    }
    #[cfg(not(windows))]
    {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .recursive(!exclusive)
            .create(path)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => "ALREADY_INITIALIZED",
                _ => "CREATE_DIRECTORY_FAILED",
            })?;
        check_path(path)
    }
}

pub fn read_regular(path: &Path, limit: usize, private: bool) -> Result<Vec<u8>> {
    check_path(path)?;
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags, open};
        File::from(
            open(
                path,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| "SOURCE_UNAVAILABLE")?,
        )
    };
    #[cfg(not(unix))]
    let file = File::open(path).map_err(|_| "SOURCE_UNAVAILABLE")?;
    #[cfg(windows)]
    {
        windows::check(path, private)?;
        if private {
            windows::single(&file)?;
        }
    }
    let meta = file.metadata().map_err(|_| "SOURCE_UNAVAILABLE")?;
    if !meta.is_file() {
        return Err("UNSAFE_PATH");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::getuid().as_raw() {
            return Err("UNSAFE_PATH");
        }
        if private && (meta.mode() & 0o077 != 0 || meta.nlink() != 1) {
            return Err("UNSAFE_MEMORY");
        }
    }
    let mut buf = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| "SOURCE_UNAVAILABLE")?;
    if buf.is_empty() || buf.len() > limit || meta.len() != buf.len() as u64 {
        return Err("FILE_SIZE");
    }
    Ok(buf)
}

pub fn create_once(path: &Path, bytes: &[u8]) -> Result<()> {
    check_path(path)?;
    let parent = path.parent().ok_or("UNSAFE_PATH")?;
    directory(parent, false)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|_| "CREATE_FAILED")?;
    #[cfg(windows)]
    windows::restrict_new(staged.path(), false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        staged
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|_| "PERMISSION_FAILED")?;
    }
    staged.write_all(bytes).map_err(|_| "WRITE_FAILED")?;
    staged.as_file().sync_all().map_err(|_| "WRITE_FAILED")?;
    staged
        .persist_noclobber(path)
        .map_err(|e| match e.error.kind() {
            std::io::ErrorKind::AlreadyExists => "ALREADY_EXISTS",
            _ => "WRITE_FAILED",
        })?;
    if read_regular(path, bytes.len(), true)? != bytes {
        return Err("READBACK_MISMATCH");
    }
    #[cfg(unix)]
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|_| "WRITE_FAILED")?;
    Ok(())
}

// Check duplicate keys before Value construction can silently collapse them.
pub fn decode(bytes: &[u8]) -> Result<Value> {
    use serde::{
        Deserialize, Deserializer,
        de::{MapAccess, SeqAccess, Visitor},
    };
    struct Unique;
    impl<'de> Deserialize<'de> for Unique {
        fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
            d.deserialize_any(Self)
        }
    }
    impl<'de> Visitor<'de> for Unique {
        type Value = Unique;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a JSON value")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Unique, A::Error> {
            let mut keys = std::collections::BTreeSet::new();
            while let Some(key) = a.next_key::<String>()? {
                if !keys.insert(key) {
                    return Err(serde::de::Error::custom("duplicate key"));
                }
                a.next_value::<Unique>()?;
            }
            Ok(Unique)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Unique, A::Error> {
            while a.next_element::<Unique>()?.is_some() {}
            Ok(Unique)
        }
        fn visit_bool<E>(self, _: bool) -> std::result::Result<Unique, E> {
            Ok(Unique)
        }
        fn visit_i64<E>(self, _: i64) -> std::result::Result<Unique, E> {
            Ok(Unique)
        }
        fn visit_u64<E>(self, _: u64) -> std::result::Result<Unique, E> {
            Ok(Unique)
        }
        fn visit_f64<E>(self, _: f64) -> std::result::Result<Unique, E> {
            Ok(Unique)
        }
        fn visit_str<E>(self, _: &str) -> std::result::Result<Unique, E> {
            Ok(Unique)
        }
        fn visit_unit<E>(self) -> std::result::Result<Unique, E> {
            Ok(Unique)
        }
    }
    serde_json::from_slice::<Unique>(bytes).map_err(|_| "INVALID_JSON")?;
    serde_json::from_slice(bytes).map_err(|_| "INVALID_JSON")
}

pub fn replace_checked(path: &Path, expected: &[u8], bytes: &[u8]) -> Result<()> {
    replace_inner(path, expected, bytes, true)
}

/// Legacy files inside an owner-only folder may have the original process umask.
pub fn replace_in_private_folder(path: &Path, expected: &[u8], bytes: &[u8]) -> Result<()> {
    local::owned(path.parent().ok_or("UNSAFE_PATH")?, true)?;
    local::owned(path, false)?;
    replace_inner(path, expected, bytes, false)
}
fn replace_inner(path: &Path, expected: &[u8], bytes: &[u8], private: bool) -> Result<()> {
    let parent = path.parent().ok_or("UNSAFE_PATH")?;
    check_path(path)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|_| "CREATE_FAILED")?;
    #[cfg(windows)]
    windows::restrict_new(staged.path(), false)?;
    staged.write_all(bytes).map_err(|_| "WRITE_FAILED")?;
    staged.as_file().sync_all().map_err(|_| "WRITE_FAILED")?;
    if read_regular(path, expected.len(), private)? != expected {
        return Err("OUTPUT_CONFLICT");
    }
    staged.persist(path).map_err(|_| "WRITE_FAILED")?;
    if read_regular(path, bytes.len(), true)? != bytes {
        return Err("READBACK_MISMATCH");
    }
    #[cfg(unix)]
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|_| "WRITE_FAILED")?;
    Ok(())
}

/// Caller holds the shared file lock and supplies bytes read from the registered document.
pub fn replace_owned(path: &Path, expected: &[u8], bytes: &[u8]) -> Result<()> {
    local::owned(path, false)?;
    replace_inner(path, expected, bytes, false)
}

#[cfg(windows)]
pub use windows::check_socket;
