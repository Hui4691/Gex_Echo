//! Comparisons are only defined within one rule, scenario and declared dimension.
//! We never parse numbers or make decisions from prose.
use super::*;
use gex_core::{
    checks::{exact, ident},
    records,
};
use std::collections::BTreeMap;

pub fn attach(candidate: &mut Value, rows: &Value) -> Result<Option<String>> {
    let cases = records::table(text(&candidate["files"]["scenarios.md"])?, 'S')?;
    let rules = candidate["rules"].as_array().ok_or("RULES")?;
    let mut dimensions = BTreeMap::new();
    let mut lines = vec![];
    for (id, r) in rows
        .as_object()
        .filter(|m| !m.is_empty() && m.len() <= 100)
        .ok_or("INVALID_INVARIANT")?
    {
        ident(&json!(id))?;
        exact(
            r,
            &[
                "rule",
                "case",
                "object",
                "scope",
                "condition",
                "at",
                "state",
                "expected",
                "result",
            ],
        )?;
        let rule = ident(&r["rule"])?;
        let case = ident(&r["case"])?;
        if !rules.iter().any(|row| row["id"] == rule)
            || !records::ids(&cases.get(case).ok_or("UNKNOWN_SCENARIO")?[0])?.contains(rule)
        {
            return Err("UNRELATED_INVARIANT");
        }
        let mut dimension = Vec::new();
        for k in ["object", "scope", "condition", "at", "state"] {
            dimension.push(label(&r[k])?);
        }
        for k in ["expected", "result"] {
            if !r[k].is_u64() {
                label(&r[k])?;
            }
        }
        if let Some((prior, v)) = dimensions.insert(dimension.clone(), (id, &r["expected"]))
            && v != &r["expected"]
        {
            return Ok(Some(format!(
                "同一条件存在两种规则。请核对 {prior} 与 {id}。"
            )));
        }
        if r["expected"] != r["result"] {
            return Ok(Some(format!(
                "{rule} 要求 {}，{case} 结果为 {}。请核实 {}。",
                r["expected"],
                r["result"],
                dimension.join(" / ")
            )));
        }
        lines.push(format!(
            "- {id}（{rule}，{case}）{} 应为 {}",
            dimension.join(" / "),
            r["expected"]
        ));
    }
    let design = text(&candidate["files"]["design.md"])?;
    candidate["files"]["design.md"] = json!(format!(
        "{design}\n\n## 可核对的场景结果\n{}",
        lines.join("\n")
    ));
    Ok(None)
}

fn label(v: &Value) -> Result<&str> {
    let s = text(v)?;
    if s.trim() != s || s.len() > 240 || s.contains(['\n', '\r', '<', '>', '[', ']', '`', '|']) {
        return Err("INVALID_INVARIANT");
    }
    Ok(s)
}

pub fn compare(rows: &Value, actual: &Value) -> Result<Option<String>> {
    let rows = rows.as_object().ok_or("INVALID_INVARIANT")?;
    let actual = actual
        .as_object()
        .filter(|m| m.keys().eq(rows.keys()))
        .ok_or("UNCHECKED_INVARIANT")?;
    for (id, row) in rows {
        let r = &actual[id];
        exact(r, &["value", "basis"])?;
        text(&r["basis"])?;
        if r["value"] != row["expected"] {
            return Ok(Some(format!(
                "{} 与 {} 在 {id} 的终态不一致。预期 {}，观察 {}，依据 {}",
                row["rule"], row["case"], row["expected"], r["value"], r["basis"]
            )));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_booking_waitlist_and_independent_counterexample() {
        let mut draft = json!({"rules":[{"id":"B1"}],"files":{"design.md":"保留首单","scenarios.md":"| 编号 | 规则 | 角色 | 前提 | 事件 | 预期 | 影响 | 恢复 |\n| --- | --- | --- | --- | --- | --- | --- | --- |\n| S1 | B1 | 访客 | 已有人预约 | 申请 | 进入候补 | 保留首单 | 改选 |"}});
        let mut rows = json!({"I1":{"rule":"B1","case":"S1","object":"预约","scope":"同一时段","condition":"第二次提交","at":"提交后","state":"有效","expected":1,"result":2}});
        let conflict = attach(&mut draft, &rows).unwrap().unwrap();
        assert!(conflict.contains("B1") && conflict.contains("S1"));
        rows["I1"]["result"] = json!(1);
        rows["I2"] = rows["I1"].clone();
        rows["I2"]["state"] = json!("含候补");
        rows["I2"]["expected"] = json!(2);
        rows["I2"]["result"] = json!(2);
        assert_eq!(attach(&mut draft, &rows), Ok(None));
        assert!(
            text(&draft["files"]["design.md"])
                .unwrap()
                .contains("I1（B1，S1）")
        );
        assert_eq!(compare(&rows, &json!({})), Err("UNCHECKED_INVARIANT"));
        let mut actual =
            json!({"I1":{"value":2,"basis":"两单成功"},"I2":{"value":2,"basis":"两条记录"}});
        assert!(compare(&rows, &actual).unwrap().is_some());
        actual["I1"]["value"] = json!(1);
        assert_eq!(compare(&rows, &actual), Ok(None));
        rows["I2"]["state"] = json!("有效");
        assert!(attach(&mut draft, &rows).unwrap().is_some());
        rows["I2"]["case"] = json!("S3");
        assert_eq!(attach(&mut draft, &rows), Err("UNKNOWN_SCENARIO"));
    }
}
