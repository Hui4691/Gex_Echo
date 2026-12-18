//! ZIP_STORED, fixed DOS timestamp and Unix 0600 metadata. Legacy packages
//! include the writer version in their digest; keep the wire encoding stable.
//! Parsing uses zip-rs with all compression and encryption features disabled.
use super::*;
use gex_core::{Encoding, checks::member, encode};
use gex_platform::decode;
use serde_json::json;
use std::io::{Cursor, Read};
use zip::{CompressionMethod, ZipArchive};

pub const LIMIT: usize = 40 * 1024 * 1024;
const BAD: &str = "INVALID_ARCHIVE";
fn name_valid(name: &str) -> bool {
    name == "manifest.json"
        || match name.split_once('/') {
            Some(("G1" | "G2" | "G3" | "G4", name)) => member(name),
            Some(_) => false,
            None => member(name),
        }
}
fn word(data: &mut Vec<u8>, n: u16) {
    data.extend_from_slice(&n.to_le_bytes());
}
fn long(data: &mut Vec<u8>, n: u32) {
    data.extend_from_slice(&n.to_le_bytes());
}

pub fn write(manifest: &Value, files: &Value) -> Result<Vec<u8>> {
    let mut all = files.clone();
    if files.get("manifest.json").is_some() {
        return Err("INVALID_MEMBER");
    }
    all["manifest.json"] = json!(encode(manifest, Encoding::Prompt).map_err(|_| BAD)?);
    let all = all
        .as_object()
        .filter(|m| (1..=241).contains(&m.len()))
        .ok_or(BAD)?;
    let mut data = vec![];
    let mut index = vec![];
    let mut seen = BTreeSet::new();
    for (name, content) in all {
        if !name_valid(name) || !seen.insert(name.to_ascii_lowercase()) {
            return Err("INVALID_MEMBER");
        }
        let body = content.as_str().ok_or(BAD)?.as_bytes();
        if body.len() > LIMIT || data.len() + body.len() > LIMIT {
            return Err("TOO_LARGE");
        }
        let offset = data.len() as u32;
        let crc = crc32fast::hash(body);
        long(&mut data, 0x04034b50);
        long(&mut index, 0x02014b50);
        word(&mut index, 0x0314);
        for header in [&mut data, &mut index] {
            for n in [20, 0, 0, 0, 33] {
                word(header, n);
            }
            for n in [crc, body.len() as u32, body.len() as u32] {
                long(header, n);
            }
            word(header, name.len() as u16);
            word(header, 0);
        }
        for _ in 0..3 {
            word(&mut index, 0);
        }
        long(&mut index, 0o100600_u32 << 16);
        long(&mut index, offset);
        index.extend_from_slice(name.as_bytes());
        data.extend_from_slice(name.as_bytes());
        data.extend_from_slice(body);
    }
    let offset = data.len() as u32;
    data.extend_from_slice(&index);
    long(&mut data, 0x06054b50);
    for n in [0, 0, all.len() as u16, all.len() as u16] {
        word(&mut data, n);
    }
    long(&mut data, index.len() as u32);
    long(&mut data, offset);
    word(&mut data, 0);
    if data.len() > LIMIT {
        return Err("TOO_LARGE");
    }
    Ok(data)
}

pub fn read(data: &[u8]) -> Result<(Value, Value)> {
    if data.len() > LIMIT || data.len() < 22 {
        return Err(BAD);
    }
    let end = &data[data.len() - 22..];
    if end[..4] != *b"PK\x05\x06" || !(1..=241).contains(&u16::from_le_bytes([end[10], end[11]])) {
        return Err(BAD);
    }
    let mut zip = ZipArchive::new(Cursor::new(data)).map_err(|_| BAD)?;
    if !(1..=241).contains(&zip.len()) {
        return Err(BAD);
    }
    let mut seen = BTreeSet::new();
    let mut budget = LIMIT;
    let mut files = json!({});
    let mut manifest = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|_| BAD)?;
        let name = entry.name().map_err(|_| BAD)?.into_owned();
        if !name_valid(&name)
            || !seen.insert(name.to_ascii_lowercase())
            || name.as_bytes() != entry.name_raw()
            || entry.compression() != CompressionMethod::Stored
            || entry.size() != entry.compressed_size()
            || entry.size() > budget as u64
            || entry.unix_mode() != Some(0o100600)
        {
            return Err("INVALID_MEMBER");
        }
        let size = entry.size();
        let mut bytes = vec![];
        entry
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| BAD)?;
        if bytes.len() as u64 != size {
            return Err(BAD);
        }
        budget -= bytes.len();
        if name == "manifest.json" {
            manifest = Some(decode(&bytes).map_err(|_| BAD)?);
        } else {
            files[name] = Value::String(String::from_utf8(bytes).map_err(|_| BAD)?);
        }
    }
    let manifest = manifest.ok_or(BAD)?;
    if data != write(&manifest, &files)? {
        return Err("NONCANONICAL_ARCHIVE");
    }
    Ok((manifest, files))
}
