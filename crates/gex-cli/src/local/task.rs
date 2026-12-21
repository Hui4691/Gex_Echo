//! The stdio caller is the local owner. It can name a registered source,
//! never a path, actor, runtime, review policy or model result.
use super::*;
use gex_engine::Engine;
use gex_runtime::Client;
use gex_storage::workflow::Reply;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

pub struct Tasks {
    local: Mutex<Local>,
    sources: Value,
    queue: mpsc::SyncSender<String>,
    cancel: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

fn drive(local: &Local, task: &str, cancel: &AtomicBool) -> Result<(), String> {
    let routes = local.flow.routes();
    let engine = Engine {
        flow: &local.flow,
        client: Client {
            routes,
            isolated: false,
            cancel,
        },
    };
    while !cancel.load(Ordering::Relaxed) {
        let st = local.flow.status("local", task).map_err(|e| e.code())?;
        if !matches!(st["state"].as_str(), Some("WORK" | "PLAN" | "REVIEW")) {
            if let Some(card) = local
                .flow
                .linked_card("local", task)
                .map_err(|e| e.code())?
            {
                local.present(&card)?;
            }
            break;
        }
        engine.step(task)?;
    }
    Ok(())
}

impl Drop for Tasks {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.queue.try_send(String::new());
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            eprintln!("WORKER_FAILED");
        }
    }
}

fn string<'a>(obj: &'a Value, key: &str) -> Result<&'a str, String> {
    obj[key].as_str().ok_or_else(|| "BAD_REQUEST".into())
}
fn int(obj: &Value, key: &str) -> Result<i64, String> {
    obj[key].as_i64().ok_or_else(|| "BAD_REQUEST".into())
}
fn generated_id(prefix: &str) -> Result<String, String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| "NO_ENTROPY".to_owned())?;
    Ok(format!("{prefix}_{:016x}", u64::from_le_bytes(bytes)))
}

impl Tasks {
    pub fn open(root: &Path, path: Option<PathBuf>) -> Result<Self, String> {
        let sources = if let Some(p) = path {
            let p = std::path::absolute(p).map_err(|_| "UNSAFE_PATH")?;
            gex_platform::decode(&read_regular(&p, 2 * 1024 * 1024, false)?)?
        } else {
            json!({})
        };
        for item in sources.as_object().ok_or("BAD_SOURCE")?.values() {
            if item
                .as_object()
                .is_none_or(|obj| obj.keys().any(|k| !matches!(k.as_str(), "title" | "body")))
                || !item["title"].is_string()
                || item.get("body").is_some_and(|v| !v.is_string())
            {
                return Err("BAD_SOURCE".into());
            }
        }
        let local = Local::open(root)?;
        let runner = Local::with_guard(
            Project::load(root)?,
            local._guard.try_clone().map_err(|_| "PROJECT_BUSY")?,
        )?;
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (queue, rx) = mpsc::sync_channel::<String>(128);
        let worker = thread::Builder::new()
            .name("gex-task-worker".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let Ok(task) = rx.recv() else { break };
                    if !task.is_empty()
                        && let Err(code) = drive(&runner, &task, &stop)
                        && code != "INTERRUPTED"
                    {
                        eprintln!("task worker {code}");
                    }
                }
            })
            .map_err(|_| "WORKER_FAILED")?;
        Ok(Self {
            local: Mutex::new(local),
            sources,
            queue,
            cancel,
            worker: Some(worker),
        })
    }
    pub fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
        let local = self.local.lock().map_err(|_| "PROJECT_BUSY")?;
        let flow = &local.flow;
        let actor = "local";
        let task = || string(args, "task_id");
        let result = match name {
            "lookup" => flow.lookup(actor, string(args, "external_id")?),
            "open_work" => flow.status(actor, task()?),
            "read_manifest" => flow.manifest(actor, task()?),
            "read_artifact" => flow.artifact(
                actor,
                task()?,
                int(args, "generation")?,
                string(args, "candidate")?,
            ),
            "poll_review" => flow.events(actor, task()?, int(args, "after_event")?),
            "resume" => flow.resume(actor, args),
            "create_task" => {
                let key = args["source_ref"].as_str().unwrap_or_default();
                let external = if args["external_id"].as_str().unwrap_or_default().is_empty() {
                    generated_id("internal")?
                } else {
                    args["external_id"].as_str().unwrap().to_owned()
                };
                let request_id = if args["request_id"].as_str().unwrap_or_default().is_empty() {
                    generated_id("request")?
                } else {
                    args["request_id"].as_str().unwrap().to_owned()
                };
                let (origin, request) = if !key.is_empty() {
                    let item = self.sources.get(key).ok_or("NOT_AVAILABLE")?;
                    (
                        key.to_owned(),
                        New {
                            title: string(item, "title")?.into(),
                            body: item["body"].as_str().map(str::to_string),
                            file: None,
                            frame_trial: false,
                            trial_g2: false,
                            revision: false,
                            implementation: vec![],
                        },
                    )
                } else {
                    let title = string(args, "title")?;
                    (
                        format!("direct:{external}"),
                        New {
                            title: title.into(),
                            body: args["body"].as_str().map(str::to_string),
                            file: None,
                            frame_trial: false,
                            trial_g2: false,
                            revision: false,
                            implementation: vec![],
                        },
                    )
                };
                let (_, source) = local.snapshot(&request)?;
                let mut result = flow
                    .create(actor, &external, &origin, &request_id, &source, now()?)
                    .map_err(|e| e.code())?;
                result["external_id"] = json!(external);
                result["request_id"] = json!(request_id);
                Ok(result)
            }
            "supply_input" | "record_reply" => {
                let supply_input = name == "supply_input";
                let input = Reply {
                    actor,
                    task: task()?,
                    generation: int(args, "generation")?,
                    rev: int(args, "rev")?,
                    request_id: string(args, "request_id")?,
                    message: string(args, if supply_input { "answer" } else { "reply" })?,
                    supply_input,
                };
                // Linked cards keep the same notice and local-file checks as CLI replies.
                let card = flow.linked_card(actor, input.task).map_err(|e| e.code())?;
                if let Some(cid) = &card {
                    let status = flow.status(actor, input.task).map_err(|e| e.code())?;
                    if status["rev"] == input.rev {
                        flow.require_notice(cid, input.task, input.rev)
                            .map_err(|e| e.code())?;
                        if status["state"] == "HUMAN" {
                            local.present(cid)?;
                        }
                    }
                }
                let result = flow.reply(&input, now()?);
                if let (Ok(status), Some(cid)) = (&result, &card)
                    && !matches!(status["state"].as_str(), Some("WORK" | "PLAN" | "REVIEW"))
                {
                    local.present(cid)?;
                }
                result
            }
            _ => return Err("NOT_AVAILABLE".into()),
        }
        .map_err(|e| e.code())?;
        if matches!(
            name,
            "resume" | "supply_input" | "record_reply" | "create_task"
        ) && matches!(result["state"].as_str(), Some("WORK" | "PLAN" | "REVIEW"))
        {
            self.queue
                .try_send(string(&result, "task_id")?.into())
                .map_err(|_| "WORKER_BUSY")?;
        }
        Ok(result)
    }
}
