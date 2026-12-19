//! A request to reconsider a parent decision is never an approval.
//! The fresh split signature binds the exact tasks that may be carried.
use super::*;

fn signature(root: &str, rule: &str, binding: &str, reason: &str) -> Checked<String> {
    hash(&json!(["revise_split/1", root, rule, binding, reason]))
}

impl Workflow {
    pub fn revise_family(
        &self,
        root: &str,
        rule: &str,
        binding: &str,
        request: &str,
        reason: &str,
        now: i64,
    ) -> Checked<Value> {
        let actor = "local";
        self.write(||{
            self.split_owner(actor,root)?;
            let card=self.latest_card()?.ok_or(Failure("WRONG_CARD"))?;
            ensure(card.starts_with("local_") && self.db.prepare(
                "SELECT 1 FROM board_link WHERE task=? AND card=? AND pane=card")?.exists(params![root,card])?,"WRONG_CARD")?;
            let reason=reason.trim();
            ensure(reason.chars().take(8001).count()<=8000,"BAD_REPLY")?;
            ensure(!reason.is_empty(),"REASON_REQUIRED")?;
            let digest=signature(root,rule,binding,reason)?;
            if let Some(prior)=self.replay(actor,request,&digest)?{
                ensure(prior["version"]==self.version(root)? && self.active(root)?.state!="APPROVED","STALE_PARENT")?;
                return Ok(prior);
            }
            let before=self.split_manifest(actor,root)?;
            let impact=self.impact_inner(root,rule,&before)?;
            ensure(impact["binding"]==binding,"STALE")?;
            let preserved=self.preservation(&before,&impact)?;
            let pending=self.stop_affected(&before,&impact,now)?;
            let key=store(&self.db,&json!({"pending":pending,"preserved":preserved,"before":before,"impact":impact,"request":request,"reason":reason,"scope":self.scope}))?;
            let mut source=object(&self.db,text(&before["parent"]["version"])?)?;
            source["family_revision"]=json!(key);
            source["revision"]=json!(true);
            if source.get("clarifications").is_none(){source["clarifications"]=json!([]);}
            if source.get("parent_note_start").is_none(){
                source["parent_note_start"]=json!(source["clarifications"].as_array().ok_or(CHANGED)?.len());
            }
            source["clarifications"].as_array_mut().ok_or(CHANGED)?.push(json!({
                "question":format!("复核父决定 {rule}，只变更这条决定，保留其他决定及适用范围。原决定：{}，原验收：{}",text(&impact["rule"]["decision"])?,text(&impact["rule"]["test"])?),
                "answer":reason}));
            self.db.execute("UPDATE review_path SET required=4 WHERE task=?",[root])?;
            self.db.execute("UPDATE board_link SET settled=0 WHERE task=?",[root])?;
            self.replace(root,1,&source,now)?;
            for entry in impact["published_versions"].as_array().ok_or(CHANGED)?{
                ensure(!self.db.prepare("SELECT 1 FROM published_memory WHERE version=?")?.exists([entry["version"].as_i64().ok_or(CHANGED)?])?,"STALE_PARENT")?;
            }
            let ack=json!({"state":"REVIEW_REQUESTED","root":root,"revision":key,"version":self.version(root)?,
                "binding":binding,"next":"G1","affected":impact["affected"],"outside":impact["outside"],"other_tasks":impact["other_tasks"],"retired":impact["published_versions"]});
            self.remember(actor,request,&digest,&ack)?;
            Ok(ack)
        })
    }

    pub(in crate::workflow::portfolio) fn bind_revision(
        &self,
        source: &Value,
        offer: &mut Value,
    ) -> Checked<()> {
        let Some(key) = source.get("family_revision") else {
            return Ok(());
        };
        let record = object(&self.db, text(key)?)?;
        let impact = &record["impact"];
        let before = &record["before"];
        let old = object(&self.db, text(&before["choice"]["offer"])?)?;
        let parent = &offer["parent"];
        let root = text(&parent["task"])?;
        let rule = text(&impact["rule"]["id"])?;
        let sig = signature(
            root,
            rule,
            text(&impact["binding"])?,
            text(&record["reason"])?,
        )?;
        let prior = self
            .replay("local", text(&record["request"])?, &sig)?
            .ok_or(CHANGED)?;
        ensure(
            prior["revision"] == *key
                && before["parent"]["task"] == root
                && record["scope"] == self.scope
                && before["owner"] == offer["owner"]
                && before["routes"] == self.fingerprint,
            "STALE_PARENT",
        )?;
        let previous = before["parent"]["decisions"].as_array().ok_or(CHANGED)?;
        let proposed = parent["decisions"].as_array().ok_or(CHANGED)?;
        ensure(previous.len() == proposed.len(), "SCOPE_CHANGED")?;
        for item in previous {
            let new = proposed
                .iter()
                .find(|n| n["id"] == item["id"])
                .ok_or(Failure("SCOPE_CHANGED"))?;
            let mut expected = item.clone();
            expected["version"] = new["version"].clone();
            if item["id"] == rule {
                ensure(item["applies_to"] == new["applies_to"], "SCOPE_CHANGED")?;
                ensure(expected != *new, "UNCHANGED_RULE")?;
            } else {
                ensure(expected == *new, "SCOPE_CHANGED")?;
            }
        }
        let proposals = offer["proposals"].as_array().ok_or(CHANGED)?;
        let rows = old["proposals"].as_array().ok_or(CHANGED)?;
        ensure(rows.len() == proposals.len(), "SCOPE_CHANGED")?;
        let mut carried = json!({});
        let mut restart = json!({});
        for (original, row) in rows.iter().zip(proposals) {
            let id = text(&original["id"])?;
            let affected = &impact["affected"][id];
            if affected["earliest"] == 1 {
                for field in [
                    "id",
                    "rules",
                    "requires",
                    "result",
                    "owner",
                    "track",
                    "independent",
                    "success",
                ] {
                    ensure(original[field] == row[field], "SCOPE_CHANGED")?;
                }
                continue;
            }
            ensure(original == row, "SCOPE_CHANGED")?;
            let member = &before["members"][id];
            let task = text(&member["task"])?;
            let head = self.head(task)?;
            if affected["earliest"] == 2 {
                let pending = &record["pending"][id];
                ensure(
                    pending["version"] == self.version(task)?
                        && pending["generation"] == head.generation
                        && head.state == "WORK"
                        && head.gate == 2,
                    "STALE_PARENT",
                )?;
                restart[id] = json!(2);
            } else {
                ensure(impact["outside"][id].is_string(), "SCOPE_CHANGED")?;
                ensure(
                    member["version"] == self.version(task)?
                        && member["packet"] == json!(head.packet)
                        && member["candidate"] == head.body["W"]["candidate"]
                        && member["gate"] == head.gate,
                    "STALE_PARENT",
                )?;
            }
            carried[id] = json!(task);
        }
        offer["revision"] = json!({"proof":record["preserved"],"receipt":key,"carried":carried,"restart":restart,"rule":rule,"before":before["selection"]});
        Ok(())
    }
    pub(in crate::workflow::portfolio) fn carry_child(
        &self,
        task: &str,
        id: &str,
        binding: &Value,
    ) -> Checked<Value> {
        let restart = &binding["revision"]["restart"][id];
        let head = self.active(task)?;
        Ok(json!({"task":task,"gate":head.gate,"retained":restart.is_null(),"restart":restart}))
    }
}
