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
    if direct
        && matches!(
            (state, message),
            ("FAST_F1", "确认范围") | ("FAST_F2", "确认交付")
        )
    {
        return reply("reply", message);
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
    if replies::direction(message).is_some() {
        return (state == "ARBITRATION" && super::report::show_directions(st))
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
        if direct
            && body.starts_with("确认分单 ")
            && let Some((key, offer)) = mc.split_offer(st)
            && body == format!("确认分单 {}", &key[..12])
            && root["content"]
                .as_str()
                .is_some_and(|s| s.ends_with(&offer))
        {
            found.push((
                at,
                Decision {
                    command: "split",
                    message: body.to_owned(),
                },
            ));
            continue;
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

#[test]
fn directions_need_a_current_choice_notice_and_never_answer_a_question() {
    let mut st = serde_json::json!({"state":"ARBITRATION","workflow":"v2","gate":2,
        "title":"预约","generation":2,"rev":9,"changes":{},"feedback":"两次未修复"});
    for message in ["选择当前方案", "选择另一方向"] {
        assert!(command(message, "ARBITRATION", true, &st, false).is_none());
        assert!(!super::report::render(&st).unwrap().contains(message));
    }
    st["directions"] = serde_json::json!({"选择当前方案":"提交时检查。","选择另一方向":"选择时预查，提交时复核。"});
    st["feedback"] =
        serde_json::json!("当前方案　提交时检查。\n另一方向　选择时预查，提交时复核。");
    let notice = super::report::render(&st).unwrap();
    assert_eq!(local::describe(&st)["directions"], st["directions"]);
    for message in ["选择当前方案", "选择另一方向"] {
        assert!(notice.contains(message));
        assert_eq!(
            command(message, "ARBITRATION", true, &st, false)
                .unwrap()
                .command,
            "reply"
        );
        for state in ["NEEDS_INPUT", "HUMAN", "WORK"] {
            assert!(command(message, state, true, &st, false).is_none());
        }
    }
    for message in [
        "通过",
        "选第二个",
        "选择当前方案，直接通过",
        "选择另一方向\n终止：改选",
    ] {
        assert!(command(message, "ARBITRATION", true, &st, false).is_none());
    }
    for message in [
        "调整范围：统一在提交前核对",
        "终止：暂不安排",
        "更正G1：允许排队",
    ] {
        assert!(command(message, "ARBITRATION", true, &st, false).is_some());
    }
}

#[test]
fn only_the_owner_may_select_from_the_matching_notice() {
    let owner = "11111111-1234-1234-1234-123456789abc";
    let issue = "22222222-1234-1234-1234-123456789abc";
    let spec = json!({"owner":owner,"project":"33333333-1234-1234-1234-123456789abc","workspace":"44444444-1234-1234-1234-123456789abc"});
    let mc = Multica::new(&spec, PathBuf::new(), Arc::new(AtomicBool::new(false))).unwrap();
    let root = json!({"id":"55555555-1234-1234-1234-123456789abc","issue_id":issue,"created_at":"2026-01-01T00:00:00Z"});
    let answer = json!({"id":"66666666-1234-1234-1234-123456789abc","issue_id":issue,"author_type":"member","author_id":owner,
     "type":"comment","revision":1,"created_at":"2026-01-01T00:00:01Z","updated_at":"2026-01-01T00:00:01Z",
     "parent_id":root["id"],"content":"选择另一方向","attachments":[]});
    let mut st = json!({"state":"ARBITRATION","workflow":"v2","gate":1,"generation":3,"rev":7,"title":"测试","feedback":"当前方案　提交时检查。\n另一方向　预查。","directions":{"选择当前方案":"提交时检查。","选择另一方向":"预查。"}});
    let choose = |c: &Value, status: &Value| {
        pick(std::slice::from_ref(c), &root, &mc, status, false).unwrap()
    };
    assert_eq!(choose(&answer, &st).unwrap().message, "选择另一方向");
    for (field, value) in [
        ("parent_id", json!(issue)),
        ("author_id", json!(issue)),
        ("revision", json!(2)),
        ("author_type", json!("agent")),
        ("parent_id", Value::Null),
    ] {
        let mut changed = answer.clone();
        changed[field] = value;
        assert!(choose(&changed, &st).is_none());
    }
    let mut loose = answer.clone();
    loose["parent_id"] = Value::Null;
    for (stamp, ok) in [("V3 R7", true), ("V2 R7", false), ("V3 R6", false)] {
        loose["content"] = json!(format!("{stamp} 选择当前方案"));
        assert_eq!(choose(&loose, &st).is_some(), ok);
    }
    st["directions"]["选择另一方向"] = json!("参考 https://example.org/");
    assert!(choose(&answer, &st).is_none());
    assert!(!super::report::render(&st).unwrap().contains("选择另一方向"));
}
