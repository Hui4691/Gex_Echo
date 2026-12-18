//! Only the owner may answer an unchanged, version-bound notice.
use super::*;
use gex_core::replies;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub struct Decision {
    pub command: &'static str,
    pub message: String,
}
fn member(c: &Value, owner: &str, issue: &str) -> bool {
    c["author_type"] == "member"
        && c["author_id"] == owner
        && c["issue_id"] == issue
        && c["type"] == "comment"
        && c["revision"] == 1
        && c["created_at"].is_string()
        && c["created_at"] == c["updated_at"]
        && absent(
            c,
            &[
                "source_task_id",
                "actor_source",
                "quick_action_id",
                "content_truncated",
                "deleted_at",
            ],
        )
}
pub fn notice(c: &Value, mc: &Multica, issue: &str) -> bool {
    member(c, &mc.owner, issue)
        || (mc.agent.as_ref().is_some_and(|a| c["author_id"] == *a)
            && c["author_type"] == "agent"
            && c["issue_id"] == issue
            && c["type"] == "comment"
            && c["revision"] == 1
            && absent(c, &["deleted_at", "content_truncated"])
            && c["created_at"] == c["updated_at"])
}
fn order(c: &Value) -> Option<(OffsetDateTime, u64)> {
    let uid = uuid(&c["id"]).ok()?;
    let time = OffsetDateTime::parse(c["created_at"].as_str()?, &Rfc3339).ok()?;
    let tick = if &uid[14..15] == "7" && "89ab".contains(&uid[19..20]) {
        u64::from_str_radix(&uid[..13].replace('-', ""), 16).ok()?
    } else {
        0
    };
    Some((time, tick))
}
pub fn signature(c: &Value) -> Result<String> {
    let mut values = vec!["id", "issue_id", "author_id", "created_at", "content"];
    if c["author_type"] == "agent" {
        values.extend(["parent_id", "source_task_id"]);
    }
    let mut row = values.iter().map(|k| c[*k].clone()).collect::<Vec<_>>();
    let mut files = vec![];
    for f in array(&c["attachments"])? {
        files.push((
            uuid(&f["id"])?,
            text(&f["filename"])?,
            f["size_bytes"].as_u64().ok_or("MULTICA_FILES")?,
            uuid(&f["comment_id"])?,
        ));
    }
    files.sort();
    row.push(json!(files));
    digest(&json!(row))
}
fn command(
    message: &str,
    state: &str,
    direct: bool,
    st: &Value,
    refresh: bool,
) -> Option<Decision> {
    let reply = |command, body: &str| {
        Some(Decision {
            command,
            message: body.into(),
        })
    };
    if message.is_empty() || message.chars().count() > 8000 {
        return None;
    }
    if super::report::paused(state).is_some() && message == "重试" {
        return reply("retry", message);
    }
    if state == "DEFERRED" {
        let reason = message
            .strip_prefix("恢复")?
            .strip_prefix(['：', ':'])?
            .trim();
        return (!reason.is_empty())
            .then(|| reply("reply", message))
            .flatten();
    }
    if !matches!(state, "NEEDS_INPUT" | "ARBITRATION" | "HUMAN") {
        return None;
    }
    if message
        .strip_prefix("更正")
        .is_some_and(|s| s.trim_start().starts_with(['G', 'g']))
    {
        let (gate, _) = replies::correction(message)?;
        return (st["workflow"] == "v2" && st["gate"].as_u64()? >= u64::from(gate))
            .then(|| reply("reply", message))
            .flatten();
    }
    if state == "NEEDS_INPUT" {
        if let Some(s) = message
            .strip_prefix("补充")
            .and_then(|v| v.strip_prefix(['：', ':']))
        {
            return (!s.trim().is_empty())
                .then(|| reply("answer", s.trim()))
                .flatten();
        }
        if direct
            && message != "补充"
            && ![
                "通过",
                "批准",
                "同意通过",
                "确认",
                "退回",
                "调整范围",
                "终止",
                "重试",
            ]
            .iter()
            .any(|p| message.starts_with(p))
        {
            return reply("answer", message);
        }
        return None;
    }
    if refresh && state == "HUMAN" && direct && message == "更新材料" && st["workflow"] == "v2"
    {
        return reply("reply", message);
    }
    let changes = st["changes"]
        .as_object()?
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    let (action, _, _) = replies::parse(message, &changes).ok()?;
    match (state, action.as_str()) {
        ("HUMAN", "APPROVE" | "RETURN") | ("ARBITRATION", "CHANGE_SCOPE" | "CANCEL") => {
            reply("reply", message)
        }
        ("HUMAN", "DEFER" | "CANCEL") if st["workflow"] == "v2" && st["gate"] == 1 => {
            reply("reply", message)
        }
        _ => None,
    }
}
pub fn pick(
    cs: &[Value],
    root: &Value,
    mc: &Multica,
    st: &Value,
    refresh: bool,
) -> Result<Option<Decision>> {
    let issue = uuid(&root["issue_id"])?;
    let state = text(&st["state"])?;
    let start = order(root).ok_or("MULTICA_TIME")?;
    let marker = format!("V{} R{} ", st["generation"], st["rev"]);
    let mut found = vec![];
    for c in cs {
        if c["id"] == root["id"] || !member(c, &mc.owner, issue) || !absent(c, &["attachments"]) {
            continue;
        }
        let direct = c["parent_id"] == root["id"];
        if !direct && !c["parent_id"].is_null() {
            continue;
        }
        let Some(at) = order(c) else { continue };
        if at < start || (!direct && at == start) {
            continue;
        }
        let Some(mut body) = c["content"].as_str().map(str::trim) else {
            continue;
        };
        if !direct
            && (matches!(state, "HUMAN" | "ARBITRATION" | "DEFERRED")
                || (state == "NEEDS_INPUT"
                    && !body.starts_with("补充：")
                    && !body.starts_with("补充:")))
        {
            let Some(s) = body.strip_prefix(&marker) else {
                continue;
            };
            body = s.trim();
        }
        if let Some(d) = command(body, state, direct, st, refresh) {
            if d.message == "更新材料" {
                return Ok(Some(d));
            }
            found.push((at, d));
        }
    }
    Ok(found.into_iter().min_by_key(|v| v.0).map(|(_, d)| d))
}
