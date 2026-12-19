use gex_core::{Encoding, encode, sha256};
use gex_platform::{
    Result, check_path, create_once, directory, project::Project, read_regular, replace_checked,
};
use gex_storage::workflow::Workflow;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub(crate) fn review_pause(st: &Value) -> Option<&'static str> {
    if st["state"] != "BLOCKED_RUNTIME" {
        return None;
    }
    match st["detail"].as_str()? {
        "G3_SELF_CHECK_FAILED" => {
            Some("原型自查未通过，工作端已尝试修复一次。独立验收尚未开始，请检查原型交互。")
        }
        "MISSING_REVISION_BASIS" | "UNBOUND_REVISION" | "BAD_FINDING" => {
            Some("验收端的退回意见缺少可核对的依据。已保留本版稿件，重试时仅重新验收。")
        }
        "UNSUPPORTED_CLAIM" => {
            Some("验收结论写为通过，但核查中仍有冲突。已保留本版稿件，重试时仅重新验收。")
        }
        #[cfg(feature = "pi-runtime")]
        code => crate::route_hint::route_hint(code),
        #[cfg(not(feature = "pi-runtime"))]
        _ => None,
    }
}

fn txt(v: &Value) -> Result<&str> {
    v.as_str().ok_or("MISSING_CONTENT")
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}
fn immutable(path: &Path, data: &[u8]) -> Result<()> {
    check_path(path)?;
    if !path.exists() {
        return create_once(path, data);
    }
    if read_regular(path, data.len(), false).map_err(|_| "OUTPUT_CONFLICT")? != data {
        return Err("OUTPUT_CONFLICT");
    }
    Ok(())
}

fn destination(p: &Project, st: &Value) -> Result<PathBuf> {
    static INVALID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"[/\\:*?"<>|\x00-\x1f]+"#).unwrap());
    let cid = txt(&st["card"])?;
    if cid.len() > 128
        || !cid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err("BAD_CARD_ID");
    }
    let suffix = format!(" [{cid}]");
    let stem: String = INVALID
        .replace_all(txt(&st["title"])?, "-")
        .trim_matches([' ', '.'])
        .chars()
        .take(36)
        .collect();
    let stem = if stem.is_empty() { "需求" } else { &stem };
    directory(&p.output, false)?;
    let mut target = None;
    for entry in p.output.read_dir().map_err(|_| "OUTPUT_CONFLICT")? {
        let entry = entry.map_err(|_| "OUTPUT_CONFLICT")?;
        if entry.file_name().to_string_lossy().ends_with(&suffix)
            && target.replace(entry.path()).is_some()
        {
            return Err("OUTPUT_CONFLICT");
        }
    }
    let path = if let Some(existing) = target {
        check_path(&existing)?;
        if !existing.is_dir() || !existing.join(".pm-task").is_file() {
            return Err("OUTPUT_CONFLICT");
        }
        existing
    } else {
        let path = p.output.join(format!("{stem}{suffix}"));
        directory(&path, true)?;
        path
    };
    let identity =
        encode(&json!([cid, st["task_id"]]), Encoding::Prompt).map_err(|_| "BAD_CARD_ID")?;
    immutable(&path.join(".pm-task"), identity.as_bytes())?;
    Ok(path)
}

fn save(path: &Path, task: &str, rev: i64, lines: &[String]) -> Result<()> {
    static HEADER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^<!-- pm ([a-z0-9]+) ([0-9]+) ([a-f0-9]{64}) -->$").unwrap());
    let body = lines.join("\n\n") + "\n";
    let full = format!(
        "<!-- pm {task} {rev} {} -->\n{body}",
        sha256(body.as_bytes())
    );
    check_path(path)?;
    if !path.exists() {
        return create_once(path, full.as_bytes());
    }
    let old = read_regular(path, 40 * 1024 * 1024, true)?;
    if old == full.as_bytes() {
        return Ok(());
    }
    let (label, previous) = std::str::from_utf8(&old)
        .ok()
        .and_then(|s| s.split_once('\n'))
        .ok_or("OUTPUT_CONFLICT")?;
    let header = HEADER.captures(label).ok_or("OUTPUT_CONFLICT")?;
    if &header[1] != task || header[3] != sha256(previous.as_bytes()) {
        return Err("OUTPUT_CONFLICT");
    }
    if header[2].parse::<i64>().map_err(|_| "OUTPUT_CONFLICT")? >= rev {
        return Err("STALE_PROGRESS");
    }
    replace_checked(path, &old, full.as_bytes())
}
pub(crate) fn gate_name(v2: bool, gate: u64) -> Result<&'static str> {
    match (gate, v2) {
        (1, _) => Ok("需求分析"),
        (2, true) => Ok("产品设计"),
        (2, false) => Ok("页面结构"),
        (3, true) => Ok("页面与交互设计"),
        (3, false) => Ok("交互原型"),
        (4, _) => Ok("交付"),
        _ => Err("INVALID_GATE"),
    }
}
pub(crate) fn approvals(
    st: &Value,
    lines: &mut Vec<String>,
    escape: fn(&str) -> String,
    reply: &str,
) -> Result<()> {
    let mut reuse = None;
    for (key, value) in st["changes"].as_object().ok_or("MISSING_CONTENT")? {
        let row = &st["reuse"][key];
        static QUALIFIED: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^G[1-4]\.[a-zA-Z0-9-]+$").unwrap());
        let label = if QUALIFIED.is_match(key) {
            key.clone()
        } else {
            escape(key)
        };
        let mut decision = escape(txt(value)?);
        if let Some(n) = row["current"][0].as_i64().filter(|v| *v > 0) {
            decision = format!(
                "现有 V{n} {} → {decision}（涉及 {} 单）",
                escape(txt(&row["current"][1])?),
                row["dependents"]
            );
        }
        if !row["business_key"].is_null() && reuse.is_none() {
            reuse = Some(label.clone())
        }
        lines.push(format!("- {label}　{decision}"));
    }
    if matches!(st["disposition"].as_str(), Some("stop" | "defer")) {
        let label = if st["disposition"] == "stop" {
            "不做"
        } else {
            "暂缓"
        };
        lines.push(format!("建议{label}。{reply}「通过」认可此结论，或「退回：修改意见」。也可明确回复「暂缓：恢复条件」或「终止：原因」。"));
        return Ok(());
    }
    if st["gate"] == 1 {
        match st["risk"]["intake_track"].as_str() {
            Some("separate") => lines
                .push("有可独立处理的事项。回复「通过」会按原单继续，不会另行建单。".to_owned()),
            Some("parent") => {
                lines.push("请先确认总体需求和共用规则。回复「通过」会按原单继续设计。".to_owned())
            }
            _ => {}
        }
    }
    let mut action = format!("请核对文件，{reply}「通过」或「退回：修改意见」。");
    if st["disposition"] == "proceed" {
        action.push_str("也可回复「暂缓：恢复条件」或「终止：原因」。");
    }
    if let Some(key) = reuse
        && st["trial_g2"] != true
    {
        action.push_str(&format!(
            "默认仅本单生效。跨单复用请注明编号，如「通过，复用 {key}」。"
        ));
    }
    lines.push(action);
    Ok(())
}

fn append(folder: &Path, row: &Value, st: &Value, lines: &mut Vec<String>) -> Result<()> {
    let gate = row["gate"].as_u64().ok_or("INVALID_GATE")?;
    let generation = row["generation"].as_u64().ok_or("INVALID_GENERATION")?;
    let v2 = st["workflow"] == "v2";
    let name = gate_name(v2, gate)?;
    let dir = format!("G{gate}-V{generation}");
    let path = folder.join(&dir);
    directory(&path, false)?;
    let mut links = vec![];
    let original = &row["original"];
    for (file, data) in original["files"].as_object().ok_or("MISSING_CONTENT")? {
        if !gex_core::checks::member(file) {
            return Err("INVALID_MEMBER");
        }
        immutable(&path.join(file), txt(data)?.as_bytes())?;
        links.push(format!("[{file}]({dir}/{file})"));
    }
    let approved = row["approved"] == true;
    let stage = match (st["trial_g2"] == true, approved) {
        (true, true) => "试验已核对",
        (true, false) => "试验待核对",
        (false, true) => "本人已确认",
        (false, false) => "待本人确认",
    };
    let links = links.join(" · ");
    if v2 {
        let mut caption = format!("G{gate} {name} · V{generation}");
        if approved {
            caption.push_str(&format!(" · {stage}"))
        } else if st["state"] != "HUMAN" {
            caption.push_str(" · 待合并确认")
        }
        lines.push(if !approved && st["review_gates"] == json!([gate]) {
            links
        } else {
            format!("{caption}　{links}")
        });
        if !approved {
            return Ok(());
        }
    } else {
        lines.extend([
            format!("## 第 {gate} 关 · {name} · V{generation} · {stage}"),
            links,
            escape(txt(&original["summary"])?),
            format!("独立验收意见　{}", escape(txt(&row["review"])?)),
        ]);
    }
    let shared = row["shared"].as_array().ok_or("MISSING_CONTENT")?;
    for (key, content) in row["changes"].as_object().ok_or("MISSING_CONTENT")? {
        let scope = if shared.iter().any(|v| v == key) {
            "跨单复用"
        } else if approved {
            "本单"
        } else {
            "拟签"
        };
        lines.push(format!(
            "- {}（{scope}）{}",
            escape(key),
            escape(txt(content)?)
        ));
    }
    Ok(())
}

pub fn present(p: &Project, flow: &Workflow, st: &mut Value) -> Result<()> {
    let task = txt(&st["task_id"])?;
    let rev = st["rev"].as_i64().ok_or("STALE")?;
    let state = txt(&st["state"])?;
    let v2 = st["workflow"] == "v2";
    let gate = st["gate"].as_u64().ok_or("INVALID_GATE")?;
    let name = gate_name(v2, gate)?;
    let heading = match state {
        "WORK" if st["revisions"] != 0 => "退回修改",
        "FAST_READY" => "准备快速验收",
        "WORK" => "工作中",
        "PLAN" => "独立列验收计划",
        "REVIEW" => "独立验收中",
        "HUMAN" => "待本人确认",
        "DEFERRED" => "已暂缓",
        "NEEDS_INPUT" => "待补充",
        "ARBITRATION" => "待本人裁决",
        "TRIAL_ENDED" => "试验结束，未正式交付",
        "CANCELLED" => "已终止",
        "CLOSED" => "已结单",
        "APPROVED" if st["family"]["state"] == "CLOSED" => "整体交付已签认",
        "APPROVED" if st["action"] == "REVIEW_FAMILY" => "已确认拆分，等待子单与整体联验",
        _ if fast_stage(state).is_some() => "快速流程",
        _ => &format!("已暂停 · {state}"),
    };
    let folder = destination(p, st)?;
    let mut stage = fast_stage(state)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("第 {gate} 关 · {name}"));
    let revision = if v2 {
        format!(" R{rev}")
    } else {
        String::new()
    };
    if v2 && state == "HUMAN" {
        let gates = st["review_gates"].as_array().ok_or("INVALID_GATE")?;
        stage = if gates.len() > 1 {
            gates
                .iter()
                .map(|n| format!("G{n}"))
                .collect::<Vec<_>>()
                .join("、")
        } else {
            format!("G{gate} {name}")
        };
    }
    let mut lines = vec![
        format!(
            "# {}",
            escape(
                folder
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or("OUTPUT_CONFLICT")?
            )
        ),
        format!("{stage} · V{}{revision} · {heading}", st["generation"]),
    ];
    if v2 && state == "HUMAN" {
        approvals(st, &mut lines, escape, "回复")?;
    }
    if v2 && state == "DEFERRED" {
        lines.push("条件满足后回复「恢复：具体变化」，重新分析。".into());
    }
    if let Some(message) = review_pause(st) {
        lines.push(message.to_owned());
    }
    for key in ["question", "feedback", "detail"] {
        if let Some(value) = st[key].as_str().filter(|v| !v.is_empty()) {
            lines.push(escape(value));
        }
    }
    if let Some(family) = st.get("family") {
        lines.push(format!(
            "整体核验 {}，本人签认 {}",
            txt(&family["receipt"])?,
            txt(&family["seal"])?
        ));
    }
    let fast = if fast_stage(state).is_some() {
        let lab = flow
            .reviewed_fast_lab(
                "local",
                task,
                if st["fast_final_only"] == true {
                    gex_core::workflow::routing::Policy::FinalOnly
                } else {
                    gex_core::workflow::routing::Policy::Both
                },
            )
            .map_err(|e| e.code())?;
        if st["fast_head"] != lab.pin() {
            return Err("STALE");
        }
        if state == "FAST_DONE" {
            let source = gex_core::digest(lab.history().get(1).ok_or("BAD_CHAIN")?)
                .map_err(|_| "BAD_CHAIN")?;
            let bytes = gex_delivery::fast::package(&lab, &source)?;
            gex_delivery::fast::verify(&lab, &source, &bytes)?;
            Some(bytes)
        } else {
            None
        }
    } else {
        None
    };
    let rows = flow.documents(task, rev).map_err(|e| e.code())?;
    let archive = if state == "CLOSED" {
        Some(gex_delivery::export(st, &rows)?)
    } else {
        None
    };
    flow.rendered(
        txt(&st["card"])?,
        task,
        rev,
        folder.to_str().ok_or("UNSAFE_PATH")?,
        || {
            for row in &rows {
                append(&folder, row, st, &mut lines)?;
            }
            if let Some(data) = &fast {
                let name = format!("快速交付-V{}.zip", st["generation"]);
                immutable(&folder.join(&name), data)?;
                lines.push(format!("[快速交接包]({name})"));
                lines.push(format!("SHA-256 `{}`", sha256(data)));
            }
            if let Some((data, summary)) = archive {
                let name = format!("四关交付-V{}.zip", st["generation"]);
                immutable(&folder.join(&name), &data)?;
                lines.push(format!("[正式交付包]({name})"));
                lines.push(format!("SHA-256 `{}`", txt(&summary["archive_sha256"])?));
            }
            save(&folder.join("进度与决策.md"), task, rev, &lines)
        },
    )
    .map_err(|e| e.code())?;
    if let Some(data) = fast {
        st["fast_archive"] = json!(sha256(&data));
    }
    st["folder"] = json!(folder);
    Ok(())
}

#[cfg(all(target_os = "linux", feature = "pi-runtime"))]
pub(crate) fn child(
    p: &Project,
    st: &mut Value,
    id: &str,
    rows: &[Value],
) -> Result<Option<Vec<u8>>> {
    st["card"] = json!(format!("child_{}", txt(&st["task_id"])?));
    st["title"] = json!(format!("子单 {id}"));
    let folder = destination(p, st)?;
    let mut lines = vec![
        format!("# 子单 {}", escape(id)),
        format!("G{} · {}", st["gate"], txt(&st["state"])?),
    ];
    if st["state"] == "HUMAN" {
        approvals(st, &mut lines, escape, "回复")?;
    }
    for row in rows {
        append(&folder, row, st, &mut lines)?;
    }
    let archive = if st["state"] == "CLOSED" {
        let (data, summary) = gex_delivery::export(st, rows)?;
        let name = format!("四关交付-V{}.zip", st["generation"]);
        immutable(&folder.join(&name), &data)?;
        lines.push(format!("[交付包]({name})"));
        st["archive"] = json!(folder.join(name));
        st["sha256"] = summary["archive_sha256"].clone();
        Some(data)
    } else {
        None
    };
    save(
        &folder.join("进度与决策.md"),
        txt(&st["task_id"])?,
        st["rev"].as_i64().ok_or("STALE")?,
        &lines,
    )?;
    st["folder"] = json!(folder);
    Ok(archive)
}

pub(crate) fn fast_stage(state: &str) -> Option<&'static str> {
    Some(match state {
        "FAST_F1" => "F1 · 待确认范围",
        "FAST_RUN" => "F2 · 待独立验收",
        "FAST_F2" => "F2 · 待确认交付",
        "FAST_DONE" => "F2 · 已确认交付",
        _ => return None,
    })
}
