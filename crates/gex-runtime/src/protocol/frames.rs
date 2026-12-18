//! Shared validation for line-oriented client output and offline fixtures.
use gex_platform::{Result, decode};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

const BLOCKED: &str = "BLOCKED_RUNTIME";
pub(super) fn check(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(BLOCKED) }
}

pub(super) fn rows(raw: &[u8]) -> Result<Vec<Value>> {
    let rows = std::str::from_utf8(raw)
        .map_err(|_| BLOCKED)?
        .lines()
        .filter(|s| !s.trim().is_empty())
        .map(|s| decode(s.as_bytes()).map_err(|_| BLOCKED))
        .collect::<Result<Vec<_>>>()?;
    check(!rows.is_empty() && rows.iter().all(Value::is_object))?;
    Ok(rows)
}

pub(super) fn text(raw: &str) -> Result<String> {
    static BLOCK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)^\x60{3}(?:json)?\s*(\{.*\})\s*\x60{3}$").unwrap());
    let raw = raw.trim();
    let text = BLOCK
        .captures(raw)
        .and_then(|c| c.get(1))
        .map_or(raw, |m| m.as_str());
    check(decode(text.as_bytes()).map_err(|_| BLOCKED)?.is_object())?;
    Ok(text.to_owned())
}
