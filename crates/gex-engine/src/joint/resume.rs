//! Rehydrate the same approved boundary after a restart. Never send an
//! earlier review's observations to the independent delivery session.
use super::*;

impl<'a> Trial<'a> {
    fn restore(
        engine: &'a Engine<'a>,
        frozen: &Value,
        current: &'a dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let input = &frozen["input"];
        let mut trial = Self::new(
            engine,
            &input["parent"],
            &input["children"],
            &input["choice"],
            &input["edge"],
            current,
        )?;
        let plan = &frozen["plan"];
        let left = &input["left"];
        let right = &input["right"];
        let mut joint = Joint::freeze(&trial.scope, &trial.edge, plan)?;
        let seal = joint.before_prototype(&trial.scope, left, right, &frozen["review"])?;
        if text(&seal["ready"])? != text(&frozen["release"]["ready"])? {
            return Err("STALE_PAIR");
        }
        trial.bound_tasks = Some([text(&left["task"])?.into(), text(&right["task"])?.into()]);
        trial.sealed = Some(
            json!({"basis":trial.basis,"plan":plan["risks"],"shared":trial.shared,
            "output":left["output"],"input":right["input"]}),
        );
        trial.plan = plan.clone();
        trial.joint = Some(joint);
        trial.attempted = true;
        Ok(trial)
    }
}

impl Engine<'_> {
    /// Verify actual archive bytes against the authorized document chain.
    /// This is an edge check, never a substitute for checking all children.
    pub fn audit_delivery_pair(
        &self,
        actor: &str,
        from: &str,
        to: &str,
        archives: [&[u8]; 2],
        quotes: [&str; 2],
    ) -> Result<Value> {
        let snapshot = || {
            self.flow
                .frozen_mechanism(actor, from, to)
                .map_err(|e| e.code())
        };
        let frozen = snapshot()?;
        let status = |task| self.flow.status(actor, task).map_err(|e| e.code());
        let heads = [status(from)?, status(to)?];
        if heads.iter().any(|st| st["state"] != "CLOSED") {
            return Err("NO_DELIVERY");
        }
        let current = || {
            if snapshot()? != frozen || status(from)? != heads[0] || status(to)? != heads[1] {
                return Err("STALE_PAIR");
            }
            Ok(())
        };
        let docs = |i: usize| {
            self.flow
                .documents(
                    text(&heads[i]["task_id"])?,
                    heads[i]["rev"].as_i64().ok_or("STALE_PAIR")?,
                )
                .map_err(|e| e.code())
        };
        let rows = [docs(0)?, docs(1)?];
        let mut trial = Trial::restore(self, &frozen, &current)?;
        let selection = text(&trial.scope["selection"])?.to_owned();
        let seals = [text(&frozen["release"]["ready"])?.to_owned()];
        let parts = [0, 1].map(|i| Child {
            id: [from, to][i],
            status: &heads[i],
            rows: &rows[i],
            archive: archives[i],
            selection: &selection,
            joints: &seals,
        });
        let (context, packages) = trial.prepare_delivery([&parts[0], &parts[1]], quotes)?;
        let basis = json!({"input":frozen["input"],"mechanism":frozen["release"]["receipt"],
            "revisions":[heads[0]["rev"],heads[1]["rev"]],"packages":packages,"context":hash(&context)?});
        current()?;
        if let Some(previous) = self
            .flow
            .prior_delivery_pair(actor, &basis)
            .map_err(|e| e.code())?
        {
            return Ok(previous);
        }
        let result = trial.inspect_delivery(&context, &packages).map(|(_, r)| r);
        current()?;
        let mut report = json!({"mechanism":basis["mechanism"],"edge":trial.edge,"runs":trial.runs,
            "review":trial.observations.first()});
        if let Err(code) = result {
            if !trial.runs.is_empty() {
                report["stopped"] = json!(code);
                self.flow
                    .record_delivery_pair(actor, &basis, &report)
                    .map_err(|e| e.code())?;
            }
            return Err(code);
        }
        self.flow
            .record_delivery_pair(actor, &basis, &report)
            .map_err(|e| e.code())
    }
}
