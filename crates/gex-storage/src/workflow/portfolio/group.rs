//! Reconstruct the entire approved split, not just the endpoints named by
//! the caller. Every lookup is under one SQLite read or write transaction.
use super::*;
use portfolio::family;
mod approval;
mod dependencies;
mod impact;
pub(super) mod issues;
mod preservation;
mod queue;
mod related;
mod revision;

impl Workflow {
    fn split_manifest(&self, actor: &str, root: &str) -> Checked<Value> {
        self.split_owner(actor, root)?;
        let signed = self.active(root)?;
        ensure(
            signed.gate == 1 && signed.state == "APPROVED",
            "STALE_PARENT",
        )?;
        let packet = signed.packet.as_deref().ok_or(CHANGED)?;
        let reason:String=self.db.query_row(
            "SELECT c.reason FROM challenge c JOIN decision d ON d.nonce=c.nonce AND d.packet=c.packet
             WHERE c.task=? AND c.gen=? AND c.packet=? AND c.action='APPROVE'",
            params![root,signed.generation,packet],|r|r.get(0)).optional()?.ok_or(Failure("STALE_PARENT"))?;
        let key = reason
            .strip_prefix("split/1/")
            .ok_or(Failure("STALE_PARENT"))?;
        let offer = object(&self.db, key)?;
        let mut parent = offer["parent"].clone();
        ensure(
            parent["task"] == root
                && parent["generation"] == signed.generation
                && parent["candidate"] == signed.body["W"]["candidate"]
                && parent["version"] == self.version(root)?
                && offer["owner"] == actor
                && offer["scope"] == self.scope,
            "STALE_PARENT",
        )?;
        parent["state"] = json!("APPROVED");
        parent["packet"] = json!(packet);
        let children = &offer["children"];
        let choice = json!({"action":"SPLIT","parent":hash(&parent)?,"children":hash(children)?,"offer":key});
        let scope = portfolio::split(&parent, children, &choice).map_err(Failure)?;
        let selection = text(&scope["selection"])?;
        let mut members = json!({});
        for child in children.as_array().ok_or(CHANGED)? {
            let key = text(&child["id"])?;
            let task: String = if let Some(prior) = offer["revision"]["carried"][key].as_str() {
                prior.to_owned()
            } else {
                self.db
                    .query_row(
                        "SELECT task FROM binding WHERE actor=? AND external_id=?",
                        params![actor, child_alias(selection, key)?],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(Failure("ORPHAN"))?
            };
            self.split_owner(actor, &task)?;
            let a = self.active(&task)?;
            let f = dispatch::current(&self.db, &task)?.ok_or(CHANGED)?;
            ensure(
                f["task"] == root
                    && f["key"] == key
                    && f["selection"] == selection
                    && f["actor"] == actor,
                "STALE_PARENT",
            )?;
            let st = self.status_inner(&task)?;
            members[key] = json!({"task":task,"rev":st["rev"],"state":st["state"],"version":st["version"],
                 "gate":a.gate,"packet":a.packet,"candidate":a.body["W"]["candidate"],"requires":f["requires"]});
        }
        Ok(
            json!({"parent":parent,"children":children,"choice":choice,"routes":self.fingerprint,
            "members":members,"owner":actor,"selection":selection,"waves":scope["waves"]}),
        )
    }

    /// The actor can enumerate required packages even when some children
    /// are still being worked on. Only the complete set can be audited.
    pub fn family_manifest(&self, actor: &str, root: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let out = self.split_manifest(actor, root)?;
        tx.commit()?;
        Ok(out)
    }

    fn family_basis(
        &self,
        actor: &str,
        root: &str,
        packages: &Value,
        receipts: &[String],
    ) -> Checked<Value> {
        let mut manifest = self.split_manifest(actor, root)?;
        let members = manifest["members"].as_object().ok_or(CHANGED)?;
        let mut pending = BTreeSet::new();
        ensure(
            packages
                .as_object()
                .is_some_and(|v| v.len() == members.len()),
            "INCOMPLETE_SET",
        )?;
        for (id, child) in members {
            let task = text(&child["task"])?;
            ensure(
                packages[id].as_str().is_some_and(|key| {
                    key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit())
                }),
                "INCOMPLETE_SET",
            )?;
            ensure(
                child["state"] == "CLOSED" && child["gate"] == 4,
                "NO_DELIVERY",
            )?;
            dispatch::delivery_pins(&self.db, task)?;
            let chain = self.chain(task)?;
            ensure(
                chain.len() == 4
                    && chain
                        .iter()
                        .enumerate()
                        .all(|(i, a)| a.gate as usize == i + 1 && a.packet.is_some()),
                "STALE_PAIR",
            )?;
            for dep in child["requires"].as_array().ok_or(CHANGED)? {
                pending.insert((text(dep)?.to_owned(), id.clone()));
            }
        }
        let mut sorted = receipts.to_vec();
        sorted.sort();
        ensure(pending.len() == sorted.len(), "INCOMPLETE_SET")?;
        let mut edges = vec![];
        for key in &sorted {
            let report = object(&self.db, key)?;
            let ref_key = text(&report["basis"])?;
            let basis = object(&self.db, ref_key)?;
            let input = &basis["input"];
            // A carried edge can only be reused under the exact input frozen
            // by this split. prior_terminal replays the current edge below.
            if input["choice"] != manifest["choice"] {
                let offer = object(&self.db, text(&manifest["choice"]["offer"])?)?;
                let edge = &input["edge"];
                ensure(
                    offer["revision"]["proof"]["edges"][text(&edge["from"])?][text(&edge["to"])?]
                        == hash(input)?,
                    "STALE_PARENT",
                )?;
            }
            let edge = &input["edge"];
            let from = text(&edge["from"])?;
            let to = text(&edge["to"])?;
            ensure(
                pending.remove(&(from.to_owned(), to.to_owned())),
                "BAD_EDGE",
            )?;
            let saved = self
                .prior_terminal(actor, &basis)?
                .ok_or(Failure("NO_DELIVERY"))?;
            ensure(saved["receipt"] == *key, "STALE_PAIR")?;
            for (i, id) in [from, to].into_iter().enumerate() {
                ensure(
                    basis["packages"][i]["package"] == packages[id],
                    "PACKAGE_MISMATCH",
                )?;
            }
            edges.push(json!({"edge":edge,"delivery":saved["result"]["delivery"],"journey":saved["review"]["journey"]}));
        }
        ensure(pending.is_empty(), "INCOMPLETE_SET")?;
        manifest["packages"] = packages.clone();
        manifest["receipts"] = json!(sorted);
        manifest["edges"] = json!(edges);
        manifest["edge"] = json!({"family":root,"revision":1});
        Ok(manifest)
    }
    fn actual_family(&self, actor: &str, basis: &Value) -> Checked<()> {
        let root = text(&basis["parent"]["task"])?;
        let receipts: Vec<String> =
            serde_json::from_value(basis["receipts"].clone()).map_err(|_| CHANGED)?;
        ensure(
            self.family_basis(actor, root, &basis["packages"], &receipts)? == *basis,
            "STALE_PARENT",
        )
    }

    fn parent_files(&self, basis: &Value) -> Checked<Value> {
        let mut files = json!({});
        for (id, child) in basis["members"].as_object().ok_or(CHANGED)? {
            let candidate = object(&self.db, text(&child["candidate"])?)?;
            files[id] = json!(text(&candidate["files"]["prd.md"])?);
        }
        Ok(files)
    }
    pub fn prepare_family(
        &self,
        actor: &str,
        root: &str,
        packages: &Value,
        receipts: &[String],
    ) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let basis = self.family_basis(actor, root, packages, receipts)?;
        let result = self.reviewed_family(&basis)?;
        tx.commit()?;
        Ok(result)
    }
}
