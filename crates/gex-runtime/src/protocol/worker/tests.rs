use super::*;
fn wire(rows: &[Value]) -> Vec<u8> {
    rows.iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        .into_bytes()
}
fn sample(extra: usize) -> (Vec<Value>, Vec<Value>, Value) {
    let receipt = json!({"receipt":"a".repeat(64)});
    let mut rows = vec![
        json!({"type":"thread.started","thread_id":"x"}),
        json!({"type":"turn.started"}),
    ];
    let mut log = vec![];
    for i in 0..=extra + 1 {
        let (name, args, value) = if i == 0 {
            (
                "read_source",
                json!({"items":[{"id":"K"}],"purpose":"check"}),
                json!({"text":"one"}),
            )
        } else {
            (
                "submit_gate",
                json!({"kind":"W","submission_id":i.to_string(),"payload":{},"evidence_refs":[]}),
                if i > extra {
                    receipt.clone()
                } else {
                    json!({"error":"FORMAT","field":"payload"})
                },
            )
        };
        let mut item = json!({"id":i.to_string(),"server":"gex","type":"mcp_tool_call","tool":name,"arguments":args,"status":"in_progress"});
        rows.push(json!({"type":"item.started","item":item}));
        item["status"] = json!("completed");
        item["result"] = json!({"content":[{"type":"text","text":value.to_string()}]});
        rows.push(json!({"type":"item.completed","item":item}));
        log.push(json!({"request":i.to_string(),"tool":name,"args":hash(&json!([name,args])).unwrap(),"result":hash(&value).unwrap(),"error":value["error"]}));
    }
    rows.push(json!({"type":"item.completed","item":{"type":"agent_message","id":"msg","text":receipt.to_string()}}));
    rows.push(json!({"type":"turn.completed","usage":{"input_tokens":7,"cached_input_tokens":2,"output_tokens":3}}));
    (rows, log, receipt)
}
#[test]
fn one_payload_correction_never_opens_the_ordinary_decoder() {
    for n in 0..=2 {
        let (rows, log, pin) = sample(n);
        let raw = wire(&rows);
        assert!(answer(&raw, "codex").is_err());
        let result = worker_trace(&raw, &log, &pin);
        if n <= 1 {
            assert_eq!(result.unwrap()["uncached_input_tokens"], 5);
        } else {
            assert!(result.is_err());
        }
    }
}
#[test]
fn reject_other_tools_and_mismatched_events() {
    let (rows, log, pin) = sample(0);
    for key in [
        "id",
        "tool",
        "arguments",
        "server",
        "status",
        "type",
        "result",
        "error",
    ] {
        let mut changed = rows.clone();
        changed[3]["item"][key] = json!("changed");
        assert!(worker_trace(&wire(&changed), &log, &pin).is_err());
    }
    for tool in [
        "read_mcp_resource",
        "apply_patch",
        "list_mcp_resources",
        "tool_search",
    ] {
        let mut changed = rows.clone();
        let mut other = log.clone();
        for i in [2, 3] {
            changed[i]["item"]["tool"] = json!(tool);
        }
        other[0]["tool"] = json!(tool);
        other[0]["args"] = json!(hash(&json!([tool, changed[2]["item"]["arguments"]])).unwrap());
        assert!(worker_trace(&wire(&changed), &other, &pin).is_err());
    }
}
#[test]
fn host_log_and_staged_receipt_are_independent_of_client_claims() {
    let (rows, log, pin) = sample(0);
    let raw = wire(&rows);
    for key in ["args", "result", "request"] {
        let mut other = log.clone();
        other[1][key] = log[0][key].clone();
        assert!(worker_trace(&raw, &other, &pin).is_err());
    }
    assert!(worker_trace(&raw, &log, &json!({"receipt":"b".repeat(64)})).is_err());
    for i in 0..rows.len() {
        let mut missing = rows.clone();
        missing.remove(i);
        assert!(worker_trace(&wire(&missing), &log, &pin).is_err());
        let mut duplicate = rows.clone();
        duplicate.insert(i, rows[i].clone());
        assert!(worker_trace(&wire(&duplicate), &log, &pin).is_err());
    }
    let mut changed = rows;
    changed[6]["item"]["text"] = json!(json!({"receipt":"c".repeat(64)}).to_string());
    assert!(worker_trace(&wire(&changed), &log, &pin).is_err());
}
