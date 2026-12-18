//! Cross-check Codex exec events against the supervisor's ordered MCP log.
//! Checking a transcript does not authorize a tool or publish a candidate.
use super::*;
use std::collections::BTreeSet;

fn hash(v: &Value) -> Result<String> {
    digest(v).map_err(|_| BLOCKED)
}
fn field(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| !s.is_empty()).ok_or(BLOCKED)
}
fn parse(v: &Value) -> Result<Value> {
    decode(field(v)?.as_bytes()).map_err(|_| BLOCKED)
}

/// Only the host supplies attempts (trial/session.rs) and the staged receipt.
/// Require one completed turn, paired calls and a single terminal receipt.
pub fn worker_trace(raw: &[u8], attempts: &[Value], receipt: &Value) -> Result<Value> {
    check(raw.len() <= 8 * 1024 * 1024 && (1..=14).contains(&attempts.len()))?;
    let pin = field(&receipt["receipt"])?;
    check(
        pin.len() == 64
            && pin.bytes().all(|c| c.is_ascii_hexdigit())
            && *receipt == json!({"receipt":pin}),
    )?;
    let mut lines = std::str::from_utf8(raw).map_err(|_| BLOCKED)?.lines();
    let mut next = || decode(lines.next().ok_or(BLOCKED)?.as_bytes()).map_err(|_| BLOCKED);
    let start = next()?;
    check(start["type"] == "thread.started")?;
    field(&start["thread_id"])?;
    check(next()?["type"] == "turn.started")?;
    let mut ids = BTreeSet::new();
    let mut requests = BTreeSet::new();
    let mut corrected = false;
    for (index, expected) in attempts.iter().enumerate() {
        let row = next()?;
        let item = &row["item"];
        let name = field(&item["tool"])?;
        let args = &item["arguments"];
        check(
            row["type"] == "item.started"
                && item["type"] == "mcp_tool_call"
                && item["status"] == "in_progress"
                && item["server"] == "gex"
                && item["error"].is_null()
                && item["result"].is_null()
                && ids.insert(field(&item["id"])?.to_owned())
                && args.is_object()
                && crate::pi::TOOLS.contains(&name)
                && expected["tool"] == name
                && requests.insert(field(&expected["request"])?)
                && expected["args"] == hash(&json!([name, args]))?,
        )?;
        let end = next()?;
        let done = &end["item"];
        check(
            end["type"] == "item.completed"
                && done["status"] == "completed"
                && done["error"].is_null()
                && ["type", "id", "server", "tool", "arguments"]
                    .iter()
                    .all(|&k| done[k] == item[k]),
        )?;
        let result = &done["result"];
        let [text] = result["content"].as_array().ok_or(BLOCKED)?.as_slice() else {
            return Err(BLOCKED);
        };
        check(text["type"] == "text" && result["structured_content"].is_null())?;
        let value = parse(&text["text"])?;
        check(
            value.is_object()
                && expected["result"] == hash(&value)?
                && expected["error"] == value["error"],
        )?;
        if index + 1 == attempts.len() {
            check(name == "submit_gate" && args["kind"] == "W" && value == *receipt)?;
        } else if name == "submit_gate" {
            check(
                !corrected
                    && args["kind"] == "W"
                    && value["field"] == "payload"
                    && value.get("receipt").is_none(),
            )?;
            field(&value["error"])?;
            corrected = true;
        }
    }
    let row = next()?;
    let msg = &row["item"];
    check(
        row["type"] == "item.completed"
            && msg["type"] == "agent_message"
            && ids.insert(field(&msg["id"])?.to_owned())
            && parse(&msg["text"])? == *receipt,
    )?;
    let end = next()?;
    check(end["type"] == "turn.completed" && lines.next().is_none())?;
    let meter = crate::meter::reported(&[end], "codex");
    check(meter["uncached_input_tokens"].is_u64() && meter["output_tokens"].is_u64())?;
    Ok(meter)
}

#[cfg(test)]
mod tests;
