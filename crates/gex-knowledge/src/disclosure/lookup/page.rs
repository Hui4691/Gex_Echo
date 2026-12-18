//! Shared ranking for legacy SEARCH and scoped cursor pages.
use super::*;

pub(in crate::disclosure) fn page(
    docs: &Archive,
    q: &Value,
    offset: usize,
    repo: Option<&str>,
) -> Result<(Vec<Value>, bool)> {
    let mut more = false;
    if !fields(q, &["verdict", "queries", "kind", "purpose"])
        || !matches!(q["kind"].as_str(), Some("all" | "wiki" | "code"))
    {
        return Err(BAD);
    }
    let queries = q["queries"]
        .as_array()
        .filter(|a| (1..=5).contains(&a.len()))
        .ok_or(BAD)?;
    let mut out = vec![];
    let code: BTreeMap<_, _> = docs
        .iter()
        .filter(|(_, d)| d["kind"] == "code")
        .filter_map(|(id, d)| Some((d["path"].as_str()?, id)))
        .collect();
    for query in queries {
        let term = text(query)?.trim().to_ascii_lowercase();
        if !(2..=128).contains(&term.chars().count()) {
            return Err(BAD);
        }
        for kind in ["wiki", "code"] {
            if q["kind"] != "all" && q["kind"] != kind {
                continue;
            }
            let mut ranked = vec![];
            for (id, d) in docs {
                if d["kind"] != kind
                    || repo.is_some_and(|r| {
                        d["path"].as_str().and_then(|p| p.split('/').next()) != Some(r)
                    })
                {
                    continue;
                }
                let body = text(&d["body"])?;
                let path = text(&d["path"])?;
                let exact = id.eq_ignore_ascii_case(&term) || path.eq_ignore_ascii_case(&term);
                let name = path.to_ascii_lowercase().contains(&term)
                    || d["title"]
                        .as_str()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&term));
                let hay = body.to_ascii_lowercase();
                let count = hay.match_indices(&term).take(12).count();
                if !exact && !name && count == 0 {
                    continue;
                }
                let score = usize::from(exact) * 100 + usize::from(name) * 15 + count;
                ranked.push((std::cmp::Reverse(score), id));
            }
            ranked.sort_unstable();
            more |= ranked.len() > offset + 2;
            for (_, id) in ranked.into_iter().skip(offset).take(2) {
                let d = &docs[id];
                let body = text(&d["body"])?;
                let (n, line) = body
                    .lines()
                    .enumerate()
                    .find(|(_, s)| s.to_ascii_lowercase().contains(&term))
                    .unwrap_or((0, body.lines().next().unwrap_or("")));
                let pos = line.to_ascii_lowercase().find(&term).unwrap_or(0);
                let preview = line
                    .chars()
                    .skip(line[..pos].chars().count().saturating_sub(40))
                    .take(200)
                    .collect::<String>();
                let mut v = hit(id, d, n + 1, n + 1, &preview);
                v["excerpt"] = json!(true);
                if kind == "wiki" {
                    let mut links = BTreeMap::new();
                    for link in body.split("file://").skip(1) {
                        let p = link.split(['"', '#', ')']).next().unwrap_or("");
                        if let Some(target) = code.get(p) {
                            links.insert(*target, p.rsplit('/').next().unwrap_or(""));
                            if links.len() == 4 {
                                break;
                            }
                        }
                    }
                    if !links.is_empty() {
                        v["linked_code"] = json!(links);
                    }
                }
                out.push(v);
            }
        }
    }
    Ok((out, more))
}
