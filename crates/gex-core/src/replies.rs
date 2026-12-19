//! Parse one explicit owner reply. The caller verifies identity, revision and gate.

use std::collections::BTreeSet;

// Python str.strip() and Unicode regex whitespace include these four separators.
fn space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

pub const CURRENT: &str = "选择当前方案";
pub const OTHER: &str = "选择另一方向";

/// A direction never signs off a gate. Both entry points require the same
/// exact command and an active pair from the host, never free-form feedback.
pub fn direction(reply: &str) -> Option<&'static str> {
    let message = reply.trim_matches(space);
    match message.strip_suffix('。').unwrap_or(message) {
        CURRENT => Some(CURRENT),
        OTHER => Some(OTHER),
        _ => None,
    }
}

pub fn correction(reply: &str) -> Option<(u8, String)> {
    let target = reply
        .trim_matches(space)
        .strip_prefix("更正")?
        .trim_start_matches(space)
        .strip_prefix(['G', 'g'])?;
    let mut chars = target.chars();
    let gate = chars.next()?.to_digit(10)? as u8;
    let reason = chars
        .as_str()
        .strip_prefix(['：', ':'])?
        .trim_start_matches(space);
    ((1..=4).contains(&gate) && !reason.is_empty()).then(|| (gate, reason.to_owned()))
}

fn reuse_list(message: &str) -> Option<&str> {
    let keys = message
        .strip_prefix("通过")?
        .strip_prefix(['，', ','])?
        .trim_start_matches(space)
        .strip_prefix("复用")?
        .strip_prefix(space)?
        .trim_start_matches(space);
    if keys.is_empty() || keys.contains(['\n', '\r']) {
        return None;
    }
    Some(keys.strip_suffix('。').unwrap_or(keys))
}

pub fn parse(
    reply: &str,
    changes: &[String],
) -> Result<(String, Vec<String>, String), &'static str> {
    if reply.is_empty() || reply.chars().take(8001).count() > 8000 {
        return Err("BAD_REPLY");
    }
    let message = reply.trim_matches(space);
    if matches!(
        message,
        "通过" | "通过。" | "批准" | "批准。" | "确认通过" | "同意通过"
    ) {
        return Ok(("APPROVE".into(), vec![], message.into()));
    }
    if let Some(list) = reuse_list(message) {
        let mut picks = BTreeSet::new();
        let mut keys = list.split(['、', '，', ',']).peekable();
        while let Some(key) = keys.next() {
            // Whitespace belongs to a separator, never trim a key before the final 。.
            let key = if keys.peek().is_some() {
                key.trim_matches(space)
            } else {
                key.trim_start_matches(space)
            };
            if key.is_empty() || !changes.iter().any(|c| c == key) || !picks.insert(key) {
                return Err("BAD_PICK");
            }
        }
        return Ok((
            "APPROVE".into(),
            picks.into_iter().map(str::to_owned).collect(),
            message.into(),
        ));
    }
    for (prefix, action) in [
        ("退回", "RETURN"),
        ("调整范围", "CHANGE_SCOPE"),
        ("暂缓", "DEFER"),
        ("终止", "CANCEL"),
    ] {
        if let Some(rest) = message
            .strip_prefix(prefix)
            .and_then(|tail| tail.strip_prefix(['：', ':']))
        {
            let reason = rest.trim_matches(space);
            if reason.is_empty() {
                return Err("REASON_REQUIRED");
            }
            return Ok((action.into(), vec![], reason.into()));
        }
    }
    Err("AMBIGUOUS_REPLY")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_approvals_only() {
        for text in ["通过", "通过。", "批准", "批准。", "确认通过", "同意通过"] {
            assert_eq!(
                parse(&format!("\u{3000}{text}\n"), &[]),
                Ok(("APPROVE".into(), vec![], text.into()))
            );
        }
        for text in [
            "建议通过",
            "通过\n终止：取消",
            "同意通过。",
            "不终止：继续",
            " ",
        ] {
            assert_eq!(parse(text, &[]), Err("AMBIGUOUS_REPLY"));
        }
    }

    #[test]
    fn approval_picks_are_explicit_unique_and_sorted() {
        let changes = ["D1".into(), "D2".into(), "D3".into()];
        let text = "通过, 复用\n D3 ， D1、D2。";
        assert_eq!(
            parse(text, &changes),
            Ok(("APPROVE".into(), changes.to_vec(), text.into()))
        );
        for bad in ["D2,D2", "D4", "D1、", "、D1", "D1,,D2", "D1 。", "。"] {
            assert_eq!(
                parse(&format!("通过，复用 {bad}"), &changes),
                Err("BAD_PICK")
            );
        }
        for bad in ["通过，复用D1", "通过，复用 D1\nD2", "批准，复用 D1"] {
            assert_eq!(parse(bad, &changes), Err("AMBIGUOUS_REPLY"));
        }
    }

    #[test]
    fn decisions_require_a_reason_and_preserve_its_content() {
        for (prefix, action) in [
            ("退回", "RETURN"),
            ("调整范围", "CHANGE_SCOPE"),
            ("暂缓", "DEFER"),
            ("终止", "CANCEL"),
        ] {
            assert_eq!(parse(&format!("{prefix}：\t"), &[]), Err("REASON_REQUIRED"));
            assert_eq!(
                parse(&format!("{prefix}: \n待定\n通过后再发布。 "), &[]),
                Ok((action.into(), vec![], "待定\n通过后再发布。".into()))
            );
        }
    }

    #[test]
    fn correction_has_one_target_and_nonblank_reason() {
        assert_eq!(
            correction(" 更正\t g1: 按原范围\n保留入口 "),
            Some((1, "按原范围\n保留入口".into()))
        );
        assert_eq!(correction("更正G4：补证据"), Some((4, "补证据".into())));
        for text in [
            "更正G0：无",
            "更正G5：无",
            "更正G２：无",
            "更正G1： ",
            "建议更正G2：无",
            "更正G3 ：无",
        ] {
            assert_eq!(correction(text), None);
        }
    }

    #[test]
    fn length_counts_unicode_codepoints_before_trimming() {
        let limit = format!("退回：{}", "🦀".repeat(7997));
        assert!(parse(&limit, &[]).is_ok());
        assert_eq!(parse(&(limit + " "), &[]), Err("BAD_REPLY"));
        assert_eq!(parse("", &[]), Err("BAD_REPLY"));
        assert_eq!(parse("\x1c通过\x1f", &[]).unwrap().0, "APPROVE");
    }
}
