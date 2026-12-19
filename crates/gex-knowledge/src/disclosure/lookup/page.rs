//! Shared ranking for legacy SEARCH and scoped cursor pages.
use super::*;

/// Independent positions for each term in one kind and repository scope.
/// Lookahead never consumes the next unseen result. The historical all-kinds
/// search uses the original first two per kind, without deduplication.
#[derive(Default)]
pub(in crate::disclosure) struct Window {
    pub offsets: [usize; 5],
    pub more: bool,
    pub matched: bool,
    pub seen: Option<Set>,
    pub all_terms: Vec<usize>,
}
impl Window {
    pub fn collect(
        &mut self,
        term: usize,
        items: impl Iterator<Item = Value>,
        out: &mut Vec<Value>,
    ) -> Result<()> {
        let mut count = 0;
        for item in items.skip(self.offsets[term]) {
            self.matched = true;
            if let Some(seen) = &mut self.seen {
                let key = hash(&item)?;
                if seen.contains(&key) {
                    self.offsets[term] += 1;
                    continue;
                }
                if count == 2 {
                    self.more = true;
                    break;
                }
                self.offsets[term] += 1;
                seen.insert(key);
            } else if count == 2 {
                break;
            }
            count += 1;
            out.push(item);
        }
        Ok(())
    }
}

pub(in crate::disclosure) fn page(
    docs: &Archive,
    q: &Value,
    window: &mut Window,
    repo: Option<&str>,
) -> Result<Vec<Value>> {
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
    for (i, query) in queries.iter().enumerate() {
        let term = text(query)?.trim().to_ascii_lowercase();
        if !(2..=128).contains(&term.chars().count()) {
            return Err(BAD);
        }
        for kind in ["wiki", "code"] {
            if q["kind"] != "all" && q["kind"] != kind {
                continue;
            }
            let mut ranked = rank(docs, kind, repo, &[&term])?;
            // Only a scoped code search may suggest co-occurrence. Decide
            // before pagination or dedup so a seen phrase never broadens.
            let mut words = vec![];
            if ranked.is_empty() && kind == "code" && window.seen.is_some() {
                words = term.split_whitespace().collect();
                if !(2..=5).contains(&words.len())
                    || words
                        .iter()
                        .enumerate()
                        .any(|(i, w)| w.chars().count() < 2 || words[..i].contains(w))
                {
                    continue;
                }
                ranked = rank(docs, kind, repo, &words)?;
            }
            let before = out.len();
            ranked.sort_unstable();
            let hits = ranked.into_iter().map(|(_, id, body)| {
                let d = &docs[id];
                let (n, line, pos) = body
                    .lines()
                    .enumerate()
                    .find_map(|(n, line)| {
                        let lower = line.to_ascii_lowercase();
                        let pos = if words.is_empty() {
                            lower.find(&term)
                        } else {
                            words.iter().filter_map(|w| lower.find(w)).min()
                        };
                        pos.map(|pos| (n, line, pos))
                    })
                    .unwrap_or((0, body.lines().next().unwrap_or(""), 0));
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
                v
            });
            window.collect(i, hits, &mut out)?;
            if !words.is_empty() {
                window.all_terms.extend(before..out.len());
            }
        }
    }
    Ok(out)
}

type Ranked<'a> = (std::cmp::Reverse<usize>, &'a str, &'a str);

fn rank<'a>(
    docs: &'a Archive,
    kind: &str,
    repo: Option<&str>,
    terms: &[&str],
) -> Result<Vec<Ranked<'a>>> {
    let mut ranked = vec![];
    for (id, d) in docs {
        if d["kind"] != kind
            || repo.is_some_and(|r| d["path"].as_str().and_then(|p| p.split('/').next()) != Some(r))
        {
            continue;
        }
        let body = text(&d["body"])?;
        let path = text(&d["path"])?;
        let hay = body.to_ascii_lowercase();
        let path_folded = path.to_ascii_lowercase();
        let title = d["title"].as_str().unwrap_or("").to_ascii_lowercase();
        let mut score = 0;
        for &term in terms {
            let exact = id.eq_ignore_ascii_case(term) || path.eq_ignore_ascii_case(term);
            let name = path_folded.contains(term) || title.contains(term);
            let count = hay.match_indices(term).take(12).count();
            if !exact && !name && count == 0 {
                score = 0;
                break;
            }
            score += usize::from(exact) * 100 + usize::from(name) * 15 + count;
        }
        if score == 0 {
            continue;
        }
        ranked.push((std::cmp::Reverse(score), id.as_str(), body));
    }
    Ok(ranked)
}
