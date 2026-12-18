use super::*;
use std::collections::BTreeMap;

pub(super) fn anonymous(body: &Value) -> Result<Value> {
    static META: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^[\s#*|>\-]*(?:作者|组别|模型|模板|author|model|group|template)[*\s]*[:：|]",
        )
        .unwrap()
    });
    let mut view = json!({});
    for key in VIEW {
        let value = text(&body[key])?
            .lines()
            .filter(|line| !META.is_match(line))
            .collect::<Vec<_>>()
            .join("\n");
        ensure(!value.trim().is_empty(), "MISSING_CONTENT")?;
        view[key] = json!(value);
    }
    Ok(view)
}

pub(super) fn normalize(body: &Value) -> Result<Value> {
    static FORMAT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:\x60{3}\w*|(?:flowchart|graph) \w+|sequenceDiagram|[- :|]+)$").unwrap()
    });
    static HEAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:决策|规则|边界|恢复要点|恢复|decision|rules|boundary|recovery)(?:\s*[:：]\s*|$)").unwrap()
    });
    static ARROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-{1,2}>>?").unwrap());
    static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"S[1-9]\d*").unwrap());
    static PIPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\|\s*").unwrap());
    let mut view = anonymous(body)?;
    let mut aliases = BTreeMap::new();
    for key in VIEW {
        let mut lines = vec![];
        for raw in text(&view[key])?.lines() {
            let line = raw.trim().trim_matches(['#', '*', '|', ' ']).trim();
            if FORMAT.is_match(line) {
                continue;
            }
            let line = HEAD.replace(line, "");
            let line = ARROW.replace_all(&line, "→");
            let replaced = CODE.replace_all(&line, |c: &regex::Captures<'_>| {
                let m = c.get(0).unwrap();
                if line[..m.start()]
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                    || line
                        .as_bytes()
                        .get(m.end())
                        .is_some_and(u8::is_ascii_alphanumeric)
                {
                    return m.as_str().to_owned();
                }
                let n = aliases.len() + 1;
                aliases
                    .entry(m.as_str().to_owned())
                    .or_insert_with(|| format!("情形{n}"))
                    .clone()
            });
            if !replaced.is_empty() {
                lines.push(PIPE.replace_all(&replaced, " · ").into_owned());
            }
        }
        view[key] = json!(lines.join("\n"));
        text(&view[key])?;
    }
    Ok(view)
}

pub(super) fn family(v: &Value) -> String {
    v.as_str()
        .unwrap_or("")
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !"_./-".contains(*c))
        .collect()
}
pub(super) fn by_id(values: &Value) -> Result<Value> {
    let mut out = json!({});
    for row in list(values)? {
        let key = text(&row["id"])?;
        ensure(out.get(key).is_none(), "BALLOT_CHANGED")?;
        out[key] = row.clone();
    }
    Ok(out)
}
pub(super) fn ballot(token: &str, case: &Value, labels: &Value, body: &Value) -> Result<Value> {
    Ok(
        json!({"id":token,"g1":case["g1"],"materials":fallback(case,"materials",json!([])),
        "rubric":labels["rubric"],"alternatives":fallback(labels,"alternatives",json!([])),
        "exclusions":fallback(labels,"exclusions",json!([])),"answer":normalize(body)?}),
    )
}
pub(super) fn judge<'a>(receipt: &'a Value, setup: &Value) -> Result<&'a Value> {
    let key = family(&receipt["family"]);
    let roles = &setup["families"];
    ensure(
        !key.is_empty()
            && key == family(&roles["judge"])
            && key != family(&roles["worker"])
            && key != family(&roles["reviewer"])
            && text(&receipt["receipt"]).is_ok(),
        "JUDGE_MISMATCH",
    )?;
    Ok(&receipt["reviews"])
}
pub(super) fn votes<'a>(row: &'a Value, rubric: &Value) -> Result<&'a Object> {
    text(&row["evidence"])?;
    let m = map(&row["met"])?;
    ensure(
        !m.is_empty() && m.keys().eq(map(rubric)?.keys()) && m.values().all(Value::is_boolean),
        "RUBRIC_MISMATCH",
    )?;
    Ok(m)
}
impl Trial {
    fn grade_calibration(&self) -> Result<Value> {
        let packet = self.folder.load("calibration-results")?;
        let forms = by_id(&self.folder.load("calibration")?)?;
        let gold = map(&self.answers["gold"])?;
        ensure(map(&forms)?.keys().eq(gold.keys()), "BALLOT_CHANGED")?;
        for (k, g) in gold {
            ensure(forms[k] == ballot(k, g, g, &g["answer"])?, "BALLOT_CHANGED")?;
        }
        let setup = &self.answers["setup"];
        let reviews = judge(&packet, setup)?;
        ensure(map(reviews)?.keys().eq(gold.keys()), "MISSING_GOLD")?;
        let (mut matched, mut total) = (0, 0);
        for (k, g) in gold {
            let actual = votes(&reviews[k], &g["rubric"])?;
            total += actual.len();
            matched += actual.iter().filter(|(id, v)| g["met"][*id] == **v).count();
        }
        ensure(total > 0, "MISSING_GOLD")?;
        let rate = matched as f64 / total as f64;
        Ok(
            json!({"pin":self.pin,"matched":matched,"total":total,"agreement":rate,
            "receipt":hash(&packet)?,"passed":rate>=num(&setup["limits"]["agreement"])?}),
        )
    }
    pub fn calibrate(&self) -> Result<Value> {
        ensure(
            self.pack["mode"] == "holdout" && !self.folder.exists("runs")?,
            "CALIBRATION_CLOSED",
        )?;
        let result = self.grade_calibration()?;
        if result["passed"] != true {
            self.retire("金标校准未达预先锁定的一致率")?;
        }
        self.folder.write("agreement", &result)?;
        Ok(result)
    }
    pub(super) fn calibrated(&self, error: &'static str) -> Result<()> {
        let receipt = self.folder.optional("agreement", Value::Null)?;
        ensure(
            receipt["passed"] == true && self.grade_calibration().is_ok_and(|r| r == receipt),
            error,
        )
    }
}
