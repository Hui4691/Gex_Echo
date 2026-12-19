//! Deterministic local rendering checks for Markdown deliverables.
mod archive;
mod bundle;
pub mod fast;
pub mod portfolio;
pub use bundle::{export, verify};
use gex_core::sha256;
use gex_platform::Result;
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, sync::LazyLock};

pub fn validate_diagrams(files: &Value) -> Result<usize> {
    static FENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?mi)^\s*\x60{3}mermaid\b").unwrap());
    static BODY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?ms)^\x60{3}mermaid[ \t]*\r?\n(.*?)\r?\n\x60{3}[ \t]*\r?$").unwrap()
    });
    let mut seen = BTreeSet::new();
    for (name, body) in files.as_object().ok_or("INVALID_FILES")? {
        if !name.ends_with(".md") {
            continue;
        }
        let body = body.as_str().ok_or("INVALID_FILES")?;
        if BODY.find_iter(body).count() != FENCE.find_iter(body).count() {
            return Err("DIAGRAM_PARSE");
        }
        for m in BODY.captures_iter(body) {
            let source = &m[1];
            if !seen.insert(sha256(source.as_bytes())) {
                continue;
            }
            let image = merman::Renderer::new()
                .render_svg(source)
                .map_err(|_| "DIAGRAM_PARSE")?;
            let svg = roxmltree::Document::parse(image.svg()).map_err(|_| "DIAGRAM_PARSE")?;
            let root = svg.root_element();
            if !root.has_tag_name(("http://www.w3.org/2000/svg", "svg"))
                || !root.children().any(|c| c.is_element())
            {
                return Err("INVALID_RENDER");
            }
        }
    }
    Ok(seen.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn render_once() {
        let chart = "\x60\x60\x60mermaid\nflowchart LR\nA[登记] --> B[核对]\n\x60\x60\x60";
        let sequence = "\x60\x60\x60mermaid\nsequenceDiagram\nUser->>Service: 申请\n\x60\x60\x60";
        assert_eq!(
            validate_diagrams(&json!({"scope.md":chart,"prd.md":chart,"sequence.md":sequence})),
            Ok(2)
        );
        assert_eq!(
            validate_diagrams(&json!({"scope.md":format!("{chart}\n\x60\x60\x60mermaid\n")})),
            Err("DIAGRAM_PARSE")
        );
        assert_eq!(
            validate_diagrams(
                &json!({"scope.md":"\x60\x60\x60mermaid\ninvalid syntax\n\x60\x60\x60"})
            ),
            Err("DIAGRAM_PARSE")
        );
    }
}

#[cfg(test)]
mod handoff;
