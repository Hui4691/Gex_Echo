//! Decoder shared by the historical default build and the offline test client.
//! No process, route selection or access to a live invocation.
use super::frames::{check, text};
use gex_platform::Result;
use serde_json::{Value, json};

pub(super) fn review(rows: &[Value]) -> Result<String> {
    const BLOCKED: &str = "BLOCKED_RUNTIME";
    let last = rows.last().ok_or(BLOCKED)?;
    let mut results = 0;
    for row in rows {
        match row["type"].as_str() {
            Some("system") if row["subtype"] == "init" => {
                for key in ["tools", "mcp_servers"] {
                    check(row[key].is_null() || row[key] == json!([]))?;
                }
            }
            Some("assistant") => {
                for part in row["message"]["content"].as_array().ok_or(BLOCKED)? {
                    check(!part["type"].as_str().ok_or(BLOCKED)?.contains("tool"))?;
                }
            }
            Some("result") => results += 1,
            _ => {}
        }
    }
    check(
        results == 1
            && last["type"] == "result"
            && last["subtype"] == "success"
            && last["is_error"] == false
            && last["num_turns"] == 1,
    )?;
    text(last["result"].as_str().ok_or(BLOCKED)?)
}
