//! Owner-only read model. No diagnosis is a release, approval or model input.
use super::*;

// Only the current pointer changes. The audit and usage receipts remain immutable.
pub(in crate::workflow::portfolio) fn track(
    db: &Connection,
    input: &Value,
    stage: &str,
    audit: Option<&str>,
) -> Checked<()> {
    let selection = hash(&input["choice"])?;
    let slot = hash(&json!([stage, input["edge"]]))?;
    if let Some(key) = audit {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS joint_issue(
          selection TEXT NOT NULL, slot TEXT NOT NULL, stage TEXT NOT NULL,
          receipt TEXT NOT NULL REFERENCES object(hash), PRIMARY KEY(selection,slot))",
        )?;
        db.execute(
            "INSERT INTO joint_issue VALUES(?,?,?,?) ON CONFLICT(selection,slot)
              DO UPDATE SET receipt=excluded.receipt",
            params![selection, slot, stage, key],
        )?;
    } else if db.table_exists(None, "joint_issue")? {
        db.execute(
            "DELETE FROM joint_issue WHERE selection=? AND slot=?",
            params![selection, slot],
        )?;
    }
    Ok(())
}

fn display(v: &Value) -> Value {
    // Never project unvalidated objects or model-supplied commands.
    v.as_str().map_or(Value::Null, |s| {
        json!(s.chars().take(1800).collect::<String>())
    })
}

fn reasons(plan: &Value, answer: &Value) -> Vec<Value> {
    let mut findings = vec![];
    let mut rows = BTreeMap::new();
    for row in answer["observations"].as_array().into_iter().flatten() {
        if let Some(id) = row["id"].as_str() {
            rows.entry(id).or_insert_with(Vec::new).push(row);
        }
    }
    for item in plan.as_array().into_iter().flatten() {
        let Some(id) = item["id"].as_str() else {
            continue;
        };
        let observed = rows.remove(id).unwrap_or_default();
        let mut finding =
            json!({"id":id,"step":display(&item["step"]),"expected":display(&item["expected"])});
        if let Some(goal) = item["goal"].as_str() {
            finding["goal"] = json!(goal);
        }
        match observed.as_slice() {
            [row] if row["status"] == "match" && text(&row["actual"]).is_ok() => continue,
            [row] => {
                finding["status"] = match row["status"].as_str() {
                    Some("unknown" | "conflict") => row["status"].clone(),
                    _ => json!("invalid"),
                };
                finding["actual"] = display(&row["actual"]);
            }
            [] => finding["status"] = json!("missing"),
            _ => finding["status"] = json!("duplicate"),
        }
        findings.push(finding);
    }
    findings
}

fn journey(review: &Value) -> Value {
    let mut steps = json!({});
    for key in [
        "create",
        "handoff",
        "consume",
        "change",
        "recover",
        "order",
        "compatibility",
    ] {
        steps[key] = display(&review["journey"][key]);
    }
    steps
}

fn affected(members: &Value, edge: &Value) -> Checked<Vec<String>> {
    let members = members.as_object().ok_or(CHANGED)?;
    let mut scope = BTreeSet::from([text(&edge["from"])?, text(&edge["to"])?]);
    loop {
        let n = scope.len();
        for (id, row) in members {
            if row["requires"]
                .as_array()
                .ok_or(CHANGED)?
                .iter()
                .any(|v| v.as_str().is_some_and(|k| scope.contains(k)))
            {
                scope.insert(id.as_str());
            }
        }
        if n == scope.len() {
            break;
        }
    }
    Ok(scope.into_iter().map(str::to_owned).collect())
}

impl Workflow {
    /// Re-authorize and re-bind within one snapshot, even after process restart.
    pub fn family_issues(&self, actor: &str, root: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let manifest = self.split_manifest(actor, root)?;
        let selection = text(&manifest["selection"])?;
        let members = &manifest["members"];
        let mut issues = vec![];
        if tx.table_exists(None, "joint_issue")? {
            let mut stmt = tx.prepare(
                "SELECT slot,stage,receipt FROM joint_issue WHERE selection=? ORDER BY stage,slot",
            )?;
            let entries = stmt.query_map([selection], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for entry in entries {
                let (slot, stage, key) = entry?;
                let report = object(&tx, &key)?;
                let basis = object(&tx, text(&report["basis"])?)?;
                let input = if stage == "handoff" {
                    &basis["input"]
                } else {
                    &basis
                };
                let edge = &input["edge"];
                ensure(
                    input["parent"]["task"] == root
                        && input["choice"] == manifest["choice"]
                        && input["owner"] == actor
                        && input["routes"] == self.fingerprint
                        && slot == hash(&json!([stage, edge]))?,
                    "STALE_PARENT",
                )?;
                let mut issue = json!({"stage":stage,"audit":key,"reason":report["stopped"]});
                if stage == "family" {
                    if basis["members"] != *members {
                        continue;
                    }
                    self.actual_family(actor, &basis)?;
                    let current = self.reviewed_family(&basis)?;
                    if !matches!(current["state"].as_str(), Some("PLAN" | "REVIEW"))
                        || report["plan_receipt"] != current["plan_receipt"]
                    {
                        continue;
                    }
                    pair::registered(&tx, &report["run"])?;
                    issue["phase"] = report["run"]["phase"].clone();
                    issue["restriction"] =
                        json!("父单保持开放。按原目标核对未完成项，重验后另行签认。");
                    if report["run"]["phase"] == "R2" {
                        let answer = &report["answer"];
                        issue["checks"] = json!(reasons(&current["plan"]["plan"], answer));
                        issue["result"] = display(&answer["result"]);
                        issue["journey"] = journey(answer);
                    }
                } else {
                    ensure(
                        matches!(stage.as_str(), "mechanism" | "handoff"),
                        "STALE_PAIR",
                    )?;
                    let left = &members[text(&edge["from"])?];
                    let right = &members[text(&edge["to"])?];
                    let from = text(&left["task"])?;
                    let to = text(&right["task"])?;
                    match self.authorized_pair(actor, from, to) {
                        Ok(now) if now != *input => continue,
                        Ok(_) => {}
                        Err(e) if matches!(e.code(), "MECHANISM_REQUIRED" | "MISSING_HANDOFF") => {
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                    let runs = report["runs"].as_array().ok_or(CHANGED)?;
                    for run in runs {
                        pair::registered(&tx, run)?;
                    }
                    issue["phase"] = runs.last().ok_or(CHANGED)?["phase"].clone();
                    issue["edge"] = edge.clone();
                    issue["affected"] = json!(affected(members, edge)?);
                    let plan = if stage == "mechanism" {
                        if let Some(result) = pair::prior(&tx, input)? {
                            if result.get("ready").is_some() {
                                continue;
                            }
                            ensure(result["receipt"] == key, "STALE_PAIR")?;
                            issue["reason"] = json!("CONTRACT_CONFLICT");
                            issue["conflicts"] = result["conflicts"].clone();
                        }
                        issue["output"] = input["left"]["output"].clone();
                        issue["input"] = input["right"]["input"].clone();
                        issue["restriction"] = json!(
                            "先核对双方已签 G2 决定和交接条件。缺证据先补证，修正后重验该交接再推进关联 G3。"
                        );
                        report["plan"]["risks"].clone()
                    } else {
                        if basis["revisions"] != json!([left["rev"], right["rev"]]) {
                            continue;
                        }
                        if self.prior_terminal(actor, &basis)?.is_some() {
                            continue;
                        }
                        issue["journey"] = journey(&report["review"]);
                        issue["restriction"] = json!(
                            "该交接不能用于整体验收。核对两份交付包与 G2 决定，修正最早出错的版本后重验。"
                        );
                        self.live_mechanism(actor, from, to)?["plan"]["risks"].clone()
                    };
                    issue["checks"] = json!(reasons(&plan, &report["review"]));
                }
                issues.push(issue);
            }
        }
        let mut parts = json!({});
        for (id, child) in members.as_object().ok_or(CHANGED)? {
            let mut waiting = vec![];
            for dep in child["requires"].as_array().ok_or(CHANGED)? {
                if members[text(dep)?]["state"] != "CLOSED" {
                    waiting.push(dep);
                }
            }
            parts[id] = json!({"state":child["state"],"gate":child["gate"],"requires":child["requires"],
                "pending_dependencies":waiting,"version":child["version"]});
        }
        tx.commit()?;
        Ok(
            json!({"issues":issues,"members":parts,"selection":selection,
            "scope":"仅列当前版本有记录的联验问题。子单结案不代表依赖已通过或获准上线。",
            "rollback":"保留上次有效签认和交付包。未核实兼容与恢复条件前，暂停相关交接，按原版本处理已有记录。"}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repair_scope_and_evidence_do_not_authorize_siblings() {
        let rows = json!({"a":{"requires":[]},"b":{"requires":["a"]},"c":{"requires":["b"]},"d":{"requires":[]}});
        assert_eq!(
            affected(&rows, &json!({"from":"a","to":"b"})).unwrap(),
            ["a", "b", "c"]
        );
        let plan = json!([{"id":"a"},{"id":"b"},{"id":"c"},{"id":"d"}]);
        let report = json!({"observations":[{"id":"a","status":"match","actual":"ok"},{"id":"c"},{"id":"c"},{"id":"d","actual":{"approve":true}}]});
        let reasons = reasons(&plan, &report);
        assert_eq!(reasons.len(), 3);
        assert_eq!(reasons[0]["status"], "missing");
        assert_eq!(reasons[1]["status"], "duplicate");
        assert_eq!(reasons[2]["status"], "invalid");
        assert!(reasons[2]["actual"].is_null());
    }
}
