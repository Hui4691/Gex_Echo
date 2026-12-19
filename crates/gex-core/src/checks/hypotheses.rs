use super::*;
fn sample() -> (Value, Value) {
    let ctx = json!({"workflow":"v2","gate":2,"assured":true,"entries":{"row1":"避免重复占用"},
 "prior_rules":[[{"id":"B1","source":"row1"}]],
 "plan":[{"id":"T1","source":"row1","step":"同时预约","expected":"首单生效","covers":["G1/B1"]},
 {"id":"T6","source":"row1","step":"取消","expected":"释放","hypothesis":true}],
 "candidate":{"rules":[{"id":"B1","source":"row1","behavior":"仅首单","test":"次单失败"}],"files":{"design.md":"[B1] 仅首单"}}});
    let rows = json!([{"id":"T1","actual":"重复失败","evidence":[{"rule":"B1","file":"design.md","quote":"[B1] 仅首单"}]},
 {"id":"T6","actual":"仅约定提交，不含取消","applicability":"outside_scope","evidence":[]}]);
    (ctx, rows)
}
#[test]
fn hypothetical_checks_never_replace_frozen_obligations() {
    let (mut ctx, rows) = sample();
    plan(&ctx["plan"], &ctx).unwrap();
    upstream_plan(&ctx, &ctx["plan"]).unwrap();
    let receipt = review(&rows, &ctx).unwrap();
    assert_eq!(receipt["observed"], 1);
    assert_eq!(receipt["excluded"][0]["id"], "T6");
    ctx["plan"][0]["hypothesis"] = json!(true);
    assert_eq!(plan(&ctx["plan"], &ctx).unwrap_err(), "INCOMPLETE_PLAN");
    assert_eq!(
        upstream_plan(&ctx, &ctx["plan"]).unwrap_err(),
        "INCOMPLETE_UPSTREAM"
    );
    ctx["gate"] = json!(1);
    assert!(plan(&ctx["plan"], &ctx).is_err());
}
#[test]
fn no_reclassification_faked_citation_or_missing_delivery_case() {
    let (mut ctx, rows) = sample();
    for (key, value) in [
        ("evidence", rows[0]["evidence"].clone()),
        ("id", json!("T1")),
        ("actual", json!("")),
        ("applicability", json!("passed")),
    ] {
        let mut bad = rows.clone();
        bad[1][key] = value;
        assert!(review(&bad, &ctx).is_err());
    }
    ctx["assured"] = json!(false);
    assert_eq!(review(&rows, &ctx).unwrap_err(), "REQUIRED_CHECK");
    ctx["assured"] = json!(true);
    ctx["gate"] = json!(4);
    ctx["candidate"]["files"] = json!({"prd.md":"[B1] 仅首单","acceptance.md":"[B1] 次单失败"});
    ctx["candidate"]["assembly"] = json!({"cases":{"S1":{}}});
    let mut delivery = rows.clone();
    delivery[0]["scenarios"] = json!([]);
    delivery[0]["evidence"] = json!([{"rule":"B1","file":"prd.md","quote":"[B1] 仅首单"},{"rule":"B1","file":"acceptance.md","quote":"[B1] 次单失败"}]);
    assert_eq!(review(&delivery, &ctx).unwrap_err(), "UNREVIEWED_SCENARIO");
    delivery[0]["scenarios"] = json!([{"id":"S1","actual":"仅首单成功"}]);
    review(&delivery, &ctx).unwrap();
}

#[test]
fn bind_checks_binds_evidence_to_plan_rule() {
    let (mut ctx, mut rows) = sample();
    ctx["candidate"]["rules"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id":"B2","source":"row1","behavior":"失败提示原因","test":"重试提示冲突"
        }));
    ctx["candidate"]["files"]["design.md"] = json!("[B1] 仅首单\n[B2] 失败提示原因");
    ctx["prior_rules"][0] = ctx["candidate"]["rules"].clone();
    ctx["plan"].as_array_mut().unwrap().push(json!({
        "id":"T2","source":"row1","covers":["G1/B2"],"step":"重复提交看提示","expected":"提示冲突"
    }));
    rows.as_array_mut().unwrap().push(json!({
        "id":"T2","actual":"提示冲突","evidence":[{"file":"design.md","rule":"B2","quote":"[B2] 失败提示原因"}]
    }));
    ctx["bind_checks"] = json!(true);
    plan(&ctx["plan"], &ctx).unwrap();
    upstream_plan(&ctx, &ctx["plan"]).unwrap();
    rows.as_array_mut().unwrap().reverse();
    review(&rows, &ctx).unwrap();

    let mut swapped = rows.clone();
    swapped[0]["evidence"] = rows[2]["evidence"].clone();
    swapped[2]["evidence"] = rows[0]["evidence"].clone();
    let mut legacy = ctx.clone();
    legacy.as_object_mut().unwrap().remove("bind_checks");
    review(&swapped, &legacy).unwrap();
    assert_eq!(review(&swapped, &ctx), Err("UNBOUND_PLAN_RULE"));

    ctx["plan"][0]["covers"] = json!(["G1/B1", "G1/B2"]);
    assert_eq!(review(&rows, &ctx), Err("UNBOUND_PLAN_RULE"));
    let extra = rows[0]["evidence"][0].clone();
    rows[2]["evidence"].as_array_mut().unwrap().push(extra);
    review(&rows, &ctx).unwrap();
}
