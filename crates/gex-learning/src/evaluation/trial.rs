use super::*;

pub(super) fn isolated(entries: &[&Value]) -> bool {
    let mut homes = BTreeSet::new();
    !entries.is_empty()
        && entries.iter().all(|row| {
            let proof = &row["proof"];
            let env = &proof["isolation"];
            proof["fixture_only"] != true
                && env["isolated"] == true
                && env["loaded"] == json!(["prompt"])
                && filled(&env["evidence"])
                && text(&env["home"]).is_ok_and(|key| homes.insert(key))
        })
}
pub(super) fn entries(log: &Value) -> Result<Vec<&Value>> {
    let mut entries = vec![];
    for trial in map(&log["trials"])?.values() {
        entries.extend(map(&trial["calls"])?.values());
    }
    Ok(entries)
}

struct Repeat<'a> {
    trial: &'a Trial,
    client: Option<&'a Client<'a>>,
    case: &'a Value,
    repeat: u64,
    log: &'a mut Value,
    key: String,
}
impl Repeat<'_> {
    fn clean(&self, value: &str) -> Result<()> {
        if value.contains(text(&self.trial.answers["marker"])?) {
            self.trial.folder.write(
                "invalid",
                &json!({"case":self.case["id"],"reason":"marker"}),
            )?;
            return Err("CONTAMINATED_SAMPLE");
        }
        Ok(())
    }
    fn ask(&mut self, step: &str, phase: &str, mut input: Value, fields: &[&str]) -> Result<Value> {
        let pack = &self.trial.pack;
        input["g1"] = self.case["g1"].clone();
        if pack["materials_first"] == true || !step.ends_with("-frame") {
            input["materials"] = self.case["materials"].clone();
        }
        let materials = hash(&self.case["materials"])?;
        let prompt = encode(&input, Encoding::Prompt).map_err(|_| BAD)?;
        self.clean(&prompt)?;
        let binding = hash(&json!([
            self.trial.pin,
            self.case["id"],
            self.repeat,
            step,
            phase,
            prompt
        ]))?;
        let calls = &self.log["trials"][&self.key]["calls"];
        let new = calls.get(step).is_none();
        let entry = if new {
            let client = self.client.ok_or("BAD_RECEIPT")?;
            let start = Instant::now();
            let res = match client.run(
                phase,
                &prompt,
                &binding,
                Duration::from_secs(client.gate_secs(phase)),
                &[],
            ) {
                Ok(r) => r,
                Err(code) => {
                    if self.log.get("failed").is_none() {
                        self.log["failed"] = json!([]);
                    }
                    self.log["failed"]
                        .as_array_mut()
                        .ok_or(BAD)?
                        .push(json!({"case":self.case["id"],"repeat":self.repeat,
                        "step":step,"seconds":start.elapsed().as_secs_f64()}));
                    self.trial.folder.write("runs", self.log)?;
                    return Err(code);
                }
            };
            self.clean(&res.text)?;
            ensure(
                res.evidence["text_sha256"] == sha256(res.text.as_bytes()),
                "BAD_RECEIPT",
            )?;
            let body = decode(res.text.as_bytes())?;
            let mut row = json!({"body":body,"proof":res.evidence,"seconds":(start.elapsed().as_secs_f64()*1000.).round()/1000.,
                "content":hash(&body)?});
            if input.get("materials").is_some() {
                row["materials_sha256"] = json!(materials);
            }
            row
        } else {
            calls[step].clone()
        };
        let proof = &entry["proof"];
        let routes = gex_runtime::active_routes()?;
        let role = if phase == "W" { "worker" } else { "reviewer" };
        ensure(
            proof["binding"] == binding
                && proof["phase"] == phase
                && proof["harness"] == routes[role]["harness"]
                && proof["prompt_sha256"] == sha256(prompt.as_bytes())
                && entry["content"] == hash(&entry["body"])?,
            "BAD_RECEIPT",
        )?;
        if entry.get("materials_sha256").is_some()
            || (pack["mode"] == "holdout" && input.get("materials").is_some())
        {
            ensure(entry["materials_sha256"] == materials, "MATERIALS_CHANGED")?;
        }
        let body = &entry["body"];
        self.clean(&body.to_string())?;
        exact(body, fields)?;
        for field in fields {
            if *field == "read" {
                ensure(
                    body[*field].as_array().is_some_and(|rows| {
                        rows.iter()
                            .all(|v| v.as_str().is_some_and(|k| input["index"].get(k).is_some()))
                    }),
                    "UNKNOWN_METHOD",
                )?;
            } else {
                text(&body[*field])?;
            }
        }
        if new {
            self.log["trials"][&self.key]["calls"][step] = entry.clone();
            self.trial.folder.write("runs", self.log)?;
        }
        Ok(body.clone())
    }
    fn design(&mut self, key: &str, mut payload: Value) -> Result<Value> {
        payload["instruction"] = self.trial.pack["goal"].clone();
        self.ask(key, "W", payload, &VIEW)
    }
    fn layered(&mut self, key: &str, cues: bool) -> Result<Value> {
        let pack = &self.trial.pack;
        let mut index = json!({});
        if cues {
            for (k, v) in map(&pack["methods"])? {
                if let Some(id) = k.strip_prefix("W/") {
                    index[id] = v["trigger"].clone();
                }
            }
        }
        let method = &pack["base"]["W"];
        let frame=self.ask(&format!("{key}-frame"),"W",json!({"method":method,"index":index,
            "instruction":r#"只返回 {"frame":"初步机制和风险","read":["按需选择 index 英文键"]}。无适用项填空数组。"#}),&["frame","read"])?;
        let mut details = vec![];
        for id in list(&frame["read"])? {
            details.push(&pack["methods"][format!("W/{}", text(id)?)]);
        }
        self.design(
            key,
            json!({"method":method,"frame":frame["frame"],"details":details}),
        )
    }
    fn generate(&mut self, full: bool) -> Result<Value> {
        let base = &self.trial.pack["base"];
        let generic = self.design("A", json!({}))?;
        let draft = self.layered("D", true)?;
        let mut outputs = json!({});
        for arm in ["A+", "E", "F"] {
            let initial = if arm == "A+" { &generic } else { &draft };
            let (planner, reviewer) = if arm == "F" { ("R1", "R2") } else { ("W", "W") };
            let guidance = |phase: &str| {
                if arm == "A+" {
                    json!({})
                } else {
                    json!({"method":base[phase]})
                }
            };
            let mut request = guidance(planner);
            if arm != "F" {
                request["draft"] = initial.clone();
            }
            request["instruction"] =
                json!(r#"只返回 {"plan":"需要核实的任务目标、风险、反例和判据"}。"#);
            let plan = self.ask(&format!("{arm}-plan"), planner, request, &["plan"])?;
            let mut check = guidance(reviewer);
            check["draft"] = initial.clone();
            check["plan"] = plan["plan"].clone();
            check["instruction"] = json!(
                r#"只返回 {"feedback":"逐项核对业务后果与证据，指出要修正的缺口，允许合理替代"}。"#
            );
            let review = self.ask(&format!("{arm}-check"), reviewer, check, &["feedback"])?;
            let mut rewrite = guidance("W");
            rewrite["draft"] = initial.clone();
            rewrite["feedback"] = review["feedback"].clone();
            outputs[arm] = self.design(arm, rewrite)?;
        }
        if full {
            outputs["A"] = generic;
            outputs["B"] = self.design("B", json!({"method":base["W"]}))?;
            outputs["C"] = self.layered("C", false)?;
            outputs["D"] = draft;
        }
        Ok(outputs)
    }
}

impl Trial {
    fn replay(
        &self,
        log: &mut Value,
        client: Option<&Client<'_>>,
        full: bool,
    ) -> Result<Vec<Value>> {
        ensure(log["pin"] == self.pin, "TRIAL_CHANGED")?;
        let repeats = log["repeats"]
            .as_u64()
            .filter(|n| (1..=3).contains(n))
            .ok_or("REPEATS")?;
        let full = full
            || map(&log["trials"])?
                .values()
                .any(|v| v["ids"].get("B").is_some());
        let mut rows = vec![];
        let mut expected = BTreeSet::new();
        for case in list(&self.pack["cases"])? {
            let id = text(&case["id"])?;
            for repeat in 1..=repeats {
                let key = hash(&json!([case, repeat]))?;
                ensure(expected.insert(key.clone()), "TRIAL_CHANGED")?;
                if log["trials"].get(&key).is_none() {
                    ensure(client.is_some(), "TRIAL_CHANGED")?;
                    log["trials"][&key] = json!({"case":id,"repeat":repeat,"calls":{},"ids":{}});
                }
                let trial = &log["trials"][&key];
                ensure(
                    trial["case"] == id
                        && trial["repeat"] == repeat
                        && trial["calls"].is_object()
                        && trial["ids"].is_object(),
                    "TRIAL_CHANGED",
                )?;
                let results = Repeat {
                    trial: self,
                    case,
                    repeat,
                    client,
                    log,
                    key: key.clone(),
                }
                .generate(full)?;
                let trial = &mut log["trials"][&key];
                ensure(
                    map(&trial["calls"])?.len() == if full { 15 } else { 12 },
                    "BAD_RECEIPT",
                )?;
                for (arm, body) in map(&results)? {
                    if trial["ids"].get(arm).is_none() {
                        ensure(client.is_some(), "BALLOT_CHANGED")?;
                        trial["ids"][arm] = json!(token::<8>()?);
                    }
                    let code = text(&trial["ids"][arm])?;
                    rows.push(ballot(code, case, &self.answers["keys"][id], body)?);
                }
                ensure(
                    map(&trial["ids"])?.len() == map(&results)?.len(),
                    "BALLOT_CHANGED",
                )?;
                if client.is_some() {
                    self.folder.write("runs", log)?;
                }
            }
        }
        ensure(
            map(&log["trials"])?.len() == expected.len(),
            "TRIAL_CHANGED",
        )?;
        Ok(rows)
    }
    pub fn run(&self, client: &Client<'_>, repeats: u8, full: bool) -> Result<Value> {
        let formal = self.pack["mode"] == "holdout";
        ensure(
            repeats == 3 || !formal && matches!(repeats, 1 | 2),
            "REPEATS",
        )?;
        if formal {
            self.calibrated("CALIBRATION_REQUIRED")?;
        }
        ensure(
            client.isolated && self.pack["routes"] == fingerprint(client.routes)?,
            "CLIENT_CHANGED",
        )?;
        let mut log = self.folder.optional(
            "runs",
            json!({"pin":self.pin,"repeats":repeats,"trials":{}}),
        )?;
        ensure(log["repeats"] == repeats, "TRIAL_CHANGED")?;
        let mut blind = self.replay(&mut log, Some(client), full)?;
        let calls = entries(&log)?;
        let failed = log.get("failed").map(list).transpose()?.unwrap_or_default();
        let mut result = json!({"mode":self.pack["mode"],"reason":self.pack["reason"]});
        if formal && (!isolated(&calls) || !failed.is_empty()) {
            result = self.retire(ISOLATION)?;
        }
        shuffle(&mut blind)?;
        self.folder.write("blind", &Value::Array(blind.clone()))?;
        result["outputs"] = json!(blind.len());
        result["calls"] = json!(calls.len() + failed.len());
        Ok(result)
    }
    pub(super) fn verify_ballots(&self, log: &mut Value) -> Result<Value> {
        let expected = by_id(&Value::Array(self.replay(log, None, false)?))?;
        let submitted = by_id(&self.folder.load("blind")?)?;
        ensure(submitted == expected, "BALLOT_CHANGED")?;
        Ok(submitted)
    }
}
