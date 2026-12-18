use super::*;
const MEASURES: [&str; 6] = [
    "misses",
    "quality",
    "false_positives",
    "calls",
    "seconds",
    "cost_usd",
];

pub(super) fn cost(entries: &[&Value]) -> Result<Value> {
    let mut seconds = 0.;
    let mut usd = Some(0.);
    for c in entries {
        let t = num(&c["seconds"])?;
        ensure(t >= 0., "BAD_TIME")?;
        seconds += t;
        let price = &c["proof"]["cost_usd"];
        if price.is_null() {
            usd = None;
        } else {
            let p = num(price)?;
            ensure(p >= 0., "BAD_COST")?;
            usd = usd.map(|sum| sum + p);
        }
    }
    let rounded = format!("{seconds:.3}").parse::<f64>().map_err(|_| BAD)?;
    Ok(json!({"calls":entries.len(),"seconds":rounded,"cost_usd":usd}))
}
fn workload(mut row: Value) -> Result<Value> {
    text(&row["task"])?;
    let times = &row["minutes"];
    let keys = [
        "background",
        "coordination",
        "review",
        "rework",
        "waiting",
        "away",
    ];
    exact(times, &keys)?;
    let mut human = 0.;
    for (i, key) in keys.iter().enumerate() {
        let minutes = num(&times[*key]).map_err(|_| "BAD_TIME")?;
        ensure(minutes >= 0., "BAD_TIME")?;
        if i < 4 {
            human += minutes;
        }
    }
    ensure(
        row["corrections"].is_u64() && row["new_scope"].is_u64(),
        "BAD_COUNT",
    )?;
    row["review_minutes"] = times["review"].clone();
    row["human_minutes"] = json!(human);
    row["misses"] = json!(
        list(&row["missed"])?
            .iter()
            .map(text)
            .collect::<Result<BTreeSet<_>>>()?
            .len()
    );
    ensure(row.get("severe").is_some(), BAD)?;
    Ok(row)
}
pub(super) fn practice(data: Value) -> Result<Value> {
    if !filled(&data) {
        return Ok(json!({"decision":"待补同等难度的真实项目数据"}));
    }
    text(&data["owner"])?;
    text(&data["comparable"])?;
    let before = workload(data["before"].clone())?;
    let after = workload(data["after"].clone())?;
    ensure(before["task"] != after["task"], "UNPAIRED_TASKS")?;
    let mut approve = !filled(&after["severe"]);
    let mut improved = false;
    for k in ["misses", "human_minutes", "corrections", "review_minutes"] {
        let (a, b) = (num(&before[k])?, num(&after[k])?);
        approve &= b <= a;
        improved |= b < a;
    }
    Ok(
        json!({"before":before,"after":after,"decision":if approve && improved{"建议扩大日常使用"}else{"保留原流程，复核差异"}}),
    )
}
fn medians(rows: &[Value], pairs: bool) -> Result<Value> {
    let mut result = json!({});
    for k in MEASURES.into_iter().chain(pairs.then_some("severe")) {
        result[k] = Value::Null;
        if rows.is_empty() || rows.iter().any(|r| r[k].is_null()) {
            continue;
        }
        let mut values = rows
            .iter()
            .map(|r| num(&r[k]))
            .collect::<Result<Vec<_>>>()?;
        values.sort_by(f64::total_cmp);
        let mid = values.len() / 2;
        result[k] = json!(if values.len() % 2 == 0 {
            (values[mid - 1] + values[mid]) / 2.
        } else {
            values[mid]
        });
    }
    Ok(result)
}

pub(super) fn summarize(groups: &mut Value) -> Result<()> {
    for group in groups.as_object_mut().ok_or(BAD)?.values_mut() {
        for data in group.as_object_mut().ok_or(BAD)?.values_mut() {
            data["median"] = medians(list(&data["runs"])?, false)?;
        }
        let base = group["A+"]["median"].clone();
        for data in group.as_object_mut().ok_or(BAD)?.values_mut() {
            for (key, name) in [
                ("calls", "call_ratio_to_baseline"),
                ("seconds", "seconds_ratio"),
                ("cost_usd", "cost_usd_ratio"),
            ] {
                let amount = &data["median"][key];
                data[name] = if filled(&base[key]) && !amount.is_null() {
                    json!(num(amount)? / num(&base[key])?)
                } else {
                    Value::Null
                };
            }
        }
    }
    Ok(())
}
pub(super) fn increment(groups: &Value, formal: bool, hidden: bool) -> Result<Value> {
    if hidden {
        return Ok(json!({"cases":{},"gain":null,"decision":"待完成盲评"}));
    }
    let mut cases = json!({});
    let (mut better, mut worse, mut overhead) = (false, false, false);
    for (case, arms) in map(groups)? {
        let a = list(&arms["E"]["runs"])?;
        let b = list(&arms["F"]["runs"])?;
        ensure(a.len() == b.len(), "UNPAIRED_REVIEW")?;
        let mut pairs = vec![];
        let mut severe = 0;
        for (e, f) in a.iter().zip(b) {
            ensure(e["repeat"] == f["repeat"], "UNPAIRED_REVIEW")?;
            let mut diff = json!({"repeat":e["repeat"],"severe":null});
            for k in MEASURES {
                diff[k] = if e[k].is_null() || f[k].is_null() {
                    Value::Null
                } else {
                    json!(num(&f[k])? - num(&e[k])?)
                };
            }
            if let (Some(x), Some(y)) = (e["severe"].as_array(), f["severe"].as_array()) {
                let delta = y.len() as i64 - x.len() as i64;
                diff["severe"] = json!(delta);
                severe += delta;
            }
            pairs.push(diff);
        }
        pairs.sort_by_key(|row| row["repeat"].as_u64());
        let delta = medians(&pairs, true)?;
        cases[case] = json!({"pairs":pairs,"median":delta});
        if formal {
            better |= num(&delta["misses"])? < 0. || severe < 0;
            worse |=
                num(&delta["misses"])? > 0. || severe > 0 || num(&delta["false_positives"])? > 0.;
            overhead |= ["calls", "seconds", "cost_usd"]
                .iter()
                .any(|k| num(&delta[*k]).is_ok_and(|n| n > 0.));
        }
    }
    if !formal {
        return Ok(json!({"cases":cases,"gain":null,"decision":"仅作工程回归"}));
    }
    let mut decision = if worse {
        "复核 F 相对 E 增加的遗漏或误报"
    } else if better {
        "F 组合方案有增量，独立验收的贡献待同模型复核"
    } else {
        "F 相对 E 未证明质量增益"
    }
    .to_string();
    if (worse || !better) && overhead {
        decision.push_str("，建议停用仅增加开销的可选机制");
    }
    Ok(json!({"cases":cases,"gain":better && !worse,"decision":decision}))
}

pub(super) fn decision(
    formal: bool,
    groups: &Value,
    serious: &[Value],
    missing: bool,
    limits: &Value,
    limited: bool,
    increment: &Value,
) -> Result<String> {
    if !formal {
        return Ok("仅作工程回归".into());
    }
    if missing {
        return Ok("待补初筛、争议裁定或本人抽检".into());
    }
    if limited {
        return Ok("格式仍可辨识，待重新盲评".into());
    }
    let groups = map(groups)?;
    if groups.len() < 2
        || groups.values().any(|g| {
            ["A+", "E", "F"]
                .iter()
                .any(|key| g[*key]["runs"].as_array().is_none_or(|r| r.len() != 3))
        })
    {
        return Ok("样本不足，无法证明增益".into());
    }
    let (mut baseline, mut current) = (0., 0.);
    for g in groups.values() {
        let before = num(&g["A+"]["median"]["misses"])?;
        let after = num(&g["F"]["median"]["misses"])?;
        if after > before {
            return Ok("逐案复核新增遗漏".into());
        }
        baseline += before;
        current += after;
    }
    let count = |arm: &str| {
        serious
            .iter()
            .filter(|r| r["arm"] == arm)
            .map(|r| r["outcomes"].as_array().map_or(0, Vec::len))
            .sum::<usize>() as f64
    };
    let (a, f) = (count("A+"), count("F"));
    if baseline == 0. || a == 0. {
        return Ok("关键或严重遗漏基线为零，无法证明增益".into());
    }
    if (baseline - current) / baseline < num(&limits["miss_drop"])?
        || (a - f) / a < num(&limits["severe_drop"])?
    {
        return Ok("关键或严重遗漏降幅不足".into());
    }
    for g in groups.values() {
        let t = &g["F"];
        let max = num(&limits["max_false_positives"])?;
        if list(&t["runs"])?
            .iter()
            .any(|r| r["false_positives"].as_f64().is_none_or(|n| n > max))
        {
            return Ok("误报超出上限".into());
        }
        if num(&t["call_ratio_to_baseline"])? > num(&limits["max_call_ratio"])? {
            return Ok("调用开销超出上限".into());
        }
        if let Some(cap) = limits.get("max_cost_ratio") {
            let max = num(cap)?;
            if t["cost_usd_ratio"].as_f64().is_none_or(|n| n > max) {
                return Ok("缺少可比金额或金额超出上限".into());
            }
        }
    }
    if increment["gain"] != true {
        return Ok(text(&increment["decision"])?.to_string());
    }
    Ok("建议扩大组合方案的受控试用，独立验收的贡献待同模型复核".into())
}
