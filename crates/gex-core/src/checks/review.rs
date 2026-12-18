use super::*;
static SENTENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^。！？]+[。！？]?").unwrap());
fn anchored(line: &str, q: &str) -> bool {
    line.trim() == q || SENTENCE.find_iter(line).any(|s| s.as_str().trim() == q)
}

pub fn analysis_evidence(files: &Value, evidence: &Value) -> Result<()> {
    let keys = ["need", "process", "current", "feasibility", "direction"];
    exact(evidence, &keys)?;
    let scope = text(&files["scope.md"])?;
    let mut distinct = BTreeSet::new();
    for key in keys {
        let q = text(&evidence[key])?.trim();
        ensure(
            enough(q)
                && scope
                    .lines()
                    .any(|l| !l.trim_start().starts_with('#') && anchored(l, q)),
            "G1_ANALYSIS_EVIDENCE",
        )?;
        distinct.insert(q);
    }
    ensure(distinct.len() > 1, "G1_ANALYSIS_INCOMPLETE")
}

pub fn review(observations: &Value, ctx: &Value) -> Result<Value> {
    let gate = gate(ctx)?;
    let v2 = ctx["workflow"] == "v2";
    let data = &ctx["candidate"];
    let items = ctx["plan"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("PLAN")?;
    let rows = observations
        .as_array()
        .filter(|v| v.len() == items.len())
        .ok_or("OBSERVATIONS")?;
    let mut pending = BTreeMap::new();
    for entry in items {
        pending.insert(ident(&entry["id"])?, text(&entry["source"])?);
    }
    let mut rules = BTreeMap::new();
    let mut covered = BTreeMap::new();
    let mut direct = Set::new();
    for rule in data["rules"].as_array().ok_or("RULES")? {
        let key = ident(&rule["id"])?;
        rules.insert(key, rule);
        covered.insert(key, Set::new());
        direct.insert(quote(rule, false)?);
    }
    let files = &data["files"];
    let documents = rule_documents(files, gate, v2)?;
    let delivery = v2 && gate == 4;
    let mut remaining = Set::new();
    if delivery {
        remaining.extend(
            data["assembly"]["cases"]
                .as_object()
                .ok_or("INVALID_FILES")?
                .keys()
                .cloned(),
        );
    }
    for row in rows {
        let mut keys = vec!["id", "actual", "evidence"];
        if delivery {
            keys.push("scenarios");
            for item in row["scenarios"]
                .as_array()
                .ok_or("MISSING_SCENARIO_REVIEW")?
            {
                exact(item, &["id", "actual"])?;
                ensure(
                    remaining.remove(ident(&item["id"])?),
                    "UNKNOWN_OR_REPEATED_SCENARIO",
                )?;
                text(&item["actual"])?;
            }
        }
        if items[0].get("counterexample").is_some() && row["id"] == items[0]["id"] {
            keys.push("decision_quote");
            let q = text(&row["decision_quote"])?.trim();
            ensure(
                text(&files["scope.md"])?.lines().any(|line| {
                    !line.trim_start().starts_with('#')
                        && line.contains(q)
                        && (!v2 || enough(q) && anchored(line, q))
                        && !direct.iter().any(|rule| line.contains(rule))
                }) && q.chars().any(char::is_alphanumeric)
                    && row["actual"] != q
                    && items[0]["counterexample"] != q,
                "GOAL_EVIDENCE_MISMATCH",
            )?;
        }
        exact(row, &keys)?;
        let source = pending.remove(ident(&row["id"])?).ok_or("OPEN_BLOCKER")?;
        text(&row["actual"])?;
        let mut cited = BTreeSet::new();
        for item in row["evidence"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("MISSING_EVIDENCE")?
        {
            exact(item, &["rule", "file", "quote"])?;
            let id = ident(&item["rule"])?;
            let file = ident(&item["file"])?;
            let rule = rules.get(id).ok_or("EVIDENCE_MISMATCH")?;
            ensure(
                rule["source"] == source && documents.contains_key(file),
                "EVIDENCE_MISMATCH",
            )?;
            ensure(cited.insert((id, file)), "DUPLICATE_EVIDENCE")?;
            let expected = quote(rule, file == "acceptance.md")?;
            ensure(
                item["quote"] == expected && documents[file].contains(&expected),
                "EVIDENCE_MISMATCH",
            )?;
            covered
                .get_mut(id)
                .ok_or("UNKNOWN_RULE")?
                .insert(file.into());
        }
    }
    ensure(remaining.is_empty(), "UNREVIEWED_SCENARIO")?;
    ensure(
        pending.is_empty() && covered.values().all(|v| !v.is_empty()),
        "UNREVIEWED_RULE",
    )?;
    ensure(
        gate != 4 || covered.values().all(|v| v.len() == documents.len()),
        "UNREVIEWED_DELIVERY_PAIR",
    )?;
    Ok(
        json!({"plan":digest(&ctx["plan"]).map_err(|_|"PLAN")?,"observed":rows.len(),
        "rule_ids":covered.keys().collect::<Vec<_>>(),"evidence_digest":digest(observations).map_err(|_|"OBSERVATIONS")?}),
    )
}
