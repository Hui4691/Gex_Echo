mod excerpts;
pub(super) mod fallback;
mod guard;
use super::*;

/// Internal service data. Only the narrower, role-filtered prompt may leave
/// the host. The manifest commits to the context *before* any client runs.
pub struct Invocation {
    pub context: Value,
    pub manifest: Value,
    pub media: Vec<Vec<u8>>,
    pub(super) turns: std::cell::RefCell<Vec<Value>>,
}
pub enum Started {
    Ready(Invocation),
    Paused(Value),
}
impl Invocation {
    pub fn lease(&self) -> &Value {
        &self.manifest["lease"]
    }
}
impl Workflow {
    pub(super) fn decisions_for(&self, task: &str, head: &Attempt) -> Checked<Value> {
        let mut project = json!({});
        let mut stmt=self.db.prepare("SELECT p.k,m.v FROM projection p JOIN memory m USING(version) WHERE p.task=? AND p.gen=?")?;
        let mut rows = stmt.query(params![task, head.generation])?;
        while let Some(row) = rows.next()? {
            project[row.get::<_, String>(0)?] = json!(row.get::<_, String>(1)?);
        }
        let approved: Vec<_> = self
            .chain(task)?
            .into_iter()
            .filter(|a| {
                matches!(
                    a.state.as_str(),
                    "APPROVED" | "CLOSED" | "TRIAL_APPROVED" | "TRIAL_ENDED"
                )
            })
            .collect();
        let mut counts = BTreeMap::new();
        for a in &approved {
            for key in a.body["W"]["changes"].as_object().ok_or(CHANGED)?.keys() {
                *counts.entry(key).or_insert(0usize) += 1;
            }
        }
        let mut local = json!({});
        for a in &approved {
            for (k, v) in a.body["W"]["changes"].as_object().ok_or(CHANGED)? {
                let name = if head.v2() && counts[k] > 1 {
                    format!("G{}.{k}", a.gate)
                } else {
                    k.clone()
                };
                ensure(
                    !head.v2() || local.get(&name).is_none(),
                    "AMBIGUOUS_DECISION",
                )?;
                local[name] = v.clone();
            }
        }
        Ok(json!({"project":project,"task":local}))
    }
    fn outstanding(&self, task: &str, a: &Attempt) -> Checked<Value> {
        let mut findings = json!({});
        let mut stmt=self.db.prepare("SELECT gen,body FROM attempt WHERE task=? AND gate=? AND state='RETURNED' ORDER BY gen DESC LIMIT ?")?;
        let mut rows = stmt.query(params![task, a.gate, a.retries])?;
        while let Some(row) = rows.next()? {
            let generation: i64 = row.get(0)?;
            let body = parse(&row.get::<_, String>(1)?)?;
            let result = &body["R2"];
            if result["verdict"] == "REVISE" {
                if let Some(list) = result["findings"].as_array() {
                    for (i, issue) in list.iter().enumerate() {
                        findings[format!("V{generation}-{}", i + 1)] = issue.clone();
                    }
                } else {
                    findings[format!("V{generation}-1")] = result["reason"].clone();
                }
            }
        }
        Ok(findings)
    }
    fn inputs(&self, task: &str, issued: &Value) -> Checked<Value> {
        let head = self.active(task)?;
        let source = object(&self.db, text(&issued["source"])?)?;
        let phase = text(&issued["lease"]["phase"])?;
        let mut prior = vec![];
        let mut excerpts = vec![];
        let mut measures = None;
        let mut approved = vec![];
        for a in self.chain(task)? {
            if a.gate >= head.gate {
                continue;
            }
            prior.push(object(&self.db, text(&a.body["W"]["candidate"])?)?);
            approved.push(a.packet.is_some());
            if a.gate == 2 {
                measures = a.body["W"].get("invariants").cloned();
            }
            // Only the same phase of an approved ancestor can nominate
            // locations. Never copy its text, rationale or other model output.
            if source["library"].get("research").is_some()
                && source["library"]["frame_trial"] == false
                && a.state == "APPROVED"
                && a.packet.is_some()
                && let Some(key) = a.body[phase]["evidence"].as_str()
            {
                let proof = object(&self.db, key)?;
                if proof["source"] == issued["source"] && proof["phase"] == phase {
                    excerpts::collect(&proof, a.gate, &mut excerpts);
                }
            }
        }
        let mut ctx = json!({"source":source,"view":issued["view"],"gate":head.gate,"phase":phase,
            "prior":prior,"approved":approved,"decisions":self.decisions_for(task,&head)?});
        if head.gate == 2 && phase == "R2" {
            measures = head.body["W"].get("invariants").cloned();
        }
        if let Some(rows) = measures {
            ctx["invariants"] = rows;
        }
        if let Some(restart) = &self.restart {
            restart.project(task, &head, issued, &mut ctx)?;
        } else if source.get("fast_restart_head").is_some()
            && let Some(restart) =
                fallback::Restart::persisted(self, task, &head, text(&issued["source"])?)?
        {
            restart.project(task, &head, issued, &mut ctx)?;
        }
        if !excerpts.is_empty() {
            ctx["prior_excerpts"] = json!(excerpts);
        }
        if phase == "R2" {
            ctx["candidate"] = object(&self.db, text(&issued["view"]["candidate"])?)?;
            ctx["disposition"] = head.body["W"]["disposition"].clone();
            if let Some(rows) = head.body["W"].get("qualifications") {
                ctx["qualifications"] = rows.clone();
            }
            ctx["findings"] = self.outstanding(task, &head)?;
        }
        if phase == "W"
            && let Some(key) = head.body.get("selected_draft")
        {
            // As with a clarified requirement, the former files are revision
            // material for W alone, never approved facts or a substitute plan.
            ctx["returned"] = object(&self.db, text(key)?)?;
            ctx["answered"] = json!(true);
        } else if phase == "W"
            && (issued["view"]["feedback"].is_string()
                || source["clarifications"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty()))
        {
            let previous:Option<(String,String)>=self.db.query_row(
                "SELECT state,body FROM attempt WHERE task=? AND gen=? AND gate=? AND valid=0 AND state IN ('RETURNED','NEEDS_INPUT')",
                params![task,head.generation-1,head.gate],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((state, body)) = previous {
                let old = parse(&body)?;
                if let Some(key) = old["W"]["candidate"]
                    .as_str()
                    .or_else(|| old["W"]["draft"].as_str())
                {
                    ctx["returned"] = object(&self.db, key)?;
                    ctx["answered"] = json!(state == "NEEDS_INPUT");
                }
            }
        }
        Ok(ctx)
    }
    pub fn begin_call(
        &self,
        task: &str,
        now: i64,
        preview_version: &str,
        project: impl FnOnce(&Value) -> Result<(Value, String), &'static str>,
    ) -> Checked<Started> {
        self.write(|| {
            let issued = self.issue_inner(task, now, 600)?;
            match self.prepare_call(task, &issued, preview_version, project) {
                Ok(call) => Ok(Started::Ready(call)),
                Err(Failure(
                    code @ ("MEDIA_UNAVAILABLE" | "STALE_BINDING" | "SKILL_INTEGRITY"
                    | "MISSING_CONTEXT"),
                )) => {
                    self.db.execute(
                        "UPDATE task SET paused='BLOCKED_RUNTIME' WHERE id=?",
                        [task],
                    )?;
                    self.event(task, now, code)?;
                    Ok(Started::Paused(self.status_inner(task)?))
                }
                Err(e) => Err(e),
            }
        })
    }
    fn prepare_call(
        &self,
        task: &str,
        issued: &Value,
        preview_version: &str,
        project: impl FnOnce(&Value) -> Result<(Value, String), &'static str>,
    ) -> Checked<Invocation> {
        let inputs = self.inputs(task, issued)?;
        let (context, version) = project(&inputs).map_err(Failure)?;
        let phase = text(&issued["lease"]["phase"])?;
        let key = format!("{}{phase}", issued["gate"]);
        let pins = inputs["source"]
            .get("method_versions")
            .unwrap_or(&self.profile["skills"]);
        ensure(pins[&key] == version, "STALE_BINDING")?;
        let lease = &issued["lease"];
        let token = token::<16>()?;
        let mut manifest = json!({"lease":lease,"gate":issued["gate"],"profile":self.pin,"catalog":version,
                "input":hash(&context)?,"source":issued["source"],"invocation":token});
        if context["gate"] == 3 && phase == "R2" && context.get("exercise").is_none() {
            manifest["preview"] = json!(preview_version);
        }
        if phase == "W"
            && context["gate"] == 3
            && context["workflow"] == "v2"
            // Evaluation control for the preflight ablation. Release builds
            // always run the worker check. Independent R2 replay is unchanged.
            && !cfg!(all(debug_assertions, feature="preflight-control"))
            && self.routes["transport"] == "paired-v1"
        {
            manifest["draft_preview"] = json!(preview_version);
        }
        let mut media = vec![];
        for item in context["media"].as_array().ok_or(CHANGED)? {
            let key = text(&item["sha256"])?;
            let blob: Vec<u8> = self
                .db
                .query_row("SELECT data FROM media_store WHERE hash=?", [key], |row| {
                    row.get(0)
                })
                .optional()?
                .ok_or(Failure("MEDIA_UNAVAILABLE"))?;
            ensure(
                sha256(&blob) == key && item["size"] == blob.len(),
                "MEDIA_UNAVAILABLE",
            )?;
            media.push(blob);
        }
        self.db.execute(
            "INSERT INTO invocation VALUES(?,?,?,?,?,?,?,NULL)",
            params![
                token,
                task,
                lease["gen"].as_i64().ok_or(CHANGED)?,
                phase,
                lease["fence"].as_i64().ok_or(CHANGED)?,
                hash(&manifest)?,
                encode(&manifest, Encoding::Prompt).map_err(|_| CHANGED)?
            ],
        )?;
        Ok(Invocation {
            context,
            manifest,
            media,
            turns: Default::default(),
        })
    }

    pub fn finish_call(
        &self,
        call: &Invocation,
        mut output: Value,
        mut proof: Value,
        objects: &[Value],
        now: i64,
    ) -> Checked<Value> {
        self.write(|| {
            let lease=call.lease();
            let task=text(&lease["task"])?;
            let (mut head,phase)=self.check_invocation(call,now)?;
            let token=text(&call.manifest["invocation"])?;
            let context=hash(&call.manifest)?;
            ensure(call.manifest["input"]==hash(&call.context)?,"STALE")?;
            if let Some(version)=call.manifest.get("preview") {
                let capture=&proof["preview"];
                ensure(capture["binding"]==*version && capture["version"]==*version,"STALE_BINDING")?;
                let files=objects.iter().find(|o|o.get("screenshot").is_some() && o.get("clicks").is_none()).ok_or(CHANGED)?;
                let actual=objects.iter().find(|o|o.get("clicks").is_some()).ok_or(CHANGED)?;
                ensure(hash(files)?==capture["capture"] && hash(actual)?==capture["observation"] && actual["trace"]==capture["trace"] &&
                    actual["digest"]==hash(&call.context["candidate"])? && actual["plan"]==hash(&call.context["plan"])? &&
                    proof["image_sha256"].as_array().and_then(|a|a.last())==Some(&actual["screenshot"]),"STALE_BINDING")?;
            }
            if let Some(version)=call.manifest.get("draft_preview")
                && output["verdict"]=="PASS" {
                let draft=&proof["draft_preview"];
                let candidate=objects.iter().find(|v|hash(v).is_ok_and(|id|output["candidate"]==id)).ok_or(CHANGED)?;
                if candidate["files"].get("prototype.html").is_some(){
                    ensure(draft["version"]==*version && draft["passed"]==true
                        && draft["candidate"]==output["candidate"] && draft["trace"].is_string(),"STALE_BINDING")?;
                }
            }
            let (role,route)=if phase==Phase::Work{("W","worker")}else{("R","reviewer")};
            let harness=&self.routes[route]["harness"];
            for run in proof["previous"].as_array().ok_or(CHANGED)?.iter().chain(std::iter::once(&proof)){
                ensure(run["harness"]==*harness && run["phase"]==phase.id() && (self.scope.starts_with("offline/") || run["fixture_only"]!=true),"RUN_MISMATCH")?;
                let run_id=text(&run["run_id"])?;
                let n=self.db.execute("INSERT OR IGNORE INTO call_record VALUES(?,?,?)",params![hash(&json!(run_id))?,hash(run)?,token])?;
                ensure(n==1,"RUN_MISMATCH")?;
                if self.routes["transport"]=="paired-v1" {
                    let staged=self.uses_snapshot(call);
                    ensure(staged==run.get("tools").is_some() && (!staged || proof["previous"]==json!([])),"RUN_MISMATCH")?;
                    if phase!=Phase::Work {
                        usage::register_pi_response(&self.db,run,&self.routes[route])?;
                    } else if staged {
                        ensure(run["transport"]=="paired-v1" && run["requested_model"]==self.routes[route]["model"] &&
                            run["declared_family"]==self.routes[route]["family"],"WORKER_RECEIPT")?;
                        usage::validate_journal(run,&self.routes[route],"WORKER_RECEIPT")?;
                    }
                }
            }
            if phase==Phase::Work && output.get("changes").is_some(){
                head.body["W"]=output.clone();
                output["memory_base"]=self.base(task,&head)?;
            }
            proof["source"]=call.manifest["source"].clone();
            proof["invocation"]=json!(context);
            let trace=store(&self.db,&proof)?;
            output["evidence"]=json!(trace);
            let receipt=json!({"route":[role,harness],"binding":hash(&json!([SCOPE,lease,output]))?,
                "trace":trace,"verified":true,"routes_hash":self.fingerprint});
            self.complete_inner(lease,&output,&receipt,objects,now)?;
            self.status_inner(task)
        })
    }

    pub fn return_preview(
        &self,
        call: &Invocation,
        actual: &Value,
        files: &Value,
        now: i64,
    ) -> Checked<Value> {
        self.write(|| {
            let lease = call.lease();
            let task = text(&lease["task"])?;
            let (head, phase) = self.live(lease, now)?;
            ensure(
                phase.id() == "R2"
                    && head.gate == 3
                    && call.manifest.get("preview").is_some()
                    && call.manifest["input"] == hash(&call.context)?,
                "STALE",
            )?;
            let mut copy = call.context.clone();
            copy["interaction"] = actual.clone();
            ensure(
                gex_core::checks::preview::interaction(&copy) == Err("INTERACTION_FAILED"),
                "PREVIEW_UNAVAILABLE",
            )?;
            let mut reason = "原型实测发现阻断错误，按检查计划逐项修订".to_owned();
            for step in actual["clicks"].as_array().ok_or(CHANGED)? {
                let label = step["label"].as_str().ok_or(CHANGED)?;
                if label.trim().is_empty() || step["before"] == step["after"] {
                    let what = if label.trim().is_empty() {
                        "未找到唯一可见且有名称的可用控件"
                    } else if text(&step["step"])?.contains('@') {
                        "操作未改变可见内容或控件值，请核对控件类型、输入样本和反馈"
                    } else {
                        "点击后无可见文本或选中状态变化"
                    };
                    reason.push_str(&format!("。{} {what}", text(&step["step"])?));
                    break;
                }
            }
            if let Ok(Some(gap)) = gex_core::checks::preview::outcome_gap(&copy) {
                reason.push_str(&format!("。{gap}"));
            }
            if actual["external_requests"] != 0 {
                reason.push_str("。原型尝试发出外部请求");
            }
            let bundle = store(&self.db, &json!({"result":actual,"files":files}))?;
            let n = self.db.execute(
                "UPDATE invocation SET feedback=? WHERE id=? AND context=? AND feedback IS NULL",
                params![
                    bundle,
                    text(&call.manifest["invocation"])?,
                    hash(&call.manifest)?
                ],
            )?;
            ensure(n == 1, "STALE")?;
            self.db.execute(
                "UPDATE job SET status='VOID' WHERE task=? AND status='OPEN'",
                [task],
            )?;
            self.revise(task, head, &reason)?;
            self.event(task, now, "INTERACTION_FAILED")?;
            self.status_inner(task)
        })
    }
    pub fn suspend(&self, call: &Invocation, code: &str, now: i64) -> Checked<Value> {
        self.write(|| {
            let lease=call.lease();
            let task=text(&lease["task"])?;
            let (a,phase)=self.live(lease,now)?;
            let detail=if !code.is_empty() && code.len()<64 && code.bytes().all(|c|c.is_ascii_uppercase() || c.is_ascii_digit() || c==b'_'){code}else{"CHECK_FAILED"};
            let n=self.db.execute("UPDATE invocation SET feedback=? WHERE id=? AND context=? AND feedback IS NULL",params![detail,text(&call.manifest["invocation"])?,hash(&call.manifest)?])?;
            ensure(n==1,"STALE")?;
            usage::unsettled::persist(&self.db, call)?;
            if code=="INTERRUPTED"{
                self.db.execute("UPDATE job SET deadline=0 WHERE task=? AND gen=? AND phase=? AND status='OPEN'",params![task,a.generation,phase.id()])?;
                self.event(task,now,detail)?;
            }else{
                let paused=match code{"RUN_MISMATCH"|"STALE_BINDING"|"PREVIEW_UNAVAILABLE"|"MEDIA_UNAVAILABLE"=>code,_=>"BLOCKED_RUNTIME"};
                self.db.execute("UPDATE task SET paused=? WHERE id=?",params![paused,task])?;
                self.event(task,now,detail)?;
            }
            self.status_inner(task)
        })
    }
    pub fn retry(&self, task: &str, generation: i64, rev: i64, now: i64) -> Checked<Value> {
        self.write(|| {
            self.access("local",task)?;
            let st=self.status_inner(task)?;
            ensure(st["rev"]==rev && st["generation"]==generation,"STALE")?;
            ensure(matches!(st["state"].as_str(),Some("RUN_MISMATCH"|"STALE_BINDING"|"PREVIEW_UNAVAILABLE"|"MEDIA_UNAVAILABLE"|"BLOCKED_RUNTIME")),"NOT_BLOCKED")?;
            let phase=Phase::for_state(&self.head(task)?.state).ok_or(Failure("NOT_BLOCKED"))?;
            let n=self.db.execute("UPDATE job SET fence=fence+1,deadline=0 WHERE task=? AND gen=? AND phase=? AND status='OPEN'",params![task,generation,phase.id()])?;
            ensure(n==1,"NO_ACTION")?;
            self.db.execute("UPDATE task SET paused=NULL WHERE id=?",[task])?;
            self.active(task)?;
            self.event(task,now,"RETRY")?;
            self.status_inner(task)
        })
    }
}
