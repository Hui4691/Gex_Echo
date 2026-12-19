use super::*;
pub fn paused(s: &str) -> Option<&'static str> {
    Some(match s {
        "PREVIEW_UNAVAILABLE" => "无法完成原型检查",
        "MEDIA_UNAVAILABLE" => "无法读取附图",
        "RUN_MISMATCH" => "执行回执与本次任务不符",
        "STALE_BINDING" => "执行配置已变化",
        "BLOCKED_RUNTIME" => "执行端暂时不可用",
        _ => return None,
    })
}
pub fn display(st: &Value, title: &str) -> Result<(String, &'static str)> {
    let state = text(&st["state"])?;
    if let Some(label) = progress::fast_stage(state) {
        return Ok((
            format!(
                "{label} · V{} | {}",
                number(&st["generation"])?,
                local::plain_title(title)?
            ),
            if local::auto_fast(st) {
                "doing"
            } else if state == "FAST_DONE" {
                "done"
            } else {
                "review"
            },
        ));
    }
    let label = match state {
        "WORK" if st["revisions"] != 0 || st["reason"] == "returned" => "退回修改",
        "FAST_READY" => "准备快速验收",
        "WORK" => "工作中",
        "PLAN" => "制定验收计划",
        "REVIEW" => "独立验收",
        "HUMAN" => "待本人确认",
        "DEFERRED" => "已暂缓",
        "NEEDS_INPUT" => "待补充",
        "ARBITRATION" => "待裁决",
        "CLOSED" => "已结单",
        "TRIAL_ENDED" => "试验结束",
        "CANCELLED" => "已终止",
        "PREVIEW_UNAVAILABLE" => "原型检查暂停",
        "MEDIA_UNAVAILABLE" => "材料检查暂停",
        "RUN_MISMATCH" => "执行异常",
        "STALE_BINDING" => "配置已变化",
        "BLOCKED_RUNTIME" => "执行暂停",
        _ => "待处理",
    };
    let column = if working(state) {
        "doing"
    } else if end(state) {
        "done"
    } else {
        "review"
    };
    let gate = number(&st["gate"])?;
    let name = progress::gate_name(st["workflow"] == "v2", gate as u64)?;
    Ok((
        format!(
            "第{gate}关 · {name} · {label} · V{} | {}",
            number(&st["generation"])?,
            local::plain_title(title)?
        ),
        column,
    ))
}
pub(super) fn clean(raw: &str) -> String {
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:https?|ftp)://[^\s，。；、]+").unwrap());
    let plain = raw
        .replace('\0', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = String::new();
    let mut chars = LINK
        .replace_all(&plain, "（链接省略）")
        .into_owned()
        .chars()
        .collect::<Vec<_>>();
    let mut prev = false;
    chars.push(' ');
    for pair in chars.windows(2) {
        let c = pair[0];
        out.push(match c {
            '.' if prev && pair[1].is_ascii_alphabetic() => '．',
            '@' | '[' | ']' | '<' | '>' | '&' | '`' | '\\' | '*' | '|' | '~' => {
                char::from_u32(0xfee0 + c as u32).unwrap_or(c)
            }
            _ => c,
        });
        prev = c.is_ascii_alphanumeric() || c == '-';
    }
    out
}
fn shortened(v: &Value, n: usize) -> String {
    let s = clean(v.as_str().unwrap_or(""));
    if s.chars().count() <= n {
        s
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}
fn approval(st: &Value, lines: &mut Vec<String>) -> Result<()> {
    if st["workflow"] == "v2" {
        progress::approvals(st, lines, clean, "直接回复本条通知")?;
        lines
            .last_mut()
            .ok_or("NO_NOTICE")?
            .push_str("原卡正文或附件有变更时回复「更新材料」。");
        return Ok(());
    }
    lines.push(shortened(&st["summary"], 350));
    lines.push(format!("独立验收通过　{}", shortened(&st["report"], 450)));
    let choices = map(&st["changes"])?;
    if !choices.is_empty() {
        lines.push("**本次待确认的决定**".into());
        for (key, value) in choices {
            lines.push(format!(
                "• {}　{}\n\n　复核意见　{}",
                clean(key),
                clean(string(value)?),
                shortened(&st["decision_checks"][key], 180)
            ));
        }
    }
    lines.push("请查看附件，直接回复本条通知「通过」或「退回：修改意见」。".into());
    if let Some(key) = choices.keys().next() {
        lines.push(format!(
            "默认仅本单生效。若要跨需求复用，请注明编号，例如「通过，复用 {}」。",
            clean(key)
        ));
    }
    Ok(())
}
// A masked URL or changed character must never be selected sight unseen.
pub(super) fn show_directions(st: &Value) -> bool {
    use gex_core::replies::{CURRENT, OTHER};
    st["state"] == "ARBITRATION"
        && st["workflow"] == "v2"
        && matches!(st["gate"].as_u64(), Some(1 | 2))
        && [CURRENT, OTHER].into_iter().all(|key| {
            st["directions"][key]
                .as_str()
                .is_some_and(|s| !s.is_empty() && clean(s) == s)
        })
}
pub fn render(st: &Value) -> Result<String> {
    let state = text(&st["state"])?;
    let gate = number(&st["gate"])?;
    let v2 = st["workflow"] == "v2";
    let (_, column) = display(st, text(&st["title"])?)?;
    ensure(column != "doing", "NO_NOTICE")?;
    if let Some(stage) = progress::fast_stage(state) {
        let contents = text(&st["question"])?
            .lines()
            .map(clean)
            .collect::<Vec<_>>()
            .join("\n");
        let message = format!(
            "**{stage}**　V{} R{}\n\n{contents}",
            st["generation"], st["rev"]
        );
        ensure(message.encode_utf16().count() <= 64000, "NOTICE_TOO_LONG")?;
        return Ok(message);
    }
    let title = match state {
        "HUMAN" => "待本人确认",
        "ARBITRATION" => "待本人裁决",
        "TRIAL_ENDED" => "试验结束，未正式交付",
        "NEEDS_INPUT" => "待补充",
        "DEFERRED" => "已暂缓",
        "CLOSED" => "已结单",
        "CANCELLED" => "已终止",
        _ => "已暂停",
    };
    let name = progress::gate_name(v2, gate as u64)?;
    let stage = if state == "HUMAN" && v2 {
        let gates = array(&st["review_gates"])?;
        if gates.len() > 1 {
            gates
                .iter()
                .map(|k| format!("G{k}"))
                .collect::<Vec<_>>()
                .join("、")
        } else {
            format!("G{gate} {name}")
        }
    } else {
        format!("第 {gate} 关 · {name}")
    };
    let mut lines = vec![format!(
        "**{stage} · {title}**　V{} R{}",
        st["generation"], st["rev"]
    )];
    match state {
        "HUMAN" => approval(st, &mut lines)?,
        "CLOSED" => lines.push("四关均已确认。完整交付包已校验，请在附件中下载。".into()),
        "DEFERRED" => lines.extend([
            clean(st["detail"].as_str().unwrap_or("")),
            "条件满足后回复「恢复：具体变化」，重新分析。".into(),
        ]),
        "NEEDS_INPUT" => lines.extend([
            clean(text(&st["question"])?),
            "直接回复本条通知补充，或在本卡评论「补充：具体内容」。".into(),
        ]),
        "ARBITRATION" => {
            if show_directions(st) {
                use gex_core::replies::{CURRENT, OTHER};
                lines.extend(text(&st["feedback"])?.lines().map(clean));
                lines.push(format!(
                    "回复「{CURRENT}」或「{OTHER}」，本关将按选定方向重新起草并独立验收。"
                ));
            } else {
                lines.push(clean(text(&st["feedback"])?));
            }
            lines.push("可回复「调整范围：具体说明」或「终止：原因」。".into());
        }
        "TRIAL_ENDED" => lines.push("两关试验已结束。".into()),
        "CANCELLED" => lines.push("本单已停止处理。".into()),
        "BLOCKED_RUNTIME" if progress::review_pause(st).is_some() => {
            lines.push(format!(
                "{}处理后请回复「重试」。",
                progress::review_pause(st).ok_or("NO_NOTICE")?
            ));
        }
        _ => {
            let detail = if st["detail"].is_null() {
                &st["state"]
            } else {
                &st["detail"]
            };
            lines.push(format!(
                "{}（{}）。修复后请回复「重试」。",
                paused(state).ok_or("NO_NOTICE")?,
                shortened(detail, 140)
            ));
        }
    }
    if matches!(state, "HUMAN" | "NEEDS_INPUT" | "ARBITRATION") && gate > 1 && v2 {
        lines.push("若推翻前关结论，回复「更正G1：具体变化」，将 G1 换成最早受影响的关卡。".into());
    }
    let content = lines.join("\n\n");
    ensure(content.encode_utf16().count() <= 64000, "NOTICE_TOO_LONG")?;
    Ok(content)
}
pub struct Attachment {
    pub path: PathBuf,
    pub digest: String,
    pub len: usize,
}
fn read(path: &Path) -> Result<Vec<u8>> {
    owned(path, false)?;
    Ok(read_regular(path, 40 * 1024 * 1024, false)?)
}
pub fn attachments(st: &Value) -> Result<Vec<Attachment>> {
    if st["state"] != "HUMAN" && st["state"] != "CLOSED" && st["state"] != "FAST_DONE" {
        return Ok(vec![]);
    }
    let root = Path::new(text(&st["folder"])?);
    let cid = text(&st["card"])?;
    ensure(
        root.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.ends_with(&format!(" [{cid}]"))),
        "WRONG_CARD",
    )?;
    let marker = decode(&read(&root.join(".pm-task"))?)?;
    ensure(marker == json!([cid, st["task_id"]]), "WRONG_CARD")?;
    let data = read(&root.join("进度与决策.md"))?;
    let (header, body) = std::str::from_utf8(&data)
        .map_err(|_| "STALE_PROGRESS")?
        .split_once('\n')
        .ok_or("STALE_PROGRESS")?;
    ensure(
        header
            == format!(
                "<!-- pm {} {} {} -->",
                text(&st["task_id"])?,
                st["rev"],
                sha256(body.as_bytes())
            ),
        "STALE_PROGRESS",
    )?;
    if st["state"] == "FAST_DONE" {
        let path = root.join(format!("快速交付-V{}.zip", st["generation"]));
        let bytes = read(&path)?;
        let digest = sha256(&bytes);
        ensure(
            st["fast_archive"] == digest && body.ends_with(&format!("SHA-256 `{digest}`\n")),
            "INVALID_ARCHIVE",
        )?;
        return Ok(vec![Attachment {
            path,
            digest,
            len: bytes.len(),
        }]);
    }
    if st["state"] == "CLOSED" {
        let path = root.join(format!("四关交付-V{}.zip", st["generation"]));
        let bytes = read(&path)?;
        let digest = sha256(&bytes);
        ensure(
            body.ends_with(&format!("SHA-256 `{digest}`\n")),
            "INVALID_ARCHIVE",
        )?;
        let report = gex_delivery::verify(&bytes, &digest, false)?;
        ensure(
            report["generation"] == st["generation"] && report["rev"] == st["delivery_rev"],
            "STALE",
        )?;
        return Ok(vec![Attachment {
            path,
            digest,
            len: bytes.len(),
        }]);
    }
    let mut files = vec![];
    let mut add = |row: &Value, hashes: &Value| -> Result<()> {
        let dir = root.join(format!(
            "G{}-V{}",
            number(&row["gate"])?,
            number(&row["generation"])?
        ));
        for (name, key) in map(hashes)? {
            ensure(gex_core::checks::member(name), "INVALID_MEMBER")?;
            let path = dir.join(name);
            let bytes = read(&path)?;
            let digest = sha256(&bytes);
            ensure(key == &digest, "FILE_CHANGED")?;
            files.push(Attachment {
                path,
                digest,
                len: bytes.len(),
            });
        }
        Ok(())
    };
    if st["gate"] != 4 {
        for row in array(&st["included"])? {
            add(row, &row["hashes"])?;
        }
    }
    add(st, &st["file_hashes"])?;
    ensure(!files.is_empty(), "MISSING_CONTENT")?;
    Ok(files)
}

#[cfg(test)]
#[test]
fn explain_review_pauses_without_exposing_model_text_or_suggesting_worker_changes() {
    let mut st = serde_json::json!({"state":"BLOCKED_RUNTIME","detail":"UNBOUND_REVISION",
    "title":"预约","workflow":"v2","gate":2,"generation":3,"rev":5,"feedback":"private draft"});
    let notice = render(&st).unwrap();
    assert!(notice.contains("仅重新验收") && notice.contains("重试"));
    assert!(!notice.contains("private draft") && !notice.contains("暂时不可用"));
    assert_eq!(
        local::describe(&st)["review_pause"],
        progress::review_pause(&st).unwrap()
    );
    #[cfg(feature = "pi-runtime")]
    for (code, role) in [("PI_ENDPOINT", "Pi"), ("WORKER_ENDPOINT", "Codex")] {
        st["detail"] = serde_json::json!(code);
        let notice = render(&st).unwrap();
        assert!(notice.contains(role) && notice.contains("重试"));
        assert!(!notice.contains("private draft") && !notice.contains("仅重新验收"));
        assert_eq!(
            local::describe(&st)["review_pause"],
            progress::review_pause(&st).unwrap()
        );
    }
    st["detail"] = serde_json::json!("PI_PROTOCOL");
    assert!(render(&st).unwrap().contains("暂时不可用"));
    assert!(local::describe(&st).get("review_pause").is_none());
}
