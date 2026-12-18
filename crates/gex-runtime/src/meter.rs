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

pub(super) fn reported(rows: &[Value], harness: &str) -> Value {
    let last = &rows[rows.len() - 1];
    let usage = &last["usage"];
    let codex = harness == "codex";
    let input = usage["input_tokens"].as_u64();
    let output = usage["output_tokens"].as_u64();
    // Codex includes cache hits in input. Claude reports three separate counters.
    let read = usage[if codex {
        "cached_input_tokens"
    } else {
        "cache_read_input_tokens"
    }]
    .as_u64();
    let write = if codex {
        None
    } else {
        usage["cache_creation_input_tokens"].as_u64()
    };
    let total = if codex {
        input
    } else {
        input
            .zip(read)
            .zip(write)
            .and_then(|((i, r), w)| i.checked_add(r)?.checked_add(w))
    };
    let model = label(&last["model"]).or_else(|| {
        rows.iter().find_map(|row| match row["type"].as_str() {
            Some("system") if row["subtype"] == "init" => label(&row["model"]),
            Some("assistant") => label(&row["message"]["model"]),
            _ => None,
        })
    });
    let mut report = json!({
        "model":model,"reasoning_effort":label(&last["reasoning_effort"]),
        "input_tokens":total,"uncached_input_tokens":if codex {input.zip(read).and_then(|(i,r)|i.checked_sub(r))}else{input},
        "cache_read_tokens":read.filter(|n| !codex || input.is_none_or(|i| *n<=i)),
        "cache_write_tokens":write,"output_tokens":output,
        "reasoning_tokens":usage["reasoning_output_tokens"].as_u64()
    });
    if !codex
        && last["total_cost_usd"]
            .as_f64()
            .is_some_and(|v| v.is_finite() && v >= 0.)
    {
        report["cost_usd"] = last["total_cost_usd"].clone();
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_is_counted_once_and_missing_is_unknown() {
        let c = reported(
            &[json!({"usage":{"input_tokens":90,"cached_input_tokens":60,"output_tokens":5}})],
            "codex",
        );
        assert_eq!(c["input_tokens"], 90);
        assert_eq!(c["uncached_input_tokens"], 30);
        assert!(c["cost_usd"].is_null());
        let a = reported(
            &[
                json!({"type":"system","subtype":"init","model":"claude-test"}),
                json!({"usage":{"input_tokens":15,"cache_read_input_tokens":60,"cache_creation_input_tokens":15},"total_cost_usd":0.01}),
            ],
            "claude-code",
        );
        assert_eq!(a["input_tokens"], 90);
        assert_eq!(a["model"], "claude-test");
        assert_eq!(a["cost_usd"], 0.01);
        let missing = reported(
            &[json!({"result":"private","total_cost_usd":-1,"usage":{"input_tokens":8}})],
            "claude-code",
        );
        assert!(missing["input_tokens"].is_null() && missing["cost_usd"].is_null());
        assert!(!missing.to_string().contains("private"));
    }
}
