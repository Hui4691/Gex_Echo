use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;

pub(super) fn verify_files(
    worker: &Path,
    reviewer: &Path,
    left: &Path,
    right: &Path,
) -> Result<(), &'static str> {
    let uid = rustix::process::getuid().as_raw();
    let ok_owner = |m: &std::fs::Metadata| {
        let u = m.uid();
        (u == uid || u == 0) && (m.mode() & 0o022) == 0
    };
    let bin = |p: &Path, err: &'static str| -> Result<std::fs::Metadata, &'static str> {
        gex_platform::check_path(p).map_err(|_| err)?;
        let m = std::fs::symlink_metadata(p).map_err(|_| err)?;
        if !m.file_type().is_file() || !ok_owner(&m) || (m.mode() & 0o111) == 0 {
            return Err(err);
        }
        Ok(m)
    };
    let wm = bin(worker, "WORKER_BINARY")?;
    let rm = bin(reviewer, "PI_BINARY")?;

    let pkg = reviewer.with_file_name("package.json");
    gex_platform::check_path(&pkg).map_err(|_| "PI_BINARY")?;
    let pm = std::fs::symlink_metadata(&pkg).map_err(|_| "PI_BINARY")?;
    if !pm.file_type().is_file() || !ok_owner(&pm) {
        return Err("PI_BINARY");
    }
    if wm.dev() == rm.dev() && wm.ino() == rm.ino() {
        return Err("ROUTE_ALIAS");
    }

    let sock = |p: &Path, err: &'static str| -> Result<std::fs::Metadata, &'static str> {
        gex_platform::check_path(p).map_err(|_| err)?;
        let m = std::fs::symlink_metadata(p).map_err(|_| err)?;
        if !m.file_type().is_socket() || m.uid() != uid || (m.mode() & 0o077) != 0 {
            return Err(err);
        }
        let parent = p.parent().ok_or(err)?;
        let dir = std::fs::symlink_metadata(parent).map_err(|_| err)?;
        if dir.uid() != uid || dir.mode() & 0o077 != 0 {
            return Err(err);
        }
        Ok(m)
    };
    let lm = sock(left, "WORKER_ENDPOINT")?;
    let rmm = sock(right, "PI_ENDPOINT")?;
    if lm.dev() == rmm.dev() && lm.ino() == rmm.ino() {
        return Err("ROUTE_ALIAS");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::verify_files;
    use std::{
        fs,
        os::unix::{
            fs::{PermissionsExt, symlink},
            net::UnixListener,
        },
        path::Path,
    };
    use tempfile::tempdir;

    fn perm(p: &Path, m: u32) {
        fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
    }

    #[test]
    fn filesystem_pair_verifier() {
        let t = tempdir().unwrap();
        let d = t.path().join("p");
        fs::create_dir(&d).unwrap();
        perm(&d, 0o700);
        let (w, r, pkg, l, r2) = (
            d.join("w"),
            d.join("r"),
            d.join("package.json"),
            d.join("l"),
            d.join("r2"),
        );
        fs::write(&w, b"").unwrap();
        perm(&w, 0o700);
        fs::write(&r, b"").unwrap();
        perm(&r, 0o700);
        fs::write(&pkg, b"{}").unwrap();
        perm(&pkg, 0o644);
        let _l1 = UnixListener::bind(&l).unwrap();
        let _l2 = UnixListener::bind(&r2).unwrap();
        perm(&l, 0o600);
        perm(&r2, 0o600);
        assert!(verify_files(&w, &r, &l, &r2).is_ok());

        let sym = d.join("sym");
        symlink(&w, &sym).unwrap();
        assert!(verify_files(&sym, &r, &l, &r2).is_err());
        fs::remove_file(&sym).unwrap();
        assert!(verify_files(&w, &r, &l, &r2).is_ok());

        let alias = d.join("alias");
        fs::hard_link(&w, &alias).unwrap();
        assert!(verify_files(&w, &alias, &l, &r2).is_err());
        fs::remove_file(&alias).unwrap();
        assert!(verify_files(&w, &r, &l, &r2).is_ok());

        let salias = d.join("salias");
        fs::hard_link(&l, &salias).unwrap();
        assert!(verify_files(&w, &r, &l, &salias).is_err());
        fs::remove_file(&salias).unwrap();
        assert!(verify_files(&w, &r, &l, &r2).is_ok());

        perm(&d, 0o755);
        assert!(verify_files(&w, &r, &l, &r2).is_err());
        perm(&d, 0o700);
        assert!(verify_files(&w, &r, &l, &r2).is_ok());

        perm(&pkg, 0o666);
        assert!(verify_files(&w, &r, &l, &r2).is_err());
        perm(&pkg, 0o644);
        assert!(verify_files(&w, &r, &l, &r2).is_ok());
    }
}
