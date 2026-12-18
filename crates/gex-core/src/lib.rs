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
