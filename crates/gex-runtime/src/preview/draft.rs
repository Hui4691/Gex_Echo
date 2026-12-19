//! Worker-only preflight. Never supply an R1 plan or reuse this capture for R2.
use super::*;

pub struct DraftCheck {
    pub receipt: Value,
    pub failure: Option<Value>,
}

pub fn draft(
    ctx: &Value,
    candidate: &Value,
    version: &Value,
    cancel: &AtomicBool,
) -> Result<DraftCheck> {
    check(
        ctx["gate"] == 3
            && ctx["phase"] == "W"
            && ctx.get("plan").is_none()
            && version.as_str() == Some(VERSION.as_str()),
    )?;
    let mut probe = json!({"candidate":candidate,"preview_profile":"click-path-v1","plan":null});
    if let Some(rows) = ctx.get("invariants") {
        probe["invariants"] = rows.clone();
    }
    let start = Instant::now();
    let result = observe(&probe, version, cancel, "preview.draft@1")?;
    probe["interaction"] = result.actual;
    let actual = &probe["interaction"];
    let mut receipt = json!({"version":version,"candidate":actual["digest"],"trace":actual["trace"],
        "elapsed_ms":start.elapsed().as_millis() as u64});
    let diagnostics = &result.proof["diagnostics"];
    let exceptions = diagnostics["exceptions"].as_u64().ok_or(INVALID)?;
    receipt["diagnostics"] = diagnostics.clone();
    let failure = match preview::interaction(&probe) {
        Ok(()) if exceptions == 0 => None,
        Ok(()) | Err("INTERACTION_FAILED") if actual["external_requests"] == 0 => {
            let last = actual["clicks"]
                .as_array()
                .and_then(|a| a.last())
                .ok_or(INVALID)?;
            let compact = |v: &Value| {
                v.as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(160)
                    .collect::<String>()
            };
            let reason = if last["before"] == last["after"] {
                "操作没有产生可见结果，请检查事件处理和控件状态。".to_owned()
            } else {
                preview::outcome_gap(&probe)?
                    .unwrap_or_else(|| "回放出现未捕获的脚本异常，所列为最后操作。".to_owned())
            };
            Some(
                json!({"step":last["step"],"diagnostics":diagnostics,"label":compact(&last["label"]),"reason":reason,
                "before":compact(&last["before"]["text"]),"after":compact(&last["after"]["text"])}),
            )
        }
        Ok(()) => return Err(INVALID),
        Err(code) => return Err(code),
    };
    receipt["passed"] = json!(failure.is_none());
    if let Some(detail) = &failure {
        receipt["failure"] = detail.clone();
    }
    Ok(DraftCheck { receipt, failure })
}
