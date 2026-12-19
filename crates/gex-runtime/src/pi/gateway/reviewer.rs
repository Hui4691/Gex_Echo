//! Pi inserts a default output ceiling even for models without maxTokens.
//! Leave output length to the provider. Preserve the response stream verbatim.
use std::io::{self, BufReader, Read, Write};

pub(super) fn forward(stream: impl Read, mut out: impl Write) -> io::Result<()> {
    let mut input = BufReader::new(stream);
    let bad = io::ErrorKind::InvalidData;
    while let Some((header, len)) = super::permit::head(&mut input)? {
        // Bound buffering of a local POST (including image data), not generation.
        if len > 64 * 1024 * 1024 {
            return Err(bad.into());
        }
        let mut body = vec![0; len as usize];
        input.read_exact(&mut body)?;
        let mut request = gex_platform::decode(&body).map_err(|_| bad)?;
        let fields = request.as_object_mut().ok_or(bad)?;
        for key in ["max_output_tokens", "max_tokens", "max_completion_tokens"] {
            fields.remove(key);
        }
        let bytes = serde_json::to_vec(&request)?;
        let mut h = String::new();
        for line in std::str::from_utf8(&header).map_err(|_| bad)?.lines() {
            if line.is_empty() {
                break;
            }
            if let Some((name, _)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    continue;
                }
                if name.eq_ignore_ascii_case("content-encoding") {
                    return Err(bad.into());
                }
            }
            h.push_str(line);
            h.push_str("\r\n");
        }
        write!(out, "{h}Content-Length: {}\r\n\r\n", bytes.len())?;
        out.write_all(&bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn post(body: &str) -> String {
        format!(
            "POST /v1/responses HTTP/1.1\r\nX-Test: pi\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }
    #[test]
    fn provider_controls_length_even_on_reused_connections() {
        let model = r#"{"input":"中文","tools":[{"max_tokens":7}]}"#;
        let capped = model.replace(
            "{\"input\"",
            "{\"max_output_tokens\":16384,\"max_tokens\":1,\"max_completion_tokens\":2,\"input\"",
        );
        let mut out = vec![];
        forward((post(&capped) + &post(model)).as_bytes(), &mut out).unwrap();
        assert_eq!(out, post(model).repeat(2).as_bytes());
        for bad in [
            post("[]"),
            post("{"),
            post("{}").replace("Length: 2", "Length: 3"),
        ] {
            let mut empty = vec![];
            assert!(forward(bad.as_bytes(), &mut empty).is_err());
            assert!(empty.is_empty());
        }
    }
}
