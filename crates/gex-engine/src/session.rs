//! Per-invocation journal. No write capability. A stage receipt alone never
//! completes the lease, not even on the last tool call.
use super::*;
use gex_runtime::pi::Route;
use std::sync::atomic::AtomicBool;

pub(super) enum Review<'a> {
    Lab {
        flow: &'a Workflow,
        route: &'a Route<'a>,
        cancel: &'a AtomicBool,
        stage: bool,
    },
    Paired {
        engine: &'a Engine<'a>,
        images: &'a [&'a [u8]],
    },
}

use gex_knowledge::disclosure::investigation::Inquiry;
use std::collections::BTreeMap;
const BAD: &str = "BAD_SUBMISSION";

#[derive(Default)]
struct Staged {
    body: Option<(String, Value, Value)>,
    corrections: u8,
    references: Value,
}
impl Staged {
    fn submit(
        &mut self,
        ctx: &Value,
        args: &Value,
        binding: &str,
        inquiry: &Inquiry,
    ) -> Result<Value> {
        let key = hash(&json!([binding, args]))?;
        if let Some((prior, _, receipt)) = &self.body {
            return if prior == &key {
                Ok(receipt.clone())
            } else {
                Err("SUBMISSION_CONFLICT")
            };
        }
        if args["kind"] != ctx["phase"] {
            return Err("WRONG_PHASE");
        }
        if !inquiry.missing.is_empty() {
            return Err("REQUIRED_SOURCE");
        }
        let refs = args["evidence_refs"]
            .as_array()
            .filter(|a| a.len() <= 12)
            .ok_or(BAD)?;
        for r in refs {
            if !inquiry
                .receipts
                .iter()
                .any(|row| row["ref"] == *r && row["bytes"].as_u64().is_some_and(|n| n > 0))
            {
                return Err("UNBOUND_SOURCE");
            }
        }
        let payload = &args["payload"];
        if args.as_object().is_none_or(|m| m.len() != 4)
            || text(&args["submission_id"])?.len() > 128
        {
            return Err(BAD);
        }
        let originals = inquiry.originals();
        let disclosed = originals
            .iter()
            .filter(|s| s.get("receipt").is_none() || refs.contains(&s["receipt"]))
            .cloned()
            .collect::<Vec<_>>();
        if let Err(code) = assurance::finish(ctx, payload.clone(), &disclosed) {
            self.corrections += 1;
            if self.corrections > 1 {
                return Err(BAD);
            }
            return Ok(submission_error(ctx, payload, code));
        }
        let receipt = json!({"receipt":hash(&json!([key,inquiry.receipts]))?});
        self.references = args["evidence_refs"].clone();
        self.body = Some((key, payload.clone(), receipt.clone()));
        Ok(receipt)
    }
    fn finish(self, terminal: &Value) -> Result<Value> {
        let (_, body, receipt) = self.body.ok_or("NO_SUBMISSION")?;
        if &receipt != terminal {
            return Err("RECEIPT_MISMATCH");
        }
        Ok(body)
    }
}
impl Review<'_> {
    pub(super) fn run(
        &self,
        call: &Invocation,
        scope: &mut Scope,
        prompt: &str,
        binding: &str,
    ) -> Result<(Value, Value)> {
        let ctx = &call.context;
        let phase = text(&ctx["phase"])?;
        let (flow, cancel, stage) = match self {
            Self::Lab {
                flow,
                cancel,
                stage,
                ..
            } => (*flow, *cancel, *stage),
            Self::Paired { engine, .. } => (engine.flow, engine.client.cancel, true),
        };
        let guard = || {
            match self {
                Self::Lab { .. } => flow.check_trial_reply(call, now()?),
                Self::Paired { engine, .. } => {
                    if engine.client.routes != flow.routes()
                        || *flow.routes() != gex_runtime::active_routes()?
                    {
                        return Err("ROUTE_CHANGED");
                    }
                    flow.check_snapshot_reply(call, now()?)
                }
            }
            .map_err(|e| e.code())
        };
        guard()?;
        let mut inquiry = Inquiry::new(scope, binding)?;
        if let Some(leads) = ctx["library"]["research"].get("term_leads") {
            inquiry.seed(leads)?;
        }
        let mut cache = BTreeMap::<String, (String, Value)>::new();
        let mut staged = Staged::default();
        let mut attempts = Vec::new();
        let mut resolve = |request: &Value, name: &str, args: &Value| {
            flow.renew_call(call, now()?, 600).map_err(|e| e.code())?;
            let id = hash(request)?;
            let digest = hash(&json!([name, args]))?;
            if let Some((prior, value)) = cache.get(&id) {
                if prior != &digest {
                    return Err("REQUEST_CONFLICT");
                }
                return Ok(value.clone());
            }
            let result = if name == "submit_gate" {
                if !stage {
                    return Err("WRONG_EXIT");
                }
                staged.submit(ctx, args, binding, &inquiry)?
            } else {
                if staged.body.is_some() {
                    return Err("SUBMISSION_CLOSED");
                }
                match inquiry.read(name, args) {
                    Ok(r) => r,
                    Err("LINE_RANGE") => json!({"error":"LINE_RANGE","min_start":1,"max_lines":80}),
                    Err(code @ ("NO_NEW" | "STALE" | "BAD_REQUEST" | "NOT_AVAILABLE")) => {
                        json!({"error":code})
                    }
                    Err(e) => return Err(e),
                }
            };
            attempts.push(json!({"request":id,"args":digest,"tool":name,"result":hash(&result)?,"error":result["error"]}));
            cache.insert(id, (digest, result.clone()));
            Ok(result)
        };
        let mut handle = |request: &Value, name: &str, args: &Value| {
            let answer = resolve(request, name, args)?;
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("INTERRUPTED");
            }
            guard()?;
            Ok(answer)
        };
        let reply = match self {
            Self::Lab { route, .. } => {
                route.run(phase, prompt, binding, cancel, Some((stage, &mut handle)))?
            }
            Self::Paired { engine, images } => {
                engine
                    .client
                    .run_snapshot(phase, prompt, binding, images, &mut handle)?
            }
        };
        call.measured(&reply.evidence);
        guard()?;
        if matches!(self, Self::Paired { .. }) && reply.evidence["meter"]["tools"] != attempts.len()
        {
            return Err("PI_RECEIPT");
        }
        flow.renew_call(call, now()?, 600).map_err(|e| e.code())?;
        if !inquiry.missing.is_empty() {
            return Err("REQUIRED_SOURCE");
        }
        let terminal = decode(reply.text.as_bytes())?;
        let references = staged.references.clone();
        let answer = if stage {
            staged.finish(&terminal)?
        } else {
            terminal
        };
        let mut proof = reply.evidence;
        if proof["phase"] != phase
            || proof["binding"] != binding
            || proof["text_sha256"] != sha256(reply.text.as_bytes())
            || proof["prompt_sha256"] != sha256(prompt.as_bytes())
        {
            return Err("RUN_MISMATCH");
        }
        if stage {
            proof["evidence_refs"] = references;
            proof["terminal"] = decode(reply.text.as_bytes())?;
        }
        proof["candidate_hash"] = json!(hash(&answer)?);
        proof["tools"] = json!(attempts);
        proof["disclosures"] = json!(inquiry.receipts);
        Ok((answer, proof))
    }
}

// Give a structural correction only on failure. Never choose a verdict or
// amend a submitted plan on the reviewer's behalf.
fn submission_error(ctx: &Value, payload: &Value, code: &str) -> Value {
    let mut out = json!({"error":code,"field":"payload"});
    if ctx["phase"] == "R1"
        && ctx["gate"] == 1
        && ctx["workflow"] == "v2"
        && (code == "BAD_VERDICT"
            || payload["verdict"] == "PASS"
                && payload.as_object().is_some_and(|fields| {
                    fields
                        .keys()
                        .any(|k| !matches!(k.as_str(), "verdict" | "plan" | "risk"))
                }))
    {
        out["repair"] = json!(
            "核对 payload.verdict。计划完成时仅提交 verdict=PASS、plan 数组和可选 risk，依据回执放在外层 evidence_refs。需澄清时按合同提交 NEEDS_INPUT 和 question。仅剩一次修正。"
        );
    }
    out
}

#[test]
fn plan_repair_preserves_the_error_and_never_supplies_a_verdict() {
    let mut ctx = json!({"phase":"R1","gate":1,"workflow":"v2"});
    let invalid = json!({"plan":[],"verified_facts":[]});
    let err = submission_error(&ctx, &invalid, "BAD_VERDICT");
    assert_eq!(err["error"], "BAD_VERDICT");
    assert!(err["repair"].as_str().unwrap().contains("NEEDS_INPUT"));
    assert!(err.get("verdict").is_none());
    assert!(
        submission_error(
            &ctx,
            &json!({"verdict":"PASS","plan":[],"extra":true}),
            "FIELDS"
        )["repair"]
            .is_string()
    );
    assert!(
        submission_error(&ctx, &json!({"verdict":"PASS","plan":[]}), "PLAN")
            .get("repair")
            .is_none()
    );
    ctx["phase"] = json!("R2");
    assert_eq!(
        submission_error(&ctx, &invalid, "BAD_VERDICT"),
        json!({"error":"BAD_VERDICT","field":"payload"})
    );
}

#[test]
fn replay_guard_validates_terminal_receipt() {
    let body = json!({"payload": 1});
    let expected = json!({"receipt": "digest"});
    let guard = || Staged {
        body: Some(("key".into(), body.clone(), expected.clone())),
        ..Staged::default()
    };
    assert_eq!(Staged::default().finish(&expected), Err("NO_SUBMISSION"));
    for invalid in [
        json!("digest"),
        json!({"receipt": 1}),
        json!({"receipt": "other"}),
        json!({"receipt": "digest", "extra":true}),
    ] {
        assert_eq!(guard().finish(&invalid), Err("RECEIPT_MISMATCH"));
    }
    assert_eq!(guard().finish(&expected), Ok(body));
}

impl Engine<'_> {
    pub(super) fn investigate(
        &self,
        call: &Invocation,
        scope: &mut Scope,
        mut view: Value,
        images: &[&[u8]],
    ) -> Result<(Value, Value, Vec<Value>)> {
        let ctx = &call.context;
        if view.get("research").is_none() {
            return Err("RESEARCH_SNAPSHOT_UNAVAILABLE");
        }
        // The regular role contract governs the payload, not the MCP envelope.
        view["required"] = json!(format!(
            "{}已知需多项时合并查阅，依赖前一项结果再分轮。按 read_contract 使用工具。",
            projection::BASE_REQUIREMENT
        ));
        if ctx["phase"] == "W"
            && view["preferences"]
                .as_array()
                .is_some_and(|p| !p.is_empty())
        {
            view["required"] = json!(format!(
                "{}{}",
                text(&view["required"])?,
                projection::PREFERENCE
            ));
        }
        view["read_contract"] = json!(
            "可用本阶段授权的快照工具批量查阅。目录项可直接用 read_source，搜索摘要不能作为原文。read_skill 的 installed:技能名先看 L1 条件，触发必读时取 L2 原文和引用。将本关合同要求的完整结果放入 submit_gate.payload，kind 等于当前阶段，evidence_refs 只填本会话采用的 evidence_ref。最终只返回该工具给出的 receipt JSON。"
        );
        let prompt = encode(&view, Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
        let binding = hash(&json!([
            "g1-mcp-v1",
            call.manifest,
            sha256(prompt.as_bytes())
        ]))?;
        self.flow
            .renew_call(call, now()?, 600)
            .map_err(|e| e.code())?;
        let start = Instant::now();
        call.start_turn();
        let (mut answer, mut proof) = Review::Paired {
            engine: self,
            images,
        }
        .run(call, scope, &prompt, &binding)?;
        if proof["image_sha256"] != json!(images.iter().map(|v| sha256(v)).collect::<Vec<_>>()) {
            return Err("RUN_MISMATCH");
        }
        proof["elapsed_ms"] = json!(start.elapsed().as_millis() as u64);
        proof["meter"]["prompt_bytes"] = json!(prompt.len());
        proof["meter"]["action"] = answer["verdict"].clone();
        proof["meter"]["images"] = json!(images.len());
        proof["meter"]["image_bytes"] = json!(images.iter().map(|i| i.len()).sum::<usize>());
        proof["previous"] = json!([]);
        scope.finish(&mut answer)?;
        let refs = proof["evidence_refs"].as_array().ok_or(BAD)?;
        let originals = scope
            .originals()
            .into_iter()
            .filter(|r| r.get("receipt").is_none_or(|s| refs.contains(s)))
            .collect::<Vec<_>>();
        let (out, objects) = assurance::finish(ctx, answer, &originals)?;
        proof["usage"] = scope.usage();
        if ctx["phase"] == "W" && out["risk"]["track"] == "local" {
            proof["fast_originals"] = fast_originals(&ctx["entries"], &originals)?;
        }
        Ok((out, proof, objects))
    }
}
