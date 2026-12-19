//! Rebuild each delivery from the host's current, authorized ledger projection.
//! Inputs here are NOT reviewed model output. The caller must hold a consistent
//! authorized view until the decision is committed. This trial never signs.
use super::*;
use gex_core::{
    checks::{ident, text},
    digest,
    workflow::portfolio::{self, Joint},
};
use serde_json::json;

/// Pin the design content, task and generation, not the mutable current gate,
/// last event or approval packet (which can arrive after G2 in grouped reviews).
pub fn design(status: &Value, row: &Value) -> Result<String> {
    if status["workflow"] != "v2"
        || row["gate"] != 2
        || !row["generation"].as_u64().is_some_and(|v| v > 0)
        || row["candidate"] != digest(&row["original"]).map_err(|_| "STALE_DESIGN")?
    {
        return Err("STALE_DESIGN");
    }
    digest(&json!([
        "gex.g2/1",
        text(&status["deployment_scope"])?,
        ident(&status["task_id"])?,
        text(&status["version"])?,
        row["generation"],
        row["candidate"]
    ]))
    .map_err(|_| "STALE_DESIGN")
}

pub struct Child<'a> {
    pub id: &'a str,
    pub status: &'a Value,
    pub rows: &'a [Value],
    pub archive: &'a [u8],
    /// Captured at dispatch, never inferred from current scope or final feedback.
    pub selection: &'a str,
    pub joints: &'a [String],
}

impl Child<'_> {
    /// Use this projection for R2. The package bytes and unshared material
    /// stay on the host. Do not accept the projection back as authority.
    pub fn projection(&self) -> Result<Value> {
        if self.status["task_id"] != self.id
            || self.status["state"] != "CLOSED"
            || self.rows.len() != 4
            || self.rows.iter().any(|r| r["approved"] != true)
        {
            return Err("NO_DELIVERY");
        }
        let design = design(self.status, &self.rows[1])?;
        let (expected, report) = export(self.status, self.rows)?;
        if expected != self.archive {
            return Err("PACKAGE_MISMATCH");
        }
        Ok(
            json!({"id":self.id,"gate":4,"state":"CLOSED","package":report["archive_sha256"],
            "design":design,"selection":self.selection,"joints":self.joints}),
        )
    }
}

/// Recompute from fresh evidence after review. Even unconnected children must
/// have a complete package. A package from a different deployment cannot join.
pub fn journey(
    scope: &Value,
    deployment: &str,
    children: &[Child<'_>],
    checks: &[(&Joint, &Value)],
    goals: &Value,
) -> Result<Value> {
    let selection = text(&scope["selection"])?;
    let expected = scope["children"].as_object().ok_or("EMPTY_SPLIT")?;
    if children.len() != expected.len() {
        return Err("INCOMPLETE_SET");
    }
    let mut packages = vec![];
    let mut seen = BTreeSet::new();
    for child in children {
        if !seen.insert(child.id) || !expected.contains_key(child.id) {
            return Err("INCOMPLETE_SET");
        }
        if child.selection != selection || child.status["deployment_scope"] != deployment {
            return Err("STALE_PAIR");
        }
        packages.push(child.projection()?);
    }
    portfolio::journey(scope, &Value::Array(packages), checks, goals)
}
