//! Deterministic paired scenarios for an evaluator. Inputs are typed snapshots
//! supplied by the test oracle, never guessed from the words of a product brief.
use super::*;
use std::collections::BTreeMap;
type Rows = BTreeMap<String, Value>;
fn rows(list: &Value) -> Result<Rows> {
    let mut map = Rows::new();
    for row in list.as_array().ok_or("NO_OBSERVATION")? {
        let key = text(&row["id"])?;
        ensure(
            map.insert(key.to_owned(), row.clone()).is_none(),
            "REPEATED_MEMBER",
        )?;
    }
    Ok(map)
}
/// Differences are per member even when cardinalities match. Only fields
/// named in the independently fixed expectation constrain the implementation.
pub fn compare(expected: &Value, actual: &Value) -> Result<Value> {
    let before = rows(expected)?;
    let after = rows(actual)?;
    ensure(!before.is_empty() || !after.is_empty(), "NO_OBSERVATION")?;
    let mut issues = vec![];
    for (key, row) in &before {
        let Some(seen) = after.get(key) else {
            issues.push(json!({"id":key,"kind":"missing"}));
            continue;
        };
        for (field, value) in row.as_object().ok_or("NO_OBSERVATION")? {
            if seen.get(field) != Some(value) {
                issues.push(json!({"id":key,"kind":"changed","field":field}));
            }
        }
    }
    for key in after.keys().filter(|k| !before.contains_key(*k)) {
        issues.push(json!({"id":key,"kind":"extra"}));
    }
    Ok(json!({"expected":hash(expected)?,"observed":hash(actual)?,"differences":issues}))
}

/// A receipt partitions the exact selection. A retry is the outstanding set,
/// never a new query against a list whose filters may have changed.
pub fn retry(selection: &Value, results: &Value) -> Result<Value> {
    let selected = rows(selection)?;
    let outcomes = rows(results)?;
    ensure(
        !selected.is_empty() && selected.keys().eq(outcomes.keys()),
        "OUTSIDE_SELECTION",
    )?;
    let mut pending = vec![];
    for (id, row) in outcomes {
        let original = &selected[&id];
        ensure(
            text(&original["scope"])? == text(&row["scope"])?,
            "SCOPE_CHANGED",
        )?;
        match text(&row["status"])? {
            "success" => {
                text(&row["receipt"])?;
            }
            "failed" => pending.push(original),
            _ => return Err("UNKNOWN_RESULT"),
        }
    }
    Ok(json!(pending))
}
