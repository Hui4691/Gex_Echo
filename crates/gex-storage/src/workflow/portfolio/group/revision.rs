//! A request to reconsider a parent decision is never an approval.
//! The fresh split signature binds the exact tasks that may be carried.
use super::*;

fn signature(root: &str, rule: &str, binding: &str, reason: &str) -> Checked<String> {
    hash(&json!(["revise_split/1", root, rule, binding, reason]))
}

impl Workflow {
    pub fn revise_family(&self, root: &str, args: RevisionRequest<'_>, now: i64) -> Checked<Value> {
        self.write(|| self.revise_inner(root, args, now))
    }

    fn revise_inner(&self, root: &str, args: RevisionRequest<'_>, now: i64) -> Checked<Value> {
        let actor = "local";
        let RevisionRequest {
            rule,
            binding,
            request,
            reason,
            related,
        } = args;
        self.split_owner(actor, root)?;
        let card = self.latest_card()?.ok_or(Failure("WRONG_CARD"))?;
        let here = card.starts_with("local_")
            && self
                .db
                .prepare("SELECT 1 FROM board_link WHERE task=? AND card=? AND pane=card")?
                .exists(params![root, card])?;
        ensure(
            here || related.is_some_and(|(current, _)| current == card),
            "WRONG_CARD",
        )?;
        let reason = reason.trim();
        ensure(reason.chars().take(8001).count() <= 8000, "BAD_REPLY")?;
        ensure(!reason.is_empty(), "REASON_REQUIRED")?;
        let digest = signature(root, rule, binding, reason)?;
        let digest = if let Some((current, confirmations)) = related {
            hash(&json!(["coordinated/1", digest, current, confirmations]))?
        } else {
            digest
        };
        if let Some(prior) = self.replay(actor, request, &digest)? {
            ensure(
                here && prior["version"] == self.version(root)?
                    && self.active(root)?.state != "APPROVED",
                "STALE_PARENT",
            )?;
            return Ok(prior);
        }
        let before = self.split_manifest(actor, root)?;
        let impact = self.impact_inner(root, rule, &before)?;
        ensure(impact["binding"] == binding, "STALE")?;
        if let Some((current, confirmations)) = related {
            if here {
                ensure(
                    current == card && impact["confirmations"] != json!({}),
                    "WRONG_CARD",
                )?;
            } else {
                self.check_upstream(root, current, &impact)?;
            }
            ensure(
                impact["confirmations"] == *confirmations,
                "RELATED_REVIEW_REQUIRED",
            )?;
        } else {
            ensure(
                impact["confirmations"] == json!({}),
                "RELATED_REVIEW_REQUIRED",
            )?;
        }
        let mut consent = json!({"rule":rule,"request":request,"reason":reason,"scope":self.scope,
                "binding":binding,"root":root,"related":related});
        let mut groups = json!({});
        // Build the chain backwards. Each prior revision pins the full
        // successor identity; a newly opened card cannot join this batch.
        for target in impact["review_order"]
            .as_array()
            .ok_or(CHANGED)?
            .iter()
            .rev()
        {
            let target = text(target)?;
            let view = &impact["related_groups"][target];
            let previous = self.split_manifest(actor, text(&view["parent"]["task"])?)?;
            ensure(hash(&previous)? == view["manifest"], "STALE_PARENT")?;
            let mut view = view.clone();
            view["binding"] = impact["confirmations"][target].clone();
            groups[target] = self.reopen_group(&previous, &view, &consent, Some(target), now)?;
            consent["next_group"] = groups[target].clone();
        }
        let primary = self.reopen_group(&before, &impact, &consent, None, now)?;
        self.invalidate_dependents(now)?;
        for entry in impact["published_versions"].as_array().ok_or(CHANGED)? {
            ensure(
                !self
                    .db
                    .prepare("SELECT 1 FROM published_memory WHERE version=?")?
                    .exists([entry["version"].as_i64().ok_or(CHANGED)?])?,
                "STALE_PARENT",
            )?;
        }
        ensure(
            self.db
                .prepare("SELECT 1 FROM board_link WHERE task=? AND card=?")?
                .exists(params![root, self.latest_card()?])?,
            "WRONG_CARD",
        )?;
        let ack = json!({"state":"REVIEW_REQUESTED","root":root,"revision":primary["revision"],"version":primary["version"],
                "binding":binding,"next":"G1","affected":impact["affected"],"outside":impact["outside"],"other_tasks":impact["other_tasks"],"retired":impact["published_versions"],"related":groups,"review_order":impact["review_order"]});
        self.remember(actor, request, &digest, &ack)?;
        Ok(ack)
    }

    fn reopen_group(
        &self,
        before: &Value,
        impact: &Value,
        consent: &Value,
        target: Option<&str>,
        now: i64,
    ) -> Checked<Value> {
        let root = text(&before["parent"]["task"])?;
        ensure(!self.amending(root)?, "FINISH_AMENDMENT_FIRST")?;
        let preserved = self.preservation(before, impact)?;
        let pending = self.stop_affected(before, impact, now)?;
        let mut record = consent.clone();
        record["target"] = json!(target);
        record["pending"] = pending;
        record["preserved"] = preserved;
        record["before"] = before.clone();
        record["impact"] = impact.clone();
        let key = store(&self.db, &record)?;
        let mut source = object(&self.db, text(&before["parent"]["version"])?)?;
        source["family_revision"] = json!(key);
        source["revision"] = json!(true);
        if source.get("clarifications").is_none() {
            source["clarifications"] = json!([]);
        }
        if source.get("parent_note_start").is_none() {
            source["parent_note_start"] =
                json!(source["clarifications"].as_array().ok_or(CHANGED)?.len());
        }
        let note = if target.is_some() {
            json!({"question":"跨单发布的依据已退出复用。请按当前授权资料重新核对原有父级决定及其适用范围。","answer":"仅复核受影响的范围。若缺少关键依据请提出澄清。"})
        } else {
            json!({"question":format!("复核父决定 {}，只变更这条决定，保留其他决定及适用范围。原决定：{}，原验收：{}",text(&impact["rule"]["id"])?,text(&impact["rule"]["decision"])?,text(&impact["rule"]["test"])?),"answer":consent["reason"]})
        };
        source["clarifications"]
            .as_array_mut()
            .ok_or(CHANGED)?
            .push(note);
        self.db
            .execute("UPDATE review_path SET required=4 WHERE task=?", [root])?;
        self.db
            .execute("UPDATE board_link SET settled=0 WHERE task=?", [root])?;
        self.replace_input(root, 1, &source, now, target.is_some())?;
        Ok(
            json!({"revision":key,"version":self.version(root)?,"generation":self.head(root)?.generation,"root":root}),
        )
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
        let target = record["target"].as_str();
        let rule = if target.is_some() {
            ""
        } else {
            text(&impact["rule"]["id"])?
        };
        let sig = if record["related"].is_array() {
            let from = text(&record["root"])?;
            let binding = text(&record["binding"])?;
            let current = text(&record["related"][0])?;
            let confirmations = &record["related"][1];
            if let Some(card) = target {
                ensure(confirmations[card] == impact["binding"], "STALE_PARENT")?;
            } else {
                ensure(
                    from == root
                        && impact["binding"] == binding
                        && impact["confirmations"] == *confirmations,
                    "STALE_PARENT",
                )?;
            }
            let digest = signature(
                from,
                text(&record["rule"])?,
                binding,
                text(&record["reason"])?,
            )?;
            hash(&json!(["coordinated/1", digest, current, confirmations]))?
        } else {
            signature(
                root,
                rule,
                text(&impact["binding"])?,
                text(&record["reason"])?,
            )?
        };
        let prior = self
            .replay("local", text(&record["request"])?, &sig)?
            .ok_or(CHANGED)?;
        ensure(
            target.map_or_else(
                || prior["revision"] == *key,
                |card| {
                    prior["related"][card]["revision"] == *key
                        && prior["related"][card]["root"] == root
                },
            ) && before["parent"]["task"] == root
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
            if target.is_some() && impact["parent"]["projected_versions"].is_array() {
                ensure(item["applies_to"] == new["applies_to"], "SCOPE_CHANGED")?;
            } else if item["id"] == rule {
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
        offer["revision"] = json!({"proof":record["preserved"],"receipt":key,"carried":carried,"restart":restart,"rule":impact["rule"]["id"],"before":before["selection"]});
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
