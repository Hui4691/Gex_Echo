//! Independent, read-only cross-item review. Callers supply an authorized,
//! consistent ledger view and must recheck it at each invocation boundary.
//! Nothing here approves a child, writes a task, or closes the parent.
use super::*;
mod family;
mod resume;
use gex_core::{
    checks::{exact, ident},
    workflow::portfolio::{Joint, split},
};
use gex_delivery::portfolio::Child;
use std::collections::BTreeSet;

const PLAN: &str = "按原始目标和两端各自要实现的结果独立列交接风险。只返回 JSON {plan:[{id,step,expected}]}。写可复现的动作与预期，覆盖正常、异常、变更和恢复，不猜实现。";
const MECHANISM: &str = "这是原型前的设计联审。按上游 output 到下游 input 的方向逐字段比对，值不同且无已批映射即指出具体冲突。只评设计能否闭环，不要求生产执行记录；设计未说明的关键条件仍为 unknown。依照计划和共同决定核对上下游对象、ID、角色、状态、生效时机、异常、幂等与责任人。只返回 JSON {observations:[{id,status,actual}]}，严格按 plan 每个 id 恰好一项。共同决定和交接字段只作依据，写进对应 actual，不另编检查号。确认一致为 match，有缺陷为 conflict，缺证据为 unknown。后两种在 actual 中指出双方和最早错误决定。";
const DELIVERY: &str = "按计划核对两端交付引文是否实现原始目标，追踪创建、交接、消费、变更、恢复、上线顺序和历史兼容。缺证据不得通过。只返回 JSON {observations:[{id,status,actual}],resolved:布尔值,journey:{create,handoff,consume,change,recover,order,compatibility}}。逐项沿用 plan 的 id，不增删、不重复。每项观察用 match、conflict 或 unknown，轨迹各项写明核验依据。";

pub struct Trial<'a> {
    engine: &'a Engine<'a>,
    scope: Value,
    bound_tasks: Option<[String; 2]>,
    edge: Value,
    basis: Value,
    shared: Value,
    plan: Value,
    joint: Option<Joint>,
    sealed: Option<Value>,
    observations: Vec<Value>,
    attempted: bool,
    finished: bool,
    runs: Vec<Value>,
    ids: BTreeSet<String>,
    current: &'a dyn Fn() -> Result<()>,
}

impl<'a> Trial<'a> {
    pub fn new(
        engine: &'a Engine<'a>,
        parent: &Value,
        children: &Value,
        approved: &Value,
        edge: &Value,
        current: &'a dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        if !engine.client.isolated
            || engine.client.routes != engine.flow.routes()
            || engine.client.routes["transport"] != "paired-v1"
        {
            return Err("WRONG_DEPLOYMENT");
        }
        current()?;
        let scope = split(parent, children, approved)?;
        exact(edge, &["from", "to"])?;
        let from = ident(&edge["from"])?;
        let to = ident(&edge["to"])?;
        if !scope["children"][to]["requires"]
            .as_array()
            .is_some_and(|a| a.contains(&edge["from"]))
        {
            return Err("BAD_EDGE");
        }
        let mut outcomes = json!({});
        for row in children.as_array().ok_or("MISSING_LIST")? {
            let id = ident(&row["id"])?;
            if id == from || id == to {
                outcomes[id] = json!(text(&row["result"])?);
            }
        }
        let basis = json!({"need":text(&parent["need"])?,"edge":edge,"outcomes":outcomes});
        let mut shared = vec![];
        for rule in parent["decisions"].as_array().ok_or("MISSING_LIST")? {
            let applies = rule["applies_to"].as_array();
            if rule["status"] == "active"
                && applies.is_some_and(|a| a.contains(&edge["from"]) && a.contains(&edge["to"]))
            {
                let mut mapping = json!({});
                for field in gex_core::workflow::portfolio::CONTRACT {
                    if let Some(item) = rule["mapping"].get(field) {
                        exact(item, &["from", "to", "trigger"])?;
                        for key in ["from", "to", "trigger"] {
                            text(&item[key])?;
                        }
                        mapping[field] = item.clone();
                    }
                }
                shared.push(json!({"id":rule["id"],"version":rule["version"],"decision":text(&rule["decision"])?,"mapping":mapping}));
            }
        }
        Ok(Self {
            engine,
            scope,
            bound_tasks: None,
            edge: edge.clone(),
            basis,
            shared: json!(shared),
            plan: Value::Null,
            joint: None,
            sealed: None,
            observations: vec![],
            attempted: false,
            finished: false,
            runs: vec![],
            ids: BTreeSet::new(),
            current,
        })
    }
    pub fn runs(&self) -> &[Value] {
        &self.runs
    }
    pub fn observations(&self) -> &[Value] {
        &self.observations
    }
    pub fn scope(&self) -> &Value {
        &self.scope
    }

    fn ask(
        &mut self,
        phase: &str,
        gate: u8,
        contract: &str,
        context: &Value,
        source: &Value,
    ) -> Result<Value> {
        (self.current)()?;
        let payload =
            json!({"phase":phase,"gate":gate,"step":"joint","contract":contract,"context":context});
        let prompt = encode(&payload, Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
        let prompt_hash = sha256(prompt.as_bytes());
        let binding = hash(&json!([
            "joint-shadow-v1",
            self.scope["selection"],
            self.edge,
            phase,
            gate,
            hash(source)?,
            prompt_hash
        ]))?;
        let answer = self.engine.client.run(
            phase,
            &prompt,
            &binding,
            Duration::from_secs(self.engine.client.gate_secs(phase)),
            &[],
        )?;
        self.runs.push(answer.evidence);
        (self.current)()?;
        let proof = self.runs.last_mut().ok_or("MISSING_RECEIPT")?;
        proof["meter"]["prompt_bytes"] = json!(prompt.len());
        receipts::verified(
            self.engine,
            &mut self.ids,
            proof,
            phase,
            &binding,
            &prompt_hash,
            &answer.text,
        )
    }

    pub fn mechanism(&mut self, left: &Value, right: &Value) -> Result<Value> {
        self.plan_mechanism(left, right)?;
        self.check_mechanism(left, right)
    }
    fn plan_mechanism(&mut self, left: &Value, right: &Value) -> Result<()> {
        if std::mem::replace(&mut self.attempted, true) {
            return Err("STALE");
        }
        for (side, row, key) in [("from", left, "output"), ("to", right, "input")] {
            if row["id"] != self.edge[side] || row["gate"] != 2 {
                return Err("STALE_PAIR");
            }
            text(&row["design"])?;
            // Do not send host-only child records or unrelated endpoint fields.
            exact(&row[key], &gex_core::workflow::portfolio::CONTRACT)?;
            for field in gex_core::workflow::portfolio::CONTRACT {
                text(&row[key][field])?;
            }
        }
        let raw = self.ask("R1", 2, PLAN, &self.basis.clone(), &self.edge.clone())?;
        exact(&raw, &["plan"])?;
        let mut checks = vec![];
        for risk in raw["plan"].as_array().ok_or("MISSING_PLAN")? {
            exact(risk, &["id", "step", "expected"])?;
            checks.push(ident(&risk["id"])?);
            text(&risk["step"])?;
            text(&risk["expected"])?;
        }
        self.plan = json!({"checks":checks,"risks":raw["plan"],"parent":hash(&self.scope)?,"edge":hash(&self.edge)?});
        Joint::freeze(&self.scope, &self.edge, &self.plan)?;
        Ok(())
    }
    fn check_mechanism(&mut self, left: &Value, right: &Value) -> Result<Value> {
        let mut joint = Joint::freeze(&self.scope, &self.edge, &self.plan)?;
        let context = json!({"basis":self.basis,"plan":self.plan["risks"],"shared":self.shared,
            "output":left["output"],"input":right["input"]});
        let mut review = self.ask("R2", 2, MECHANISM, &context, &json!([left, right]))?;
        exact(&review, &["observations"])?;
        self.bind(&mut review, left, right)?;
        self.observations.push(review.clone());
        let mut result = joint.before_prototype(&self.scope, left, right, &review)?;
        if result.get("ready").is_some() {
            self.sealed = Some(context);
            self.joint = Some(joint);
        }
        result["simulation"] = json!(true);
        Ok(result)
    }
    fn bind(&self, r: &mut Value, left: &Value, right: &Value) -> Result<()> {
        r["plan"] = json!(hash(&self.plan)?);
        r["from"] = json!(hash(left)?);
        r["to"] = json!(hash(right)?);
        Ok(())
    }

    /// Only the two approved G4 excerpts supplied by the authorized host
    /// are disclosed. Verify the full archives locally before any Pi call.
    pub fn delivery(
        &mut self,
        children: [&Child<'_>; 2],
        quotes: [&str; 2],
    ) -> Result<(&Joint, Value)> {
        if std::mem::replace(&mut self.finished, true) {
            return Err("STALE");
        }
        let (context, packages) = self.prepare_delivery(children, quotes)?;
        self.inspect_delivery(&context, &packages)
    }
    fn prepare_delivery(
        &self,
        children: [&Child<'_>; 2],
        quotes: [&str; 2],
    ) -> Result<(Value, Vec<Value>)> {
        let mut context = self.sealed.clone().ok_or("MECHANISM_REQUIRED")?;
        let mut packages = vec![];
        for ((side, child), quote) in ["from", "to"].into_iter().zip(children).zip(quotes) {
            let index = usize::from(side == "to");
            let key = text(&self.edge[side])?;
            let task = self
                .bound_tasks
                .as_ref()
                .map_or(key, |ids| ids[index].as_str());
            if child.id != task
                || child.selection != self.scope["selection"]
                || child.status["deployment_scope"] != children[0].status["deployment_scope"]
            {
                return Err("STALE_PAIR");
            }
            let mut item = child.projection()?;
            // Only a restored, signed pair resolves a local alias to an actual
            // generated task id. Archive verification always uses the task id.
            item["id"] = json!(key);
            if quote.trim().is_empty()
                || !text(&child.rows[3]["original"]["files"]["prd.md"])?.contains(quote)
            {
                return Err("UNBOUND_SOURCE");
            }
            context["delivery"][side] = json!({"id":key,"quote":quote});
            packages.push(item);
        }
        let [left, right] = packages.as_slice() else {
            return Err("INCOMPLETE_SET");
        };
        self.joint
            .as_ref()
            .ok_or("MECHANISM_REQUIRED")?
            .check_packages(&self.scope, left, right)?;
        Ok((context, packages))
    }
    fn inspect_delivery(&mut self, context: &Value, packages: &[Value]) -> Result<(&Joint, Value)> {
        let [left, right] = packages else {
            return Err("INCOMPLETE_SET");
        };
        let mut review = self.ask("R2", 4, DELIVERY, context, &json!(packages))?;
        exact(&review, &["observations", "resolved", "journey"])?;
        self.bind(&mut review, left, right)?;
        self.observations.push(review.clone());
        let joint = self.joint.as_ref().ok_or("MECHANISM_REQUIRED")?;
        joint.delivery(&self.scope, left, right, &review)?;
        Ok((joint, review))
    }
}

impl Engine<'_> {
    /// Trusted paired runtime entry. Neither a simulated outcome nor a caller
    /// supplied pair can be submitted here. Resolve both sides from the ledger.
    pub fn review_mechanism(&self, actor: &str, from: &str, to: &str) -> Result<Value> {
        let snapshot = || {
            self.flow
                .mechanism_input(actor, from, to)
                .map_err(|e| e.code())
        };
        // Re-read after committing R1, before building an independent R2 context.
        for _ in 0..2 {
            let view = snapshot()?;
            if !view["previous"].is_null() {
                return Ok(view["previous"].clone());
            }
            let input = &view["input"];
            let current = || {
                if snapshot()? == view {
                    Ok(())
                } else {
                    Err("STALE_PAIR")
                }
            };
            let mut trial = Trial::new(
                self,
                &input["parent"],
                &input["children"],
                &input["choice"],
                &input["edge"],
                &current,
            )?;
            let frozen = &view["frozen"];
            let prior = usize::from(!frozen.is_null());
            let result = if frozen.is_null() {
                trial.plan_mechanism(&input["left"], &input["right"])
            } else {
                trial.plan = frozen["plan"].clone();
                let run = &frozen["run"];
                for field in [
                    &run["profile_sha256"],
                    &run["run_id"],
                    &run["meter"]["requests"][0],
                ] {
                    trial.ids.insert(text(field)?.to_owned());
                }
                trial.runs.push(run.clone());
                trial
                    .check_mechanism(&input["left"], &input["right"])
                    .map(|_| ())
            };
            if let Err(code) = result {
                if trial.runs.len() > prior && current().is_ok() {
                    let stopped = json!({"plan":trial.plan,"review":trial.observations.first(),"runs":trial.runs,"stopped":code});
                    self.flow
                        .record_mechanism(actor, input, &stopped)
                        .map_err(|e| e.code())?;
                }
                return Err(code);
            }
            if prior == 0 {
                self.flow
                    .freeze_mechanism_plan(
                        actor,
                        input,
                        &trial.plan,
                        trial.runs.first().ok_or("MISSING_RECEIPT")?,
                    )
                    .map_err(|e| e.code())?;
                continue;
            }
            let report = json!({"plan":trial.plan,"review":trial.observations.first().ok_or("UNRESOLVED_RISK")?,"runs":trial.runs});
            return self
                .flow
                .record_mechanism(actor, input, &report)
                .map_err(|e| e.code());
        }
        Err("STALE_PAIR")
    }
}
