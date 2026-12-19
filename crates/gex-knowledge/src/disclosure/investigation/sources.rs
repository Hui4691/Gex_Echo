use super::*;
pub(super) fn closure(
    docs: &Archive,
    id: &str,
    stack: &mut Set,
    out: &mut Vec<Value>,
) -> Result<()> {
    if stack.len() > 32 || !stack.insert(id.to_owned()) {
        return Err("SKILL_CYCLE");
    }
    let d = docs
        .get(id)
        .filter(|v| v["kind"] == "skill")
        .ok_or("REQUIRED_SOURCE")?;
    let body = text(&d["body"])?;
    if d["sha256"] != sha256(body.as_bytes()) {
        return Err("STALE_SKILL");
    }
    if !out.iter().any(|r| r["id"] == id) {
        out.extend(lookup::open(
            docs,
            &json!({"verdict":"OPEN","items":[{"id":id}],"purpose":"required"}),
        )?);
        for link in body.split("](references/").skip(1) {
            let file = link.split_once(')').ok_or("REQUIRED_SOURCE")?.0;
            if file.contains('/') || file.contains("..") {
                return Err("REQUIRED_SOURCE");
            }
            closure(
                docs,
                &format!(
                    "{}/{}",
                    id.split('/').next().ok_or("REQUIRED_SOURCE")?,
                    file
                ),
                stack,
                out,
            )?;
        }
    }
    stack.remove(id);
    Ok(())
}
pub(super) fn directory(
    scope: &Scope,
    kind: &str,
    q: &Value,
    window: &mut lookup::Window,
) -> Result<Vec<Value>> {
    let queries = q["queries"]
        .as_array()
        .filter(|q| (1..=5).contains(&q.len()))
        .ok_or(BAD)?;
    let mut rows = vec![];
    for (i, query) in queries.iter().enumerate() {
        let term = text(query)?.trim().to_ascii_lowercase();
        if !(2..=128).contains(&term.chars().count()) {
            return Err(BAD);
        }
        let mut found = vec![];
        if kind == "decision"
            && let Some(decisions) = scope.base["effective_decisions"].as_object()
        {
            for (id, value) in decisions {
                if id.to_ascii_lowercase().contains(&term)
                    || value.to_string().to_ascii_lowercase().contains(&term)
                {
                    found.push(
                        json!({"id":id,"kind":"decision","text":value,"sha256":hash(value)?}),
                    );
                }
            }
        }
        for r in &scope.index {
            if !scope.available.contains_key(&r.id) {
                continue;
            }
            if kind != "directory" && !r.source.as_ref().is_some_and(|s| s["type"] == kind) {
                continue;
            }
            if r.title.to_ascii_lowercase().contains(&term) || r.id.eq_ignore_ascii_case(&term) {
                found.push(json!({"id":r.id,"kind":r.kind,"title":r.title,"version":r.version,"sha256":r.pin}))
            }
        }
        window.collect(i, found.into_iter(), &mut rows)?;
    }
    Ok(rows)
}

pub(super) fn valid_repo(r: &str) -> bool {
    !r.trim().is_empty()
        && r.len() <= 128
        && !matches!(r, "." | "..")
        && !r.contains(['/', '\\', ':'])
        && !r.chars().any(char::is_control)
}

// Validate the range before resolving the ID. A bad span must neither imply
// that the ID exists nor turn into a misleading "resource not available".
pub(super) fn read_lines(
    docs: &Archive,
    item: &Value,
    purpose: &str,
    id: &str,
    covered: &mut BTreeMap<String, BTreeSet<u64>>,
    out: &mut Vec<Value>,
) -> Result<()> {
    let start = item["start"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("LINE_RANGE")?;
    let end = item["end"].as_u64().ok_or("LINE_RANGE")?;
    if end < start || end - start >= 80 {
        return Err("LINE_RANGE");
    }
    let row = lookup::open(
        docs,
        &json!({"verdict":"OPEN","items":[item],"purpose":purpose}),
    )
    .map_err(|_| DENY)?
    .pop()
    .ok_or(DENY)?;
    let mut line = row["start"].as_u64().ok_or(BAD)?;
    let end = row["end"].as_u64().ok_or(BAD)?;
    let lines = covered.entry(id.to_owned()).or_default();
    while line <= end {
        if lines.contains(&line) {
            line += 1;
            continue;
        }
        let first = line;
        while line <= end && lines.insert(line) {
            line += 1;
        }
        out.extend(lookup::open(docs,&json!({"verdict":"OPEN","items":[{"id":id,"start":first,"end":line-1}],"purpose":purpose}))?);
    }
    Ok(())
}

pub(super) fn skill_group(docs: &Archive, key: &str, meta: &Value) -> Result<Vec<Value>> {
    let mut group = vec![];
    closure(docs, key, &mut Set::new(), &mut group)?;
    for row in meta["references"].as_array().ok_or("REQUIRED_SOURCE")? {
        closure(
            docs,
            &format!("{key}/{}", text(row)?),
            &mut Set::new(),
            &mut group,
        )?;
    }
    Ok(group)
}

/// The index is navigation, never proof of reading the linked documents.
/// Keep the exact routing text and source positions, not a generated summary.
pub(super) fn skill_index(docs: &Archive, key: &str, meta: &Value) -> Result<Value> {
    let group = skill_group(docs, key, meta)?;
    let mut index = meta.clone();
    // Same serialized hit size charged by Inquiry. The full cost stays
    // stable across repeat reads and is independent of prior receipts.
    index["l2_bytes"] = json!(group.iter().map(|hit| hit.to_string().len()).sum::<usize>());
    let mut links = vec![];
    for source in group {
        let name = text(&source["id"])?;
        let doc = docs.get(name).ok_or("REQUIRED_SOURCE")?;
        let mut lines = vec![];
        for (line, s) in text(&doc["body"])?.lines().enumerate() {
            if s.contains("](references/") || s.starts_with("**适用") || s.starts_with("**例外")
            {
                lines.push(json!([line + 1, s]));
            }
        }
        if name == key || !lines.is_empty() {
            links.push(json!({"source":name,"version":doc["sha256"],"lines":lines}));
        }
    }
    index["routing"] = json!(links);
    Ok(index)
}

/// A limited batch releases no partial hits. Bound the diagnostic too.
#[derive(Default)]
pub(super) struct SkillCost {
    bytes: usize,
    count: usize,
    ids: Vec<Value>,
}
impl SkillCost {
    pub(super) fn include(&mut self, hit: &Value, size: usize) {
        self.bytes += size;
        self.count += 1;
        if self.ids.len() < 8 {
            self.ids.push(hit["id"].clone());
        }
    }
    pub(super) fn report(self, out: &mut Value) {
        out["required_bytes"] = json!(self.bytes);
        out["unread_count"] = json!(self.count);
        out["unread"] = json!(self.ids);
    }
}

/// Resolve against the full authorized set, never the unread remainder of
/// a cursor. Return a normal OPEN range; search previews are not evidence.
pub(super) fn short_code(docs: &Archive, term: &Value, purpose: &str) -> Result<Value> {
    let term = term
        .as_str()
        .map(str::trim)
        .filter(|s| (2..=128).contains(&s.chars().count()))
        .ok_or(BAD)?;
    let query = json!({"verdict":"SEARCH","queries":[term],"purpose":purpose,"kind":"code"});
    let hits = lookup::page(docs, &query, &mut lookup::Window::default(), None)?;
    let [hit] = hits.as_slice() else {
        return Err(DENY);
    };
    let id = text(&hit["id"])?;
    short_range(docs, id)
}

pub(super) fn short_range(docs: &Archive, id: &str) -> Result<Value> {
    let doc = docs.get(id).filter(|d| d["kind"] == "code").ok_or(DENY)?;
    let body = text(&doc["body"])?;
    if body.len() > 1024 || body.lines().count() > 80 {
        return Err(DENY);
    }
    Ok(json!({"id":id,"start":1,"end":body.lines().count()}))
}
