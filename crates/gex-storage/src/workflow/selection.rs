//! Only the immediate successor of an explicit owner selection holds this
//! binding. Never infer a selection from a reason or a similar quotation.
use super::*;

pub(super) struct Selection {
    pub draft: Option<String>,
    topic: String,
}

impl Selection {
    pub fn new(a: &Attempt, key: &str) -> Checked<Self> {
        let r = &a.body["R2"];
        let basis = &r["basis"];
        let mut pair = [text(&r["claim"])?, text(&r["alternative"])?];
        pair.sort_unstable();
        // A receipt belongs to one invocation. Compare its source and exact
        // span instead, keeping context and the whole business question fixed.
        let topic = hash(&json!([
            a.gate,
            a.body["parents"],
            pair,
            basis["kind"],
            basis["id"],
            basis["start"],
            basis["end"],
            basis["version"],
            basis["quote_hash"],
            r["tradeoff"],
            r["counterexample"],
            r["switch_when"]
        ]))?;
        let draft = if key == gex_core::replies::CURRENT {
            Some(text(&a.body["W"]["candidate"])?.to_owned())
        } else {
            None
        };
        Ok(Self { draft, topic })
    }

    pub fn binding(&self, reason: &str) -> Checked<String> {
        hash(&json!([self.topic, reason]))
    }

    pub fn record(&self, a: &Attempt, rows: &mut Vec<Value>, answer: Value) -> Checked<()> {
        if let Some(binding) = a.body.get("owner_selection") {
            let last = rows.last_mut().ok_or(CHANGED)?;
            if last["question"] == answer["question"]
                && text(binding)? == self.binding(text(&last["answer"])?)?
            {
                // The earlier source object and signed decision stay intact.
                // Keep every other answer/N slot stable in this new snapshot.
                *last = answer;
                return Ok(());
            }
        }
        rows.push(answer);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gex_core::replies::{CURRENT, OTHER};

    #[test]
    fn only_an_identical_consecutive_dispute_can_replace_the_last_answer() -> Checked<()> {
        let mut a = Attempt {
            generation: 4,
            rev: 1,
            gate: 2,
            state: "ARBITRATION".into(),
            seal: "new".into(),
            packet: None,
            retries: 0,
            body: json!({"parents":["approved"],
                "W":{"candidate":"old"},
                "R2":{"basis":{"id":"row1","kind":"need","start":1,"end":2,"version":"v","quote_hash":"q","receipt":"first"},
                "claim":"one","alternative":"two","tradeoff":"cost","switch_when":"scale","counterexample":"collision"}}),
        };
        let first = Selection::new(&a, CURRENT)?;
        assert_eq!(first.draft.as_deref(), Some("old"));
        let previous = vec![
            json!({"answer":"unrelated"}),
            json!({"question":"scope","answer":"one"}),
        ];
        let next = json!({"question":"scope","answer":"two"});
        let mut changed = a.body.clone();
        changed["owner_selection"] = json!(first.binding("one")?);
        changed["R2"]["basis"]["receipt"] = json!("fresh");
        changed["R2"]["claim"] = json!("two");
        changed["R2"]["alternative"] = json!("one");
        let check = |a: &Attempt, count: usize| -> Checked<()> {
            let second = Selection::new(a, OTHER)?;
            assert!(second.draft.is_none());
            let mut rows = previous.clone();
            second.record(a, &mut rows, next.clone())?;
            assert_eq!(rows.len(), count);
            assert_eq!(rows.last(), Some(&next));
            assert_eq!(rows[..count - 1], previous[..count - 1]);
            Ok(())
        };
        check(&a, 3)?;
        a.body = changed.clone();
        check(&a, 2)?;
        a.gate = 1;
        check(&a, 3)?;
        a.gate = 2;
        for pointer in [
            "/parents/0",
            "/owner_selection",
            "/R2/basis/id",
            "/R2/basis/kind",
            "/R2/basis/start",
            "/R2/basis/end",
            "/R2/basis/version",
            "/R2/basis/quote_hash",
            "/R2/claim",
            "/R2/alternative",
            "/R2/tradeoff",
            "/R2/switch_when",
            "/R2/counterexample",
        ] {
            a.body = changed.clone();
            *a.body.pointer_mut(pointer).unwrap() = json!("different");
            check(&a, 3)?;
        }
        Ok(())
    }
}
