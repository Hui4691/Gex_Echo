//! Wire formats already persisted by the community workflow.
pub mod replies;
mod wire;
pub use wire::{Encoding, encode};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// A historical namespace, independent of any project or runtime configuration.
pub const SCOPE: &str = "gex-community/v1";

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn digest(value: &Value) -> Result<String, String> {
    Ok(sha256(encode(value, Encoding::Ledger)?.as_bytes()))
}
pub mod checks;
pub mod records;
pub mod workflow;

/// Pi returns one response per assistant turn, including the terminal text.
/// Legacy receipts have exactly one call per nonterminal turn.
pub fn pi_turns_match(meter: &Value, tools: usize) -> bool {
    let Some(ids) = meter["requests"].as_array() else {
        return false;
    };
    let Some(counts) = meter.get("tool_counts") else {
        return ids.len() == tools + 1;
    };
    let Some(counts) = counts.as_array() else {
        return false;
    };
    tools <= 14
        && counts.len() == ids.len()
        && counts.last().is_some_and(|c| c == 0)
        && counts.iter().rev().nth(1).is_some_and(|c| c == 1)
        && counts
            .iter()
            .rev()
            .skip(1)
            .try_fold(0_u64, |n, c| n.checked_add(c.as_u64().filter(|v| *v > 0)?))
            == Some(tools as u64)
}

#[test]
fn pi_turn_counts_require_isolated_submission_and_complete_coverage() {
    use serde_json::json;
    let mut m = json!({"requests":["a","b","c"]});
    assert!(pi_turns_match(&m, 2));
    assert!(!pi_turns_match(&m, 3));
    m["tool_counts"] = json!([2, 1, 0]);
    assert!(pi_turns_match(&m, 3));
    for bad in [
        json!([1, 2, 0]),
        json!([2, 0, 1]),
        json!([2, 1]),
        json!([3, 1, 0]),
        json!([u64::MAX, 1, 0]),
    ] {
        m["tool_counts"] = bad;
        assert!(!pi_turns_match(&m, 3));
    }
}
