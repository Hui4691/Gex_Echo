//! Trusted invocation host. The model receives the role projection only.
//! Evidence, revisions and receipts are constructed by this process.
mod output;
mod projection;
use gex_core::{Encoding, checks::text, digest, encode, sha256};
use gex_knowledge::disclosure::Scope;
use gex_platform::{Result, decode, local::now};
use gex_runtime::Client;
use gex_storage::workflow::{Invocation, Workflow};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

fn hash(v: &Value) -> Result<String> {
    digest(v).map_err(|_| "INVALID_JSON")
}

pub struct Engine<'a> {
    pub flow: &'a Workflow,
    pub client: Client<'a>,
}

impl Engine<'_> {
    fn infer(&self, call: &Invocation) -> Result<(Value, Value)> {
        let ctx = &call.context;
        let phase = text(&ctx["phase"])?;
        if ctx["gate"] == 3 && phase == "R2" && ctx.get("exercise").is_none() {
            return Err("PREVIEW_UNAVAILABLE");
        }
        let mut scope = Scope::new(ctx)?;
        let mut trail = vec![];
        let timeout = if phase == "W" && ctx["gate"].as_u64().is_some_and(|n| n >= 3) {
            900
        } else {
            300
        };
        let images: Vec<_> = call.media.iter().map(Vec::as_slice).collect();
        for i in 0..scope.max_turns() {
            self.flow
                .renew(call.lease(), now()?, 600.max(timeout + 120))
                .map_err(|e| e.code())?;
            let prompt = encode(scope.render(), Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
            let binding = hash(&json!([
                call.manifest,
                sha256(prompt.as_bytes()),
                i,
                hash(&json!(trail))?
            ]))?;
            let selected = if scope.awaiting_restatement() {
                &[][..]
            } else {
                images.as_slice()
            };
            let start = Instant::now();
            let response = self.client.run(
                phase,
                &prompt,
                &binding,
                Duration::from_secs(timeout as u64),
                selected,
            )?;
            let mut proof = response.evidence;
            if proof["phase"] != phase
                || proof["binding"] != binding
                || proof["prompt_sha256"] != sha256(prompt.as_bytes())
                || proof["text_sha256"] != sha256(response.text.as_bytes())
                || proof["image_sha256"]
                    != json!(selected.iter().map(|v| sha256(v)).collect::<Vec<_>>())
            {
                return Err("RUN_MISMATCH");
            }
            proof["elapsed_ms"] = json!(start.elapsed().as_millis() as u64);
            let mut answer = decode(response.text.as_bytes())?;
            if matches!(
                answer["verdict"].as_str(),
                Some("READ" | "FRAME" | "RESTATE")
            ) {
                scope.expand(&answer)?;
                trail.push(proof);
            } else {
                scope.finish(&mut answer)?;
                proof["previous"] = json!(trail);
                proof["usage"] = scope.usage();
                return Ok((answer, proof));
            }
        }
        Err("READ_BUDGET")
    }
    fn execute(&self, call: &Invocation) -> Result<Value> {
        let (answer, proof) = self.infer(call)?;
        let (output, objects) = output::check(&call.context, answer)?;
        self.flow
            .finish_call(call, output, proof, &objects, now()?)
            .map_err(|e| e.code())
    }
    pub fn step(&self, task: &str) -> Result<Value> {
        let call = self
            .flow
            .begin_call(task, now()?, projection::project)
            .map_err(|e| e.code())?;
        match self.execute(&call) {
            Ok(st) => Ok(st),
            Err(code) => {
                let status = self
                    .flow
                    .suspend(&call, code, now()?)
                    .map_err(|e| e.code())?;
                if code == "INTERRUPTED" {
                    Err(code)
                } else {
                    Ok(status)
                }
            }
        }
    }
}
