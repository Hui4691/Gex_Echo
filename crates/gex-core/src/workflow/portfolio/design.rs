use super::*;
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
