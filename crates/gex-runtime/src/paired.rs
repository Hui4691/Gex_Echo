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
    pair["worker"]["family"] = json!(match string(&pair["worker"]["model"])? {
        "workbuddy/deepseek-v4.1-flash" => "deepseek",
        "gpt-5.5" => "openai",
        _ => return Err("WORKER_MODEL"),
    });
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
    worker::probe(
        &pair["worker"],
        &cancel,
        Instant::now() + Duration::from_secs(6),
    )?;
    Ok(
        json!({"codex":true,"pi":true,"worker":pair["worker"]["model"],
        "reviewer":reviewer.model,"family":reviewer.family,"image_declared":reviewer.images,
        "image_verified":false,"provider_verified":false,"transport":"paired-v1"}),
    )
}

pub(super) fn run<'h>(
    client: &Client<'_>,
    phase: &str,
    prompt: &str,
    binding: &str,
    timeout: Duration,
    images: &[&[u8]],
    handler: Option<&'h mut pi::Handler<'h>>,
) -> Result<Reply> {
    let start = Instant::now();
    let deadline = start.checked_add(timeout).ok_or(BLOCKED)?;
    if *client.routes != active_routes()? {
        return Err("ROUTE_CHANGED");
    }
    let pair = client.routes;
    let reviewer = checked(pair)?;
    let mut reply = match phase {
        "W" => {
            worker::probe(&pair["worker"], client.cancel, deadline)?;
            worker::invoke(
                &pair["worker"],
                client.cancel,
                prompt,
                binding,
                deadline,
                images,
                handler,
            )?
        }
        "R1" | "R2" => {
            let mut r = reviewer;
            let end = deadline.min(start + r.timeout);
            r.probe_until(client.cancel, end)?;
            r.timeout = end
                .checked_duration_since(Instant::now())
                .filter(|s| !s.is_zero())
                .ok_or("RUNTIME_TIMEOUT")?;
            let staged = handler.is_some();
            let answer = r.run_media(
                phase,
                prompt,
                binding,
                client.cancel,
                handler.map(|h| (true, h)),
                images,
            )?;
            let meter = &answer.evidence["meter"];
            let tools = meter["tools"].as_u64().ok_or("PI_RECEIPT")?;
            if (if staged {
                !(1..=14).contains(&tools)
            } else {
                tools != 0
            }) || meter["model"] != r.model
                || !gex_core::pi_turns_match(meter, tools as usize)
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
    // A fresh profile is observable, a complete list of what the CLI loaded
    // is not. Keep formal evaluation ineligible until it can be proven.
    if client.isolated {
        let profile = reply.evidence["profile_sha256"].as_str().ok_or(BLOCKED)?;
        let receipt = digest(&json!([
            "paired-v1",
            profile,
            phase,
            binding,
            reply.evidence["prompt_sha256"],
            reply.evidence["run_id"]
        ]))
        .map_err(|_| BLOCKED)?;
        reply.evidence["isolation"] = json!({"home":profile,"isolated":true,"loaded":null,
            "evidence":receipt});
    }
    let actor = &pair[if phase == "W" { "worker" } else { "reviewer" }];
    reply.evidence["transport"] = json!("paired-v1");
    reply.evidence["requested_model"] = actor["model"].clone();
    reply.evidence["declared_family"] = actor["family"].clone();
    reply.evidence["provider_verified"] = json!(false);
    reply.evidence["elapsed_ms"] = json!(start.elapsed().as_millis());
    Ok(reply)
}
