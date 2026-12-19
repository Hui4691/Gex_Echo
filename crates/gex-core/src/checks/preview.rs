//! Static offline contract and independent verification of host-supplied
//! browser evidence. Static inspection alone cannot prove an interaction.
use super::*;
use html5gum::{DefaultEmitter, Token, Tokenizer};
const BAD: &str = "PREVIEW_UNAVAILABLE";
const FAILED: &str = "INTERACTION_FAILED";
const UNSAFE: &str = "OFFLINE_HTML_ONLY";

static PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^ *(S[1-9]\d*) *[:：] *([a-z0-9@-]+(?:(?: +| *[,，] *)[a-z0-9@-]+)*) *$")
        .unwrap()
});
fn routes(map: &str) -> Vec<(String, Vec<String>)> {
    PATH.captures_iter(map)
        .map(|m| {
            (
                m[1].into(),
                m[2].split([',', '，'])
                    .flat_map(str::split_whitespace)
                    .map(str::to_string)
                    .collect(),
            )
        })
        .collect()
}

fn check_steps(steps: &[String], controls: &Controls) -> Result<()> {
    ensure(!steps.is_empty(), "CHECK_CONTROLS")?;
    for step in steps {
        let name = if let Some((verb, target)) = step.split_once('@') {
            ensure(
                matches!(verb, "fill" | "enter" | "escape" | "hover" | "file")
                    && !target.contains('@')
                    && !target.is_empty(),
                "CHECK_CONTROLS",
            )?;
            target
        } else {
            step
        };
        // Template literals are only candidates. The browser checks the live DOM at every step.
        ensure(
            match controls.labels.get(name) {
                Some(n) => *n == 1,
                None => controls.templates.contains(name),
            },
            "CHECK_CONTROLS",
        )?;
    }
    Ok(())
}

#[derive(Default)]
struct Controls {
    templates: BTreeSet<String>,
    ids: BTreeMap<String, usize>,
    labels: BTreeMap<String, usize>,
}
fn inspect(page: &str) -> Result<Controls> {
    ensure(
        !page.is_empty() && page.len() <= 128 * 1024,
        "HTML_ENTRY_REQUIRED",
    )?;
    static EXEMPT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\sxmlns\s*=\s*(?:"http://www\.w3\.org/2000/svg"|'http://www\.w3\.org/2000/svg')"#).unwrap()
    });
    static BLOCKED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:https?|wss?|file|ftp)://|@import\b|\b(?:window\.open|fetch|XMLHttpRequest|WebSocket|EventSource|sendBeacon|RTCPeerConnection|Worker|serviceWorker|localStorage|sessionStorage|indexedDB|eval)\b").unwrap()
    });
    ensure(!BLOCKED.is_match(&EXEMPT.replace_all(page, " ")), UNSAFE)?;
    // Visible labels may say "Location". Keep navigation blocked in executable
    // text and event handlers, including decoded HTML character references.
    static LOCATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\blocation\b").unwrap());
    static TEMPLATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i:\sdata-pm)\s*=\s*(?:"([a-z0-9-]+)"|'([a-z0-9-]+)')"#).unwrap()
    });
    let mut in_script = false;
    let mut emitter = DefaultEmitter::<()>::default();
    emitter.naively_switch_states(true);
    let mut controls = Controls::default();
    let (mut html, mut script) = (false, false);
    for token in Tokenizer::new_with_emitter(page, emitter) {
        let tag = match token.map_err(|_| UNSAFE)? {
            Token::StartTag(tag) => tag,
            Token::EndTag(tag) if tag.name.0 == b"script" => {
                in_script = false;
                continue;
            }
            Token::String(s) if in_script => {
                let body = std::str::from_utf8(&s.value.0).map_err(|_| UNSAFE)?;
                for m in TEMPLATE.captures_iter(body) {
                    if let Some(name) = m.get(1).or_else(|| m.get(2)) {
                        controls.templates.insert(name.as_str().to_owned());
                    }
                }
                ensure(!LOCATION.is_match(body), UNSAFE)?;
                continue;
            }
            _ => continue,
        };
        let name = std::str::from_utf8(&tag.name.0).map_err(|_| UNSAFE)?;
        match name {
            "html" => html = true,
            "script" => {
                script = true;
                in_script = true;
            }
            "iframe" | "object" | "embed" | "base" | "link" | "frame" | "portal" => {
                return Err(UNSAFE);
            }
            _ => {}
        }
        for (k, v) in tag.attributes {
            let key = std::str::from_utf8(&k.0).map_err(|_| UNSAFE)?;
            let value = String::from_utf8(v.value.0).map_err(|_| UNSAFE)?;
            if key.starts_with("on") {
                ensure(
                    !LOCATION.is_match(&value) && !BLOCKED.is_match(&value),
                    UNSAFE,
                )?;
            }
            match key {
                "id" => *controls.ids.entry(value).or_default() += 1,
                "data-pm" => *controls.labels.entry(value).or_default() += 1,
                "http-equiv" if name == "meta" => ensure(
                    value.eq_ignore_ascii_case("content-security-policy"),
                    UNSAFE,
                )?,
                "src" if name == "script" => return Err(UNSAFE),
                "src" | "href" | "action" | "srcset" | "formaction" | "xlink:href" => {
                    let url = value.trim().to_ascii_lowercase();
                    ensure(
                        url.starts_with('#')
                            || url.starts_with("data:image/")
                            || url.starts_with("blob:"),
                        UNSAFE,
                    )?;
                }
                _ => {}
            }
        }
    }
    ensure(html && script, "HTML_ENTRY_REQUIRED")?;
    Ok(controls)
}
pub(super) fn scenarios(files: &Value, pages: &records::Records, expected: &Set) -> Result<()> {
    static ANCHOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^#[A-Za-z][A-Za-z0-9_-]*$").unwrap());
    let controls = inspect(text(&files["prototype.html"])?)?;
    let routes = routes(text(&files["map.md"])?);
    let scenarios: Set = routes.iter().map(|(k, _)| k.clone()).collect();
    ensure(
        !routes.is_empty() && routes.len() == expected.len() && &scenarios == expected,
        "MAP_NEEDS_ONE_PATH_PER_SCENARIO",
    )?;
    let mut anchors = BTreeSet::new();
    for row in pages.values() {
        ensure(
            matches!(row[2].as_str(), Some("页面" | "弹窗" | "抽屉")),
            "PAGE_TYPE",
        )?;
        let anchor = text(&row[5])?;
        ensure(
            ANCHOR.is_match(anchor)
                && anchors.insert(anchor)
                && controls.ids.get(&anchor[1..]) == Some(&1),
            "INVALID_ANCHOR",
        )?;
    }
    for (_, steps) in routes {
        check_steps(&steps, &controls)?;
    }
    Ok(())
}
pub fn actions(files: &Value) -> Result<Vec<String>> {
    exact(files, &["prototype.html", "map.md", "controls.md"]).map_err(|_| "AMBIGUOUS_ENTRY")?;
    let controls = inspect(text(&files["prototype.html"])?)?;
    let routes = routes(text(&files["map.md"])?);
    if routes.is_empty() {
        let steps: Vec<_> = controls
            .labels
            .keys()
            .filter(|k| {
                k.strip_prefix("step-")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .cloned()
            .collect();
        ensure(
            (2..=8).contains(&steps.len())
                && steps
                    .iter()
                    .enumerate()
                    .all(|(i, s)| s == &format!("step-{}", i + 1)),
            "PROTOTYPE_NEEDS_STEP_1_AND_STEP_2",
        )?;
        return Ok(steps);
    }
    for (_, steps) in &routes {
        check_steps(steps, &controls)?;
    }
    Ok(routes
        .into_iter()
        .flat_map(|(key, path)| path.into_iter().map(move |s| format!("{key}:{s}")))
        .collect())
}
pub fn interaction(ctx: &Value) -> Result<()> {
    let actual = &ctx["interaction"];
    ensure(ctx["preview_profile"] == "click-path-v1", BAD)?;
    let mut names = vec![
        "digest",
        "plan",
        "before",
        "after",
        "screenshot",
        "trace",
        "clicks",
        "external_requests",
    ];
    if let Some(flag) = actual.get("fixture_only") {
        ensure(flag == false, BAD)?;
        names.push("fixture_only");
    }
    if ctx.get("invariants").is_some() {
        names.push("observed")
    }
    exact(actual, &names).map_err(|_| BAD)?;
    for field in ["screenshot", "trace"] {
        ensure(
            actual[field].as_str().is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            }),
            BAD,
        )?;
    }
    ensure(
        actual["screenshot"] != actual["trace"]
            && actual["digest"] == digest(&ctx["candidate"]).map_err(|_| BAD)?
            && actual["plan"] == digest(&ctx["plan"]).map_err(|_| BAD)?,
        BAD,
    )?;
    ensure(
        actual["external_requests"].as_u64().ok_or(BAD)? == 0,
        FAILED,
    )?;
    let expected = actions(&ctx["candidate"]["files"])?;
    let clicks = actual["clicks"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= expected.len())
        .ok_or(BAD)?;
    ensure(
        actual["before"] == clicks[0]["before"]
            && actual["after"] == clicks[clicks.len() - 1]["after"],
        BAD,
    )?;
    for (i, row) in clicks.iter().enumerate() {
        exact(row, &["step", "label", "before", "after"]).map_err(|_| BAD)?;
        ensure(row["step"] == expected[i] && row["label"].is_string(), BAD)?;
        for side in [&row["before"], &row["after"]] {
            exact(side, &["text", "selected"]).map_err(|_| BAD)?;
            ensure(side["text"].is_string() && side["selected"].is_array(), BAD)?;
        }
        if i > 0
            && expected[i].contains(':')
            && expected[i].split(':').next() != expected[i - 1].split(':').next()
        {
            ensure(row["before"] == clicks[0]["before"], FAILED)?;
        }
        ensure(
            text(&row["label"]).is_ok()
                && row["before"] != row["after"]
                && (text(&row["after"]["text"]).is_ok() || row["after"]["selected"] != json!([])),
            FAILED,
        )?;
    }
    ensure(expected.len() == clicks.len(), FAILED)?;
    if outcome_gap(ctx)?.is_some() {
        return Err(FAILED);
    }
    Ok(())
}

/// Only visible terminal output for the pinned scenario can witness a count.
/// Missing evidence must not be treated as zero or as a matching result.
pub fn outcome_gap(ctx: &Value) -> Result<Option<String>> {
    let Some(rows) = ctx.get("invariants") else {
        return Ok(None);
    };
    let known = rows.as_object().ok_or(BAD)?;
    let observed = ctx["interaction"]["observed"].as_array().ok_or(BAD)?;
    let mut indexed = BTreeMap::new();
    for item in observed {
        let pair = item.as_array().filter(|a| a.len() == 2).ok_or(BAD)?;
        let id = ident(&pair[0]).map_err(|_| BAD)?;
        ensure(known.contains_key(id), BAD)?;
        if indexed.insert(id, &pair[1]).is_some() {
            return Ok(Some(format!("{id} 的终态重复，无法确认唯一结果")));
        }
    }
    for (id, row) in known {
        let expected = match &row["expected"] {
            Value::String(v) => v.clone(),
            n if n.is_u64() => n.to_string(),
            _ => return Err(BAD),
        };
        let value = indexed.get(id.as_str()).and_then(|v| v.as_str());
        if value != Some(expected.as_str()) {
            return Ok(Some(format!(
                "{} 的 {id} 预期 {expected}，实测 {}。请核对该场景末步可见的 data-pm-result",
                text(&row["case"])?,
                value.unwrap_or("缺少唯一可见值")
            )));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod offline_tests {
    use super::*;
    #[test]
    fn bounded_offline_actions() {
        let mut files = json!({"prototype.html":"<html><input data-pm='q'><script></script></html>","map.md":"S1: fill@q enter@q escape@q hover@q file@q","controls.md":"q"});
        assert_eq!(actions(&files).unwrap().len(), 5);
        for bad in [
            "S1: file@q@q",
            "S1: script@q",
            "S1: fill@missing",
            "S1: open@q",
            "S1: @q",
        ] {
            files["map.md"] = json!(bad);
            assert!(actions(&files).is_err());
        }
    }

    #[test]
    fn dynamic_routes_keep_order_and_reject_empty_steps() {
        let mut files = json!({"prototype.html":r#"<html><button data-pm="open"></button><script>let template='<button data-pm="retry">Retry</button>'</script></html>"#,"map.md":"S1: open, retry，open","controls.md":"controls"});
        assert_eq!(actions(&files).unwrap(), ["S1:open", "S1:retry", "S1:open"]);
        files["map.md"] = json!(format!("S1: {}", ["open"; 19].join(", ")));
        assert_eq!(actions(&files).unwrap().len(), 19);
        for bad in [
            "open,,retry",
            "open,",
            ",open",
            "open, missing",
            "open, foo@retry",
        ] {
            files["map.md"] = json!(format!("S1: {bad}"));
            assert!(actions(&files).is_err());
        }
    }

    #[test]
    fn location_is_allowed_as_a_label_only() {
        assert!(
            inspect(r#"<html><script></script><button title="Location">Location</button></html>"#)
                .is_ok()
        );
        for body in [
            r#"<script>window.location='#x'</script>"#,
            r#"<script>LOCATION.assign('x')</script>"#,
            r#"<a onclick="loc&#97;tion='#x'">go</a>"#,
            r#"<script>fetch('x')</script>"#,
            r#"<a href="https://example.org">go</a>"#,
        ] {
            assert!(matches!(
                inspect(&format!("<html><script></script>{body}</html>")),
                Err(UNSAFE)
            ));
        }
    }
}
