//! One attestation path for isolated, text-only simulations.
use super::*;
use std::collections::BTreeSet;
pub(super) fn verified(
    engine: &Engine<'_>,
    ids: &mut BTreeSet<String>,
    proof: &mut Value,
    phase: &str,
    binding: &str,
    prompt_hash: &str,
    answer: &str,
) -> Result<Value> {
    if proof["phase"] != phase
        || proof["binding"] != binding
        || proof["harness"] != if phase == "W" { "codex" } else { "pi" }
        || proof["prompt_sha256"] != prompt_hash
        || proof["text_sha256"] != sha256(answer.as_bytes())
        || proof["image_sha256"] != json!([])
        || proof["isolation"]["isolated"] != true
    {
        return Err("UNBOUND_SOURCE");
    }
    for field in ["profile_sha256", "run_id"] {
        if !ids.insert(text(&proof[field])?.to_owned()) {
            return Err("REUSED_RUN");
        }
    }
    if phase != "W" {
        let [id] = proof["meter"]["requests"]
            .as_array()
            .ok_or("PI_RECEIPT")?
            .as_slice()
        else {
            return Err("PI_RECEIPT");
        };
        let id = text(id)?;
        engine
            .flow
            .check_shadow_response(id)
            .map_err(|e| e.code())?;
        if !ids.insert(id.to_owned()) {
            return Err("PI_RESPONSE_REUSED");
        }
    }
    response::parse(answer, proof)
}
