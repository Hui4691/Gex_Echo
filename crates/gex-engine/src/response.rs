//! Only the final Pi text response may have a single, complete JSON fence.
//! Verify the original wire digest first. No recovery from partial JSON.
use super::*;
pub(super) fn parse(raw: &str, proof: &mut Value) -> Result<Value> {
    if proof["harness"] == "pi" {
        let s = raw.trim();
        if let Some(rest) = s
            .strip_prefix("```json\n")
            .or_else(|| s.strip_prefix("```json\r\n"))
        {
            let body = rest.strip_suffix("\n```").ok_or("INVALID_JSON")?;
            let parsed = decode(body.as_bytes())?;
            if !parsed.is_object() {
                return Err("INVALID_JSON");
            }
            proof["envelope"] = json!("json-fence");
            proof["content_sha256"] = json!(sha256(body.as_bytes()));
            return Ok(parsed);
        }
    }
    decode(raw.as_bytes())
}

#[cfg(test)]
#[test]
fn only_one_whole_object_is_eligible() {
    let wrap = |v: &str| format!("```json\n{v}\n```");
    let ok = wrap(r#"{"verdict":"PASS"}"#);
    let mut p = json!({"harness":"pi","text_sha256":sha256(ok.as_bytes())});
    assert_eq!(parse(&ok, &mut p).unwrap()["verdict"], "PASS");
    assert_eq!(p["text_sha256"], sha256(ok.as_bytes()));
    assert_eq!(p["envelope"], "json-fence");
    for bad in [
        wrap("[]"),
        wrap("{} {}"),
        wrap(r#"{"a":1,"a":2}"#),
        format!("ok{ok}"),
        format!("{ok} ok"),
        format!("{ok}\n{ok}"),
        wrap("{"),
    ] {
        assert!(parse(&bad, &mut p).is_err());
    }
    assert!(parse(&ok, &mut json!({"harness":"codex"})).is_err());
}
