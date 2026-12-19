//! Match the declared tool and arguments to the private relay before each
//! read. Verify the entire transcript again before accepting a draft.
use super::*;
use gex_platform::decode;
use std::{
    io::Write,
    os::unix::net::{UnixListener, UnixStream},
};
pub(super) const CONFIG: &str = r#"
[mcp_servers.gex]
command="/trial"
args=["snapshot","W","stage"]
cwd="/agent"
enabled_tools=["search_code","search_knowledge","read_source","read_skill","submit_gate"]
default_tools_approval_mode="approve"
required=true
"#;
fn hash(v: &Value) -> Result<String> {
    digest(v).map_err(|_| BLOCKED)
}

pub(super) fn run(
    cmd: &mut Command,
    prompt: &str,
    deadline: Instant,
    cancel: &AtomicBool,
    socket: &mut pi::Bridge<'_>,
    root: &Path,
) -> Result<(String, Value)> {
    let listener = UnixListener::bind(root.join("permit")).map_err(|_| BLOCKED)?;
    listener.set_nonblocking(true).map_err(|_| BLOCKED)?;
    let mut permits: Option<UnixStream> = None;
    let mut attempts = Vec::new();
    let mut receipt = None;
    let mut message = None;
    let raw = process::pump(
        cmd,
        prompt.as_bytes(),
        deadline,
        cancel,
        Some(&mut |line| {
            let row = decode(line)?;
            let item = &row["item"];
            match (row["type"].as_str(), item["type"].as_str()) {
                (Some("item.started"), Some("mcp_tool_call")) => {
                    if item["server"] != "gex"
                        || !item["tool"]
                            .as_str()
                            .is_some_and(|s| pi::TOOLS.contains(&s))
                    {
                        return Err("WORKER_TOOL");
                    }
                    check(
                        item["status"] == "in_progress"
                            && receipt.is_none()
                            && message.is_none()
                            && attempts.len() < 14,
                    )?;
                    let name = string(&item["tool"])?;
                    let args = &item["arguments"];
                    let (id, result) = socket.deliver(name, args, cancel, deadline)?;
                    // The private gateway connects before spawning Codex. No credit
                    // on failed dispatch, unknown tools or receipt-only terminals.
                    if permits.is_none() {
                        permits = Some(listener.accept().map_err(|_| BLOCKED)?.0);
                    }
                    permits
                        .as_mut()
                        .ok_or(BLOCKED)?
                        .write_all(&[1])
                        .map_err(|_| BLOCKED)?;
                    attempts.push(json!({"request":hash(&id)?,"args":hash(&json!([name,args]))?,"tool":name,"result":hash(&result)?,"error":result["error"]}));
                    if name == "submit_gate" && result["receipt"].is_string() {
                        receipt = Some(result);
                    }
                }
                (Some("item.completed"), Some("agent_message")) => {
                    check(receipt.is_some() && message.is_none())?;
                    message = Some(string(&item["text"])?.to_owned());
                }
                (Some("item.completed"), Some("mcp_tool_call"))
                | (Some("thread.started" | "turn.started" | "turn.completed"), None) => {}
                _ => return Err("WORKER_EVENT"),
            }
            Ok(false)
        }),
        true,
    )?;
    let mut meter = protocol::worker_trace(&raw, &attempts, &receipt.ok_or("NO_SUBMISSION")?)
        .map_err(|_| "WORKER_RECEIPT")?;
    meter["tools"] = json!(attempts.len());
    Ok((message.ok_or("WORKER_RECEIPT")?, meter))
}
