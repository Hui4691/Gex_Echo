//! Offline benchmark. Only de-identified prompt views are sent to model clients.
//! Keep the evaluator's private labels in a separate file and bind every resumed call.
mod blind;
mod freeze;
mod metrics;
mod report;
pub mod scenarios;
mod trial;
use super::{ensure, hash};
use blind::{ballot, by_id, judge, votes};
pub use freeze::freeze;
use gex_core::{
    Encoding,
    checks::{exact, text},
    encode, sha256,
};
use gex_knowledge::catalog;
use gex_platform::{
    Result, check_path, create_once, decode, directory, local::owned, read_regular,
    replace_in_private_folder,
};
use gex_runtime::Client;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, Instant},
};

const VIEW: [&str; 4] = ["decision", "rules", "boundary", "recovery"];
const BAD: &str = "INVALID_TRIAL_INPUT";
const LIMIT: usize = 64 * 1024 * 1024;
const ISOLATION: &str = "实测上下文或隔离证据不足";
type Object = Map<String, Value>;
fn map(v: &Value) -> Result<&Object> {
    v.as_object().ok_or(BAD)
}
fn list(v: &Value) -> Result<&[Value]> {
    v.as_array().map(Vec::as_slice).ok_or(BAD)
}
fn num(v: &Value) -> Result<f64> {
    v.as_f64().filter(|x| x.is_finite()).ok_or(BAD)
}
fn fallback(v: &Value, key: &str, other: Value) -> Value {
    v.get(key).cloned().unwrap_or(other)
}
fn filled(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(_) => v.as_f64() != Some(0.0),
        Value::String(s) => !s.trim().is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Array(a) => !a.is_empty(),
    }
}
fn token<const N: usize>() -> Result<String> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|_| "NO_ENTROPY")?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}
fn shuffle(rows: &mut [Value]) -> Result<()> {
    for i in (1..rows.len()).rev() {
        let limit = (i + 1) as u64;
        loop {
            let x = getrandom::u64().map_err(|_| "NO_ENTROPY")?;
            if x < u64::MAX - u64::MAX % limit {
                rows.swap(i, (x % limit) as usize);
                break;
            }
        }
    }
    Ok(())
}
fn fingerprint(routes: &Value) -> Result<String> {
    Ok(sha256(
        encode(routes, Encoding::Routes)
            .map_err(|_| BAD)?
            .as_bytes(),
    ))
}
pub fn read(path: &Path) -> Result<Value> {
    let path = std::path::absolute(path).map_err(|_| BAD)?;
    decode(&read_regular(&path, LIMIT, false)?)
}
struct Folder {
    path: PathBuf,
    _lock: File,
}
impl Folder {
    fn open(path: &Path) -> Result<Self> {
        let path = std::path::absolute(path).map_err(|_| BAD)?;
        owned(&path, true)?;
        let lock = File::open(&path).map_err(|_| BAD)?;
        lock.try_lock().map_err(|_| "TRIAL_BUSY")?;
        Ok(Self { path, _lock: lock })
    }
    fn file(&self, name: &str) -> PathBuf {
        self.path.join(format!("{name}.json"))
    }
    fn exists(&self, name: &str) -> Result<bool> {
        let path = self.file(name);
        check_path(&path)?;
        path.try_exists().map_err(|_| BAD)
    }
    fn load(&self, name: &str) -> Result<Value> {
        read(&self.file(name))
    }
    fn optional(&self, name: &str, default: Value) -> Result<Value> {
        if self.exists(name)? {
            self.load(name)
        } else {
            Ok(default)
        }
    }
    fn write(&self, name: &str, value: &Value) -> Result<()> {
        let path = self.file(name);
        let data = format!("{value:#}\n");
        ensure(data.len() <= LIMIT, "FILE_SIZE")?;
        if self.exists(name)? {
            let prior = read_regular(&path, LIMIT, false)?;
            replace_in_private_folder(&path, &prior, data.as_bytes())
        } else {
            create_once(&path, data.as_bytes())
        }
    }
}

pub struct Trial {
    folder: Folder,
    pack: Value,
    answers: Value,
    pin: String,
}
impl Trial {
    pub fn open(path: &Path) -> Result<Self> {
        let folder = Folder::open(path)?;
        let mut pack = folder.load("inputs")?;
        let answers = folder.load("answers")?;
        let pin = hash(&json!([pack, answers]))?;
        ensure(folder.load("pin")? == pin, "FROZEN_INPUT_CHANGED")?;
        ensure(!folder.exists("invalid")?, "CONTAMINATED_SAMPLE")?;
        ensure(
            matches!(pack["mode"].as_str(), Some("holdout" | "regression")),
            BAD,
        )?;
        let keys = map(&answers["keys"])?;
        text(&answers["marker"])?;
        if folder.exists("regression")? {
            pack["mode"] = json!("regression");
            pack["reason"] = folder.load("regression")?["reason"].clone();
        } else if pack["mode"] == "holdout" && !keys.values().all(freeze::original) {
            pack["mode"] = json!("regression");
            pack["reason"] = json!("缺少冻结原始资料的来源证据");
        }
        Ok(Self {
            folder,
            pack,
            answers,
            pin,
        })
    }
    pub fn retire(&self, reason: &str) -> Result<Value> {
        ensure(!reason.trim().is_empty(), "MISSING_CONTENT")?;
        let data = json!({"mode":"regression","reason":reason});
        self.folder.write("regression", &data)?;
        Ok(data)
    }
    pub fn readback(&self, token: &str) -> Result<Value> {
        let log = self.folder.load("runs")?;
        ensure(log["pin"] == self.pin, "TRIAL_CHANGED")?;
        let ballots = by_id(&self.folder.load("blind")?)?;
        let cases = by_id(&self.pack["cases"])?;
        for trial in map(&log["trials"])?.values() {
            for (key, id) in map(&trial["ids"])? {
                if id != token {
                    continue;
                }
                let case = text(&trial["case"])?;
                let entry = &trial["calls"][key];
                ensure(entry["content"] == hash(&entry["body"])?, "BAD_RECEIPT")?;
                let labels = &self.answers["keys"][case];
                ensure(
                    ballots[token] == ballot(token, &cases[case], labels, &entry["body"])?,
                    "BALLOT_CHANGED",
                )?;
                return Ok(json!({"id":token,"answer":blind::anonymous(&entry["body"])?}));
            }
        }
        Err("UNKNOWN_BALLOT")
    }
}
