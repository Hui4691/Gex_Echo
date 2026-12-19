use serde_json::{Value, json};

/// Project only verified route fields. Neither preview changes an approval.
pub(crate) fn compare(st: &Value, data: &mut Value) {
    let preview = &st["route_preview"];
    let route = &preview["route"];
    if st["workflow"] != "v2"
        || st["state"] != "HUMAN"
        || st["gate"] != 1
        || st["trial_g2"] != false
        || preview["simulation"] != true
        || !matches!(st["review_count"].as_u64(), Some(1 | 2 | 4))
    {
        return;
    }
    if route["track"] == "fast"
        && st["require_all_gates"] != true
        && route["requires_opt_in"] == true
        && route["stops"] == json!(["F2"])
    {
        data["route_preview"] = json!({
            "simulation":true,
            "current_reviews":st["review_count"],
            "route":{"track":"fast","requires_opt_in":true,"stops":["F2"]},
            "alternative_stops":["F1","F2"],
            "summary":format!("本单仍走标准四关，按当前策略确认 {} 次。快速流程仅供比较，可在交付时确认一次，或分别确认范围和交付。",st["review_count"])
        });
    } else if st["disposition"] == "proceed" {
        if route["track"] == "separate"
            && route["requires_owner"] == true
            && let Some(items) = route["items"].as_array()
            && items.len() >= 2
            && items
                .iter()
                .all(|s| s.as_str().is_some_and(|s| !s.trim().is_empty()))
        {
            data["intake_preview"] = json!({"simulation":true, "track":"separate",
                "requires_owner":true, "items":items,
                "summary":"以下事项可分别评估。尚未建单，拆分须本人确认。"});
        } else if route["track"] == "parent" && route["split_after"] == "approved_G1" {
            data["intake_preview"] = json!({"simulation":true,"track":"parent",
                "split_after":"approved_G1","summary":"先确认总体需求和共用规则，再评估如何拆分。"});
        }
    }
}

#[cfg(test)]
use super::describe;
#[test]
fn describe_projection_guards_route_preview() {
    let base = json!({
        "workflow": "v2",
        "gate": 1,
        "state": "HUMAN",
        "trial_g2": false,
        "review_count": 4,
        "route_preview": {
            "simulation": true,
            "route": {
                "track": "fast",
                "requires_opt_in": true,
                "stops": ["F2"]
            }
        }
    });

    for (ptr, invalid) in [
        ("/workflow", vec![json!("v1"), Value::Null, json!(2)]),
        ("/gate", vec![json!(0), Value::Null, json!("1")]),
        ("/state", vec![json!("BOT"), Value::Null, json!(1)]),
        ("/trial_g2", vec![json!(true), Value::Null, json!("false")]),
        ("/review_count", vec![json!(3), Value::Null, json!("4")]),
        ("/route_preview", vec![Value::Null, json!("preview")]),
        (
            "/route_preview/simulation",
            vec![json!(false), Value::Null, json!("true")],
        ),
        ("/route_preview/route", vec![Value::Null, json!([])]),
        (
            "/route_preview/route/track",
            vec![
                json!("separate"),
                json!("parent"),
                json!("standard"),
                Value::Null,
                json!(1),
            ],
        ),
        (
            "/route_preview/route/requires_opt_in",
            vec![json!(false), Value::Null, json!("true")],
        ),
        (
            "/route_preview/route/stops",
            vec![
                json!([]),
                json!(["F2", "F3"]),
                json!(["F3"]),
                Value::Null,
                json!("F2"),
            ],
        ),
    ] {
        for bad in invalid {
            let mut input = base.clone();
            *input.pointer_mut(ptr).unwrap() = bad;
            assert!(describe(&input).get("route_preview").is_none(), "{ptr}");
        }
    }
    let mut locked = base.clone();
    locked["require_all_gates"] = json!(true);
    assert!(describe(&locked).get("route_preview").is_none());
    let mut valid = base;
    valid["route_preview"]["route"]["secret"] = json!("SECRET_TOKEN_123");
    valid["route_preview"]["route"]["internal"] = json!({"token":"SECRET_NESTED_456"});
    for count in [1, 2, 4] {
        valid["review_count"] = json!(count);
        let out = describe(&valid);
        assert_eq!(out["route_preview"]["current_reviews"], count);
        assert!(!out.to_string().contains("SECRET_"));
    }
}
