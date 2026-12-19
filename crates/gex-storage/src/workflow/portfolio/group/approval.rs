use super::*;

impl Workflow {
    fn stage_receipt(&self, basis: &Value, phase: &str) -> Checked<Option<Value>> {
        if !self.db.table_exists(None, "family_review")? {
            return Ok(None);
        }
        let key: Option<String> = self
            .db
            .query_row(
                "SELECT receipt FROM family_review WHERE basis=? AND phase=?",
                params![hash(basis)?, phase],
                |r| r.get(0),
            )
            .optional()?;
        let Some(key) = key else { return Ok(None) };
        let mut item = object(&self.db, &key)?;
        ensure(
            item["basis"] == hash(basis)? && item["run"]["phase"] == phase,
            "STALE_PARENT",
        )?;
        pair::registered(&self.db, &item["run"])?;
        item["receipt"] = json!(key);
        Ok(Some(item))
    }
    pub(super) fn reviewed_family(&self, basis: &Value) -> Checked<Value> {
        let goals = family::targets(&basis["parent"], &basis["children"]).map_err(Failure)?;
        let mut result = json!({"basis":basis,"goals":goals,"state":"PLAN"});
        if let Some(plan) = self.stage_receipt(basis, "R1")? {
            family::validate_plan(&goals, &plan["answer"]).map_err(Failure)?;
            result["plan"] = plan["answer"].clone();
            result["plan_receipt"] = plan["receipt"].clone();
            result["state"] = json!("REVIEW");
            if let Some(review) = self.stage_receipt(basis, "R2")? {
                ensure(
                    review["plan_receipt"] == plan["receipt"]
                        && review["run"]["profile_sha256"] != plan["run"]["profile_sha256"],
                    "PI_RECEIPT",
                )?;
                family::validate_review(
                    &goals,
                    &plan["answer"],
                    &self.parent_files(basis)?,
                    &review["answer"],
                )
                .map_err(Failure)?;
                result["state"] = json!("HUMAN");
                result["receipt"] = review["receipt"].clone();
                result["review"] = review["answer"].clone();
                if let Some(signed) = self.family_signature(
                    text(&basis["parent"]["task"])?,
                    text(&basis["parent"]["packet"])?,
                )? {
                    ensure(signed["receipt"] == review["receipt"], "ALREADY_SIGNED")?;
                    result["state"] = json!("CLOSED");
                    result["approval"] = signed;
                }
            }
        }
        Ok(result)
    }
    // Register the verified client call even when the answer cannot settle
    // the stage. Never hold a transaction across the two model calls.
    pub fn settle_family(
        &self,
        actor: &str,
        view: &Value,
        run: &Value,
        answer: &Value,
        failed: Option<&'static str>,
    ) -> Checked<Value> {
        self.write(||{
            let basis=&view["basis"];
            self.actual_family(actor,basis)?;
            ensure(self.reviewed_family(basis)?==*view,"STALE_PARENT")?;
            let phase=match view["state"].as_str(){
                Some("PLAN")=>"R1",Some("REVIEW")=>"R2",_=>return Err(Failure("STALE_PARENT"))
            };
            let source=json!([hash(basis)?,view["plan_receipt"]]);
            self.register_joint(basis,run,phase,4,&source)?;
            let key=store(&self.db,basis)?;
            let mut record=json!({"basis":key,"plan_receipt":view["plan_receipt"],"run":run,"answer":answer});
            self.db.execute_batch("CREATE TABLE IF NOT EXISTS family_review(
                basis TEXT NOT NULL REFERENCES object(hash),phase TEXT NOT NULL,receipt TEXT NOT NULL REFERENCES object(hash),
                PRIMARY KEY(basis,phase));
              CREATE TABLE IF NOT EXISTS family_attempt(receipt TEXT PRIMARY KEY REFERENCES object(hash));")?;
            let check=if let Some(code)=failed{Err(Failure(code))}
                else if phase=="R1"{family::validate_plan(&view["goals"],answer).map_err(Failure)}
                else{
                    let plan=self.stage_receipt(basis,"R1")?.ok_or(CHANGED)?;
                    if plan["run"]["profile_sha256"]==run["profile_sha256"]{Err(Failure("PI_RECEIPT"))}
                    else {family::validate_review(&view["goals"],&view["plan"],&self.parent_files(basis)?,answer).map_err(Failure)}
                };
            if let Err(error)=check{
                record["stopped"]=json!(error.code());
                let receipt=store(&self.db,&record)?;
                self.db.execute("INSERT INTO family_attempt VALUES(?)",[&receipt])?;
                issues::track(&self.db,basis,"family",Some(&receipt))?;
                return Ok(json!({"stopped":error.code(),"audit":receipt}))
            }
            let receipt=store(&self.db,&record)?;
            issues::track(&self.db,basis,"family",None)?;
            self.db.execute("INSERT INTO family_review VALUES(?,?,?)",params![key,phase,receipt])?;
            self.reviewed_family(basis)
        })
    }

    fn family_signature(&self, root: &str, packet: &str) -> Checked<Option<Value>> {
        if !self.db.table_exists(None, "family_approval")? {
            return Ok(None);
        }
        let seal: Option<String> = self
            .db
            .query_row(
                "SELECT seal FROM family_approval WHERE task=? AND packet=?",
                params![root, packet],
                |r| r.get(0),
            )
            .optional()?;
        let Some(seal) = seal else { return Ok(None) };
        let mut signed = object(&self.db, &seal)?;
        ensure(
            signed["task"] == root && signed["packet"] == packet,
            "STALE_PARENT",
        )?;
        let owner = text(&signed["actor"])?;
        let request = text(&signed["request"])?;
        let signature = hash(&json!(["confirm_family", root, signed["receipt"]]))?;
        let prior = self.replay(owner, request, &signature)?.ok_or(CHANGED)?;
        ensure(prior["seal"] == seal, "STALE_PARENT")?;
        signed["seal"] = json!(seal);
        Ok(Some(signed))
    }

    /// Explicit owner action. A normal G1 reply or a model's "resolved"
    /// field cannot create this record, even on an already approved split.
    pub fn confirm_family(
        &self,
        actor: &str,
        root: &str,
        request: &str,
        receipt: &str,
        now: i64,
    ) -> Checked<Value> {
        self.write(||{
            self.split_owner(actor,root)?;
            let item=object(&self.db,receipt)?;
            let basis=object(&self.db,text(&item["basis"])?)?;
            ensure(basis["parent"]["task"]==root && item["run"]["phase"]=="R2","STALE_PARENT")?;
            self.actual_family(actor,&basis)?;
            let view=self.reviewed_family(&basis)?;
            ensure(view["receipt"]==receipt,"STALE_PARENT")?;
            let signature=hash(&json!(["confirm_family",root,receipt]))?;
            if let Some(prior)=self.replay(actor,request,&signature)?{
                ensure(view["approval"]["seal"]==prior["seal"],"STALE_PARENT")?;
                return Ok(prior)
            }
            ensure(view["state"]=="HUMAN","ALREADY_SIGNED")?;
            let packet=text(&basis["parent"]["packet"])?;
            let seal=store(&self.db,&json!({"task":root,"packet":packet,"actor":actor,"request":request,
                 "time":now,"receipt":receipt,"basis":item["basis"]}))?;
            self.db.execute_batch("CREATE TABLE IF NOT EXISTS family_approval(
                task TEXT NOT NULL REFERENCES task(id),packet TEXT NOT NULL,seal TEXT NOT NULL REFERENCES object(hash),
                PRIMARY KEY(task,packet))")?;
            self.db.execute("INSERT INTO family_approval VALUES(?,?,?)",params![root,packet,seal])?;
            let result=json!({"state":"CLOSED","seal":seal,"receipt":receipt,"task":root});
            self.remember(actor,request,&signature,&result)?;
            self.event(root,now,"FAMILY_APPROVED")?;
            ensure(self.reviewed_family(&basis)?["approval"]["seal"]==seal,"READBACK_MISMATCH")?;
            self.release_successor(root,now)?;
            Ok(result)
        })
    }

    pub(in crate::workflow) fn signed_family(
        &self,
        root: &str,
        packet: &str,
    ) -> Checked<Option<Value>> {
        let Some(signed) = self.family_signature(root, packet)? else {
            return Ok(None);
        };
        let basis = object(&self.db, text(&signed["basis"])?)?;
        self.actual_family(text(&signed["actor"])?, &basis)?;
        let view = self.reviewed_family(&basis)?;
        ensure(
            view["state"] == "CLOSED" && view["approval"] == signed,
            "STALE_PARENT",
        )?;
        Ok(Some(
            json!({"state":"CLOSED","receipt":signed["receipt"],"seal":signed["seal"]}),
        ))
    }
}
