use super::*;
static SENTENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^。！？]+[。！？]?").unwrap());
// A labelled fact may contain multiple complete clauses on a single line.
// Only allow a clause boundary, never a clipped word or cross-line splice.
fn labelled_fact(line: &str, q: &str) -> bool {
    let Some((label, body)) = line.split_once('：') else {
        return false;
    };
    let Some(source) = label
        .trim()
        .strip_prefix("已证实（")
        .and_then(|s| s.strip_suffix('）'))
    else {
        return false;
    };
    !source.is_empty()
        && body
            .trim_start()
            .strip_prefix(q)
            .is_some_and(|tail| tail.starts_with('；'))
}
fn anchored(line: &str, q: &str) -> bool {
    line.trim() == q || SENTENCE.find_iter(line).any(|s| s.as_str().trim() == q)
}

pub fn analysis_evidence(files: &Value, evidence: &Value) -> Result<()> {
    let keys = ["need", "process", "current", "feasibility", "direction"];
    exact(evidence, &keys)?;
    let scope = artifacts::PROSE.replace_all(text(&files["scope.md"])?, "");
    let mut distinct = BTreeSet::new();
    for key in keys {
        let q = text(&evidence[key])?.trim();
        let supplement = match key {
            "current" => files.get("facts.md"),
            "process" => files.get("flow.md"),
            _ => None,
        };
        let matches = |body: &str| {
            body.lines().any(|l| {
                !l.trim_start().starts_with('#')
                    && (anchored(l, q) || (key == "current" && labelled_fact(l, q)))
            })
        };
        ensure(
            enough(q)
                && (matches(&scope)
                    || supplement
                        .and_then(Value::as_str)
                        .is_some_and(|body| matches(&artifacts::PROSE.replace_all(body, "")))),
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
        pending.insert(ident(&entry["id"])?, (text(&entry["source"])?, entry));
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
    // G2 is frozen before composition. Never infer links from R2 prose.
    let scenario_rules = if delivery && ctx["bind_scenarios"] == true {
        let table = text(&ctx["prior"][1]["files"]["scenarios.md"])?;
        Some(records::table(table, 'S')?)
    } else {
        None
    };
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
    let mut excluded = vec![];
    for row in rows {
        if row.get("applicability").is_some() {
            let id = ident(&row["id"])?;
            ensure(
                v2 && gate > 1
                    && ctx["assured"] == true
                    && row["applicability"] == "outside_scope"
                    && items
                        .iter()
                        .any(|i| i["id"] == id && i["hypothesis"] == true),
                "REQUIRED_CHECK",
            )?;
            pending.remove(id).ok_or("OPEN_BLOCKER")?;
            exact(row, &["id", "actual", "applicability", "evidence"])?;
            ensure(row["evidence"] == json!([]), "UNSUPPORTED_EVIDENCE")?;
            excluded.push(json!({"id":id,"reason":text(&row["actual"])?}));
            continue;
        }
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
                if let Some(table) = &scenario_rules {
                    let scenario = table.get(ident(&item["id"])?).ok_or("UNKNOWN_SCENARIO")?;
                    let related = records::ids(&scenario[0])?;
                    let evidence = row["evidence"].as_array().ok_or("MISSING_EVIDENCE")?;
                    ensure(
                        evidence.iter().any(|citation| {
                            citation["rule"]
                                .as_str()
                                .is_some_and(|id| related.contains(id))
                        }),
                        "UNBOUND_SCENARIO",
                    )?;
                }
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
        let (source, check) = pending.remove(ident(&row["id"])?).ok_or("OPEN_BLOCKER")?;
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
        // R1 bound each qualified key to its source. Candidate validation
        // preserves that rule across gates, so one citation covers repeated IDs.
        if ctx["bind_checks"] == true
            && let Some(covers) = check.get("covers")
        {
            let cited_ids: BTreeSet<_> = cited.iter().map(|(id, _)| *id).collect();
            for key in covers.as_array().ok_or("BAD_UPSTREAM")? {
                let (_, id) = text(key)?.split_once('/').ok_or("BAD_UPSTREAM")?;
                ensure(cited_ids.contains(id), "UNBOUND_PLAN_RULE")?;
            }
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
    let mut receipt = json!({"plan":digest(&ctx["plan"]).map_err(|_|"PLAN")?,"observed":rows.len()-excluded.len(),
        "rule_ids":covered.keys().collect::<Vec<_>>(),"evidence_digest":digest(observations).map_err(|_|"OBSERVATIONS")?});
    if !excluded.is_empty() {
        receipt["excluded"] = json!(excluded);
    }
    Ok(receipt)
}

#[cfg(test)]
mod discovery {
    use super::*;
    #[test]
    fn fact_clause_keeps_its_polarity_and_boundary() {
        let line = "已证实（row1）：无法看到占用；仅支持两个时段。";
        assert!(labelled_fact(line, "无法看到占用"));
        for q in ["看到占用", "无法看到", "无法看到占用；仅支持"] {
            assert!(!labelled_fact(line, q));
        }
        assert!(!labelled_fact(
            "尚未证实：无法看到占用；待查",
            "无法看到占用"
        ));
    }

    #[test]
    fn separate_sources_support_analysis_without_redefining_rules() {
        let files = json!({"scope.md":"希望接力处理。\n复用任务池可行。\n[B1] 同一任务只处理一次","facts.md":"已有待办队列。","flow.md":"员工接手直至完成。\n\x60\x60\x60mermaid\nflowchart LR\nA-->B\n\x60\x60\x60"});
        let mut draft = json!({"files":files,"summary":"接手","rules":[{"source":"row1","id":"B1","test":"无重复"}]});
        let result = brief(&draft).unwrap();
        candidate(
            &result,
            &json!({"gate":1,"workflow":"v2","prior_rules":[],"entries":{"row1":"原文"}}),
        )
        .unwrap();
        let mut proof = json!({"need":"希望接力处理。","process":"员工接手直至完成。","current":"已有待办队列。","feasibility":"复用任务池可行。","direction":"[B1] 同一任务只处理一次"});
        analysis_evidence(&files, &proof).unwrap();
        for wrong in ["A-->B", "员工接手", "推断为事实"] {
            proof["process"] = json!(wrong);
            assert!(analysis_evidence(&files, &proof).is_err());
        }
        draft["files"].as_object_mut().unwrap().remove("flow.md");
        assert!(brief(&draft).is_err());
    }
}

#[cfg(test)]
#[path = "hypotheses.rs"]
mod hypotheses;
