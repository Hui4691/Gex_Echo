//! One authorized G1 connection. Never resolve a resource via a live path.
use super::*;
use crate::research::Archive;
use std::time::Instant;
const BAD: &str = "BAD_REQUEST";
const DENY: &str = "NOT_AVAILABLE";
const STALE: &str = "STALE";
const LIMIT: &str = "LIMIT";
const RANK: &str = "literal-v2";

impl Scope {
    pub fn compact(&self, tools: bool) -> Result<Value> {
        let mut view = self.render().clone();
        if self.awaiting || self.delayed || self.research.is_none() {
            return Ok(view);
        }
        if let Some(skills) = view["skills"].as_object_mut() {
            let mut triggers = BTreeMap::new();
            for entry in skills.values() {
                let hint = text(&entry["description"])?;
                let first = hint.split(['。', '，', '；']).next().unwrap_or(hint);
                *triggers.entry(first.to_owned()).or_insert(0) += 1;
            }
            for (_, entry) in skills {
                let hint = text(&entry["description"])?;
                let first = hint.split(['。', '，', '；']).next().unwrap_or(hint);
                let trigger = if first.chars().count() >= 8 && triggers.get(first) == Some(&1) {
                    first
                } else {
                    hint
                };
                *entry = json!([trigger, entry["references"]]);
            }
        }
        view["read_contract"] = if tools {
            json!(
                "按需查快照。read_skill 的 installed:技能名 L1 看条件和引用，L2 取原文与引用。目录用 read_source。仅 submit_gate 暂存，最终只回收据 JSON。"
            )
        } else {
            let n = self.limit().saturating_sub(self.reads);
            json!(format!(
                r#"余{n}轮。补读仅回一种 JSON。目录 {{"verdict":"READ","ids":["实际ID"]}} 可加 "full":true 合读。查证 {{"verdict":"SEARCH","queries":["词"],"kind":"all","purpose":"目的"}} 限1–5词，kind选all/wiki/code，可带items。原文 {{"verdict":"OPEN","items":[{{"id":"C1","start":1,"end":30}},{{"id":"技能名"}},{{"id":"技能名/引用名"}}],"purpose":"目的"}}。每批≤8项，每段≤80行，摘录不替代原文。相关项合批，勿重复，足够即按合同提交。"#
            ))
        };
        Ok(view)
    }
}

pub struct Inquiry<'a> {
    scope: &'a mut Scope,
    terms: Vec<Value>,
    revoked: bool,
    ranges: BTreeMap<String, BTreeSet<u64>>,
    binding: String,
    cursors: BTreeMap<String, (String, [usize; 5], Instant)>,
    seen: Set,
    misses: BTreeMap<String, u8>,
    pub receipts: Vec<Value>,
    spent: usize,
    calls: usize,
    pub missing: Set,
}
fn only(v: &Value, keys: &[&str]) -> Result<()> {
    if v.as_object()
        .is_none_or(|m| m.keys().any(|k| !keys.contains(&k.as_str())))
    {
        return Err(BAD);
    }
    Ok(())
}
impl<'a> Inquiry<'a> {
    pub fn new(scope: &'a mut Scope, binding: &str) -> Result<Self> {
        if scope.awaiting || scope.delayed || scope.base["gate"] != 1 || binding.is_empty() {
            return Err(DENY);
        }
        let binding = hash(&json!([
            binding,
            scope.pins,
            scope.pin,
            scope.base["phase"],
            RANK
        ]))?;
        Ok(Self {
            scope,
            terms: vec![],
            revoked: false,
            ranges: BTreeMap::new(),
            binding,
            cursors: BTreeMap::new(),
            seen: Set::new(),
            misses: BTreeMap::new(),
            receipts: vec![],
            spent: 0,
            calls: 0,
            missing: Set::new(),
        })
    }
    /// A host-only, one-run hypothesis. Both endpoints must have support in
    /// this role's visible documents. Suggestions never rewrite the query.
    pub fn suggest(
        &mut self,
        term: &str,
        target: &str,
        source: &str,
        destination: &str,
    ) -> Result<()> {
        if self.revoked
            || self.calls != 0
            || self.terms.len() >= 32
            || term == target
            || [term, target]
                .iter()
                .any(|t| !(2..=64).contains(&t.chars().count()))
        {
            return Err(BAD);
        }
        let docs = self.scope.research.as_mut().ok_or(DENY)?.archive()?;
        let locate = |key: &str, word: &str| -> Result<Value> {
            let doc = docs
                .get(key)
                .filter(|d| matches!(d["kind"].as_str(), Some("code" | "wiki")))
                .ok_or(DENY)?;
            let n = text(&doc["body"])?
                .lines()
                .position(|l| l.contains(word))
                .ok_or(DENY)?;
            Ok(json!({"id":key,"line":n+1,"sha256":doc["sha256"]}))
        };
        let edge = json!({"term":term,"target":target,"from":locate(source,term)?,"to":locate(destination,target)?,
            "relation":"candidate","status":"待查，不能推断业务等价或访问权限"});
        self.binding = hash(&json!([self.binding, edge]))?;
        self.terms.push(edge);
        Ok(())
    }
    pub fn originals(&self) -> Vec<Value> {
        self.scope.originals()
    }
    pub fn revoke(&mut self) {
        self.revoked = true;
        self.cursors.clear();
    }
    pub fn read(&mut self, name: &str, args: &Value) -> Result<Value> {
        if self.revoked {
            return Err(STALE);
        }
        let start = Instant::now();
        self.calls += 1;
        if self.calls > 12 {
            return Err(LIMIT);
        }
        let purpose = text(&args["purpose"])?;
        if purpose.trim().is_empty() || purpose.chars().count() > 256 {
            return Err(BAD);
        }
        let query = hash(&json!([
            self.binding,
            name,
            args["queries"].as_array().map(|qs| qs
                .iter()
                .map(|v| v.as_str().map(|s| s.trim().to_ascii_lowercase()))
                .collect::<Vec<_>>()),
            args["kind"],
            args["repo_id"],
            args["items"]
        ]))?;
        let offset = match args.get("cursor") {
            None => [0; 5],
            Some(v) => {
                self.cursors
                    .get(v.as_str().ok_or(BAD)?)
                    .filter(|(k, _, deadline)| k == &query && start < *deadline)
                    .ok_or(STALE)?
                    .1
            }
        };
        if self.misses.get(&query).copied().unwrap_or(0) >= 2 {
            return Err("NO_NEW");
        }
        let mut window = lookup::Window {
            offsets: offset,
            ..Default::default()
        };
        let mut needed = Set::new();
        if name == "search_knowledge" && args["kind"] == "code" {
            return Err(BAD);
        }
        let docs = self.scope.research.as_mut().ok_or(DENY)?.archive()?;
        let candidates = match name {
            "search_code" | "search_knowledge" => {
                let code = name == "search_code";
                if code {
                    only(args, &["purpose", "queries", "cursor", "repo_id"])?
                } else {
                    only(args, &["purpose", "queries", "cursor", "kind"])?
                }
                let kind = if code {
                    "code"
                } else {
                    args.get("kind").map_or(Ok("wiki"), text)?
                };
                let repo = args
                    .get("repo_id")
                    .map(|value| value.as_str().ok_or(BAD))
                    .transpose()?;
                if repo.is_some_and(|r| !valid_repo(r)) {
                    return Err(BAD);
                }
                let q = json!({"verdict":"SEARCH","queries":args["queries"],"purpose":purpose,"kind":kind});
                window.seen = Some(self.seen.clone());
                match kind {
                    "code" if code => lookup::page(docs, &q, &mut window, repo)?,
                    "wiki" if !code => lookup::page(docs, &q, &mut window, None)?,
                    "directory" | "fact" | "decision" | "history" if !code => {
                        directory(self.scope, kind, &q, &mut window)?
                    }
                    _ => return Err(BAD),
                }
            }
            "read_source" | "read_skill" => {
                if !fields(args, &["purpose", "items"]) {
                    return Err(BAD);
                }
                let items = args["items"]
                    .as_array()
                    .filter(|a| (1..=8).contains(&a.len()))
                    .ok_or(BAD)?;
                let mut out = vec![];
                let mut covered = self.ranges.clone();
                for item in items {
                    let id = text(&item["id"])?;
                    if id.trim().is_empty() || id.chars().count() > 128 {
                        return Err(BAD);
                    }
                    if name == "read_skill" {
                        let key = id.strip_prefix("installed:").ok_or(DENY)?;
                        let meta = &self.scope.base["skills"][key];
                        if meta.is_null() || !fields(item, &["id", "level"]) {
                            return Err(DENY);
                        }
                        match text(&item["level"])? {
                            "L1" => {
                                let index = sources::skill_index(docs, key, meta)?;
                                out.push(json!({"id":id,"kind":"skill_index","text":index,"sha256":hash(&index)?}));
                            }
                            "L2" => {
                                for r in sources::skill_group(docs, key, meta)? {
                                    needed.insert(hash(&r)?);
                                    out.push(r);
                                }
                            }
                            _ => return Err(BAD),
                        }
                    } else if fields(item, &["id", "start", "end"]) {
                        sources::read_lines(docs, item, purpose, id, &mut covered, &mut out)?;
                    } else if fields(item, &["id"]) {
                        let mut next = Some(id);
                        while let Some(key) = next {
                            let r = self
                                .scope
                                .index
                                .iter()
                                .find(|r| {
                                    r.id == key
                                        && (key != id || self.scope.available.contains_key(key))
                                })
                                .ok_or(DENY)?;
                            out.push(json!({"id":key,"kind":r.kind,"version":r.version,"sha256":r.pin,"text":r.body}));
                            next = self
                                .scope
                                .index
                                .iter()
                                .find(|x| x.previous.as_deref() == Some(key) && !x.delayed)
                                .map(|x| x.id.as_str());
                        }
                    } else {
                        return Err(BAD);
                    }
                }
                out
            }
            _ => return Err(DENY),
        };
        let mut hits = vec![];
        let mut refs = vec![];
        let mut bytes = 0;
        let mut limited = false;
        let mut cost = sources::SkillCost::default();
        let mut add = Set::new();
        let more = window.more;
        let empty = candidates.is_empty() && !window.matched;
        for hit in candidates {
            let pin = hash(&hit)?;
            if self.seen.contains(&pin) || !add.insert(pin.clone()) {
                continue;
            }
            let size = hit.to_string().len();
            if name == "read_skill" {
                cost.include(&hit, size);
            }
            if limited || self.spent + bytes + size > lookup::BYTES {
                limited = true;
                if name == "read_skill" {
                    continue;
                }
                break;
            }
            bytes += size;
            let mut r = select(&hit, &["id", "kind", "start", "end", "sha256", "excerpt"]);
            r["hash"] = json!(pin);
            refs.push(r);
            hits.push(hit);
        }
        self.missing.extend(needed);
        if limited {
            hits.clear();
            refs.clear();
            bytes = 0;
        } else {
            self.seen.extend(add);
            for r in &hits {
                if r.get("excerpt").is_none()
                    && let (Some(i), Some(s), Some(e)) =
                        (r["id"].as_str(), r["start"].as_u64(), r["end"].as_u64())
                {
                    self.ranges.entry(i.into()).or_default().extend(s..=e);
                }
            }
        }
        self.missing.retain(|k| !self.seen.contains(k));
        self.spent += bytes;
        let state = if limited {
            LIMIT
        } else if more {
            "MORE"
        } else if empty && name.starts_with("search_") {
            "NO_MATCH"
        } else if hits.is_empty() {
            "NO_NEW"
        } else {
            "END"
        };
        if !limited && hits.is_empty() {
            *self.misses.entry(query.clone()).or_default() += 1
        } else {
            self.misses.remove(&query);
        }
        let mut out = json!({"hits":hits,"more":more||limited,"outcome":state,"remaining":lookup::BYTES-self.spent,"calls_left":12-self.calls});
        if let Some(queries) = args["queries"].as_array() {
            let hints = self
                .terms
                .iter()
                .filter(|t| queries.contains(&t["term"]) && !queries.contains(&t["target"]))
                .take(2.min(5 - queries.len()))
                .collect::<Vec<_>>();
            let size = json!(hints).to_string().len();
            if !hints.is_empty() && !limited && self.spent + size <= lookup::BYTES {
                out["suggestions"] = json!(hints);
                bytes += size;
                self.spent += size;
                out["remaining"] = json!(lookup::BYTES - self.spent);
            }
        }
        if limited && name == "read_skill" {
            cost.report(&mut out);
        }
        if self.calls >= 8 {
            out["warning"] = json!("调用接近上限，保留提交与未决缺口。")
        }
        if more || limited && name.starts_with("search_") {
            let next = if limited { offset } else { window.offsets };
            // Two connections may have the same prompt, role and call number.
            // Only the connection that minted this handle may use it.
            let mut nonce = [0u8; 24];
            getrandom::fill(&mut nonce).map_err(|_| "NO_ENTROPY")?;
            let cursor = sha256(&nonce);
            self.cursors.insert(
                cursor.clone(),
                (
                    query.clone(),
                    next,
                    start + std::time::Duration::from_secs(600),
                ),
            );
            out["cursor"] = json!(cursor);
        }
        let mut row = json!({"binding":self.binding,"phase":self.scope.base["phase"],"scope":self.scope.pins["library"],"tool":name,"purpose":purpose,"query_hash":query,"rank":RANK,"sources":refs,
            "bytes":bytes,"elapsed_us":start.elapsed().as_micros(),"status":state,"previous":self.receipts.last().map(|r|&r["ref"])});
        row["response_hash"] = json!(hash(&out)?);
        let pin = hash(&row)?;
        row["ref"] = json!(pin);
        out["evidence_ref"] = json!(pin);
        if name == "read_source" {
            for mut hit in hits {
                if matches!(hit["kind"].as_str(), Some("wiki" | "code"))
                    && hit.get("excerpt").is_none()
                {
                    hit["receipt"] = row["ref"].clone();
                    self.scope.originals.push(hit);
                }
            }
        }
        self.receipts.push(row);
        Ok(out)
    }
}
mod sources;
use sources::{directory, valid_repo};
#[cfg(test)]
mod tests;
