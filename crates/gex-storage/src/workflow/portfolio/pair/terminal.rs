//! Persist a single edge audit. A successful edge never signs the parent.
use super::*;

impl Workflow {
    fn verify_terminal(&self, actor: &str, basis: &Value) -> Checked<Value> {
        let input = &basis["input"];
        let from = text(&input["left"]["task"])?;
        let to = text(&input["right"]["task"])?;
        let frozen = self.live_mechanism(actor, from, to)?;
        ensure(
            frozen["input"] == *input && frozen["release"]["receipt"] == basis["mechanism"],
            "STALE_PAIR",
        )?;
        for (idx, task) in [from, to].into_iter().enumerate() {
            let st = self.status_inner(task)?;
            ensure(
                st["state"] == "CLOSED" && st["rev"] == basis["revisions"][idx],
                "STALE_PAIR",
            )?;
        }
        Ok(frozen)
    }

    pub(in crate::workflow::portfolio) fn prior_terminal(
        &self,
        actor: &str,
        basis: &Value,
    ) -> Checked<Option<Value>> {
        let frozen = self.verify_terminal(actor, basis)?;
        if !self.db.table_exists(None, "joint_delivery")? {
            return Ok(None);
        }
        let key: Option<String> = self
            .db
            .query_row(
                "SELECT receipt FROM joint_delivery WHERE basis=?",
                [hash(basis)?],
                |r| r.get(0),
            )
            .optional()?;
        let Some(key) = key else { return Ok(None) };
        let mut report = object(&self.db, &key)?;
        ensure(
            report["basis"] == hash(basis)? && report.get("stopped").is_none(),
            "STALE_PAIR",
        )?;
        let runs = report["runs"]
            .as_array()
            .filter(|a| a.len() == 1)
            .ok_or(CHANGED)?;
        registered(&self.db, &runs[0])?;
        let input = &basis["input"];
        let scope = portfolio::split(&input["parent"], &input["children"], &input["choice"])
            .map_err(Failure)?;
        let mut joint = Joint::freeze(&scope, &input["edge"], &frozen["plan"]).map_err(Failure)?;
        joint
            .before_prototype(&scope, &input["left"], &input["right"], &frozen["review"])
            .map_err(Failure)?;
        let packages = &basis["packages"];
        report["result"] = joint
            .delivery(&scope, &packages[0], &packages[1], &report["review"])
            .map_err(Failure)?;
        report["receipt"] = json!(key);
        Ok(Some(report))
    }
    /// Only called after the engine has re-exported both archives locally.
    pub fn prior_delivery_pair(&self, actor: &str, basis: &Value) -> Checked<Option<Value>> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let result = self.prior_terminal(actor, basis)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn record_delivery_pair(
        &self,
        actor: &str,
        basis: &Value,
        report: &Value,
    ) -> Checked<Value> {
        self.write(|| {
            ensure(self.prior_terminal(actor, basis)?.is_none(), "STALE_PAIR")?;
            let input = &basis["input"];
            let runs = report["runs"]
                .as_array()
                .filter(|a| a.len() == 1)
                .ok_or(CHANGED)?;
            let run = &runs[0];
            let earlier = object(&self.db, text(&basis["mechanism"])?)?;
            ensure(
                !earlier["runs"]
                    .as_array()
                    .ok_or(CHANGED)?
                    .iter()
                    .any(|old| old["profile_sha256"] == run["profile_sha256"]),
                "PI_RECEIPT",
            )?;
            self.register_joint(input, run, "R2", 4, &basis["packages"])?;
            let mut saved = report.clone();
            saved["basis"] = json!(store(&self.db, basis)?);
            let receipt = store(&self.db, &saved)?;
            group::issues::track(
                &self.db,
                input,
                "handoff",
                saved.get("stopped").map(|_| receipt.as_str()),
            )?;
            if let Some(reason) = saved.get("stopped") {
                return Ok(json!({"stopped":reason,"audit":receipt}));
            }
            self.db.execute_batch(
                "CREATE TABLE IF NOT EXISTS joint_delivery(
                basis TEXT PRIMARY KEY NOT NULL REFERENCES object(hash),
                receipt TEXT NOT NULL REFERENCES object(hash))",
            )?;
            self.db.execute(
                "INSERT INTO joint_delivery VALUES(?,?)",
                params![hash(basis)?, receipt],
            )?;
            self.prior_terminal(actor, basis)?
                .ok_or(Failure("READBACK_MISMATCH"))
        })
    }
}
