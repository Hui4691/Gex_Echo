//! An independent plan belongs to one exact pair of signed designs.
//! A failed R2 may not discard it or pay for it twice.
use super::*;

pub(super) fn load(db: &Connection, input: &Value) -> Checked<Option<Value>> {
    if !db.table_exists(None, "joint_plan")? {
        return Ok(None);
    }
    let basis = hash(input)?;
    let key: Option<String> = db
        .query_row(
            "SELECT receipt FROM joint_plan WHERE basis=?",
            [&basis],
            |r| r.get(0),
        )
        .optional()?;
    let Some(key) = key else { return Ok(None) };
    let stored = object(db, &key)?;
    ensure(
        stored["basis"] == basis && stored["run"]["phase"] == "R1",
        "STALE_PAIR",
    )?;
    registered(db, &stored["run"])?;
    checked_plan(input, &stored["plan"])?;
    Ok(Some(stored))
}

impl Workflow {
    pub fn freeze_mechanism_plan(
        &self,
        actor: &str,
        input: &Value,
        plan: &Value,
        run: &Value,
    ) -> Checked<()> {
        self.write(|| {
            let current = self.authorized_pair(
                actor,
                text(&input["left"]["task"])?,
                text(&input["right"]["task"])?,
            )?;
            ensure(
                current == *input
                    && prior(&self.db, input)?.is_none()
                    && load(&self.db, input)?.is_none(),
                "STALE_PAIR",
            )?;
            checked_plan(input, plan)?;
            self.register_joint(input, run, "R1", 2, &input["edge"])?;
            let basis = store(&self.db, input)?;
            let saved = json!({"basis":basis,"plan":plan,"run":run});
            let receipt = store(&self.db, &saved)?;
            self.db.execute_batch(
                "CREATE TABLE IF NOT EXISTS joint_plan(
                basis TEXT PRIMARY KEY NOT NULL REFERENCES object(hash),
                receipt TEXT NOT NULL REFERENCES object(hash))",
            )?;
            self.db.execute(
                "INSERT INTO joint_plan VALUES(?,?)",
                params![basis, receipt],
            )?;
            ensure(
                load(&self.db, input)?.as_ref() == Some(&saved),
                "READBACK_MISMATCH",
            )
        })
    }
}
