//! A shorter R1 projection. Validation still uses every original gate and ID.
use super::*;
pub fn grouped(ctx: &Value) -> Result<Value> {
    let gates = ctx["prior_rules"].as_array().ok_or("BAD_CHAIN")?;
    let approval = ctx["prior_approved"].as_array().ok_or("BAD_CHAIN")?;
    if approval.len() != gates.len() || ctx["gate"] != gates.len() + 1 {
        return Err("BAD_CHAIN");
    }
    let mut by_rule = BTreeMap::new();
    let mut output: Vec<Value> = vec![];
    let mut refs = Set::new();
    for (i, rows) in gates.iter().enumerate() {
        let approved = approval[i].as_bool().ok_or("BAD_CHAIN")?;
        for rule in rows.as_array().ok_or("BAD_CHAIN")? {
            let id = gex_core::checks::ident(&rule["id"])?;
            let key = format!("G{}/{id}", i + 1);
            if !refs.insert(key.clone()) {
                return Err("BAD_CHAIN");
            }
            let index = *by_rule
                .entry((approved, rule.to_string()))
                .or_insert_with(|| {
                    let alias = format!("U{}", output.len() + 1);
                    output.push(json!({"ref":alias,"covers":[],"approved":approved,"rule":rule}));
                    output.len() - 1
                });
            output[index]["covers"]
                .as_array_mut()
                .ok_or("BAD_CHAIN")?
                .push(json!(key));
        }
    }
    Ok(json!(output))
}

#[cfg(test)]
#[test]
fn identical_rules_keep_all_refs_and_approval_boundaries() {
    let a = json!({"id":"B1","source":"row1","behavior":"first only","test":"overlap"});
    let mut ctx = json!({"prior_rules":[[a],[a],[a]],"prior_approved":[true,true,false],"gate":4});
    let grouped_rows = grouped(&ctx).unwrap();
    assert_eq!(grouped_rows[0]["covers"], json!(["G1/B1", "G2/B1"]));
    assert_eq!(grouped_rows[1]["covers"], json!(["G3/B1"]));
    assert_eq!(grouped_rows[1]["approved"], false);
    assert_eq!(grouped_rows[0]["rule"], a);
    ctx["prior_rules"][1][0]["test"] = json!("cross org");
    assert_eq!(grouped(&ctx).unwrap().as_array().unwrap().len(), 3);
    ctx["prior_rules"][1] = json!([a, a]);
    assert_eq!(grouped(&ctx), Err("BAD_CHAIN"));
    ctx["prior_approved"] = json!([true]);
    assert_eq!(grouped(&ctx), Err("BAD_CHAIN"));
}
