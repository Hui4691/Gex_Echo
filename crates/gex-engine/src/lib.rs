//! Trusted invocation host. The model receives the role projection only.
//! Evidence, revisions and receipts are constructed by this process.
mod assurance;
mod invariants;
pub use assurance::version as review_version;
#[cfg(target_os = "linux")]
pub mod fast;
#[cfg(target_os = "linux")]
pub mod joint;
mod media;
mod output;
mod preflight;
mod projection;
#[cfg(target_os = "linux")]
mod receipts;
mod response;
#[cfg(target_os = "linux")]
mod session;
#[cfg(target_os = "linux")]
pub mod trial;

const PRODUCT: &str = include_str!("../../../gex_echo/skills/product.json");
const V2_CONTRACT: &str = include_str!("../../../gex_echo/skills/v2.json");

/// A task keeps its original instructions through subsequent approvals.
pub fn product_version() -> String {
    sha256(
        [V2_CONTRACT.as_bytes(), PRODUCT.as_bytes()]
            .concat()
            .as_slice(),
    )
}
use gex_core::{Encoding, checks::text, digest, encode, sha256};
use gex_knowledge::disclosure::Scope;
use gex_platform::{Result, decode, local::now};
use gex_runtime::{
    Client,
    preview::{self, Capture},
};
use gex_storage::workflow::{Invocation, Started, Workflow};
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
    fn infer(
        &self,
        call: &Invocation,
        ctx: &Value,
        capture: Option<&Capture>,
    ) -> Result<(Value, Value, Vec<Value>)> {
        let phase = text(&ctx["phase"])?;
        let mut scope = Scope::new(ctx)?;
        let mut trail = vec![];
        let timeout = if phase == "W" && ctx["gate"].as_u64().is_some_and(|n| n >= 3) {
            gex_runtime::MAX_GATE_SECS as i64
        } else {
            self.client.gate_secs(phase) as i64
        };
        let (mut images, numbers) = media::unique(&call.media);
        // The last image is always the independently captured G3 evidence.
        if let Some(v) = capture {
            images.push(&v.screen);
        }
        #[cfg(target_os = "linux")]
        if self.flow.uses_snapshot(call) {
            let mut view = scope.compact(true)?;
            if numbers.len() != images.len() {
                media::remap(&mut view, &numbers)?;
            }
            return self.investigate(call, &mut scope, view, &images);
        }
        let mut repair: Option<preflight::Repair> = None;
        let mut correction: Option<&'static str> = None;
        for i in 0..=scope.max_turns() {
            if i == scope.max_turns() && repair.is_none() && correction.is_none() {
                break;
            }
            self.flow
                .renew_call(call, now()?, 600.max(timeout + 120))
                .map_err(|e| e.code())?;
            let mut payload = scope.render().clone();
            if !scope.awaiting_restatement()
                && numbers.len() != images.len() - usize::from(capture.is_some())
            {
                media::remap(&mut payload, &numbers)?;
            }
            if let Some(v) = capture {
                payload["prototype_screenshot"] = json!({"image":images.len(),"sha256":v.actual["screenshot"],"layout":v.layout,"description":"同版末步截图。按轨迹判断操作。layout 是首屏、末步和窄屏初始页的几何提示。clips、covered 为 data-pm 元素序号（从0起），overlaps 为 SVG 文字相交数，broken 为缺失锚点数。结合任务判断影响。"});
            }
            if let Some(note) = correction {
                payload["format_error"] = Value::String(note.to_owned());
            }
            if let Some(fix) = &repair {
                payload = fix.prompt();
            }
            let prompt = encode(&payload, Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
            let binding = hash(&json!([
                call.manifest,
                sha256(prompt.as_bytes()),
                i,
                hash(&json!(trail))?
            ]))?;
            let selected = if scope.awaiting_restatement() || repair.is_some() {
                &[][..]
            } else {
                images.as_slice()
            };
            let start = Instant::now();
            call.start_turn();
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
            proof["meter"]["images"] = json!(selected.len());
            proof["meter"]["image_bytes"] = json!(selected.iter().map(|b| b.len()).sum::<usize>());
            proof["meter"]["prompt_bytes"] = json!(prompt.len());
            call.measured(&proof);
            let answer = match response::parse(&response.text, &mut proof) {
                Err("INVALID_JSON")
                    if correction.is_none()
                        && matches!(phase, "R1" | "R2")
                        && !scope.awaiting_restatement()
                        && response::can_correct(ctx, &proof) =>
                {
                    correction = Some(if phase == "R2" && ctx["gate"] == 3 {
                        "请重交完整合法 JSON，顶层先写 verdict，正文用中文引号。待联调风险写进 report 和 observations.actual。conditional、proposed、gap 仅逐项对应工作稿 qualifications，未声明时不能自行添加。独立判断是否通过。"
                    } else {
                        "上一份回复不是完整合法的 JSON。请独立重交一个完整对象，顶层先写 verdict，所有字段放在同一对象内，正文引用用中文引号或正确转义。仅一次修正。"
                    });
                    proof["meter"]["action"] = json!("FORMAT_ERROR");
                    proof["format_error"] = json!("INVALID_JSON");
                    trail.push(proof);
                    continue;
                }
                result => result?,
            };
            proof["meter"]["action"] = json!(answer["verdict"].as_str().unwrap_or("UNKNOWN"));
            let repairing = repair.is_some();
            let answer = if let Some(fix) = repair.take() {
                fix.apply(&answer)?
            } else {
                answer
            };
            if matches!(
                answer["verdict"].as_str(),
                Some("READ" | "FRAME" | "RESTATE" | "SEARCH" | "OPEN")
            ) {
                // A correction may only resubmit a terminal answer. It cannot
                // reopen investigation or extend the disclosure allowance.
                if correction.is_some() {
                    return Err("BAD_VERDICT");
                }
                scope.expand(&answer)?;
                trail.push(proof);
            } else {
                let draft = call.manifest.get("draft_preview").is_some()
                    && answer["verdict"] == "PASS"
                    && answer["candidate"]["files"].get("prototype.html").is_some();
                let original = draft.then(|| answer.clone());
                let hint = response::correction(ctx, &proof, &answer);
                let (output, objects) = match assurance::complete(ctx, &mut scope, answer) {
                    Err(code) if correction.is_none() && hint.is_some_and(|(e, _)| code == e) => {
                        correction = hint.map(|(_, note)| note);
                        proof["meter"]["action"] = json!("FORMAT_ERROR");
                        proof["format_error"] = json!(code);
                        trail.push(proof);
                        continue;
                    }
                    result => result?,
                };
                if repairing && output["verdict"] != "PASS" {
                    return Err("G3_SELF_CHECK_FAILED");
                }
                if let Some(original) = original
                    && output["verdict"] == "PASS"
                {
                    let candidate = objects.first().ok_or("RUN_MISMATCH")?;
                    if let Some(fix) =
                        preflight::inspect(self, call, original, candidate, &mut proof)?
                    {
                        if repairing {
                            return Err("G3_SELF_CHECK_FAILED");
                        }
                        repair = Some(fix);
                        proof["meter"]["action"] = json!("SELF_CHECK");
                        trail.push(proof);
                        continue;
                    }
                }
                proof["previous"] = Value::Array(trail);
                proof["usage"] = scope.usage();
                if phase == "W" && ctx["gate"] == 1 && output["risk"]["track"] == "local" {
                    // Hash disclosed originals, never search snippets or the whole archive.
                    // This is a local receipt. No extra prompt or model round.
                    proof["fast_originals"] = fast_originals(&ctx["entries"], &scope.originals())?;
                }
                return Ok((output, proof, objects));
            }
        }
        Err("READ_BUDGET")
    }
    fn execute(&self, call: &Invocation) -> Result<Value> {
        let mut ctx = call.context.clone();
        let capture = if let Some(version) = call.manifest.get("preview") {
            let item = preview::capture(&ctx, version, self.client.cancel)?;
            ctx["interaction"] = item.actual.clone();
            match gex_core::checks::preview::interaction(&ctx) {
                Err("INTERACTION_FAILED") => {
                    return self
                        .flow
                        .return_preview(call, &item.actual, &item.files, now()?)
                        .map_err(|e| e.code());
                }
                other => other?,
            }
            Some(item)
        } else {
            None
        };
        let (mut output, mut proof, mut objects) = self.infer(call, &ctx, capture.as_ref())?;
        if let Some(item) = capture {
            if output["verdict"] == "PASS" {
                output["check_evidence"]["interaction"] = item.proof["observation"].clone();
                output["check_evidence"]["files"] = item.proof["capture"].clone();
            }
            proof["preview"] = item.proof;
            objects.extend([item.files, item.actual]);
        }
        self.flow
            .finish_call(call, output, proof, &objects, now()?)
            .map_err(|e| e.code())
    }
    pub fn step(&self, task: &str) -> Result<Value> {
        let started = self
            .flow
            .begin_call(task, now()?, &preview::VERSION, projection::project)
            .map_err(|e| e.code())?;
        let call = match started {
            Started::Ready(call) => call,
            Started::Paused(st) => return Ok(st),
        };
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

fn fast_originals(entries: &Value, originals: &[Value]) -> Result<Value> {
    let mut pins = json!({});
    for (id, data) in entries.as_object().ok_or("MISSING_CONTEXT")? {
        pins[id] = json!(hash(data)?);
    }
    for row in originals {
        let id = text(&row["id"])?;
        let pin = json!(hash(row)?);
        // Multiple windows with one ID are ambiguous without an excerpt selector.
        if pins.get(id).is_some_and(|previous| *previous != pin) {
            pins[id] = Value::Null;
        } else {
            pins[id] = pin;
        }
    }
    Ok(pins)
}

#[cfg(test)]
mod fast_tests {
    use super::*;
    #[test]
    fn conflicting_windows_and_colliding_ids_do_not_identify_one_original() {
        let row = json!({"id":"C1","text":"first"});
        let entries = json!({"row1":"request"});
        let pins = fast_originals(&entries, &[row.clone(), row.clone()]).unwrap();
        assert_eq!(pins["C1"], hash(&row).unwrap());
        assert_eq!(pins["row1"], hash(&entries["row1"]).unwrap());
        let ambiguous = fast_originals(
            &entries,
            &[
                row.clone(),
                json!({"id":"C1","text":"second"}),
                row,
                json!({"id":"row1","text":"collision"}),
            ],
        )
        .unwrap();
        assert!(ambiguous["C1"].is_null() && ambiguous["row1"].is_null());
    }
}
