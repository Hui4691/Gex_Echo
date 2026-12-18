use super::*;
use gex_core::workflow::Phase;
use gex_engine::Engine;
use gex_runtime::Client;
use gex_storage::workflow::Reply;
use std::sync::{Arc, atomic::AtomicBool};

impl Local {
    pub fn run(&self) -> Result<Value, String> {
        let cid = self
            .flow
            .latest_card()
            .map_err(|e| e.code())?
            .ok_or("NO_TASK")?;
        self.advance(&cid)
    }
    fn advance(&self, cid: &str) -> Result<Value, String> {
        let mut st = self.flow.card_status(cid, cid).map_err(|e| e.code())?;
        let routes = gex_runtime::default_routes();
        let cancel = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            signal_hook::flag::register(signal, Arc::clone(&cancel)).map_err(|_| "SIGNAL_SETUP")?;
        }
        let engine = Engine {
            flow: &self.flow,
            client: Client {
                routes: &routes,
                isolated: false,
                cancel: &cancel,
            },
        };
        while Phase::for_state(st["state"].as_str().ok_or("INVALID_STATE")?).is_some() {
            if self.flow.current_card().map_err(|e| e.code())?.as_deref() != Some(cid) {
                return Err("WRONG_CARD".into());
            }
            let updated = engine.step(st["task_id"].as_str().ok_or("NO_TASK")?)?;
            if updated["rev"] == st["rev"] {
                return Err("NO_PROGRESS".into());
            }
            st = updated;
        }
        self.present(cid)
    }

    pub fn reply(&self, card: &str, rev: i64, raw: &str) -> Result<Value, String> {
        let active = self.flow.current_card().map_err(|e| e.code())?;
        let status = self
            .flow
            .card_status(card, card)
            .map_err(|_| "WRONG_CARD")?;
        if !card.starts_with("local_")
            || active.as_deref() != Some(card)
                && !(active.is_none() && status["state"] == "DEFERRED")
        {
            return Err("WRONG_CARD".into());
        }
        if status["rev"] != rev {
            return Err("STALE".into());
        }
        let task = status["task_id"].as_str().ok_or("NO_TASK")?;
        let generation = status["generation"].as_i64().ok_or("NO_TASK")?;
        self.flow
            .require_notice(card, task, rev)
            .map_err(|e| e.code())?;
        if status["state"] == "HUMAN" {
            self.present(card)?;
        }
        let raw = raw.trim();
        if raw == "重试" {
            self.flow
                .retry(task, generation, rev, now()?)
                .map_err(|e| e.code())?;
        } else {
            let answer = raw
                .strip_prefix("补充：")
                .or_else(|| raw.strip_prefix("补充:"));
            let message = answer.unwrap_or(raw).trim();
            if answer.is_some() && message.is_empty() {
                return Err("EMPTY_ANSWER".into());
            }
            let command = if answer.is_some() { "answer" } else { "reply" };
            let id = digest(&json!([card, rev, command, message]))?;
            self.flow
                .reply(
                    &Reply {
                        actor: "local",
                        task,
                        generation,
                        rev,
                        request_id: &id,
                        message,
                        supply_input: answer.is_some(),
                    },
                    now()?,
                )
                .map_err(|e| e.code())?;
        }
        self.advance(card)
    }

    pub fn change(
        &self,
        card: &str,
        rev: i64,
        command: &str,
        mut params: Value,
    ) -> Result<Value, String> {
        if self
            .flow
            .current_card()
            .map_err(|e| e.code())?
            .is_some_and(|cid| cid != card)
        {
            return Err("ACTIVE_TASK".into());
        }
        let st = self
            .flow
            .card_status(card, card)
            .map_err(|_| "WRONG_CARD")?;
        if st["rev"] != rev {
            return Err("STALE".into());
        }
        params["request_id"] = json!(digest(&json!([command, card, rev, params]))?);
        params["task_id"] = st["task_id"].clone();
        params["generation"] = st["generation"].clone();
        params["rev"] = json!(rev);
        self.flow
            .maintain("local", command, &params, now()?)
            .map_err(|e| e.code())?;
        self.present(card)
    }
}
