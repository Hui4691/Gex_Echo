// Validate identifiers before interpolating the worker model in TOML.
// Provider prefixes distinguish model families across client names.
pub(super) fn family(model: &str) -> Option<&'static str> {
    let id = model.rsplit('/').next()?;
    if !model
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || b"._/-".contains(&c))
    {
        return None;
    }
    let (name, variant) = id.split_once('-')?;
    if !variant.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    match name {
        "gpt" => Some("openai"),
        "gemini" => Some("gemini"),
        "deepseek" => Some("deepseek"),
        "glm" => Some("glm"),
        "qwen" => Some("qwen"),
        "kimi" => Some("kimi"),
        _ => None,
    }
}

pub(super) fn validate_pair(v: &serde_json::Value) -> Result<(), &'static str> {
    use serde_json::Value;

    let root = v.as_object().ok_or("ROUTE_CONFIG")?;
    if root.len() != 2 {
        return Err("ROUTE_CONFIG");
    }
    let worker = root
        .get("worker")
        .and_then(Value::as_object)
        .ok_or("ROUTE_CONFIG")?;
    let reviewer = root
        .get("reviewer")
        .and_then(Value::as_object)
        .ok_or("ROUTE_CONFIG")?;
    let staged = match worker.get("investigation") {
        None => false,
        Some(mode) if mode == "g1-mcp-v1" => true,
        _ => return Err("ROUTE_CONFIG"),
    };
    let native = worker.get("login").is_some();
    if native && (worker["login"] != "chatgpt" || staged) {
        return Err("ROUTE_CONFIG");
    }
    let custom_timeout = worker.get("timeout_secs");
    if custom_timeout.is_some_and(|v| {
        !v.as_u64()
            .is_some_and(|t| (1..=crate::MAX_GATE_SECS).contains(&t))
    }) {
        return Err("WORKER_TIMEOUT");
    }
    if worker.len()
        != 4 + usize::from(staged) + usize::from(native) + usize::from(custom_timeout.is_some())
    {
        return Err("ROUTE_CONFIG");
    }

    let w_bin = worker
        .get("binary")
        .and_then(Value::as_str)
        .ok_or("ROUTE_CONFIG")?;
    let w_sock = worker
        .get("socket")
        .and_then(Value::as_str)
        .ok_or("ROUTE_CONFIG")?;
    let w_model = worker
        .get("model")
        .and_then(Value::as_str)
        .ok_or("ROUTE_CONFIG")?;
    let w_think = worker
        .get("thinking")
        .and_then(Value::as_str)
        .ok_or("ROUTE_CONFIG")?;

    let r_bin = reviewer
        .get("binary")
        .and_then(Value::as_str)
        .ok_or("ROUTE_CONFIG")?;
    let r_sock = reviewer
        .get("socket")
        .and_then(Value::as_str)
        .ok_or("ROUTE_CONFIG")?;
    let r_model = reviewer
        .get("model")
        .and_then(Value::as_str)
        .ok_or("ROUTE_CONFIG")?;
    let r_think = reviewer
        .get("thinking")
        .and_then(Value::as_str)
        .ok_or("ROUTE_CONFIG")?;

    let w_family = family(w_model).ok_or("WORKER_MODEL")?;
    if !matches!(w_family, "openai" | "deepseek") || (native && !w_model.starts_with("gpt-")) {
        return Err("WORKER_MODEL");
    }
    if !matches!(w_think, "low" | "medium" | "high" | "xhigh") {
        return Err("WORKER_MODEL");
    }
    let r_family = family(r_model).ok_or("PI_MODEL_MISMATCH")?;
    if !r_model.contains('/') || w_family == r_family {
        return Err("PI_MODEL_MISMATCH");
    }
    if !matches!(r_think, "off" | "low" | "medium" | "high" | "xhigh") {
        return Err("PI_MODEL_MISMATCH");
    }

    let timeout = reviewer.get("timeout_secs").ok_or("ROUTE_CONFIG")?;
    let timeout = timeout.as_u64().ok_or("PI_TIMEOUT")?;
    if !(1..=crate::MAX_GATE_SECS).contains(&timeout) {
        return Err("PI_TIMEOUT");
    }

    if !matches!(reviewer.get("images"), Some(Value::Bool(true))) {
        return Err("PI_IMAGE_UNAVAILABLE");
    }
    let expected = match reviewer.get("investigation") {
        None => 6,
        Some(mode) if mode == "g1-mcp-v1" => 7,
        _ => return Err("ROUTE_CONFIG"),
    };
    if reviewer.len() != expected {
        return Err("ROUTE_CONFIG");
    }

    let check_path = |p: &str| -> Result<(), &'static str> {
        if !p.starts_with('/') || p.contains('\0') || p.split('/').any(|c| c == "..") {
            return Err("ROUTE_PATH");
        }
        Ok(())
    };
    for p in [w_bin, w_sock, r_bin, r_sock] {
        check_path(p)?;
    }
    let mut paths = [w_bin, w_sock, r_bin, r_sock].map(std::path::Path::new);
    paths.sort_unstable();
    if paths.windows(2).any(|w| w[0] == w[1]) {
        return Err("ROUTE_PATH");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_pair;
    use serde_json::json;

    #[test]
    fn validates_pair() {
        let ok = json!({
            "worker":{"binary":"/opt/w","socket":"/run/w","model":"gpt-5.5","thinking":"high"},
            "reviewer":{"binary":"/opt/r","socket":"/run/r","model":"workbuddy/glm-5.3-flash","thinking":"off","timeout_secs":180,"images":true}
        });
        assert!(validate_pair(&ok).is_ok());
        let mut personal = ok.clone();
        personal["worker"]["model"] = json!("gpt-6.3-astra");
        personal["worker"]["login"] = json!("chatgpt");
        personal["reviewer"]["model"] = json!("agy-cli/gemini-4-neon");
        validate_pair(&personal).unwrap();
        personal["reviewer"]["model"] = json!("other/gpt-6.2-astra");
        assert_eq!(validate_pair(&personal), Err("PI_MODEL_MISMATCH"));
        personal["worker"]["model"] = json!("gpt-6.3\nfoo");
        assert_eq!(validate_pair(&personal), Err("WORKER_MODEL"));
        let mut staged = ok.clone();
        staged["reviewer"]["investigation"] = json!("g1-mcp-v1");
        validate_pair(&staged).unwrap();
        staged["worker"]["investigation"] = json!("g1-mcp-v1");
        validate_pair(&staged).unwrap();
        staged["reviewer"]["unknown"] = json!(true);
        assert!(validate_pair(&staged).is_err());
        for t in [1, 300, 301, 404, 900] {
            let mut v = ok.clone();
            v["reviewer"]["timeout_secs"] = json!(t);
            assert!(validate_pair(&v).is_ok());
            let cancel = std::sync::atomic::AtomicBool::new(false);
            assert_eq!(
                crate::Client {
                    routes: &v,
                    isolated: true,
                    cancel: &cancel
                }
                .gate_secs("W"),
                900
            );
            v["worker"]["timeout_secs"] = json!(300);
            validate_pair(&v).unwrap();
            let client = crate::Client {
                routes: &v,
                isolated: true,
                cancel: &cancel,
            };
            assert_eq!(client.gate_secs("R1"), t);
            assert_eq!(client.gate_secs("R2"), t);
            assert_eq!(client.gate_secs("W"), 300);
        }
        let mut v = ok.clone();
        v["reviewer"]["model"] = json!("agy-cli/gemini-4-neon");
        assert!(validate_pair(&v).is_ok());

        let mut flash = ok.clone();
        flash["worker"]["model"] = json!("workbuddy/deepseek-v4.1-flash");
        assert!(validate_pair(&flash).is_ok());

        for role in ["worker", "reviewer"] {
            let mut v = ok.clone();
            v[role].as_object_mut().unwrap().remove("model");
            assert!(validate_pair(&v).is_err());
        }
        for (role, key, invalid) in [
            ("worker", "investigation", json!(true)),
            ("worker", "investigation", json!("all")),
            ("reviewer", "investigation", json!(true)),
            ("reviewer", "investigation", json!("all")),
            ("reviewer", "investigation", json!(null)),
            ("reviewer", "model", json!("gpt-5.5")),
            ("worker", "model", json!("workbuddy/glm-5.3-flash")),
            ("reviewer", "model", json!("unknown/foo")),
            ("worker", "thinking", json!("banana")),
            ("reviewer", "thinking", json!("banana")),
            ("reviewer", "images", json!(false)),
            ("reviewer", "images", json!("true")),
            ("reviewer", "images", json!(1)),
            ("reviewer", "timeout_secs", json!(0)),
            ("reviewer", "timeout_secs", json!(901)),
            ("reviewer", "timeout_secs", json!("180")),
            ("reviewer", "timeout_secs", json!(180.5)),
            ("worker", "timeout_secs", json!(0)),
            ("worker", "timeout_secs", json!(901)),
            ("worker", "credential", json!("secret")),
            ("worker", "binary", json!("opt/w")),
            ("reviewer", "socket", json!("run/r")),
            ("worker", "binary", json!("/opt/../w")),
            ("reviewer", "socket", json!("/run/../r")),
            ("reviewer", "socket", json!("/run/w")),
            ("reviewer", "binary", json!("/opt/w")),
            ("worker", "binary", json!("/opt/./r")),
            ("worker", "binary", json!("/opt/x\0bad")),
        ] {
            let mut v = ok.clone();
            v[role][key] = invalid;
            assert!(validate_pair(&v).is_err(), "{v}");
        }
    }
}
