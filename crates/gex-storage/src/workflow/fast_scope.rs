//! Trusted host transition. Only a freeze is possible here, never a signature.
//! Keep disabled in live dispatch until the route rollout has been accepted.
use super::*;
use gex_core::workflow::routing::{FastLab, Policy};

impl Workflow {
    /// Recheck the reviewed G1 and fast history under the same lock as job
    /// retirement. No simulation owner receipt may create a live decision.
    pub fn hold_fast_scope(
        &self,
        actor: &str,
        task: &str,
        rev: i64,
        trial: &FastLab,
        runs: &[Value],
        now: i64,
    ) -> Checked<Value> {
        self.write(|| {
            self.access(actor, task)?;
            ensure(
                self.routes["transport"] == "paired-v1"
                    && self.restart.is_none()
                    && !self.amending(task)?,
                "STANDARD_REQUIRED",
            )?;
            let current = self.status_inner(task)?;
            ensure(current["rev"] == rev, "STALE")?;
            let active = self.active(task)?;
            let mut source = object(&self.db, &self.version(task)?)?;
            ensure(
                source.get("family").is_none()
                    && source.get("fast_restart_head").is_none()
                    && source["require_all_gates"] != true,
                "STANDARD_REQUIRED",
            )?;
            let policy=if active.state=="FAST_RUN"{Policy::Both}else{Policy::FinalOnly};
            let lab = self.fast_projection_inner(actor,task,policy,true)?
                .resume_verified(trial.history(),trial.pin()).map_err(Failure)?;
            fast_owner::check_runs(task,lab.history(),runs,policy==Policy::FinalOnly)?;
            let notice = lab.scope_notice().map_err(Failure)?;
            let audit = store(&self.db, &json!(lab.history()))?;
            source["fast_restart_history"] = json!(audit);
            source["fast_restart_head"] = json!(lab.pin());
            source["require_all_gates"] = json!(true);
            source["review_count"] = json!(4);
            self.db
                .execute("UPDATE review_path SET required=4 WHERE task=?", [task])?;
            self.reset_input(task, 1, &source, false)?;
            let mut next = self.head(task)?;
            ensure(
                next.generation > active.generation
                    && next.gate == 1
                    && next.state == "WORK"
                    && next.packet.is_none(),
                "BAD_CHAIN",
            )?;
            let n = self.db.execute(
                "UPDATE job SET status='VOID' WHERE task=? AND gen=?
                AND phase='W' AND status='OPEN' AND fence=0",
                params![task, next.generation],
            )?;
            ensure(n == 1, "BAD_CHAIN")?;
            usage::fast::record(self,task,&mut next,runs)?;
            next.body["fast_scope"] = json!({"head":lab.pin(),"archive":audit,"phase":notice["phase"],
                "detail":notice["detail"]});
            self.update(task, &next, "NEEDS_INPUT")?;
            self.event(task, now, "FAST_SCOPE_REQUIRED")?;
            self.status_inner(task)
        })
    }
}
