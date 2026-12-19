//! Host-only split transaction. No channel, prompt or tool may synthesize
//! consent. A normal approval always follows the ordinary four-gate path.
use super::*;
use gex_core::workflow::portfolio;
mod dispatch;
mod group;
mod pair;

/// A new analysis never constitutes approval of the replacement candidate.
pub struct RevisionRequest<'a> {
    pub rule: &'a str,
    pub binding: &'a str,
    pub request: &'a str,
    pub reason: &'a str,
    pub related: Option<(&'a str, &'a Value)>,
}

/// Both approvals refer to the same owner-visible G1 and ordered split offer.
pub struct SplitConsent<'a> {
    pub actor: &'a str,
    pub request: &'a str,
    pub approve_candidate: &'a str,
    pub approve_split: &'a str,
}

impl Workflow {
    fn split_owner(&self, actor: &str, task: &str) -> Checked<()> {
        self.access(actor, task)?;
        ensure(
            actor == self.profile["owner_actor"].as_str().unwrap_or("local"),
            "FORBIDDEN",
        )?;
        ensure(
            self.routes["transport"] == "paired-v1" && self.routes["reviewer"]["harness"] == "pi",
            "WRONG_DEPLOYMENT",
        )
    }

    /// Read-only offer. Rules, versions and coverage are resolved against
    /// this G1; the caller cannot issue or supply a parent approval packet.
    pub fn split_offer(&self, actor: &str, task: &str, proposals: &Value) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let offer = self.offer_inner(actor, task, proposals)?;
        tx.commit()?;
        Ok(offer)
    }

    /// Read a completed split after an interrupted owner command. Never
    /// synthesize new consent from a child list or an existing signature.
    pub fn replay_split(
        &self,
        root: &str,
        consent: SplitConsent<'_>,
        rows: &Value,
    ) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let SplitConsent {
            actor,
            request,
            approve_candidate,
            approve_split,
        } = consent;
        self.split_owner(actor, root)?;
        let current = self.active(root)?;
        ensure(
            current.state == "APPROVED"
                && current.gate == 1
                && current.body["W"]["candidate"] == approve_candidate,
            "STALE_PARENT",
        )?;
        let binding = object(&tx, approve_split)?;
        ensure(
            binding["owner"] == actor
                && binding["parent"]["task"] == root
                && binding["proposals"] == *rows,
            "CONFLICT",
        )?;
        let preview =
            portfolio::preview_split(&binding["parent"], &binding["children"]).map_err(Failure)?;
        let offer = json!({"id":approve_split,"binding":binding,"preview":preview});
        let signature = hash(&json!([
            "approve_scope_and_split",
            offer,
            approve_candidate,
            approve_split
        ]))?;
        let group = self
            .replay(actor, request, &signature)?
            .ok_or(Failure("ALREADY_SIGNED"))?;
        ensure(group["offer"] == approve_split, "STALE_PARENT")?;
        self.check_family(root, &group)?;
        tx.commit()?;
        Ok(group)
    }

    fn offer_inner(&self, actor: &str, task: &str, proposals: &Value) -> Checked<Value> {
        self.split_owner(actor, task)?;
        let a = self.active(task)?;
        ensure(
            a.v2()
                && a.gate == 1
                && a.state == "HUMAN"
                && a.body["W"]["disposition"] == "proceed"
                && self.path(task)?.is_some_and(|(_, _, trial)| !trial),
            "SPLIT_NOT_READY",
        )?;
        let version = self.version(task)?;
        let source = object(&self.db, &version)?;
        ensure(
            source.get("family").is_none() && source.get("amendment").is_none(),
            "NESTED_SPLIT",
        )?;
        let candidate = text(&a.body["W"]["candidate"])?;
        let draft = object(&self.db, candidate)?;
        let rows = proposals.as_array().ok_or(INVALID)?;
        let rules = draft["rules"].as_array().ok_or(INVALID)?;
        let mut decisions = Vec::new();
        for rule in rules {
            let id = text(&rule["id"])?;
            let mut applies = vec![];
            for child in rows {
                if child["rules"]
                    .as_array()
                    .ok_or(INVALID)?
                    .contains(&rule["id"])
                {
                    applies.push(text(&child["id"])?);
                }
            }
            ensure(!applies.is_empty(), "MISSING_PARENT_REFERENCE")?;
            decisions.push(
                json!({"id":id,"version":candidate,"status":"active","applies_to":applies,
                  "decision":rule["behavior"],"test":rule["test"],"source":rule["source"]}),
            );
        }
        let mut children = vec![];
        let mut coverage = json!({});
        for row in rows {
            let id = text(&row["id"])?;
            ident(id)?;
            let mut child = json!({"id":id,"result":row["result"],"owner":row["owner"],"success":row["success"],
                 "track":row["track"],"independent":row["independent"],"requires":row["requires"]});
            ensure(
                matches!(row["track"].as_str(), Some("fast" | "standard")),
                "BAD_PATH",
            )?;
            let mut refs = vec![];
            for key in row["rules"].as_array().ok_or(INVALID)? {
                let d = decisions
                    .iter()
                    .find(|v| v["id"] == *key)
                    .ok_or(Failure("MISSING_PARENT_REFERENCE"))?;
                refs.push(json!({"id":key,"version":candidate,"digest":hash(d)?}));
            }
            // Inherit the exact approved G1 only when every dimension is
            // explicitly cited, and all its rules apply to this child.
            let mut covered = json!({});
            for name in ["goal", "scope", "direction", "evidence", "acceptance"] {
                if let Some(claim) = row.get(name) {
                    let quote = text(claim)?.trim();
                    let in_files = draft["files"]
                        .as_object()
                        .ok_or(INVALID)?
                        .values()
                        .any(|v| {
                            v.as_str().is_some_and(|s| {
                                s.lines().any(|line| {
                                    line.trim() == quote
                                        || line
                                            .split_inclusive(['。', '！', '？'])
                                            .any(|sent| sent.trim() == quote)
                                })
                            })
                        });
                    let in_rules = rules
                        .iter()
                        .any(|r| r["test"] == quote || r["behavior"] == quote);
                    let supported = if name == "acceptance" {
                        rules.iter().any(|r| {
                            r["test"] == quote
                                && row["rules"]
                                    .as_array()
                                    .is_some_and(|ids| ids.contains(&r["id"]))
                        })
                    } else {
                        in_files || in_rules
                    };
                    ensure(
                        supported
                            && quote.chars().any(char::is_alphanumeric)
                            && !covered
                                .as_object()
                                .ok_or(INVALID)?
                                .values()
                                .any(|v| v == quote),
                        "UNBOUND_COVERAGE",
                    )?;
                    child[name] = json!(quote);
                    covered[name] = json!(quote);
                }
            }
            if refs.len() != rules.len() {
                // Partial rules require scoped analysis, never disclose an
                // unrelated sibling's approved candidate as this child's G1.
                covered.as_object_mut().ok_or(INVALID)?.remove("scope");
            }
            coverage[id] = covered;
            child["inherits"] = json!(refs);
            children.push(child);
        }
        let mut need = source["entries"]
            .as_object()
            .ok_or(INVALID)?
            .values()
            .map(text)
            .collect::<Checked<Vec<_>>>()?
            .join("\n");
        if source.get("family_revision").is_some() {
            for entry in source["clarifications"].as_array().ok_or(CHANGED)? {
                need.push_str(&format!(
                    "\n{} {}",
                    text(&entry["question"])?,
                    text(&entry["answer"])?
                ));
            }
        }
        let parent = json!({"task":task,"need":need,"gate":1,"generation":a.generation,"seal":a.seal,"version":version,
            "candidate":candidate,"decisions":decisions,"coverage":coverage});
        let mut binding = json!({"owner":actor,"scope":self.scope,"parent":parent,"notice":self.status_inner(task)?["rev"],
               "proposals":proposals,"children":children});
        self.bind_revision(&source, &mut binding)?;
        let preview = portfolio::preview_split(&parent, &binding["children"]).map_err(Failure)?;
        Ok(json!({"id":hash(&binding)?,"binding":binding,"preview":preview}))
    }

    pub fn confirm_split(
        &self,
        consent: SplitConsent<'_>,
        offer: &Value,
        now: i64,
    ) -> Checked<Value> {
        self.write(||{
            let SplitConsent{actor,request,approve_candidate,approve_split}=consent;
            let binding=&offer["binding"];
            let mut parent=binding["parent"].clone();
            let root=text(&parent["task"])?.to_owned();
            self.split_owner(actor,&root)?;
            ensure(hash(binding)?==approve_split && offer["id"]==approve_split && binding["owner"]==actor
                && parent["candidate"]==approve_candidate,"SPLIT_NOT_CONFIRMED")?;
            let signature=hash(&json!(["approve_scope_and_split",offer,approve_candidate,approve_split]))?;
            if let Some(prior)=self.replay(actor,request,&signature)?{
                self.check_family(&root,&prior)?;
                return Ok(prior)
            }
            ensure(self.offer_inner(actor,&root,&binding["proposals"])?==*offer,"STALE")?;
            let a=self.active(&root)?;
            let reference=store(&self.db,binding)?;
            let reason=format!("split/1/{reference}");
            self.sign_scope(&root,a,request,&reason,false,now)?;
            let signed=self.head(&root)?;
            let packet=signed.packet.as_ref().ok_or(CHANGED)?;
            parent["packet"]=json!(packet);
            parent["state"]=json!("APPROVED");
            let children=&binding["children"];
            let choice=json!({"action":"SPLIT","parent":hash(&parent)?,"children":hash(children)?,"offer":reference});
            let scope=portfolio::split(&parent,children,&choice).map_err(Failure)?;
            let mut record=json!({"root":root,"packet":packet,"offer":reference,"selection":scope["selection"],
                "waves":scope["waves"],"children":{}});
            for child in children.as_array().ok_or(INVALID)? {
                let id=text(&child["id"])?;
                let item=if let Some(old)=binding["revision"]["carried"][id].as_str(){
                    self.carry_child(old,id,binding)?
                }else{self.spawn_child(&parent,child,&scope,&signed,actor,now)?};
                record["children"][id]=item;
            }
            self.remember(actor,request,&signature,&record)?;
            self.check_family(&root,&record)?;
            Ok(record)
        })
    }

    fn check_family(&self, root: &str, record: &Value) -> Checked<()> {
        let signed = self.active(root)?;
        ensure(
            signed.gate == 1
                && signed.state == "APPROVED"
                && record["packet"] == text(&json!(signed.packet))?,
            "STALE_PARENT",
        )?;
        for item in record["children"].as_object().ok_or(CHANGED)?.values() {
            let task = text(&item["task"])?;
            let family = dispatch::current(&self.db, task)?.ok_or(Failure("STALE_PARENT"))?;
            ensure(
                family["selection"] == record["selection"] && family["task"] == root,
                "STALE_PARENT",
            )?;
        }
        Ok(())
    }
    fn spawn_child(
        &self,
        parent: &Value,
        child: &Value,
        scope: &Value,
        signed: &Attempt,
        actor: &str,
        now: i64,
    ) -> Checked<Value> {
        let id = text(&child["id"])?;
        let row = &scope["children"][id];
        let alias = child_alias(text(&scope["selection"])?, id)?;
        let mut source = object(&self.db, text(&parent["version"])?)?;
        source
            .as_object_mut()
            .ok_or(CHANGED)?
            .remove("family_revision");
        // Only the signed applicable decisions are inherited. Parent-only
        // reconsideration notes can include unrelated sibling evidence.
        if let Some(offset) = source
            .as_object_mut()
            .ok_or(CHANGED)?
            .remove("parent_note_start")
        {
            let notes = source["clarifications"].as_array_mut().ok_or(CHANGED)?;
            let keep = offset.as_u64().ok_or(CHANGED)? as usize;
            ensure(keep <= notes.len(), "STALE_PARENT")?;
            notes.truncate(keep);
        }
        let inherited=parent["decisions"].as_array().ok_or(INVALID)?.iter().filter(|rule|
              rule["applies_to"].as_array().is_some_and(|a|a.contains(&child["id"])))
            .map(|rule|json!({"id":rule["id"],"decision":rule["decision"],"test":rule["test"],"source":rule["source"]})).collect::<Vec<_>>();
        let local = json!({"result":child["result"],"owner":child["owner"],"success":child["success"],
                "rules":inherited,"check":row["check"]});
        let downstream = scope["children"]
            .as_object()
            .ok_or(INVALID)?
            .iter()
            .filter(|(_, item)| {
                item["requires"]
                    .as_array()
                    .is_some_and(|ids| ids.contains(&child["id"]))
            })
            .map(|(k, _)| k)
            .collect::<Vec<_>>();
        source["family"] = json!({"task":parent["task"],"version":parent["version"],"generation":parent["generation"],
             "packet":parent["packet"],"actor":actor,"key":id,"boundary":local,"downstream":downstream,"requires":row["requires"],"selection":scope["selection"]});
        let result = self.create_inner(
            actor,
            &alias,
            "split-child",
            &format!("spawn-{alias}"),
            &source,
            now,
        )?;
        let task = text(&result["task_id"])?;
        ensure(self.version(task)? == hash(&source)?, "CHILD_COLLISION")?;
        if row["start"] == 2 {
            let mut a = self.active(task)?;
            ensure(a.gate == 1 && a.state == "WORK", "NOT_READY")?;
            ensure(self.db.execute("UPDATE job SET status='VOID' WHERE task=? AND gen=? AND phase='W' AND status='OPEN' AND fence=0",
                 params![task,a.generation])?==1,"STALE")?;
            let input = a.body["input"].clone();
            a.body = signed.body.clone();
            a.body["input"] = input;
            a.body["inheritance"] = json!({"packet":parent["packet"],"selection":scope["selection"],"task":parent["task"]});
            a.body["review"]["snapshots"] = json!([[1, a.generation, parent["candidate"]]]);
            self.update(task, &a, "HUMAN")?;
            self.event(task, now, "INHERITED_SCOPE")?;
            self.sign_scope(
                task,
                self.head(task)?,
                &alias,
                &format!("inherit/1/{}", text(&parent["packet"])?),
                true,
                now,
            )?;
        }
        Ok(json!({"task":task,"gate":row["start"],"check":row["check"]}))
    }
}

fn child_alias(selection: &str, id: &str) -> Checked<String> {
    hash(&json!(["child", selection, id]))
}

pub(crate) use dispatch::check_dispatch;

pub(super) fn needs_joint(db: &Connection, task: &str) -> Checked<bool> {
    Ok(dispatch::current(db, task)?.is_some_and(|f| {
        ["requires", "downstream"]
            .iter()
            .any(|name| f[*name].as_array().is_some_and(|a| !a.is_empty()))
    }))
}
