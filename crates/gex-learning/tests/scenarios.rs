//! Synthetic controls only. These observations are never production readback.
use gex_learning::evaluation::scenarios::{compare, retry};
use serde_json::{Value, json};
fn diff(expected: &Value, observed: &Value) -> usize {
    compare(expected, observed).unwrap()["differences"]
        .as_array()
        .unwrap()
        .len()
}
fn album(n: u32) -> Value {
    Value::Array(
        (0..n)
            .map(|id| {
                json!({"id":format!("image-{id}"),"scope":"B","group":"unassigned",
        "file":format!("file-{id}"),"searchable":true,"book":format!("book-{id}"),
        "slide":format!("slide-{id}"),"label":"old","name":format!("asset-{id}"),
        "preview":format!("thumb-{id}"),"description":"ready"})
            })
            .collect(),
    )
}
#[test]
fn t09_members_and_all_references_survive() {
    let expected = album(150);
    let mut observed = expected.clone();
    observed.as_array_mut().unwrap().reverse();
    assert_eq!(diff(&expected, &observed), 0);
    observed[0]["id"] = json!("replacement");
    assert_eq!(diff(&expected, &observed), 2);
    observed[1]["id"] = json!("replacement");
    assert_eq!(compare(&expected, &observed), Err("REPEATED_MEMBER"));
    for i in [0, 119, 120, 149] {
        for k in ["group", "scope", "searchable", "book", "slide", "file"] {
            let mut bad = expected.clone();
            bad[i][k] = Value::Null;
            assert_eq!(diff(&expected, &bad), 1);
        }
    }
}
#[test]
fn t10_retry_keeps_original_destination() {
    let selection = album(3);
    let mut result = json!([{"id":"image-2","scope":"B","status":"success","receipt":"r2"},
        {"id":"image-0","scope":"B","status":"success","receipt":"r0"},
        {"id":"image-1","scope":"B","status":"failed"}]);
    assert_eq!(retry(&selection, &result).unwrap(), json!([selection[1]]));
    result[2]["scope"] = json!("default");
    assert_eq!(retry(&selection, &result), Err("SCOPE_CHANGED"));
    result[2]["id"] = json!("new");
    assert_eq!(retry(&selection, &result), Err("OUTSIDE_SELECTION"));
    result[2]["id"] = json!("image-0");
    assert_eq!(retry(&selection, &result), Err("REPEATED_MEMBER"));
}
#[test]
fn t11_rename_does_not_erase_identity_or_labels() {
    let before = album(3);
    let mut expected = before.clone();
    expected[1]["name"] = json!("renamed");
    assert_eq!(diff(&expected, &before), 1);
    for k in ["label", "preview", "description", "book", "slide"] {
        let mut after = expected.clone();
        after[1].as_object_mut().unwrap().remove(k);
        assert_eq!(diff(&expected, &after), 1);
    }
    let external = json!([{"id":"missing-destination","result":"reject"},{"id":"missing-group","result":"unassigned"},{"id":"invalid-group","result":"open"},{"id":"manual-missing-group","result":"reject"}]);
    let mut wrong = external.clone();
    for i in [0, 2, 3] {
        wrong[i]["result"] = json!("unassigned");
    }
    assert_eq!(diff(&external, &wrong), 3);
}
#[test]
fn t12_no_cross_batch_or_claim_of_live_results() {
    assert_eq!(diff(&album(120), &album(150)), 30);
    let mut expected = vec![
        json!({"id":"Q1","decision":"D6","status":"open"}),
        json!({"id":"Q2","decision":"D7","status":"open"}),
        json!({"id":"Q11","offline":"verified","production":"pending"}),
    ];
    for (prefix, range) in [("Q", 3..=10), ("A", 1..=16)] {
        expected
            .extend(range.map(|i| json!({"id":format!("{prefix}{i}"),"integration":"pending"})));
    }
    let expected = json!(expected);
    let mut wrong = expected.clone();
    wrong[0]["status"] = json!("approved");
    wrong[2]["production"] = json!("verified");
    wrong.as_array_mut().unwrap().pop();
    assert_eq!(diff(&expected, &wrong), 3);
}
#[test]
fn t15_specialty_trigger_exception_and_failure_probes() {
    // These cases test the published triggers, exceptions, role-specific
    // detail and explicit observed fields. Semantic selection still needs a model.
    let pack = gex_knowledge::catalog::builtins().unwrap();
    for (name, exclude, fields) in [
        (
            "ownership",
            "删除临时筛选",
            ["member", "destination", "reference", "restore"],
        ),
        (
            "release",
            "只预览草稿",
            ["history", "consumer", "effective", "rollback"],
        ),
        (
            "batch",
            "只浏览或排序列表",
            ["selection", "attempt", "result", "retry"],
        ),
        (
            "access",
            "只调整布局或颜色",
            ["tenant", "role", "inherited", "revoked"],
        ),
    ] {
        let w = &pack[format!("W/{name}")];
        let r = &pack[format!("R/{name}")];
        assert_ne!(w["detail"], r["detail"]);
        assert_eq!(w["trigger"], r["trigger"]);
        assert_eq!(w["exclude"], r["exclude"]);
        assert!(w["exclude"].as_str().unwrap().contains(exclude));
        for field in fields {
            let expected = json!([{"id":name, field:"verified"}]);
            let miss = json!([{"id":name,field:"contradiction"}]);
            assert_eq!(diff(&expected, &miss), 1);
            let other = json!([{"id":name,field:"verified","rendering":"different"}]);
            assert_eq!(diff(&expected, &other), 0);
            let exception = json!([{"id":name,"exception":exclude,"persistent_write":false}]);
            let altered = json!([{"id":name,"exception":exclude,"persistent_write":true}]);
            assert_eq!(diff(&exception, &altered), 1);
        }
    }
}
