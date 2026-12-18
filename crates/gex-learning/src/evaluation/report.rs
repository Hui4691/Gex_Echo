use super::*;
use indexmap::IndexMap;
use serde::Deserialize;

// JSON object order is not part of a digest, but determines the display order
// of the original Python trial log, including its list of severe misses.
#[derive(Deserialize)]
struct Order {
    trials: IndexMap<String, TrialOrder>,
}
#[derive(Deserialize)]
struct TrialOrder {
    ids: IndexMap<String, String>,
}
use metrics::{cost, decision, increment, practice, summarize};

fn grade(score: &Value, case: &Value) -> Result<Value> {
    let met = votes(score, &case["rubric"])?;
    let missed: Vec<_> = met
        .iter()
        .filter(|(_, v)| **v == false)
        .map(|(k, _)| k)
        .collect();
    let severe = fallback(case, "severe", json!([]));
    let keys = list(&severe)?;
    let serious: Vec<_> = missed
        .iter()
        .filter(|k| keys.iter().any(|s| s.as_str() == Some(k.as_str())))
        .collect();
    let false_positives = list(&score["false_positives"])?
        .iter()
        .map(text)
        .collect::<Result<BTreeSet<_>>>()?;
    Ok(
        json!({"outcomes":missed,"misses":missed.len(),"quality":(met.len()-missed.len()) as f64/met.len() as f64,
        "false_positives":false_positives.len(),"severe":serious,"evidence":score["evidence"],"blind_limit":fallback(score,"blind_limit",json!(""))}),
    )
}

fn steps(arm: &str) -> Result<&'static [&'static str]> {
    Ok(match arm {
        "A" => &["A"],
        "B" => &["B"],
        "C" => &["C-frame", "C"],
        "D" => &["D-frame", "D"],
        "A+" => &["A", "A+-plan", "A+-check", "A+"],
        "E" => &["D-frame", "D", "E-plan", "E-check", "E"],
        "F" => &["D-frame", "D", "F-plan", "F-check", "F"],
        _ => return Err("UNKNOWN_BALLOT"),
    })
}

impl Trial {
    pub fn report(&self) -> Result<Value> {
        let bytes = read_regular(&self.folder.file("runs"), LIMIT, false)?;
        let mut log = decode(&bytes)?;
        let order: Order = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
        let submitted = self.verify_ballots(&mut log)?;
        let mut total = trial::entries(&log)?;
        let failed = log.get("failed").map(list).transpose()?.unwrap_or_default();
        let requested = self.pack["mode"] == "holdout";
        let formal = requested && trial::isolated(&total) && failed.is_empty();
        let reason = if requested && !formal {
            json!(ISOLATION)
        } else {
            self.pack["reason"].clone()
        };
        let setup = &self.answers["setup"];
        let agreement = self.folder.optional("agreement", Value::Null)?;
        if formal {
            self.calibrated("CALIBRATION_CHANGED")?;
        }
        let packet = self.folder.optional("scores", json!({"reviews":{}}))?;
        let scores = if formal && self.folder.exists("scores")? {
            judge(&packet, setup)?
        } else {
            &packet["reviews"]
        };
        let owner = self.folder.optional("owner", json!({}))?;
        let checked = fallback(&owner, "reviews", json!({}));
        ensure(
            map(&checked)?.keys().all(|k| scores.get(k).is_some())
                && map(scores)?.keys().all(|k| submitted.get(k).is_some()),
            "UNKNOWN_SCORE",
        )?;
        if formal && filled(&checked) {
            ensure(owner["reviewer"] == setup["owner"], "OWNER_REQUIRED")?;
        }
        let mut pending = vec![];
        for k in map(&submitted)?.keys() {
            if scores.get(k).is_none()
                || (filled(&scores[k]["disputed"]) && checked.get(k).is_none())
            {
                pending.push(k.clone());
            }
        }
        if formal && !filled(&checked) {
            pending.push("待本人抽检".into());
        }
        let mut groups = json!({});
        let mut materials = json!({});
        let mut serious = vec![];
        let mut limits = vec![];
        for item in list(&self.pack["cases"])? {
            let case = text(&item["id"])?;
            materials[case] = json!(hash(&item["materials"])?);
        }
        for (key, trial) in order.trials {
            let entry = &log["trials"][key];
            let repeat = entry["repeat"].as_u64().ok_or(BAD)?;
            let case = text(&entry["case"])?;
            let criteria = &self.answers["keys"][case];
            for arm in trial.ids.keys() {
                let token = text(&entry["ids"][arm])?;
                let keys = steps(arm)?;
                let mut calls: Vec<_> = keys.iter().map(|k| &entry["calls"][*k]).collect();
                calls.extend(failed.iter().filter(|v| {
                    v["case"] == case
                        && v["repeat"] == repeat
                        && v["step"].as_str().is_some_and(|s| keys.contains(&s))
                }));
                let mut row = cost(&calls)?;
                row["id"] = json!(token);
                row["repeat"] = json!(repeat);
                if let Some(score) = scores.get(token) {
                    let mut result = grade(score, criteria)?;
                    if let Some(check) = checked.get(token) {
                        let mut ruling = grade(check, criteria)?;
                        if !filled(&ruling["blind_limit"]) {
                            ruling["blind_limit"] = result["blind_limit"].clone();
                        }
                        result = ruling;
                    }
                    if filled(&result["blind_limit"]) {
                        limits.push(token);
                    }
                    if filled(&result["severe"]) {
                        serious.push(json!({"case":case,"arm":arm,"id":token,"outcomes":result["severe"],"evidence":result["evidence"]}));
                    }
                    row.as_object_mut()
                        .ok_or(BAD)?
                        .extend(map(&result)?.clone());
                }
                if groups[case].get(arm).is_none() {
                    groups[case][arm] = json!({"runs":[]});
                }
                groups[case][arm]["runs"]
                    .as_array_mut()
                    .ok_or(BAD)?
                    .push(row);
            }
        }
        summarize(&mut groups)?;
        let hidden = formal && (!pending.is_empty() || !limits.is_empty());
        let gain = increment(&groups, formal, hidden)?;
        let trial = decision(
            formal,
            &groups,
            &serious,
            !pending.is_empty(),
            &setup["limits"],
            !limits.is_empty(),
            &gain,
        )?;
        total.extend(failed);
        let mut result = cost(&total)?;
        if hidden {
            groups = json!({});
            materials = json!({});
            serious.clear();
        }
        let details = json!({"mode":if formal{"holdout"}else{"regression"},"reason":reason,"agreement":agreement,"cases":groups,
            "materials_sha256":materials,"f_vs_e":gain,"missing":pending,"serious":serious,"blind_limits":limits,
            "failed_calls":failed.len(),"practice":practice(self.folder.optional("practice",Value::Null)?)?,
            "limits":setup["limits"],"trial":trial});
        result
            .as_object_mut()
            .ok_or(BAD)?
            .extend(map(&details)?.clone());
        Ok(result)
    }
}
