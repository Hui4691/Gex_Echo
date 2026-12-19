//! Independent parent review. Host identifiers describe the coverage boundary.
//! R1 chooses the actual tests, without seeing the children's work.
use super::*;
use crate::checks::exact;

pub fn targets(parent: &Value, children: &Value) -> Result<Value> {
    let mut goals = json!({"P":{"need":text(&parent["need"])?}});
    for (i, child) in children.as_array().ok_or("EMPTY_SPLIT")?.iter().enumerate() {
        let id = ident(&child["id"])?;
        goals[format!("C{}", i + 1)] = json!({"child":id,"result":text(&child["result"])?,
            "owner":text(&child["owner"])?,"success":text(&child["success"])?,"requires":child["requires"]});
        for (j, rule) in parent["decisions"]
            .as_array()
            .ok_or("MISSING_PARENT_REFERENCE")?
            .iter()
            .enumerate()
        {
            if ids(&rule["applies_to"])?.contains(id) {
                goals[format!("D{}C{}", j + 1, i + 1)] = json!({"child":id,"rule":ident(&rule["id"])?,
                     "decision":text(&rule["decision"])?,"test":text(&rule["test"])?});
            }
        }
    }
    Ok(goals)
}

pub fn validate_plan(goals: &Value, plan: &Value) -> Result<()> {
    exact(plan, &["plan"])?;
    let tests = index(&plan["plan"])?;
    let mut covered = Set::new();
    for test in tests.values() {
        exact(test, &["id", "goal", "step", "expected"])?;
        let goal = ident(&test["goal"])?;
        if goals.get(goal).is_none() {
            return Err("UNKNOWN_GOAL");
        }
        text(&test["step"])?;
        text(&test["expected"])?;
        covered.insert(goal.to_owned());
    }
    if covered.len() != goals.as_object().ok_or("MISSING_GOAL")?.len() || covered.is_empty() {
        return Err("MISSING_GOAL");
    }
    Ok(())
}

pub fn validate_review(goals: &Value, plan: &Value, files: &Value, review: &Value) -> Result<()> {
    validate_plan(goals, plan)?;
    exact(review, &["observations", "journey", "resolved", "result"])?;
    let tests = index(&plan["plan"])?;
    let answers = index(&review["observations"])?;
    if tests.keys().ne(answers.keys()) {
        return Err("MISSING_OBSERVATION");
    }
    for (id, row) in answers {
        exact(row, &["id", "child", "quote", "status", "actual"])?;
        if row["status"] != "match" {
            return Err("UNRESOLVED_RISK");
        }
        text(&row["actual"])?;
        let goal = &goals[ident(&tests[&id]["goal"])?];
        let child = ident(&row["child"])?;
        if goal.get("child").is_some_and(|expected| expected != child) {
            return Err("WRONG_CHILD");
        }
        let quote = text(&row["quote"])?;
        if !quote.chars().any(char::is_alphanumeric) || !text(&files[child])?.contains(quote) {
            return Err("UNBOUND_SOURCE");
        }
    }
    let journey = &review["journey"];
    let steps = [
        "create",
        "handoff",
        "consume",
        "change",
        "recover",
        "order",
        "compatibility",
    ];
    exact(journey, &steps)?;
    for step in steps {
        text(&journey[step])?;
    }
    text(&review["result"])?;
    if review["resolved"] != true {
        return Err("OPEN_GOAL");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_parent_goal_requires_a_bound_observation() {
        let goals = json!({"P":{"need":"能改期"},"D1C1":{"child":"from"}});
        let mut plan = json!({"plan":[{"id":"T1","goal":"P","step":"提交","expected":"改期"}]});
        assert_eq!(validate_plan(&goals, &plan), Err("MISSING_GOAL"));
        plan["plan"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"T2","goal":"D1C1","step":"失败","expected":"原单有效"}));
        let files = json!({"from":"保留原单","to":"改期成功，保留原单"});
        let mut answer = json!({"result":"可改期","resolved":true,"journey":{"create":"建单","handoff":"确认","consume":"前台","change":"改期","recover":"恢复","order":"上游先","compatibility":"保留原单"},
          "observations":[{"id":"T1","child":"to","quote":"改期成功","status":"match","actual":"可改期"},
          {"id":"T2","child":"from","quote":"保留原单","status":"match","actual":"未丢单"}]});
        validate_review(&goals, &plan, &files, &answer).unwrap();
        answer["observations"][1]["child"] = json!("to");
        assert_eq!(
            validate_review(&goals, &plan, &files, &answer),
            Err("WRONG_CHILD")
        );
        answer["observations"][1]["child"] = json!("from");
        answer["observations"][1]["quote"] = json!("改期成功");
        assert_eq!(
            validate_review(&goals, &plan, &files, &answer),
            Err("UNBOUND_SOURCE")
        );
        answer["observations"][1]["id"] = json!("T1");
        assert_eq!(
            validate_review(&goals, &plan, &files, &answer),
            Err("DUPLICATE_ID")
        );
    }
}
