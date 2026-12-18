//! SEARCH / OPEN operate only on a role-filtered immutable archive. No
//! client string is interpreted as a path. The report records exact ranges.
use super::*;
use crate::{
    library::timestamp,
    research::{Archive, load},
};
use std::time::SystemTime;

const BAD: &str = "BAD_RESEARCH_REQUEST";
const BYTES: usize = 64 * 1024;
const MORE: usize = 2;
pub(super) struct Research {
    info: Value,
    gate: u8,
    role: String,
    docs: Option<Archive>,
    spent: usize,
    misses: usize,
    seen: Set,
    reused: Vec<Value>,
}
impl Research {
    pub(super) fn contract(&self) -> &'static str {
        if self.misses >= 2 || self.spent >= BYTES {
            return "检索已停止，仍可按目录 READ。";
        }
        r#" 目录知识可加 "full":true 合读规则和原文。查现状可回 {"verdict":"SEARCH","queries":["业务词","符号或路径"],"kind":"all","purpose":"查证问题"}，1–5个字面词，kind选all/wiki/code。按返回的id和行号取原文或按skills键取完整技能与适用引用：{"verdict":"OPEN","items":[{"id":"C1","start":1,"end":30},{"id":"技能名"},{"id":"技能名/引用文件名"}],"purpose":"查证问题"}。SEARCH 可同时带 items。每批最多8项，原文每段至多80行。引文按实际行号，excerpt 为摘录。已知相关项合批，勿重复，资料足够直接提交。"#
    }
    fn archive(&mut self) -> Result<&Archive> {
        if self.docs.is_none() {
            let mut docs = load(&self.info)?;
            docs.retain(|_, d| {
                let role = d.get("roles").is_none_or(|a| {
                    if d["kind"] == "skill" {
                        a.as_str().is_some_and(|s| s.contains(self.role.as_str()))
                    } else {
                        a.as_array()
                            .is_some_and(|a| a.iter().any(|r| r == &self.role))
                    }
                });
                role && d.get("gates").is_none_or(|v| {
                    v.as_array()
                        .is_some_and(|a| a.iter().any(|g| g == self.gate))
                })
            });
            self.docs = Some(docs);
        }
        self.docs.as_ref().ok_or(BAD)
    }
}

impl Scope {
    pub(super) fn limit(&self) -> usize {
        EXPANSIONS
            + if self.research.as_ref().is_some_and(|r| !r.seen.is_empty()) {
                MORE
            } else {
                0
            }
    }
    pub(super) fn enable_research(&mut self, info: &Value, gate: u8, role: &str) -> Result<()> {
        if info["format"] != 1 || info["project"] != self.pins["project"] {
            return Err("STALE_BINDING");
        }
        self.pins["research"] = info["sha256"].clone();
        self.base["research"] = select(info, &["code", "wiki"]);
        if let Some(items) = info["skills"].as_object() {
            for (id, item) in items {
                if text(&item["roles"])?.contains(role) {
                    self.base["skills"][id] = select(item, &["description", "references"]);
                }
            }
        }
        self.base["guidance"] = json!(format!(
            "{} 涉及存量能力、复用或上下游时按需检索，Wiki 是线索，本机代码不证明线上行为。引用路径和行号，冲突并列、查无不等于不存在。技能可跨关使用，触发必读条件须读取对应引用，遵守本关交付和角色边界。",
            text(&self.base["guidance"])?
        ));
        self.research = Some(Research {
            info: info.clone(),
            role: role.into(),
            gate,
            docs: None,
            spent: 0,
            misses: 0,
            seen: Set::new(),
            reused: vec![],
        });
        self.max_turns += MORE;
        Ok(())
    }

    // The archive applies today's gate and role filters before we resolve
    // the old range. Only original text can be carried forward.
    pub(super) fn reuse(&mut self, rows: &[Value]) -> Result<()> {
        let Some(r) = self.research.as_mut() else {
            return Ok(());
        };
        for row in rows.iter().rev() {
            let id = text(&row["id"])?;
            let docs = r.archive()?;
            if !docs
                .get(id)
                .is_some_and(|d| matches!(d["kind"].as_str(), Some("wiki" | "code")))
            {
                continue;
            }
            let req = json!({"verdict":"OPEN","purpose":"复用原文","items":[select(row,&["id","start","end"])]});
            let mut v = open(docs, &req)?.pop().ok_or(BAD)?;
            let pin = hash(&v)?;
            if row["hash"] != pin {
                return Err("STALE_BINDING");
            }
            let file_hash = v.as_object_mut().ok_or(BAD)?.remove("sha256").ok_or(BAD)?;
            let n = v.to_string().len();
            if r.spent + n > 2048 || !r.seen.insert(pin.clone()) {
                continue;
            }
            r.spent += n;
            let mut record = select(&v, &["id", "path", "kind", "start", "end"]);
            record["action"] = json!("REUSE");
            record["origin"] = json!("research");
            record["purpose"] = json!("同角色已批关卡原文复用");
            record["gate"] = row["gate"].clone();
            record["sha256"] = file_hash;
            record["hash"] = json!(pin);
            record["text_hash"] = json!(sha256(v["text"].as_str().ok_or(BAD)?.as_bytes()));
            r.reused.push(record);
            append(&mut self.base, "investigation", v)?;
        }
        Ok(())
    }

    pub(super) fn drop_reuse(&mut self) -> bool {
        if let Some(r) = self.research.as_mut()
            && !r.reused.is_empty()
        {
            r.reused.clear();
            r.seen.clear();
            r.spent = 0;
            self.base
                .as_object_mut()
                .expect("projected object")
                .remove("investigation");
            return true;
        }
        false
    }
    pub(super) fn record_reuse(&mut self) {
        if let Some(r) = self.research.as_mut() {
            for mut row in r.reused.drain(..) {
                row["turn"] = self.metrics["round"].clone();
                row["read_at"] = json!(timestamp(SystemTime::now()));
                self.trace.push(row);
            }
        }
    }

    pub(super) fn lookup(&mut self, request: &Value) -> Result<()> {
        if self.reads >= self.limit() {
            return Err("DISCLOSURE_BUDGET");
        }
        let purpose = text(&request["purpose"]).map_err(|_| "IMPLEMENTATION_QUESTION_REQUIRED")?;
        if purpose.len() > 1024 {
            return Err(BAD);
        }
        let r = self.research.as_mut().ok_or("NOT_AVAILABLE")?;
        if r.misses >= 2 || r.spent >= BYTES {
            return Err("DISCLOSURE_BUDGET");
        }
        let docs = r.archive()?;
        let hits = if request["verdict"] == "SEARCH" {
            let mut q = request.clone();
            let mut results = if let Some(items) = q.as_object_mut().ok_or(BAD)?.remove("items") {
                open(
                    docs,
                    &json!({"verdict":"OPEN","items":items,"purpose":purpose}),
                )?
            } else {
                vec![]
            };
            results.extend(search(docs, &q)?);
            results
        } else {
            open(docs, request)?
        };
        let mut next = r.seen.clone();
        let mut bytes = r.spent;
        let mut results = vec![];
        let mut records = vec![];
        let mut limited = false;
        for mut hit in hits {
            let pin = hash(&hit)?;
            if next.contains(&pin) {
                continue;
            }
            let file_hash = hit
                .as_object_mut()
                .ok_or(BAD)?
                .remove("sha256")
                .ok_or(BAD)?;
            let size = hit.to_string().len();
            if size > BYTES - bytes {
                limited = true;
                continue;
            }
            next.insert(pin.clone());
            bytes += size;
            let mut record = select(&hit, &["id", "kind", "path", "start", "end", "sha256"]);
            record["sha256"] = file_hash;
            record["hash"] = json!(pin);
            record["origin"] = json!("research");
            record["text_hash"] = json!(sha256(hit["text"].as_str().ok_or(BAD)?.as_bytes()));
            record["purpose"] = json!(purpose);
            record["action"] = request["verdict"].clone();
            record["turn"] = json!(self.metrics["round"].as_u64().unwrap_or(0) + 1);
            record["read_at"] = json!(timestamp(SystemTime::now()));
            records.push(record);
            results.push(hit);
        }
        let mut submission = json!({"investigation":self.base["investigation"]});
        let miss = results.is_empty();
        if !miss {
            for result in results {
                append(&mut submission, "investigation", result)?;
            }
        }
        submission["lookup_status"] = json!(if limited {
            "部分资料超过预算，请缩小范围或说明依据缺口"
        } else if miss {
            "无新增命中，请换词或说明依据缺口"
        } else {
            "已按授权提供"
        });
        let old = (std::mem::replace(&mut r.seen, next), r.spent, r.misses);
        r.spent = bytes;
        r.misses = if miss { r.misses + 1 } else { 0 };
        self.reads += 1;
        if let Err(e) = self.commit(self.granted.clone(), purpose, submission) {
            self.reads -= 1;
            let r = self.research.as_mut().ok_or(BAD)?;
            (r.seen, r.spent, r.misses) = old;
            return Err(e);
        }
        self.trace.extend(records);
        Ok(())
    }
}

fn hit(id: &str, d: &Value, start: usize, end: usize, body: &str) -> Value {
    let mut v = select(
        d,
        &[
            "kind",
            "path",
            "sha256",
            "date",
            "environment",
            "deployment",
            "title",
        ],
    );
    v["id"] = json!(id);
    v["start"] = json!(start);
    v["end"] = json!(end);
    v["text"] = json!(body);
    v
}

fn open(docs: &Archive, q: &Value) -> Result<Vec<Value>> {
    if !fields(q, &["verdict", "purpose", "items"]) {
        return Err(BAD);
    }
    let items = q["items"]
        .as_array()
        .filter(|a| (1..=BATCH).contains(&a.len()))
        .ok_or(BAD)?;
    let mut out = vec![];
    for item in items {
        let id = text(&item["id"])?;
        let d = docs.get(id).ok_or("NOT_AVAILABLE")?;
        let body = text(&d["body"])?;
        if d["kind"] == "skill" && fields(item, &["id"]) {
            out.push(hit(id, d, 1, body.lines().count(), body));
            continue;
        }
        if !fields(item, &["id", "start", "end"]) || d["kind"] == "skill" {
            return Err(BAD);
        }
        let start = item["start"].as_u64().filter(|n| *n > 0).ok_or(BAD)?;
        let end = item["end"]
            .as_u64()
            .filter(|n| *n >= start && *n - start < 80)
            .ok_or(BAD)?;
        let content = body
            .lines()
            .skip((start - 1) as usize)
            .take((end - start + 1) as usize)
            .collect::<Vec<_>>();
        if content.is_empty() {
            return Err("MISSING_LINES");
        }
        out.push(hit(
            id,
            d,
            start as usize,
            start as usize + content.len() - 1,
            &content.join("\n"),
        ));
    }
    Ok(out)
}

fn search(docs: &Archive, q: &Value) -> Result<Vec<Value>> {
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
                if d["kind"] != kind {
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
            for (_, id) in ranked.into_iter().take(2) {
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
    Ok(out)
}
