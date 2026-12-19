//! Only use transport metadata. Never read accounting fields from model text.
use serde_json::{Value, json};

fn label(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./:@+".contains(&b))
    })
}

#[cfg(test)]
fn model(rows: &[Value]) -> Option<&str> {
    label(&rows.last()?["model"]).or_else(|| {
        rows.iter().find_map(|row| match row["type"].as_str() {
            Some("system") if row["subtype"] == "init" => label(&row["model"]),
            Some("assistant") => label(&row["message"]["model"]),
            _ => None,
        })
    })
}

// Only the offline historical receipt tests use separate cache counters.
#[cfg(test)]
pub(super) fn archive_meter(rows: &[Value]) -> Value {
    let last = rows.last().unwrap();
    let u = &last["usage"];
    let input = u["input_tokens"]
        .as_u64()
        .zip(u["cache_read_input_tokens"].as_u64())
        .zip(u["cache_creation_input_tokens"].as_u64())
        .and_then(|((i, r), w)| i.checked_add(r)?.checked_add(w));
    let cost = last["total_cost_usd"]
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0.);
    json!({"input_tokens":input,"model":model(rows),"cost_usd":cost})
}

pub(super) fn reported(rows: &[Value]) -> Value {
    let last = &rows[rows.len() - 1];
    let usage = &last["usage"];
    let input = usage["input_tokens"].as_u64();
    let read = usage["cached_input_tokens"].as_u64();
    json!({
        "model":label(&last["model"]),"reasoning_effort":label(&last["reasoning_effort"]),
        "input_tokens":input,"uncached_input_tokens":input.zip(read).and_then(|(i,r)|i.checked_sub(r)),
        "cache_read_tokens":read.filter(|n|input.is_none_or(|i| *n<=i)),
        "cache_write_tokens":null,"output_tokens":usage["output_tokens"].as_u64(),
        "reasoning_tokens":usage["reasoning_output_tokens"].as_u64()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_is_counted_once_and_missing_is_unknown() {
        let c = reported(&[
            json!({"usage":{"input_tokens":90,"cached_input_tokens":60,"output_tokens":5}}),
        ]);
        assert_eq!(c["input_tokens"], 90);
        assert_eq!(c["uncached_input_tokens"], 30);
        assert!(c["cost_usd"].is_null());
        let a = archive_meter(&[
            json!({"type":"system","subtype":"init","model":"claude-test"}),
            json!({"usage":{"input_tokens":15,"cache_read_input_tokens":60,"cache_creation_input_tokens":15},"total_cost_usd":0.01}),
        ]);
        assert_eq!(a["input_tokens"], 90);
        assert_eq!(a["model"], "claude-test");
        assert_eq!(a["cost_usd"], 0.01);
        let missing = archive_meter(&[
            json!({"result":"private","total_cost_usd":-1,"usage":{"input_tokens":8}}),
        ]);
        assert!(missing["input_tokens"].is_null() && missing["cost_usd"].is_null());
        assert!(!missing.to_string().contains("private"));
    }
}
