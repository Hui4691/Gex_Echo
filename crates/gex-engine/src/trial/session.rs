//! Per-invocation journal. No write capability. A stage receipt alone never
//! completes the lease, not even on the last tool call.
use super::*;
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
            return Ok(json!({"error":code,"field":"payload"}));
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
impl Trial<'_> {
    pub(super) fn tools(
        &self,
        call: &Invocation,
        scope: &mut Scope,
        prompt: &str,
        binding: &str,
    ) -> Result<(Value, Value)> {
        let ctx = &call.context;
        let phase = text(&ctx["phase"])?;
        let stage = self.mode == "P2";
        let mut inquiry = Inquiry::new(scope, binding)?;
        if let Some(leads) = ctx["library"]["research"].get("term_leads") {
            inquiry.seed(leads)?;
        }
        let mut cache = BTreeMap::<String, (String, Value)>::new();
        let mut staged = Staged::default();
        let mut attempts = Vec::new();
        let mut resolve = |request: &Value, name: &str, args: &Value| {
            self.flow
                .renew_call(call, now()?, 600)
                .map_err(|e| e.code())?;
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
            if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("INTERRUPTED");
            }
            self.flow
                .check_trial_reply(call, now()?)
                .map_err(|e| e.code())?;
            Ok(answer)
        };
        let reply = self.route.run(
            phase,
            prompt,
            binding,
            self.cancel,
            Some((stage, &mut handle)),
        )?;
        call.measured(&reply.evidence);
        self.flow
            .renew_call(call, now()?, 600)
            .map_err(|e| e.code())?;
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
