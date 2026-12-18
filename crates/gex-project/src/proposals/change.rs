use super::*;
const CORRUPT: &str = "INVALID_EVOLUTION_LEDGER";

fn snapshot(path: &Path, raw: &[u8]) -> Result<()> {
    if let Some(stored) = old(path)? {
        check(stored == raw, "BACKUP_MISMATCH")
    } else {
        create_once(path, raw)
    }
}
struct Ledger {
    file: PathBuf,
    prior: Option<Vec<u8>>,
    data: Value,
}
impl Ledger {
    fn load(root: &Path) -> Result<Self> {
        let file = root.join("ledger.json");
        let prior = old(&file)?;
        let data = if let Some(raw) = prior.as_deref() {
            decode(utf8(raw)?.as_bytes())?
        } else {
            json!({"version":1,"candidates":[],"changes":[]})
        };
        check(data["version"] == 1, CORRUPT)?;
        for list in ["candidates", "changes"] {
            let mut ids = BTreeSet::new();
            for row in data[list].as_array().ok_or(CORRUPT)? {
                let id = string(&row["id"])?;
                piece(id)?;
                check(ids.insert(id), CORRUPT)?;
            }
        }
        Ok(Self { file, prior, data })
    }
    fn store(&self) -> Result<()> {
        let body = format!("{:#}\n", self.data);
        check(body.len() <= 8 * 1024 * 1024, "LEDGER_FULL")?;
        write(&self.file, self.prior.as_deref(), body.as_bytes())
    }
    fn change(
        &mut self,
        path: &Path,
        before: &[u8],
        after: &[u8],
        mut record: Value,
    ) -> Result<Value> {
        let rows = self.data["changes"].as_array_mut().ok_or(CORRUPT)?;
        record["id"] = json!(format!(
            "CHG-{:04}-{}",
            rows.len() + 1,
            stamp("%Y%m%dT%H%M%SZ")
        ));
        record["approved_at"] = json!(now());
        record["before_revision"] = json!(sha256(before));
        record["after_revision"] = json!(sha256(after));
        let c = self.data["candidates"]
            .as_array_mut()
            .ok_or(CORRUPT)?
            .iter_mut()
            .find(|c| c["id"] == record["candidate_id"])
            .ok_or(CORRUPT)?;
        if record["action"] == "apply" {
            c["status"] = json!("applied");
            c["applied_change_id"] = record["id"].clone();
        } else {
            c["status"] = json!("rolled_back");
        }
        self.data["changes"]
            .as_array_mut()
            .ok_or(CORRUPT)?
            .push(record.clone());
        replace_owned(path, before, after)?;
        if let Err(error) = self.store() {
            if old(&self.file)? != self.prior {
                return Err("CHECK_EVOLUTION_RECOVERY");
            }
            replace_owned(path, after, before).map_err(|_| "CHECK_EVOLUTION_RECOVERY")?;
            return Err(error);
        }
        Ok(record)
    }
}
impl Projects {
    pub(crate) fn evolve(&self, name: &str, args: &Value) -> Result<Value> {
        let root = self.root.join("evolution");
        if name == "list_evolution" {
            return self.list(args, &Ledger::load(&root)?.data);
        }
        directory(&root, false)?;
        let _lock = document_lock(&root.join(".evolution.lock"))?;
        let mut ledger = Ledger::load(&root)?;
        if name == "propose_evolution" {
            let rows = ledger.data["candidates"].as_array_mut().ok_or(CORRUPT)?;
            let mut row = self.propose(args, rows.len() + 1)?;
            rows.push(row.clone());
            ledger.store()?;
            row.as_object_mut()
                .ok_or(INVALID)?
                .remove("proposed_content");
            return Ok(row);
        }
        let q = field(&args["approval_quote"], 2000)?;
        check(gate::valid_quote(q), "APPROVAL_QUOTE_REQUIRED")?;
        let history = root.join("history");
        if name == "apply_evolution" {
            self.apply(&history, &mut ledger, args, q)
        } else {
            self.rollback(&history, &mut ledger, args, q)
        }
    }
    fn apply(&self, history: &Path, ledger: &mut Ledger, a: &Value, q: &str) -> Result<Value> {
        let id = string(&a["candidate_id"])?;
        let c = array(&ledger.data["candidates"])?
            .iter()
            .find(|c| c["id"] == id)
            .ok_or("UNKNOWN_CANDIDATE")?;
        check(
            c["revision"] == a["expected_revision"] && c["revision"] == revision(c)?,
            STALE,
        )?;
        check(
            c["status"] == "ready_for_approval" && c["is_new"] == false && ready(&checks(c)?),
            "CANDIDATE_BLOCKED",
        )?;
        check(q != c["signoff"]["quote"], "SEPARATE_APPROVAL_REQUIRED")?;
        let checkpoint = self.checkpoint(c)?;
        let _lock = self.lock(&sha256(checkpoint.as_os_str().as_encoded_bytes()))?;
        let raw = bytes(&checkpoint)?;
        check(
            c["checkpoint_path"] == json!(checkpoint) && c["checkpoint_revision"] == sha256(&raw),
            STALE,
        )?;
        let body = utf8(&raw)?;
        check(
            signoff(body, field(&c["signoff"]["quote"], 4000)?)? == c["signoff"]
                && body.contains(field(&c["user_quote"], 4000)?),
            STALE,
        )?;
        let path = self.target(c)?;
        let before = bytes(&path)?;
        check(c["base_revision"] == sha256(&before), STALE)?;
        let text = string(&c["proposed_content"])?;
        field(&c["proposed_content"], MAX)?;
        if c["layer"] == "skill" {
            validate_skill(
                string(&c["target"])?
                    .strip_prefix("skill:")
                    .ok_or(INVALID)?,
                text,
            )?;
        }
        let after = text.as_bytes().to_vec();
        let folder = history.join(id);
        let backup = folder.join("target.before.md");
        snapshot(&backup, &before)?;
        snapshot(&folder.join("target.applied.md"), &after)?;
        let record = json!({"action":"apply","candidate_id":id,"target":c["target"],"approval_quote":q,"backup":backup});
        let change = ledger.change(&path, &before, &after, record)?;
        Ok(json!({"applied":true,"candidate":id,"change":change,"path":path}))
    }
    fn rollback(&self, history: &Path, ledger: &mut Ledger, a: &Value, q: &str) -> Result<Value> {
        let id = string(&a["change_id"])?;
        let changes = array(&ledger.data["changes"])?;
        let i = changes
            .iter()
            .position(|v| v["id"] == id && v["action"] == "apply")
            .ok_or("UNKNOWN_CHANGE")?;
        let applied = &changes[i];
        check(
            !changes[i + 1..]
                .iter()
                .any(|v| v["target"] == applied["target"]),
            STALE,
        )?;
        let c = array(&ledger.data["candidates"])?
            .iter()
            .find(|c| c["id"] == applied["candidate_id"])
            .ok_or(CORRUPT)?;
        check(
            c["status"] == "applied"
                && c["target"] == applied["target"]
                && c["applied_change_id"] == id,
            CORRUPT,
        )?;
        let path = self.target(c)?;
        let before = bytes(&path)?;
        check(
            applied["after_revision"] == a["expected_revision"]
                && applied["after_revision"] == sha256(&before),
            STALE,
        )?;
        let folder = history.join(string(&c["id"])?);
        let backup = folder.join("target.before.md");
        check(applied["backup"] == json!(backup), CORRUPT)?;
        let after = bytes(&backup)?;
        check(
            applied["before_revision"] == sha256(&after),
            "BACKUP_MISMATCH",
        )?;
        snapshot(&folder.join(format!("{id}.before-rollback.md")), &before)?;
        let record = json!({"action":"rollback","candidate_id":c["id"],"target":c["target"],"approval_quote":q,"rollback_of":id});
        let change = ledger.change(&path, &before, &after, record)?;
        Ok(json!({"rolled_back":true,"change":change,"path":path}))
    }
}
