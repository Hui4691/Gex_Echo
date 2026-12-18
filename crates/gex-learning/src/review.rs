use super::*;

fn samples(cases: &Value, scope: &str) -> Result<Value> {
    let mut names = vec![
        ("original", "miss"),
        ("alternative", "ok"),
        ("excluded", "outside"),
        ("independent", ""),
    ];
    if scope == "*" {
        names.push(("cross_project", ""));
    }
    ensure(
        cases.as_object().is_some_and(|v| {
            v.len() == names.len() && names.iter().all(|(key, _)| v.contains_key(*key))
        }),
        "MISSING_CASES",
    )?;
    let mut result = json!({});
    for (key, anchor) in names {
        let row = &cases[key];
        ensure(
            matches!(row["expected"].as_str(), Some("miss" | "ok" | "outside"))
                && text(&row["case"]).is_ok()
                && text(&row["evidence"]).is_ok(),
            "HUMAN_LABEL_REQUIRED",
        )?;
        ensure(
            anchor.is_empty() || row["expected"] == anchor,
            "WRONG_CASE_TYPE",
        )?;
        let body = text(&row["case"])?;
        ensure(
            body.contains(text(&row["evidence"])?),
            "HUMAN_QUOTE_MISMATCH",
        )?;
        let id = &hash(&json!(body))?[..16];
        ensure(result.get(id).is_none(), "DUPLICATE_CASE")?;
        result[id] = json!(body);
    }
    Ok(result)
}

fn compare(cases: &Value, scope: &str, result: &Value) -> Result<Value> {
    let blind = samples(cases, scope)?;
    ensure(
        result
            .as_object()
            .is_some_and(|r| r.keys().eq(blind.as_object().unwrap().keys())),
        "INCOMPLETE_REVIEW",
    )?;
    let mut comparison = json!({});
    for (name, row) in cases.as_object().ok_or("MISSING_CASES")? {
        let body = text(&row["case"])?;
        let actual = &result[&hash(&json!(body))?[..16]];
        let quote = text(&actual["evidence"])?;
        comparison[name] = json!({"expected":row["expected"],"observed":actual["result"],
            "expected_evidence":row["evidence"],"observed_evidence":quote,"reason":text(&actual["reason"])?,
            "matched":actual["result"]==row["expected"] && body.contains(quote) && quote.contains(text(&row["evidence"])?)});
    }
    Ok(comparison)
}
fn passed(comparison: &Value) -> bool {
    comparison
        .as_object()
        .is_some_and(|c| !c.is_empty() && c.values().all(|r| r["matched"] == true))
}
fn retained(draft: &Value, records: &Value) -> Result<Value> {
    let mut items = json!({});
    if draft["method"].is_null() {
        let name = text(&draft["name"])?;
        let package = catalog::package(records, text(&draft["scope"])?)?;
        for (key, item) in package["methods"].as_object().ok_or(BAD)? {
            if key != name && key.chars().next() == name.chars().next() {
                items[key] = item.clone();
            }
        }
    }
    Ok(items)
}
impl Evolution<'_> {
    fn sources(&self, draft: &Value, cases: &Value) -> Result<Value> {
        let feedback = self.get("feedback", text(&draft["feedback"])?)?;
        let source = &feedback["source"];
        let role = cause(text(&feedback["cause"])?)?;
        let name = text(&draft["name"])?;
        ensure(
            source["project"] == self.project
                && (draft["scope"] == "*" || draft["scope"] == self.project)
                && target(name)
                && name.starts_with(role)
                && feedback["action"] == role,
            SCOPE,
        )?;
        ensure(
            *source == self.closed(text(&source["task"])?)?,
            "SOURCE_CHANGED",
        )?;
        let independent = &cases["independent"];
        ensure(
            independent["task"] != source["task"],
            "INDEPENDENT_CASE_REQUIRED",
        )?;
        let mut evidence = vec![source.clone(), self.closed(text(&independent["task"])?)?];
        if draft["scope"] == "*" {
            let other = &cases["cross_project"];
            let config = std::path::absolute(text(&other["config"])?).map_err(|_| SCOPE)?;
            let root = config.parent().and_then(Path::parent).ok_or(SCOPE)?;
            ensure(config == root.join(".gex/project.json"), SCOPE)?;
            let scope = Project::load(root)?.scope();
            ensure(scope != self.project, "OTHER_PROJECT_REQUIRED")?;
            evidence.push(ledger(
                root,
                &scope,
                History::Closed(text(&other["task"])?),
            )?);
        }
        Ok(Value::Array(evidence))
    }

    pub fn challenge(&self, candidate: &str, cases: &Value) -> Result<Value> {
        let draft = self.get("candidate", candidate)?;
        let scope = text(&draft["scope"])?;
        let blind = samples(cases, scope)?;
        let evidence = self.sources(&draft, cases)?;
        let rubric = self.save(
            "rubric",
            json!({"candidate":candidate,"cases":cases,"owner":owner()?}),
        )?;
        let retained = retained(&draft, &catalog::active()?)?;
        let (result,proof)=self.model("R1",&json!({
            "prompt":"独立检验拟用方法能否正确区分遗漏、合理方案和不适用。退役时检验保留的同角色方法。按样本编号返回 JSON 对象，各值包含 result（miss、ok 或 outside）、evidence（逐字引用样本中关键依据所在的完整句子）、reason（该判断对应的业务行为）。",
            "method":draft["method"],"cases":blind,"retained":retained}))?;
        ensure(
            draft["worker"].is_null() || draft["worker"]["run_id"] != proof["run_id"],
            "RUN_MISMATCH",
        )?;
        let comparison = compare(cases, scope, &result)?;
        self.save("review",json!({"candidate":candidate,"rubric":rubric["id"],"evidence":evidence,
            "result":result,"comparison":comparison,"passed":passed(&comparison),"reviewer":proof,"retained":hash(&retained)?}))
    }

    pub fn approve(&self, review: &str, scope: &str) -> Result<Value> {
        let challenge = self.get("review", review)?;
        let draft = self.get("candidate", text(&challenge["candidate"])?)?;
        ensure(
            draft["scope"] == scope && (scope == self.project || scope == "*"),
            SCOPE,
        )?;
        let rubric = self.get(
            "rubric",
            text(&challenge["rubric"]).map_err(|_| "HUMAN_LABEL_REQUIRED")?,
        )?;
        ensure(rubric["owner"] == owner()?, "FORBIDDEN")?;
        ensure(rubric["candidate"] == challenge["candidate"], BAD)?;
        let cases = &rubric["cases"];
        ensure(
            challenge["evidence"] == self.sources(&draft, cases)?,
            "SOURCE_CHANGED",
        )?;
        let comparison = compare(cases, scope, &challenge["result"])?;
        ensure(
            comparison == challenge["comparison"]
                && passed(&comparison)
                && challenge["passed"] == true,
            "REVIEW_FAILED",
        )?;
        let (head, mut records) = registry::current()?;
        let name = text(&draft["name"])?;
        ensure(
            records[scope][name] == draft["base"]
                && catalog::package(&records, scope)?["methods"][name] == draft["before"],
            BAD,
        )?;
        if let Some(pin) = challenge.get("retained") {
            ensure(*pin == hash(&retained(&draft, &records)?)?, BAD)?;
        }
        ensure(
            records.is_object() && records.get(scope).is_none_or(Value::is_object),
            BAD,
        )?;
        records[scope][name] = json!({"review":review,"method":draft["method"],"invalid_if":draft["invalid_if"],"parent":head});
        registry::install(
            &head,
            &records,
            json!({"action":"approve","project":self.project,"owner":owner()?,"scope":scope,"name":name,
            "review":review,"before":draft["base"]}),
        )
    }
}
