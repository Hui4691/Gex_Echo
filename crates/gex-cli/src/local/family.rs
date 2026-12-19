//! Opt-in Linux owner commands. Never exposed as tools to a worker or reviewer.
use super::*;
use gex_core::{
    checks::{exact, text},
    workflow::Phase,
};
use gex_engine::Engine;
use gex_runtime::Client;
use gex_storage::workflow::{Reply, RevisionRequest, SplitConsent};
use std::{
    collections::BTreeMap,
    io::Read,
    sync::{Arc, atomic::AtomicBool},
};

#[derive(clap::Subcommand)]
pub enum Action {
    /// 从标准输入读取拆分方案，预览覆盖范围
    Offer,
    /// 从标准输入读取同一方案，确认 G1 稿件与拆分边界
    Split {
        candidate: String,
        offer: String,
        request: String,
    },
    /// 列出父级范围与所有子单
    List,
    /// 回查当前联验问题、交接双方和恢复条件，不发起模型调用
    Issues,
    /// 按当前父级决定预览受影响子单和需重新核对的交接
    Impact { rule: String },
    /// 从已结案的来源卡预览当前关联组受到的影响
    Upstream { rule: String, current: String },
    /// 确认预览范围并重新分析父 G1，新稿须另行签认
    Revise {
        rule: String,
        binding: String,
        request: String,
        reason: String,
        /// 当前卡号。跨组重审须从标准输入提供每组的确认摘要
        #[arg(long)]
        upstream: Option<String>,
    },
    /// 显示子单当前版本与签认依据
    Show { child: String },
    /// 推进指定子单到下一次停点
    Run { child: String },
    /// 对展示过的签认依据回复，不自动调用模型
    Reply {
        child: String,
        view: String,
        request: String,
        message: String,
    },
    /// G2 设计联验
    Mechanism { from: String, to: String },
    /// G4 交接复验，标准输入为两个子单的原文引文
    Handoff { from: String, to: String },
    /// 核验整组交付，标准输入为各交接凭证编号数组
    Review,
    /// 确认已展示的整体终验结果
    Confirm { receipt: String, request: String },
}

fn input() -> Result<Value, String> {
    let mut bytes = vec![];
    std::io::stdin()
        .take(MAX_SOURCE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "INVALID_INPUT")?;
    if bytes.len() > MAX_SOURCE {
        return Err("SOURCE_TOO_LARGE".into());
    }
    Ok(gex_platform::decode(&bytes)?)
}

impl Local {
    fn member(&self, group: &Value, id: &str) -> Result<(Value, Option<Vec<u8>>), String> {
        let task = text(&group["members"][id]["task"]).map_err(|_| "UNKNOWN_CHILD")?;
        let mut st = self.flow.status("local", task).map_err(|e| e.code())?;
        let rev = st["rev"].as_i64().ok_or("STALE")?;
        let docs = self.flow.documents(task, rev).map_err(|e| e.code())?;
        let binding = digest(&json!([
            "child-review/1",
            group["selection"],
            id,
            task,
            rev,
            st["generation"],
            st["candidate"],
            st["version"],
            st["review_gates"]
        ]))?;
        let archive = progress::child(&self.project, &mut st, id, &docs)?;
        st["view"] = json!(binding);
        Ok((st, archive))
    }
    pub fn family(&self, card: &str, action: Action) -> Result<Value, String> {
        if !card.starts_with("local_") || self.flow.routes()["transport"] != "paired-v1" {
            return Err("WRONG_CHANNEL".into());
        }
        let st = self.flow.card_status(card, card).map_err(|e| e.code())?;
        let task = text(&st["task_id"])?;
        if let Action::Upstream { rule, current } = &action {
            return self
                .flow
                .upstream_impact(task, rule, current)
                .map_err(|e| e.code().to_string());
        }
        if let Action::Revise {
            rule,
            binding,
            request,
            reason,
            upstream,
        } = &action
        {
            let confirmations = upstream.as_ref().map(|_| input()).transpose()?;
            let related = upstream.as_deref().zip(confirmations.as_ref());
            let result = self
                .flow
                .revise_family(
                    task,
                    RevisionRequest {
                        rule,
                        binding,
                        request,
                        reason,
                        related,
                    },
                    now()?,
                )
                .map_err(|e| e.code())?;
            self.present(card)?;
            return Ok(result);
        }
        if self.flow.latest_card().map_err(|e| e.code())?.as_deref() != Some(card) {
            return Err("WRONG_CARD".into());
        }
        if st["state"] == "APPROVED"
            && let Action::Split {
                candidate,
                offer,
                request,
            } = &action
        {
            let prior = self
                .flow
                .replay_split(
                    task,
                    SplitConsent {
                        actor: "local",
                        request,
                        approve_candidate: candidate,
                        approve_split: offer,
                    },
                    &input()?,
                )
                .map_err(|e| e.code())?;
            self.present(card)?;
            return Ok(prior);
        }
        if matches!(action, Action::Offer | Action::Split { .. }) {
            self.flow
                .require_notice(card, task, st["rev"].as_i64().ok_or("STALE")?)
                .map_err(|e| e.code())?;
            self.present(card)?;
            let offer = self
                .flow
                .split_offer("local", task, &input()?)
                .map_err(|e| e.code())?;
            if let Action::Split {
                candidate,
                offer: key,
                request,
            } = action
            {
                let result = self
                    .flow
                    .confirm_split(
                        SplitConsent {
                            actor: "local",
                            request: &request,
                            approve_candidate: &candidate,
                            approve_split: &key,
                        },
                        &offer,
                        now()?,
                    )
                    .map_err(|e| e.code())?;
                self.present(card)?;
                return Ok(result);
            }
            return Ok(offer);
        }
        let group = self
            .flow
            .family_manifest("local", task)
            .map_err(|e| e.code())?;
        let cancel = Arc::new(AtomicBool::new(false));
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            signal_hook::flag::register(signal, Arc::clone(&cancel)).map_err(|_| "SIGNAL_SETUP")?;
        }
        let engine = Engine {
            flow: &self.flow,
            client: Client {
                routes: self.flow.routes(),
                isolated: true,
                cancel: &cancel,
            },
        };
        let id = |key: &str| text(&group["members"][key]["task"]).map_err(|_| "UNKNOWN_CHILD");
        let archive = |key: &str| {
            self.member(&group, key)?
                .1
                .ok_or_else(|| String::from("NO_DELIVERY"))
        };
        match action {
            Action::Upstream { .. }
            | Action::Revise { .. }
            | Action::Offer
            | Action::Split { .. } => Err("WRONG_STATE".into()),
            Action::List => Ok(group),
            Action::Impact { rule } => Ok(self
                .flow
                .family_impact("local", task, &rule)
                .map_err(|e| e.code())?),
            Action::Issues => Ok(self
                .flow
                .family_issues("local", task)
                .map_err(|e| e.code())?),
            Action::Show { child } => Ok(self.member(&group, &child)?.0),
            Action::Run { child } => {
                let member = id(&child)?;
                let mut state = self.flow.status("local", member).map_err(|e| e.code())?;
                while Phase::for_state(text(&state["state"])?).is_some() {
                    let updated = engine.step(member)?;
                    if updated["rev"] == state["rev"] {
                        return Err("NO_PROGRESS".into());
                    }
                    state = updated;
                }
                Ok(self.member(&group, &child)?.0)
            }
            Action::Reply {
                child,
                view,
                request,
                message,
            } => {
                let (current, _) = self.member(&group, &child)?;
                if current["view"] != view {
                    return Err("STALE".into());
                }
                let answer = message
                    .strip_prefix("补充：")
                    .or_else(|| message.strip_prefix("补充:"));
                let reply = Reply {
                    actor: "local",
                    task: id(&child)?,
                    generation: current["generation"].as_i64().ok_or("STALE")?,
                    rev: current["rev"].as_i64().ok_or("STALE")?,
                    request_id: &request,
                    message: answer.unwrap_or(&message).trim(),
                    supply_input: answer.is_some(),
                };
                self.flow.reply(&reply, now()?).map_err(|e| e.code())?;
                Ok(self.member(&group, &child)?.0)
            }
            Action::Mechanism { from, to } => {
                Ok(engine.review_mechanism("local", id(&from)?, id(&to)?)?)
            }
            Action::Handoff { from, to } => {
                let quotes = input()?;
                exact(&quotes, &["from", "to"])?;
                let result = engine.audit_delivery_pair(
                    "local",
                    id(&from)?,
                    id(&to)?,
                    [&archive(&from)?, &archive(&to)?],
                    [text(&quotes["from"])?, text(&quotes["to"])?],
                )?;
                Ok(
                    json!({"receipt":result["receipt"],"review":result["review"],"result":result["result"]}),
                )
            }
            Action::Review => {
                let receipts: Vec<String> =
                    serde_json::from_value(input()?).map_err(|_| "BAD_EDGE")?;
                let mut files = BTreeMap::new();
                for key in group["members"].as_object().ok_or("INCOMPLETE_SET")?.keys() {
                    files.insert(key.clone(), archive(key)?);
                }
                Ok(engine.review_family("local", task, &files, &receipts)?)
            }
            Action::Confirm { receipt, request } => {
                for key in group["members"].as_object().ok_or("INCOMPLETE_SET")?.keys() {
                    archive(key)?;
                }
                let result = self
                    .flow
                    .confirm_family("local", task, &request, &receipt, now()?)
                    .map_err(|e| e.code())?;
                self.present(card)?;
                Ok(result)
            }
        }
    }
}
