//! Freeze historical release evidence while the old split is still live.
//! Retained work never bypasses the release checks on its current peers.
use super::*;

impl Workflow {
    pub(super) fn preservation(&self, before: &Value, impact: &Value) -> Checked<Value> {
        let outside = impact["outside"].as_object().ok_or(CHANGED)?;
        let mut witnesses = json!({});
        let mut edges = json!({});
        for id in outside.keys() {
            let row = &before["members"][id];
            let task = text(&row["task"])?;
            let chain = self.chain(task)?;
            let pinned = chain
                .iter()
                .filter(|a| a.gate >= 3 && a.body.get("joint").is_some())
                .collect::<Vec<_>>();
            if !pinned.is_empty() {
                dispatch::check_dispatch(&self.db, task, 4)?;
                for a in pinned {
                    let mark = dispatch::witness(
                        task,
                        &row["version"],
                        a.gate,
                        a.generation,
                        &a.body["joint"],
                    )?;
                    witnesses[id][a.generation.to_string()] = json!(mark);
                }
            }
            for dependency in row["requires"].as_array().ok_or(CHANGED)? {
                let from = text(dependency)?;
                if !outside.contains_key(from) {
                    continue;
                }
                let upstream = text(&before["members"][from]["task"])?;
                let input = match self.authorized_pair("local", upstream, task) {
                    Ok(input) => input,
                    Err(Failure("MECHANISM_REQUIRED")) => continue,
                    Err(e) => return Err(e),
                };
                if pair::prior(&self.db, &input)?.is_some_and(|a| a.get("ready").is_some()) {
                    edges[from][id] = json!(store(&self.db, &input)?);
                }
            }
        }
        Ok(json!({"witnesses":witnesses,"edges":edges}))
    }
}
