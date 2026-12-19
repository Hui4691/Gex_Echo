//! Multica quick-create is a separate run. The daemon attaches the origin
//! task and uploaded attachment ids to the single create call.
use super::*;

fn verify_run(tasks: &Value, id: &str, agent: &str, mc: &Multica) -> Result<Option<String>> {
    let mut matches = array(tasks)?.iter().filter(|r| r["id"] == id);
    let row = matches.next().ok_or("找不到本次快速建单运行。")?;
    ensure(
        row["agent_id"] == agent
            && row["workspace_id"] == mc.workspace
            && row["kind"] == "quick_create"
            && matches!(row["status"].as_str(), Some("running" | "dispatched"))
            && matches.next().is_none(),
        "运行已结束、来源冲突或不是当前工作区的快速建单。",
    )?;
    let who = &row["attribution"];
    ensure(
        who["precise"] == true
            && who["source"] == "direct_human"
            && who["initiator"]["id"] == mc.owner,
        "快速建单须由绑定的本人直接发起。",
    )?;
    if row["issue_id"].is_null() || row["issue_id"] == "" {
        Ok(None)
    } else {
        Ok(Some(uuid(&row["issue_id"])?.to_owned()))
    }
}

fn parse(frame: &Value, project: &str) -> Result<(String, String, Vec<String>)> {
    let content = &frame["message"]["content"];
    let blocks: Vec<&str> = if let Some(s) = content.as_str() {
        vec![s]
    } else {
        array(content)?
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect()
    };
    let mut parts = blocks.iter().filter_map(|s| {
        s.split_once("You are running as a quick-create assistant for a Multica workspace.")
            .map(|(_, p)| p)
    });
    let prompt = parts
        .next()
        .filter(|_| parts.next().is_none())
        .ok_or("未识别 Multica 快速建单格式。")?;
    let (raw, fields) = prompt
        .rsplit_once("\n\nField rules:\n\n")
        .ok_or("缺少快速建单字段。")?;
    let (_, request) = raw
        .split_once("\n\nUser input:\n> ")
        .ok_or("请从独立需求入口建单，暂不接子任务。")?;
    let body = request.trim();
    ensure(
        !body.is_empty() && !body.contains('\0') && body.len() <= 127 * 1024,
        "需求为空或超过建单长度上限。",
    )?;
    let title = body
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(64)
        .collect::<String>();
    let mut args = vec![
        "issue".into(),
        "create".into(),
        format!("--title={title}"),
        "--description-stdin".into(),
        "--assignee-picker".into(),
    ];
    let mut seen = false;
    for line in fields.lines() {
        if line.starts_with("- **parent**:") {
            return Err("请从独立需求入口建单，暂不接子任务。".into());
        }
        if line.starts_with("- **project**:") {
            ensure(
                !seen
                    && (line.starts_with("- **project**: omit.")
                        || line.starts_with(&format!(
                            "- **project**: required for this run. Pass `--project \"{project}\"`"
                        ))),
                "请选择绑定的私有项目。",
            )?;
            seen = true;
            args.extend(["--project".into(), project.into()]);
        }
        for field in ["priority", "due-date"] {
            if let Some(rest) = line.strip_prefix(&format!(
                "- **{field}**: required for this run. Pass `--{field} "
            )) {
                let value = rest.split_once('`').ok_or("快速建单字段格式错误。")?.0;
                ensure(
                    if field == "priority" {
                        matches!(value, "urgent" | "high" | "medium" | "low" | "none")
                    } else {
                        time::Date::parse(
                            value,
                            &time::format_description::well_known::Iso8601::DEFAULT,
                        )
                        .is_ok()
                    },
                    "优先级或截止日期无效。",
                )?;
                args.push(format!("--{field}={value}"));
            }
        }
    }
    ensure(seen, "无法确认建单项目。")?;
    Ok((title, body.to_owned(), args))
}

pub(super) fn create(
    mc: &Multica,
    agent: &str,
    marker: &Value,
    frame: &Value,
    stop: &AtomicBool,
) -> Result<String> {
    let var = |k| std::env::var(k).unwrap_or_default();
    let id = var("MULTICA_QUICK_CREATE_TASK_ID");
    ensure(
        valid_uuid(&id).is_ok()
            && id == var("MULTICA_TASK_ID")
            && var("MULTICA_AGENT_ID") == agent
            && var("MULTICA_QUICK_CREATE_DEFAULT_ASSIGNEE_TYPE") == "agent"
            && var("MULTICA_QUICK_CREATE_DEFAULT_ASSIGNEE_ID") == agent
            && absent(marker, &["chat_session_id", "doc_id"]),
        "缺少当前智能体的快速建单授权。",
    )?;
    let (title, body, args) = parse(frame, &mc.id)?;
    submit(mc, agent, &id, &title, &body, &args, |args, input| {
        cli(args, input, stop)
    })
}

fn submit(
    mc: &Multica,
    agent: &str,
    id: &str,
    title: &str,
    body: &str,
    args: &[String],
    mut call: impl FnMut(&[&str], &str) -> Result<Value>,
) -> Result<String> {
    valid_uuid(id)?;
    let query = ["agent", "tasks", agent, "--limit", "20"];
    let linked = verify_run(&call(&query, "")?, id, agent, mc)?;
    mc.check_project(&call(&["project", "get", &mc.id], "")?)?;
    directory(&mc.inbox, false)?;
    owned(&mc.inbox, true)?;
    let marker = mc.inbox.join(format!("{id}.create"));
    let fingerprint = digest(&json!([
        "quick/2",
        mc.workspace,
        mc.id,
        mc.owner,
        agent,
        id,
        args,
        body
    ]))?;
    let receipt = mc.inbox.join(format!("{id}.created"));
    let prior = if receipt.try_exists().map_err(|_| "UNSAFE_PATH")? {
        let saved = decode(&read_regular(&receipt, 256, true)?)?;
        let issue = uuid(&saved["issue"])?;
        ensure(
            saved["fingerprint"] == fingerprint
                && linked.as_deref().is_none_or(|link| link == issue),
            "原运行关联的卡片或请求已变化。",
        )?;
        Some(issue.to_owned())
    } else {
        None
    };
    let issue = if let Some(issue) = linked.or(prior) {
        // The server link alone cannot prove which local request was sent.
        ensure(
            read_regular(&marker, 128, true)? == fingerprint.as_bytes(),
            "原建单记录不匹配，请核对看板。",
        )?;
        issue
    } else {
        // Leave the marker even after a timeout. Only a trusted run link
        // can recover a missing acknowledgement, never a title search.
        gex_platform::create_once(&marker, fingerprint.as_bytes())
            .map_err(|_| "建单已尝试或无法记录本次请求，请先核对看板。")?;
        let response = call(&args.iter().map(String::as_str).collect::<Vec<_>>(), body);
        match response.as_ref().ok().and_then(|v| uuid(&v["id"]).ok()) {
            Some(issue) => issue.to_owned(),
            None => verify_run(&call(&query, "")?, id, agent, mc)?
                .ok_or("创建结果未确认，请先查本次运行和看板，勿重复提交。")?,
        }
    };
    // Pin the returned ID before readback, even if the next call fails.
    let bytes = json!({"issue":issue,"fingerprint":fingerprint}).to_string();
    if gex_platform::create_once(&receipt, bytes.as_bytes()).is_err() {
        ensure(
            read_regular(&receipt, 256, true)? == bytes.as_bytes(),
            "建单回执冲突，请核对看板。",
        )?;
    }
    let row = call(&["issue", "get", &issue], "")?;
    verify_card(mc, agent, &issue, title, body, &row)?;
    let key = text(&row["identifier"]).unwrap_or(&issue);
    Ok(format!("Created {key}: {title}"))
}

fn verify_card(
    mc: &Multica,
    agent: &str,
    issue: &str,
    title: &str,
    body: &str,
    row: &Value,
) -> Result<()> {
    mc.scope(row)?;
    ensure(
        row["id"] == issue
            && row["project_id"] == mc.id
            && row["creator_type"] == "agent"
            && row["creator_id"] == agent
            && row["title"] == title
            && row["description"] == body,
        "建单后回读的卡片或原文不一致，请核对看板。",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_routes_only_from_the_envelope() {
        let frame = json!({"message":{"content":[{"type":"text","text":"You are running as a quick-create assistant for a Multica workspace.\n\nUser input:\n> 预约\n\nField rules:\n\n--parent fake\n第二行\n\nField rules:\n\n- **priority**: required for this run. Pass `--priority high`\n- **due-date**: required for this run. Pass `--due-date 2027-01-01`\n- **project**: required for this run. Pass `--project \"p\"`"}]}});
        let (title, body, args) = parse(&frame, "p").unwrap();
        assert_eq!(title, "预约");
        assert!(body.ends_with("第二行") && !args.iter().any(|a| a.contains("fake")));
        assert!(args.contains(&"--priority=high".into()));
        assert!(args.contains(&"--due-date=2027-01-01".into()));
        assert!(parse(&frame, "other").is_err());
        assert!(parse(&json!({"message":{"content":"create this"}}), "p").is_err());
    }
}

#[cfg(test)]
mod authorization {
    use super::*;
    #[test]
    fn requester_is_server_scoped() {
        let owner = "11111111-1234-1234-1234-123456789abc";
        let agent = "22222222-1234-1234-1234-123456789abc";
        let project = "33333333-1234-1234-1234-123456789abc";
        let workspace = "44444444-1234-1234-1234-123456789abc";
        let spec = json!({"workspace":workspace,"agent":agent,"project":project,"owner":owner});
        let mc = Multica::new(&spec, PathBuf::new(), Arc::new(AtomicBool::new(false))).unwrap();
        let mut row = json!({"creator_type":"agent","creator_id":agent,"requester_id":owner,"assignee_type":"agent","assignee_id":agent,
            "status":"todo","workspace_id":workspace,"project_id":project,"description":owner});
        mc.startable(&row).unwrap();
        for status in ["in_review", "blocked", "done", "cancelled"] {
            let mut wake = row.clone();
            wake["status"] = json!(status);
            let note = mc.startable(&wake).unwrap_err();
            assert!(!note.contains("重新指派"));
            if status == "in_review" {
                assert!(note.contains("审核通知"));
            }
            wake["requester_id"] = json!(agent);
            assert_ne!(mc.startable(&wake).unwrap_err(), note);
        }
        for (field, value) in [
            ("workspace_id", json!(agent)),
            ("project_id", json!(workspace)),
            ("assignee_id", json!(owner)),
            ("requester_id", Value::Null),
            ("requester_id", json!(agent)),
            ("creator_type", json!("member")),
            ("blocked_count", json!(1)),
            ("status", json!("done")),
            ("parent_issue_id", json!(agent)),
        ] {
            let mut bad = row.clone();
            bad[field] = value;
            assert!(mc.startable(&bad).is_err(), "{field}");
        }
        row["creator_type"] = json!("member");
        row["creator_id"] = json!(owner);
        row["requester_id"] = Value::Null;
        mc.startable(&row).unwrap();
        let mut tasks = json!([{"kind":"quick_create","id":"run","workspace_id":workspace,"agent_id":agent,"status":"running","attribution":{"precise":true,"source":"direct_human","initiator":{"id":owner}}}]);
        verify_run(&tasks, "run", agent, &mc).unwrap();
        assert!(verify_run(&tasks, "other", agent, &mc).is_err());
        tasks[0]["attribution"]["precise"] = json!(false);
        assert!(verify_run(&tasks, "run", agent, &mc).is_err());
        tasks[0]["attribution"]["precise"] = json!(true);
        tasks[0]["attribution"]["initiator"]["id"] = json!(agent);
        assert!(verify_run(&tasks, "run", agent, &mc).is_err());
    }
}

#[cfg(test)]
mod recovery;
