//! Explicit Linux deployment. Configuration comes only from the operator.
//! Route identity remains readable during gateway outages. Run-time checks
//! happen on every invocation, before sending any part of a model prompt.
use super::*;
mod config;
mod files;
mod worker;

const MISSING: &str = "PI_ROUTE_REQUIRED";
fn string(v: &Value) -> Result<&str> {
    v.as_str().filter(|s| !s.is_empty()).ok_or("ROUTE_CONFIG")
}
fn path(v: &Value) -> Result<&Path> {
    Ok(Path::new(string(v)?))
}

pub fn active_routes() -> Result<Value> {
    let file = env::var_os("GEX_AGENT_ROUTES").ok_or(MISSING)?;
    let raw = read_regular(Path::new(&file), 16384, true)?;
    let mut pair = gex_platform::decode(&raw)?;
    config::validate_pair(&pair)?;
    pair["transport"] = json!("paired-v1");
    pair["worker"]["harness"] = json!("codex");
    pair["worker"]["family"] = json!("openai");
    pair["reviewer"]["harness"] = json!("pi");
    pair["reviewer"]["family"] = json!(match string(&pair["reviewer"]["model"])? {
        "workbuddy/glm-5.3-flash" => "glm",
        "agy-cli/gemini-4-neon" => "gemini",
        _ => return Err("PI_MODEL_MISMATCH"),
    });
    Ok(pair)
}

fn checked(routes: &Value) -> Result<pi::Route<'_>> {
    let w = &routes["worker"];
    let r = &routes["reviewer"];
    let binary = path(&r["binary"])?;
    let worker = path(&w["binary"])?;
    let endpoint = path(&r["socket"])?;
    files::verify_files(worker, binary, path(&w["socket"])?, endpoint)?;
    Ok(pi::Route {
        worker,
        binary,
        endpoint,
        model: string(&r["model"])?,
        family: string(&r["family"])?,
        worker_family: string(&w["family"])?,
        thinking: string(&r["thinking"])?,
        images: r["images"] == true,
        timeout: Duration::from_secs(r["timeout_secs"].as_u64().ok_or("PI_TIMEOUT")?),
    })
}

pub fn doctor() -> Result<Value> {
    let pair = active_routes()?;
    let reviewer = checked(&pair)?;
    let cancel = AtomicBool::new(false);
    reviewer.probe(&cancel)?;
    worker::probe(&pair["worker"], &cancel)?;
    Ok(
        json!({"codex":true,"pi":true,"worker":pair["worker"]["model"],
        "reviewer":reviewer.model,"family":reviewer.family,"image_declared":reviewer.images,
        "image_verified":false,"provider_verified":false,"transport":"paired-v1"}),
    )
}

pub(super) fn run(
    client: &Client<'_>,
    phase: &str,
    prompt: &str,
    binding: &str,
    timeout: Duration,
    images: &[&[u8]],
) -> Result<Reply> {
    if *client.routes != active_routes()? {
        return Err("ROUTE_CHANGED");
    }
    let pair = client.routes;
    let reviewer = checked(pair)?;
    let start = Instant::now();
    let mut reply = match phase {
        "W" => {
            worker::probe(&pair["worker"], client.cancel)?;
            worker::invoke(
                &pair["worker"],
                client.cancel,
                prompt,
                binding,
                start.checked_add(timeout).ok_or(BLOCKED)?,
                images,
            )?
        }
        "R1" | "R2" => {
            let mut r = reviewer;
            r.probe(client.cancel)?;
            r.timeout = r.timeout.min(timeout.saturating_sub(start.elapsed()));
            let answer = r.run_media(phase, prompt, binding, client.cancel, None, images)?;
            let meter = &answer.evidence["meter"];
            if meter["model"] != r.model
                || meter["requests"].as_array().is_none_or(|a| a.len() != 1)
                || !meter["input_tokens"].is_u64()
                || !meter["output_tokens"].is_u64()
            {
                return Err("PI_RECEIPT");
            }
            answer
        }
        _ => return Err(BLOCKED),
    };
    if *pair != active_routes()? {
        return Err("ROUTE_CHANGED");
    }
    let actor = &pair[if phase == "W" { "worker" } else { "reviewer" }];
    reply.evidence["transport"] = json!("paired-v1");
    reply.evidence["requested_model"] = actor["model"].clone();
    reply.evidence["declared_family"] = actor["family"].clone();
    reply.evidence["provider_verified"] = json!(false);
    reply.evidence["elapsed_ms"] = json!(start.elapsed().as_millis());
    Ok(reply)
}
