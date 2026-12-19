//! Explicit offline G1 only. Fixed worker draft, normal host lease and output
//! checks. The caller cannot inject a reviewer result or request an approval.
use super::*;
use gex_runtime::pi::Route;
use std::sync::atomic::AtomicBool;

pub struct Trial<'a> {
    pub flow: &'a Workflow,
    pub route: Route<'a>,
    pub cancel: &'a AtomicBool,
    pub fixed: &'a Value,
    pub mode: &'a str,
}
impl Trial<'_> {
    pub fn routes(route: &Route, fixed: &Value, mode: &str, cancel: &AtomicBool) -> Result<Value> {
        if !matches!(mode, "P0" | "P1" | "P2" | "bridge") {
            return Err("PI_TRIAL_MODE");
        }
        let probe = route.probe(cancel)?;
        Ok(
            json!({"worker":{"harness":"codex","binary":route.worker,"family":route.worker_family,"fixed":hash(fixed)?},
        "reviewer":{"harness":"pi","binary":route.binary,"mode":mode,"capabilities":probe}}),
        )
    }
    fn infer(&self, call: &Invocation) -> Result<(Value, Value, Vec<Value>)> {
        let ctx = &call.context;
        let phase = text(&ctx["phase"])?;
        check_gate(ctx, call)?;
        let mut scope = Scope::new(ctx)?;
        let mut trail = vec![];
        for i in 0..scope.max_turns() {
            self.flow
                .renew_call(call, now()?, 600)
                .map_err(|e| e.code())?;
            let tools = matches!(self.mode, "bridge" | "P2") && phase != "W";
            let mut view = if self.mode == "P0" || phase == "W" {
                scope.render().clone()
            } else {
                scope.compact(tools)?
            };
            if tools && self.mode == "bridge" {
                view["read_contract"] = json!(
                    "按需查快照。read_skill 的 installed:技能名 L1 看条件和引用，L2 取原文与引用。目录用 read_source。最终按原合同回完整JSON。"
                );
            }
            let prompt = encode(&view, Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
            let binding = hash(&json!([
                call.manifest,
                sha256(prompt.as_bytes()),
                i,
                hash(&json!(trail))?
            ]))?;
            if phase != "W" {
                call.start_turn();
            }
            let (answer, mut proof) = if phase == "W" {
                let body = self.fixed.to_string();
                (
                    self.fixed.clone(),
                    json!({"run_id":binding,"binding":binding,"harness":"codex","phase":"W","prompt_sha256":sha256(prompt.as_bytes()),"text_sha256":sha256(body.as_bytes()),"fixed":true}),
                )
            } else if tools {
                session::Review::Lab {
                    flow: self.flow,
                    route: &self.route,
                    cancel: self.cancel,
                    stage: self.mode == "P2",
                }
                .run(call, &mut scope, &prompt, &binding)?
            } else {
                let response = self
                    .route
                    .run(phase, &prompt, &binding, self.cancel, None)?;
                let mut p = response.evidence;
                if p["phase"] != phase
                    || p["binding"] != binding
                    || p["prompt_sha256"] != sha256(prompt.as_bytes())
                    || p["text_sha256"] != sha256(response.text.as_bytes())
                {
                    return Err("RUN_MISMATCH");
                }
                call.measured(&p);
                (response::parse(&response.text, &mut p)?, p)
            };
            proof["fixture_only"] = json!(true);
            proof["meter"]["prompt_bytes"] = json!(prompt.len());
            proof["meter"]["action"] = answer["verdict"].clone();
            if matches!(answer["verdict"].as_str(), Some("READ" | "SEARCH" | "OPEN")) {
                if tools {
                    return Err("WRONG_EXIT");
                }
                scope.expand(&answer)?;
                trail.push(proof);
            } else {
                let (output, objects) = assurance::complete(ctx, &mut scope, answer)?;
                proof["usage"] = scope.usage();
                proof["previous"] = json!(trail);
                return Ok((output, proof, objects));
            }
        }
        Err("READ_BUDGET")
    }
    pub fn step(&self, task: &str) -> Result<Value> {
        if self.flow.trial_routes().map_err(|e| e.code())?
            != &Self::routes(&self.route, self.fixed, self.mode, self.cancel)?
        {
            return Err("WRONG_DEPLOYMENT");
        }
        let call = match self
            .flow
            .begin_call(task, now()?, &preview::VERSION, projection::project)
            .map_err(|e| e.code())?
        {
            Started::Ready(c) => c,
            Started::Paused(s) => return Ok(s),
        };
        let run = || {
            let (output, proof, objects) = self.infer(&call)?;
            let mut status = self
                .flow
                .finish_call(&call, output, proof.clone(), &objects, now()?)
                .map_err(|e| e.code())?;
            status["trial"] = proof;
            Ok(status)
        };
        match run() {
            Ok(st) => Ok(st),
            Err(e) => self.flow.suspend(&call, e, now()?).map_err(|e| e.code()),
        }
    }
}
fn check_gate(ctx: &Value, call: &Invocation) -> Result<()> {
    if ctx["gate"] != 1 || !call.media.is_empty() {
        return Err("PI_G1_TEXT_ONLY");
    }
    Ok(())
}
