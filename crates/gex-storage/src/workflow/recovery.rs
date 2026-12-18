//! Exercise a reviewer cutover on an isolated copy only. Historical receipts and
//! approved seals remain untouched. A new generation invalidates pending replies.
use super::*;
impl Workflow {
    pub fn recovery_lab(&self) -> Checked<Self> {
        ensure(
            self.scope == "offline/review"
                && self.routes["reviewer"]["fixture"] == true
                && self.routes["reviewer"]["harness"] == "pi",
            "WRONG_DEPLOYMENT",
        )?;
        let mut db = Connection::open_in_memory()?;
        rusqlite::backup::Backup::new(&self.db, &mut db)?.run_to_completion(
            128,
            std::time::Duration::from_millis(1),
            None,
        )?;
        validate(&db)?;
        db.execute_batch("CREATE TABLE reviewer_restart(task TEXT NOT NULL,old_gen INTEGER NOT NULL,old_seal TEXT NOT NULL,new_gen INTEGER NOT NULL, PRIMARY KEY(task,old_gen), UNIQUE(task,new_gen), FOREIGN KEY(task,old_gen) REFERENCES attempt(task,gen), FOREIGN KEY(task,new_gen) REFERENCES attempt(task,gen))")?;
        let boot: String = db.query_row("SELECT boot FROM deployment", [], |r| r.get(0))?;
        Self::open(db, self.profile.clone(), self.routes.clone(), &boot)
    }
    pub fn restart_review_lab(&self, task: &str, old_gen: i64, now: i64) -> Checked<Value> {
        ensure(
            self.scope == "offline/review"
                && self.routes["reviewer"]["fixture"] == true
                && self.db.path() == Some("")
                && self.db.table_exists(None, "reviewer_restart")?,
            "WRONG_DEPLOYMENT",
        )?;
        self.write(||{
            let head=self.head(task)?;
            let mapped:Option<i64>=self.db.query_row("SELECT new_gen FROM reviewer_restart WHERE task=? AND old_gen=?",params![task,old_gen],|r|r.get(0)).optional()?;
            if let Some(new)=mapped {
                ensure(head.generation==new,"STALE")?;
                return self.status_inner(task)
            }
            ensure(head.generation==old_gen,"STALE")?;
            if matches!(head.state.as_str(),"CLOSED"|"TRIAL_ENDED"){
                return self.status_inner(task)
            }
            ensure(head.v2() && matches!(head.state.as_str(),"PLAN"|"REVIEW"|"HUMAN"),"UNSUPPORTED_RESTART")?;
            ensure(!self.db.prepare("SELECT 1 FROM amendment WHERE task=?")?.exists([task])?,"OPEN_AMENDMENT")?;
            let old=self.chain(task)?.into_iter().find(|a| !matches!(a.state.as_str(),"APPROVED"|"TRIAL_APPROVED")).ok_or(CHANGED)?;
            let draft=text(&old.body["W"]["candidate"])?;
            object(&self.db,draft)?;
            let trace=text(&old.body["W"]["evidence"])?;
            ensure(hash(&object(&self.db,trace)?)?==old.body["proof_W"]["trace"],"STALE_BINDING")?;
            if old.gate==3 {
                for field in ["interaction","files"] {
                    if let Some(id)=old.body["R2"]["check_evidence"][field].as_str(){
                        object(&self.db,id)?;
                    }
                }
            }
            self.db.execute("UPDATE job SET status='VOID',fence=fence+1 WHERE task=? AND status='OPEN'",[task])?;
            self.db.execute("UPDATE attempt SET valid=0,head=0 WHERE task=? AND gate>=?",params![task,old.gate])?;
            self.db.execute("UPDATE task SET paused=NULL WHERE id=? AND paused='BLOCKED_RUNTIME'",[task])?;
            self.begin(task,old.gate,old.input()?,old.retries,None)?;
            let mut fresh=self.active(task)?;
            ensure(fresh.state=="WORK","BAD_CHAIN")?;
            self.db.execute("UPDATE job SET status='VOID' WHERE task=? AND gen=? AND phase='W'",params![task,fresh.generation])?;
            for k in ["W","proof_W","base"]{fresh.body[k]=old.body[k].clone();}
            fresh.body["reused_from"]=json!(old.generation);
            self.db.execute("INSERT INTO projection SELECT task,?,k,version FROM projection WHERE task=? AND gen=?",params![fresh.generation,task,old.generation])?;
            self.update(task,&fresh,"PLAN")?;
            self.db.execute("INSERT INTO reviewer_restart VALUES(?,?,?,?)",params![task,old_gen,head.seal,fresh.generation])?;
            self.event(task,now,"独立验收重新制定计划")?;
            validate(&self.db)?;
            self.status_inner(task)
        })
    }
}
