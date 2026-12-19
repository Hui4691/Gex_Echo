//! One edge of the frozen split. Both the engine and dispatch derive their
//! view from SQLite. A caller cannot supply either child's contract or packet.
use super::*;
use portfolio::{Joint, handoffs};

fn design(
    db: &Connection,
    task: &str,
    local: &Value,
    peer: &str,
    direction: &str,
) -> Checked<Value> {
    let row:Option<(i64,String,String,String,String)>=db.query_row(
        "SELECT a.gen,a.seal,a.packet,a.body,t.version FROM task t JOIN attempt a ON a.task=t.id
         JOIN challenge c ON c.task=t.id AND c.gen=a.gen AND c.packet=a.packet AND c.action='APPROVE'
         JOIN decision d ON d.nonce=c.nonce AND d.packet=c.packet
         WHERE t.id=? AND t.paused IS NULL AND a.valid=1 AND a.state='APPROVED' AND a.gate=2",
        [task],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let (generation, seal, packet, body, version) = row.ok_or(Failure("MECHANISM_REQUIRED"))?;
    let body = parse(&body)?;
    let candidate = text(&body["W"]["candidate"])?;
    let draft = object(db, candidate)?;
    let scope: String =
        db.query_row("SELECT scope FROM deployment WHERE singleton=1", [], |r| {
            r.get(0)
        })?;
    let pin = portfolio::design(
        &json!({"task_id":task,"version":version,"deployment_scope":scope,"workflow":"v2"}),
        &json!({"gate":2,"generation":generation,"candidate":candidate,"original":draft}),
    )
    .map_err(Failure)?;
    let interfaces = handoffs(
        text(&draft["files"]["design.md"])?,
        &json!({"来自":local["requires"],"交给":local["downstream"]}),
    )
    .map_err(Failure)?;
    let contract = interfaces[direction]
        .get(peer)
        .ok_or(Failure("MISSING_HANDOFF"))?;
    let key = if direction == "交给" {
        "output"
    } else {
        "input"
    };
    Ok(
        json!({"task":task,"id":local["key"],"gate":2,"gen":generation,"version":version,
        "seal":seal,"packet":packet,"design":pin,(key):contract}),
    )
}

fn pair(db: &Connection, from: &str, to: &str) -> Checked<Value> {
    let a = dispatch::current(db, from)?.ok_or(Failure("BAD_EDGE"))?;
    let b = dispatch::current(db, to)?.ok_or(Failure("BAD_EDGE"))?;
    ensure(
        a["selection"] == b["selection"]
            && a["task"] == b["task"]
            && a["actor"] == b["actor"]
            && b["requires"]
                .as_array()
                .is_some_and(|ids| ids.contains(&a["key"])),
        "BAD_EDGE",
    )?;
    let binding = object(db, text(&a["offer"])?)?;
    let mut parent = binding["parent"].clone();
    parent["packet"] = a["packet"].clone();
    parent["state"] = json!("APPROVED");
    let choice = json!({"action":"SPLIT","parent":hash(&parent)?,"children":hash(&binding["children"])?,"offer":a["offer"]});
    ensure(hash(&choice)? == a["selection"], "STALE_PARENT")?;
    let routes: String =
        db.query_row("SELECT routes FROM deployment WHERE singleton=1", [], |r| {
            r.get(0)
        })?;
    let input = json!({"routes":routes,"parent":parent,"children":binding["children"],"choice":choice,"owner":a["actor"],
       "edge":{"from":a["key"],"to":b["key"]},
       "left":design(db,from,&a,text(&b["key"])?,"交给")?,
       "right":design(db,to,&b,text(&a["key"])?,"来自")?});
    let from_id = text(&a["key"])?;
    let to_id = text(&b["key"])?;
    if let Some(old) = binding["revision"]["proof"]["edges"][from_id][to_id].as_str() {
        let previous = object(db, old)?;
        if same_pair(&input, &previous) {
            return Ok(previous);
        }
    }
    Ok(input)
}
fn same_pair(input: &Value, previous: &Value) -> bool {
    ["owner", "routes", "edge", "left", "right"]
        .iter()
        .all(|k| input[*k] == previous[*k])
        && input["parent"]["task"] == previous["parent"]["task"]
}

// Recompute from observations instead of persisting an authoritative PASS bit.
mod plan;
fn checked_plan(input: &Value, plan: &Value) -> Checked<(Value, Joint)> {
    let scope = portfolio::split(&input["parent"], &input["children"], &input["choice"])
        .map_err(Failure)?;
    let risks = plan["risks"].as_array().ok_or(CHANGED)?;
    let mut checks = vec![];
    for risk in risks {
        text(&risk["step"])?;
        text(&risk["expected"])?;
        checks.push(text(&risk["id"])?);
    }
    ensure(plan["checks"] == json!(checks), "MISSING_PLAN")?;
    let joint = Joint::freeze(&scope, &input["edge"], plan).map_err(Failure)?;
    Ok((scope, joint))
}
fn outcome(input: &Value, report: &Value) -> Checked<Value> {
    let (scope, mut joint) = checked_plan(input, &report["plan"])?;
    joint
        .before_prototype(&scope, &input["left"], &input["right"], &report["review"])
        .map_err(Failure)
}

pub(super) fn prior(db: &Connection, input: &Value) -> Checked<Option<Value>> {
    if !db.table_exists(None, "joint_review")? {
        return Ok(None);
    }
    let key: Option<String> = db
        .query_row(
            "SELECT receipt FROM joint_review WHERE basis=?",
            [hash(input)?],
            |r| r.get(0),
        )
        .optional()?;
    let Some(key) = key else { return Ok(None) };
    let record = object(db, &key)?;
    ensure(record["basis"] == hash(input)?, "STALE_PAIR")?;
    if let Some(saved) = plan::load(db, input)? {
        ensure(
            saved["plan"] == record["plan"] && saved["run"] == record["runs"][0],
            "STALE_PAIR",
        )?;
    }
    let mut answer = outcome(input, &record)?;
    for run in record["runs"]
        .as_array()
        .filter(|v| v.len() == 2)
        .ok_or(CHANGED)?
    {
        registered(db, run)?;
    }
    answer["receipt"] = json!(key);
    Ok(Some(answer))
}

pub(super) fn release(db: &Connection, from: &str, to: &str) -> Checked<String> {
    let input = pair(db, from, to)?;
    let answer = prior(db, &input)?.ok_or(Failure("MECHANISM_REQUIRED"))?;
    ensure(answer.get("ready").is_some(), "MECHANISM_REQUIRED")?;
    Ok(text(&answer["receipt"])?.to_owned())
}

impl Workflow {
    pub(super) fn authorized_pair(&self, actor: &str, from: &str, to: &str) -> Checked<Value> {
        self.split_owner(actor, from)?;
        self.split_owner(actor, to)?;
        self.active(from)?;
        self.active(to)?;
        let input = pair(&self.db, from, to)?;
        ensure(
            input["owner"] == actor && input["routes"] == self.fingerprint,
            "STALE_PAIR",
        )?;
        Ok(input)
    }
    /// Host only. Use a consistent read view, never keep a transaction across a model call.
    pub fn mechanism_input(&self, actor: &str, from: &str, to: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let input = self.authorized_pair(actor, from, to)?;
        let result =
            json!({"input":input,"previous":prior(&tx,&input)?,"frozen":plan::load(&tx,&input)?});
        tx.commit()?;
        Ok(result)
    }

    /// Resolve a release from the present signed pair, never from a caller's
    /// cached PASS. A frozen R1 plan survives a process restart.
    pub fn frozen_mechanism(&self, actor: &str, from: &str, to: &str) -> Checked<Value> {
        let tx = self.db.unchecked_transaction()?;
        validate(&tx)?;
        let answer = self.live_mechanism(actor, from, to)?;
        tx.commit()?;
        Ok(answer)
    }

    pub(super) fn live_mechanism(&self, actor: &str, from: &str, to: &str) -> Checked<Value> {
        let input = self.authorized_pair(actor, from, to)?;
        let release = prior(&self.db, &input)?.ok_or(Failure("MECHANISM_REQUIRED"))?;
        ensure(release.get("ready").is_some(), "MECHANISM_REQUIRED")?;
        for task in [from, to] {
            if self.status_inner(task)?["state"] == "CLOSED" {
                let pins = dispatch::delivery_pins(&self.db, task)?;
                let chain = self.chain(task)?;
                ensure(
                    pins.as_array()
                        .is_some_and(|ids| ids.contains(&release["receipt"]))
                        && chain.len() == 4
                        && chain
                            .iter()
                            .filter(|a| a.gate >= 3)
                            .all(|a| a.body["joint"].is_array() && a.packet.is_some()),
                    "STALE_PAIR",
                )?;
            }
        }
        let record = object(&self.db, text(&release["receipt"])?)?;
        let answer = json!({"input":input,"release":release,"plan":record["plan"],"review":record["review"]});
        Ok(answer)
    }

    /// Called only after the isolated client has verified the two wire replies.
    pub fn record_mechanism(&self, actor: &str, input: &Value, report: &Value) -> Checked<Value> {
        self.write(|| {
            let from = text(&input["left"]["task"])?;
            let to = text(&input["right"]["task"])?;
            ensure(
                self.authorized_pair(actor, from, to)? == *input,
                "STALE_PAIR",
            )?;
            ensure(prior(&self.db, input)?.is_none(), "STALE_PAIR")?;
            let stopped = report.get("stopped").is_some();
            let basis = hash(input)?;
            let runs = report["runs"]
                .as_array()
                .filter(|a| a.len() == 2 || (stopped && a.len() == 1))
                .ok_or(Failure("PI_RECEIPT"))?;
            let saved = plan::load(&self.db, input)?;
            if let Some(existing) = &saved {
                ensure(
                    runs.len() == 2
                        && existing["run"] == runs[0]
                        && existing["plan"] == report["plan"],
                    "STALE_PAIR",
                )?;
            } else {
                ensure(stopped && runs.len() == 1, "MISSING_PLAN")?;
            }
            let mut ids = BTreeSet::new();
            let mut record = report.clone();
            record["basis"] = json!(store(&self.db, input)?);
            let receipt = store(&self.db, &record)?;
            for (run, phase) in runs.iter().zip(["R1", "R2"]) {
                let source = if phase == "R1" {
                    input["edge"].clone()
                } else {
                    json!([input["left"], input["right"]])
                };
                ensure(ids.insert(text(&run["profile_sha256"])?), "PI_RECEIPT")?;
                if phase == "R2" || saved.is_none() {
                    self.register_joint(input, run, phase, 2, &source)?;
                }
            }
            self.db.execute_batch(
                "CREATE TABLE IF NOT EXISTS joint_review(
                basis TEXT PRIMARY KEY NOT NULL REFERENCES object(hash),
                receipt TEXT NOT NULL REFERENCES object(hash))",
            )?;
            if stopped {
                group::issues::track(&self.db, input, "mechanism", Some(&receipt))?;
                return Ok(json!({"stopped":report["stopped"],"audit":receipt}));
            }
            let mut answer = outcome(input, report)?;
            self.db.execute(
                "INSERT INTO joint_review VALUES(?,?)",
                params![basis, receipt],
            )?;
            let problem = answer.get("ready").is_none().then_some(receipt.as_str());
            group::issues::track(&self.db, input, "mechanism", problem)?;
            answer["receipt"] = json!(receipt);
            ensure(
                prior(&self.db, input)?.as_ref() == Some(&answer),
                "READBACK_MISMATCH",
            )?;
            Ok(answer)
        })
    }
}

mod terminal;
pub(super) fn registered(db: &Connection, run: &Value) -> Checked<()> {
    ensure(
        db.prepare(
            "SELECT 1 FROM call_record c JOIN pi_response p ON p.run=c.response_id
            WHERE c.response_id=? AND c.constraint_hash=? AND p.digest=?",
        )?
        .exists(params![
            hash(&run["run_id"])?,
            hash(run)?,
            text(&run["meter"]["requests"][0])?
        ])?,
        "PI_RECEIPT",
    )?;
    Ok(())
}
impl Workflow {
    pub(super) fn register_joint(
        &self,
        input: &Value,
        run: &Value,
        phase: &str,
        gate: u8,
        source: &Value,
    ) -> Checked<()> {
        let basis = hash(input)?;
        text(&run["profile_sha256"])?;
        let root = text(&input["parent"]["task"])?;
        let generation = input["parent"]["generation"].as_i64().ok_or(CHANGED)?;
        ensure(
            run["phase"] == phase
                && run["isolation"]["isolated"] == true
                && run["image_sha256"] == json!([])
                && run.get("tools").is_none()
                && run["fixture_only"] != true,
            "PI_RECEIPT",
        )?;
        let expected = hash(&json!([
            "joint-shadow-v1",
            hash(&input["choice"])?,
            input["edge"],
            phase,
            gate,
            hash(source)?,
            text(&run["prompt_sha256"])?
        ]))?;
        ensure(run["binding"] == expected, "UNBOUND_SOURCE")?;
        let id = hash(&json!([&basis, phase, run["run_id"]]))?;
        let label = if gate == 4 {
            "joint-G4".to_owned()
        } else {
            format!("joint-{phase}")
        };
        let manifest = store(&self.db, run)?;
        self.db.execute("INSERT INTO invocation(id,task,gen,phase,fence,context,manifest)
                 SELECT ?,?,?,?,coalesce(max(fence),0)+1,?,? FROM invocation WHERE task=? AND gen=? AND phase=?",
                 params![id,root,generation,label,id,manifest,root,generation,label])?;
        ensure(
            self.db.execute(
                "INSERT OR IGNORE INTO call_record VALUES(?,?,?)",
                params![hash(&run["run_id"])?, manifest, id],
            )? == 1,
            "RUN_MISMATCH",
        )?;
        usage::register_pi_response(&self.db, run, &self.routes["reviewer"])?;
        Ok(())
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;
    #[test]
    fn unrelated_change_never_authorizes_a_different_pair() {
        let input = json!({"owner":"local","routes":"a","left":{"packet":"p1"},"right":{"packet":"p2"},"edge":{"from":"a","to":"b"},"parent":{"task":"parent","generation":1}});
        let mut other = input.clone();
        other["parent"]["generation"] = json!(2);
        assert!(same_pair(&input, &other));
        for k in ["owner", "routes", "edge", "left", "right", "parent"] {
            let mut changed = other.clone();
            changed[k] = json!("different");
            assert!(!same_pair(&input, &changed));
        }
    }
}
