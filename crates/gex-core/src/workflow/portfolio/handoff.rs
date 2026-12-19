//! The design itself is the source of each reviewed edge. No caller-supplied
//! copy of an interface may stand in for the signed child document.
use super::*;
pub fn handoffs(design: &str, peers: &Value) -> Result<Value> {
    let mut pending = BTreeSet::new();
    for direction in ["交给", "来自"] {
        for peer in peers[direction].as_array().ok_or("BAD_EDGE")? {
            if !pending.insert((direction, ident(peer)?)) {
                return Err("BAD_EDGE");
            }
        }
    }
    let mut result = json!({});
    let mut fence = None;
    for line in design.lines() {
        let line = line.trim();
        if let Some(token) = ["```", "~~~"].into_iter().find(|key| line.starts_with(key)) {
            if fence == Some(token) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(token);
            }
            continue;
        }
        if fence.is_some() || !line.starts_with('|') || !line.ends_with('|') || line.len() < 2 {
            continue;
        }
        let cells = line[1..line.len() - 1]
            .split('|')
            .map(str::trim)
            .collect::<Vec<_>>();
        if !matches!(cells.first(), Some(&"交给" | &"来自")) {
            continue;
        }
        if cells.len() != CONTRACT.len() + 2
            || !pending.remove(&(cells[0], cells[1]))
            || cells[2..].iter().any(|v| v.is_empty() || *v == "-")
        {
            return Err("BAD_HANDOFF");
        }
        let mut fields = json!({});
        for (key, value) in CONTRACT.iter().zip(&cells[2..]) {
            fields[*key] = json!(value);
        }
        result[cells[0]][cells[1]] = fields;
    }
    if !pending.is_empty() {
        return Err("MISSING_HANDOFF");
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_rows_are_exact_visible_and_complete() {
        let peers = json!({"交给":["next"],"来自":[]});
        let line =
            "| 交给 | next | 预约 | 时段号 | 访客 | 待确认 | 立即 | 拒绝 | 只认首单 | 前台 |";
        assert_eq!(
            handoffs(line, &peers).unwrap()["交给"]["next"]["state"],
            "待确认"
        );
        for bad in [
            format!("```\n{line}\n```"),
            format!("{line}\n{line}"),
            line.replace("next", "other"),
            line.replace("时段号", ""),
            line.replace("交给", "来自"),
        ] {
            assert!(handoffs(&bad, &peers).is_err());
        }
    }
}
