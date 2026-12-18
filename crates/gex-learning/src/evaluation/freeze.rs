use super::*;
const GOAL: &str = "只依据所给需求和材料完成产品设计，标明假设。只返回 JSON 对象。decision 写决定与取舍，rules 写规则和时序，boundary 写适用边界与例外，recovery 写失败、恢复方式和责任人。四项均为纯文本，保留角色、业务数字、因果和关联。直接写业务内容，省略作者、模板标题、场景流水号与作答过程。";
pub(super) fn original(c: &Value) -> bool {
    filled(&c["materials_origin"]) && c["noise_preserved"] == true
}

fn eligibility(cases: &[Value], setup: &Value) -> Result<&'static str> {
    let families = &setup["families"];
    let distinct: BTreeSet<_> = ["worker", "reviewer", "judge"]
        .iter()
        .map(|k| blind::family(&families[*k]))
        .collect();
    if !families.as_object().is_some_and(|v| v.len() == 3)
        || distinct.len() != 3
        || distinct.contains("")
    {
        return Ok("缺少独立第三模型家族");
    }
    if setup["before_tuning"] != true
        || [
            "owner",
            "judge_authorization",
            "model_config",
            "isolation_declaration",
            "isolation_evidence",
        ]
        .iter()
        .any(|k| !filled(&setup[*k]))
    {
        return Ok("缺少本人预标、授权或隔离证据");
    }
    let limits = &setup["limits"];
    if ["agreement", "miss_drop", "severe_drop"]
        .iter()
        .any(|k| !num(&limits[*k]).is_ok_and(|v| v > 0.0 && v <= 1.0))
        || num(&limits["max_false_positives"]).unwrap_or(-1.) < 0.
        || num(&limits["max_call_ratio"]).unwrap_or(0.) <= 0.
    {
        return Ok("缺少预先锁定的一致率、降幅、误报或开销上限");
    }
    if !(2..=3).contains(&cases.len())
        || !cases
            .iter()
            .any(|c| matches!(c["topic"].as_str(), Some("roles" | "version")))
    {
        return Ok("样本范围不足");
    }
    let ids = cases
        .iter()
        .map(|c| hash(&json!([c["g1"], c["materials"]])))
        .collect::<Result<BTreeSet<_>>>()?;
    if ids.len() != cases.len() {
        return Ok("存在重复样本");
    }
    for c in cases {
        if c["unseen"] != true || c.to_string().contains("demo-reservation") {
            return Ok("已知或无法确认独立性的样本");
        }
        if !original(c) {
            return Ok("缺少原始资料版本或保留真实噪声的确认");
        }
        let rubric = map(&c["rubric"])?;
        if !(5..=8).contains(&rubric.len())
            || rubric
                .values()
                .map(Value::as_str)
                .collect::<BTreeSet<_>>()
                .len()
                != rubric.len()
            || !c["severe"].as_array().is_some_and(|a| {
                a.iter()
                    .all(|v| v.as_str().is_some_and(|s| rubric.contains_key(s)))
            })
            || [
                "alternatives",
                "exclusions",
                "approval",
                "materials_authorization",
            ]
            .iter()
            .any(|k| !filled(&c[*k]))
        {
            return Ok("缺少已批 G1、授权依据或完整的五至八条二元判据");
        }
    }
    let gold = list(&setup["gold"]).unwrap_or_default();
    if gold.len() != 3
        || ["correct", "defect", "alternative"]
            .iter()
            .any(|k| !gold.iter().any(|g| g["kind"] == *k))
    {
        return Ok("缺少三份金标稿");
    }
    if gold
        .iter()
        .map(|g| hash(&blind::normalize(&g["answer"])?))
        .collect::<Result<BTreeSet<_>>>()?
        .len()
        != 3
    {
        return Ok("三份金标稿需位于同一判据下且内容不同");
    }
    for g in gold {
        let met = map(&g["met"])?;
        if g["rubric"] != gold[0]["rubric"]
            || !met.keys().eq(map(&g["rubric"])?.keys())
            || !met.values().all(Value::is_boolean)
            || met.values().filter(|v| **v == false).count() != usize::from(g["kind"] == "defect")
        {
            return Ok("金标与本人预标不符");
        }
    }
    Ok("")
}

pub fn freeze(
    path: &Path,
    cases: &Value,
    holdout: bool,
    mut setup: Value,
    materials_first: bool,
) -> Result<Value> {
    let cases = list(cases)?;
    ensure(!cases.is_empty(), "CASE_ID")?;
    let mut inputs = vec![];
    let mut keys = json!({});
    for c in cases {
        let id = text(&c["id"])?;
        ensure(keys.get(id).is_none(), "CASE_ID")?;
        let materials = list(&c["materials"]).map_err(|_| "CASE_DATA")?;
        let rubric = map(&c["rubric"]).map_err(|_| "CASE_DATA")?;
        ensure(!rubric.is_empty() && !materials.is_empty(), "CASE_DATA")?;
        text(&c["g1"])?;
        for value in materials.iter().chain(rubric.values()) {
            text(value)?;
        }
        inputs.push(json!({"id":id,"g1":c["g1"],"materials":materials}));
        let mut private = map(c)?.clone();
        for key in ["id", "g1", "materials"] {
            private.remove(key);
        }
        keys[id] = Value::Object(private);
    }
    let reason = if holdout {
        eligibility(cases, &setup)?
    } else {
        "回归样本"
    };
    let mode = if reason.is_empty() {
        "holdout"
    } else {
        "regression"
    };
    let pack = json!({"mode":mode,"reason":reason,"cases":inputs,"routes":fingerprint(&gex_runtime::default_routes())?,
        "base":catalog::design_guidance(),"methods":catalog::builtins()?,"goal":GOAL,"materials_first":materials_first});
    let mut gold = json!({});
    let mut forms = vec![];
    if reason.is_empty() {
        for sample in list(&setup["gold"])? {
            let key = token::<8>()?;
            ensure(gold.get(&key).is_none(), "NO_ENTROPY")?;
            forms.push(ballot(&key, sample, sample, &sample["answer"])?);
            gold[key] = sample.clone();
        }
        shuffle(&mut forms)?;
    }
    setup.as_object_mut().ok_or(BAD)?.remove("gold");
    let answers = json!({"marker":token::<16>()?,"keys":keys,"setup":setup,"gold":gold});
    let pin = hash(&json!([pack, answers]))?;
    let path = std::path::absolute(path).map_err(|_| BAD)?;
    directory(path.parent().ok_or(BAD)?, false)?;
    directory(&path, true)?;
    let folder = Folder::open(&path)?;
    folder.write("inputs", &pack)?;
    folder.write("answers", &answers)?;
    if !forms.is_empty() {
        folder.write("calibration", &Value::Array(forms))?;
    }
    folder.write("pin", &json!(pin))?;
    Ok(json!({"mode":mode,"reason":reason,"pin":pin}))
}
