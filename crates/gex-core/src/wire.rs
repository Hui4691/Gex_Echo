//! Each existing Python producer has a distinct byte contract.
use serde_json::{Number, Value};
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Ledger,   // flow.encode: ASCII, compact
    Routes,   // ModelRoutes.fingerprint: ASCII, default spaces
    Prompt,   // engine.serialize: UTF-8, compact
    Document, // project evolution: UTF-8, default spaces
}

fn string(out: &mut String, text: &str, mode: Encoding) {
    let json = serde_json::to_string(text).expect("strings are JSON encodable");
    if matches!(mode, Encoding::Prompt | Encoding::Document) {
        out.push_str(&json);
        return;
    }
    for unit in json.encode_utf16() {
        if unit < 0x7f {
            out.push(unit as u8 as char);
        } else {
            write!(out, "\\u{unit:04x}").unwrap();
        }
    }
}

fn number(n: &Number) -> Result<String, String> {
    let raw = n.to_string();
    if !raw.contains(['.', 'e', 'E']) {
        return Ok(raw);
    }
    let value = n.as_f64().ok_or("INVALID_NUMBER")?;
    if !value.is_finite() {
        return Err("INVALID_NUMBER".into());
    }
    // Python uses scientific notation outside [1e-4, 1e16), padding the exponent.
    let shortest = serde_json::to_string(&value).map_err(|_| "INVALID_NUMBER")?;
    if let Some((digits, power)) = shortest.split_once('e') {
        let power = power.parse::<i32>().map_err(|_| "INVALID_NUMBER")?;
        return Ok(format!("{digits}e{power:+03}"));
    }
    let abs = value.abs();
    if abs != 0.0 && !(1e-4..1e16).contains(&abs) {
        let digits = shortest.trim_start_matches('-');
        let point = digits.find('.').unwrap_or(digits.len());
        let flat = digits.replace('.', "");
        let significant = flat.trim_start_matches('0');
        let power = point as i32 - (flat.len() - significant.len()) as i32 - 1;
        let mut mantissa = significant.trim_end_matches('0').to_owned();
        if mantissa.len() > 1 {
            mantissa.insert(1, '.');
        }
        let sign = if value.is_sign_negative() { "-" } else { "" };
        return Ok(format!("{sign}{mantissa}e{power:+03}"));
    }
    Ok(shortest)
}

fn append(out: &mut String, value: &Value, mode: Encoding) -> Result<(), String> {
    let comma = if matches!(mode, Encoding::Routes | Encoding::Document) {
        ", "
    } else {
        ","
    };
    match value {
        Value::String(s) => string(out, s, mode),
        Value::Number(n) => out.push_str(&number(n)?),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i != 0 {
                    out.push_str(comma);
                }
                append(out, item, mode)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut fields: Vec<_> = map.iter().collect();
            fields.sort_unstable_by_key(|(key, _)| *key);
            for (i, (key, item)) in fields.into_iter().enumerate() {
                if i != 0 {
                    out.push_str(comma);
                }
                string(out, key, mode);
                out.push_str(if matches!(mode, Encoding::Routes | Encoding::Document) {
                    ": "
                } else {
                    ":"
                });
                append(out, item, mode)?;
            }
            out.push('}');
        }
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Null => out.push_str("null"),
    }
    Ok(())
}

pub fn encode(value: &Value, mode: Encoding) -> Result<String, String> {
    let mut out = String::new();
    append(&mut out, value, mode)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_producers() {
        let x = serde_json::json!({"文":"😁", "a":"\n\u{7f}"});
        assert_eq!(
            encode(&x, Encoding::Ledger).unwrap(),
            r#"{"a":"\n\u007f","\u6587":"\ud83d\ude01"}"#
        );
        assert_eq!(
            encode(&x, Encoding::Routes).unwrap(),
            r#"{"a": "\n\u007f", "\u6587": "\ud83d\ude01"}"#
        );
        assert_eq!(
            encode(&x, Encoding::Prompt).unwrap(),
            "{\"a\":\"\\n\u{7f}\",\"文\":\"😁\"}"
        );
    }

    #[test]
    fn numbers_at_python_boundaries() {
        let data = "[-0.0,1e-05,-1.234e-05,0.0001,1000000000000000.0,1e+16,1e+100,12345678901234567890123456]";
        let value = serde_json::from_str(data).unwrap();
        assert_eq!(encode(&value, Encoding::Ledger).unwrap(), data);
    }
}
