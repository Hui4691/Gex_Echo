//! Assemble a native archive from an explicit Git allowlist and its locked dependencies.
use gex_core::sha256;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[path = "../src/build_identity.rs"]
mod build_identity;
use build_identity::VERSION;

fn run(name: &str, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new(name).args(args).output()?;
    if !output.status.success() {
        return Err(format!("{name} failed: {}", String::from_utf8_lossy(&output.stderr)).into());
    }
    Ok(output.stdout)
}

fn license_files(path: &Path, nested: bool, files: &mut Vec<PathBuf>) -> Result<()> {
    for item in fs::read_dir(path)? {
        let entry = item?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if !nested
            && !["licen", "notice", "copying", "copyright"]
                .iter()
                .any(|p| name.starts_with(p))
        {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            license_files(&entry.path(), true, files)?;
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
    Ok(())
}
fn notices(target: &str) -> Result<Vec<u8>> {
    let data: Value = serde_json::from_slice(&run(
        "cargo",
        &[
            "metadata",
            "--locked",
            "--offline",
            "--format-version",
            "1",
            "--filter-platform",
            target,
        ],
    )?)?;
    let mut index = Vec::new();
    let mut entries: BTreeMap<String, usize> = BTreeMap::new();
    for krate in data["packages"].as_array().ok_or("missing packages")? {
        if krate["source"].is_null() {
            continue;
        }
        let name = krate["name"].as_str().ok_or("crate name")?;
        let version = krate["version"].as_str().ok_or("crate version")?;
        let license = krate["license"]
            .as_str()
            .ok_or_else(|| format!("Missing license for {name}"))?;
        let dir = Path::new(krate["manifest_path"].as_str().ok_or("manifest")?)
            .parent()
            .ok_or("crate root")?;
        let mut files = Vec::new();
        license_files(dir, false, &mut files)?;
        files.sort();
        let mut terms = Vec::new();
        for file in files {
            let body = fs::read_to_string(&file)?;
            if body.trim().is_empty() {
                continue;
            }
            let id = entries.len() + 1;
            terms.push(
                entries
                    .entry(body.trim().to_string())
                    .or_insert(id)
                    .to_string(),
            );
        }
        if terms.is_empty() {
            return Err(format!("Review license files for {name}").into());
        }
        index.push(format!("{name} {version}  {license}  [{}]\nhttps://crates.io/api/v1/crates/{name}/{version}/download",terms.join(", ")));
    }
    index.sort();
    let mut terms: Vec<_> = entries.into_iter().collect();
    terms.sort_by_key(|e| e.1);
    index.extend(
        terms
            .into_iter()
            .map(|(text, id)| format!("[{id}]\n{text}")),
    );
    Ok((index.join("\n\n") + "\n").into_bytes())
}

fn main() -> Result<()> {
    let out = PathBuf::from(env::args_os().nth(1).ok_or("supply an output directory")?);
    let exe = format!("gex-rs{}", env::consts::EXE_SUFFIX);
    let binary = env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or("build directory")?
        .join(&exe);
    let output = Command::new(&binary)
        .arg("--version")
        .env_clear()
        .output()?;
    if !output.status.success()
        || String::from_utf8(output.stdout)?.trim() != format!("gex-rs {VERSION}")
    {
        return Err("build the matching release binary first".into());
    }
    let info = String::from_utf8(run("rustc", &["-vV"])?)?;
    let target = info
        .lines()
        .find_map(|s| s.strip_prefix("host: "))
        .ok_or("native host")?;
    let commit = String::from_utf8(run("git", &["rev-parse", "HEAD"])?)?;
    let commit = commit.trim();
    let distribution = if cfg!(feature = "pi-runtime") {
        "community-candidate"
    } else {
        "community"
    };
    let id = format!("gex-echo-{distribution}-v{VERSION}-rust-{target}");
    if !run("git", &["status", "--porcelain", "--untracked-files=no"])?.is_empty() {
        return Err("package a clean checkout".into());
    }
    let mut files = BTreeMap::<String, Vec<u8>>::new();
    files.insert(format!("bin/{exe}"), fs::read(&binary)?);
    files.insert("THIRD-PARTY.txt".into(), notices(target)?);
    for path in include_str!("../release-files.txt").lines() {
        let name = if path == "docs/install-rust.md" {
            "INSTALL.md"
        } else {
            path
        };
        if name.contains("..")
            || name.starts_with('/')
            || name.ends_with(".py")
            || name.contains('\\')
        {
            return Err("invalid release path".into());
        }
        let path = if cfg!(feature = "pi-runtime") && name == "INSTALL.md" {
            "docs/install-paired.md"
        } else {
            path
        };
        let bytes = run("git", &["show", &format!("{commit}:{path}")])?;
        if files.insert(name.to_string(), bytes).is_some() {
            return Err("duplicate asset".into());
        }
    }
    let registry: Value = serde_json::from_slice(&files["mcp/workspaces.example.json"])?;
    if registry["projects"] != json!({}) {
        return Err("project registry must be empty".into());
    }
    let sensitive = regex::bytes::Regex::new(
        r"(?-u)/home/|/Users/|[A-Za-z]:\\Users\\|-----BEGIN (?:OPENSSH |RSA )?PRIVATE KEY-----|\bgh[pousr]_[A-Za-z0-9]{32,}",
    )?;
    let mut hashes = BTreeMap::new();
    for (name, body) in &files {
        if body.is_empty() || sensitive.is_match(body) {
            return Err(format!("review asset {name}").into());
        }
        hashes.insert(name, sha256(body));
    }
    let manifest = json!({"commit":commit,"version":VERSION,"target":target,"files":hashes});
    files.insert(
        "manifest.json".into(),
        serde_json::to_vec_pretty(&manifest)?,
    );
    fs::create_dir_all(&out)?;
    let mut temp = tempfile::NamedTempFile::new_in(&out)?;
    let mut zip = ZipWriter::new(temp.as_file_mut());
    for (name, body) in &files {
        let mode = if name.starts_with("bin/") {
            0o755
        } else {
            0o644
        };
        zip.start_file(
            format!("{id}/{name}"),
            SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .unix_permissions(mode),
        )?;
        zip.write_all(body)?;
    }
    zip.finish()?.sync_all()?;
    let mut check = ZipArchive::new(fs::File::open(temp.path())?)?;
    if check.len() != files.len() {
        return Err("archive length".into());
    }
    for (name, body) in files {
        let mut bytes = Vec::new();
        check
            .by_name(&format!("{id}/{name}"))?
            .read_to_end(&mut bytes)?;
        if bytes != body {
            return Err(format!("archive mismatch {name}").into());
        }
    }
    drop(check);
    let digest = sha256(&fs::read(temp.path())?);
    temp.persist_noclobber(out.join(format!("{id}.zip")))?;
    let mut sums = fs::File::create_new(out.join("SHA256SUMS"))?;
    writeln!(sums, "{digest}  {id}.zip")?;
    println!("{id}.zip");
    Ok(())
}
