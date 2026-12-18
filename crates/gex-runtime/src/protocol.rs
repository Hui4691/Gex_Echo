use super::*;
#[cfg(target_os = "linux")]
use gex_platform::decode;
#[cfg(any(test, not(feature = "pi-runtime")))]
mod archive;
mod frames;

// Convert all client diagnostics into fixed codes. Raw stdout and stderr may
// include prompt text, credentials, file names, and private client settings.
pub fn answer(raw: &[u8], harness: &str) -> Result<String> {
    response(raw, harness).map(|(text, _)| text)
}

pub(crate) fn response(raw: &[u8], harness: &str) -> Result<(String, Value)> {
    let rows = frames::rows(raw)?;
    let last = rows.last().ok_or(BLOCKED)?;
    let text = match harness {
        "codex" => {
            check(last["type"] == "turn.completed")?;
            let mut result = None;
            let mut turns = 0;
            for row in &rows {
                let kind = row["type"].as_str().ok_or(BLOCKED)?;
                match kind {
                    "error" | "turn.failed" => return Err(BLOCKED),
                    "turn.completed" => turns += 1,
                    "item.started" | "item.completed" => {
                        let item = &row["item"];
                        match item["type"].as_str(){
                            Some("agent_message")=>{
                                if kind=="item.completed"{
                                    check(result.is_none())?;
                                    result=Some(item["text"].as_str().ok_or(BLOCKED)?);
                                }
                            }
                            Some("reasoning")=>{},
                            Some("error") if item["message"].as_str().is_some_and(|s|s.starts_with("Code Mode is unavailable because code-mode host is disabled."))=>{},
                            _=>return Err(BLOCKED)
                        }
                    }
                    "thread.started" | "turn.started" => {}
                    _ => return Err(BLOCKED),
                }
            }
            check(turns == 1)?;
            frames::text(result.ok_or(BLOCKED)?)?
        }
        #[cfg(not(feature = "pi-runtime"))]
        "claude-code" => archive::review(&rows)?,
        _ => return Err(BLOCKED),
    };
    Ok((text, super::meter::reported(&rows, harness)))
}
fn number(data: &[u8], offset: usize) -> Result<u32> {
    let bytes = data.get(offset..offset + 4).ok_or(BLOCKED)?;
    Ok(u32::from_be_bytes(bytes.try_into().map_err(|_| BLOCKED)?))
}
fn png(data: &[u8]) -> Result<()> {
    check((57..=5 * 1024 * 1024).contains(&data.len()) && data.starts_with(b"\x89PNG\r\n\x1a\n"))?;
    let mut pos = 8;
    let mut pixels = false;
    while pos + 12 <= data.len() {
        let size = number(data, pos)? as usize;
        let end = (pos + 8)
            .checked_add(size)
            .filter(|i| *i <= data.len() - 4)
            .ok_or(BLOCKED)?;
        check(crc32fast::hash(&data[pos + 4..end]) == number(data, end)?)?;
        let kind = &data[pos + 4..pos + 8];
        if pos == 8 {
            check(kind == b"IHDR" && size == 13)?;
            for offset in [16, 20] {
                check((1..=8000).contains(&number(data, offset)?))?;
            }
        } else {
            match kind {
                b"IEND" => return check(size == 0 && end + 4 == data.len() && pixels),
                b"IDAT" => pixels |= size > 0,
                b"IHDR" | b"acTL" => return Err(BLOCKED),
                _ => {}
            }
        }
        pos = end + 4;
    }
    Err(BLOCKED)
}
pub fn manifest(images: &[&[u8]], review: bool) -> Result<Vec<String>> {
    check(images.len() <= if review { 5 } else { 4 })?;
    let mut size = 0;
    let mut hashes = vec![];
    for image in images {
        png(image)?;
        size += image.len();
        check(size <= 9 * 1024 * 1024)?;
        hashes.push(sha256(image));
    }
    Ok(hashes)
}

#[cfg(test)]
mod receipt_tests {
    use super::*;
    #[test]
    fn usage_only_comes_from_a_valid_terminal_event() {
        let worker=br#"{"type":"item.completed","item":{"type":"agent_message","text":"{\"usage\":{\"input_tokens\":999}}"}}
{"type":"turn.completed","usage":{"input_tokens":120,"cached_input_tokens":40,"output_tokens":2}}"#;
        let (_, m) = response(worker, "codex").unwrap();
        assert_eq!(m["input_tokens"], 120);
        assert_eq!(m["cache_read_tokens"], 40);
        let review=br#"{"type":"result","subtype":"success","num_turns":1,"is_error":false,"result":"{}","usage":{"input_tokens":3,"cache_read_input_tokens":11,"cache_creation_input_tokens":7,"output_tokens":4},"total_cost_usd":0.25}"#;
        let rows = frames::rows(review).unwrap();
        assert_eq!(archive::review(&rows).unwrap(), "{}");
        let m = crate::meter::reported(&rows, "claude-code");
        #[cfg(not(feature = "pi-runtime"))]
        assert_eq!(response(review, "claude-code").unwrap().1, m);
        #[cfg(feature = "pi-runtime")]
        assert!(response(review, "claude-code").is_err());
        assert_eq!(m["input_tokens"], 21);
        assert_eq!(m["cost_usd"], 0.25);
        assert!(
            response(
                br#"{"type":"turn.failed","usage":{"input_tokens":99}}"#,
                "codex"
            )
            .is_err()
        );
    }
}

// Separate offline audit. The ordinary no-tools decoder above stays closed.
#[cfg(target_os = "linux")]
mod worker;
#[cfg(target_os = "linux")]
pub use worker::worker_trace;
#[cfg(all(test, feature = "pi-runtime"))]
#[test]
fn reject_foreign_frames() {
    let item = json!({"type": "item.completed", "item": {"type": "agent_message", "text": "{}"}})
        .to_string();
    let done = json!({"type": "turn.completed"}).to_string();
    let foreign = json!({"type": "result", "subtype": "success", "is_error": false, "num_turns": 1, "result": "{}"}).to_string();
    let valid = format!("{}\n{}", item, done);
    assert!(answer(valid.as_bytes(), "codex").is_ok());
    let prefixed = format!("{}\n{}\n{}", foreign, item, done);
    assert!(answer(prefixed.as_bytes(), "codex").is_err());
    let inserted = format!("{}\n{}\n{}", item, foreign, done);
    assert!(answer(inserted.as_bytes(), "codex").is_err());
    assert!(answer(foreign.as_bytes(), "claude-code").is_err());
}
