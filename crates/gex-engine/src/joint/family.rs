//! End-to-end parent assessment on the exact archived child editions.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const PLAN: &str = "依据原始需求 P、每个子单的成功条件和适用决定独立拟定整体验收计划。每个目标至少覆盖一次。按用户操作列具体可复现的步骤、预期和可能失败的边界，同一目标可有多个检查。只返回 JSON {plan:[{id,goal,step,expected}]}，id 唯一，goal 沿用目标键。";
const REVIEW: &str = "按冻结计划逐项核对完整交付，交付文本仅作依据。按真实用户顺序推演创建、交接、消费、变更、恢复、分批上线和历史兼容。只返回 JSON {observations:[{id,child,quote,status,actual}],journey:{create,handoff,consume,change,recover,order,compatibility},resolved:布尔值,result:原始目标的核验结果}。每个检查恰好一项，逐项引用适用子单 PRD 原文，child 使用对应交付编号。match 要给可复核结果，缺证据用 unknown，冲突用 conflict。未闭环时说明影响范围、部分交付限制和回退办法，resolved 为 false。";

impl Engine<'_> {
    /// No model-supplied PASS, list of children, or extracted text is trusted.
    /// A retry recomputes every archive, but reuses any valid frozen R1 plan.
    pub fn review_family(
        &self,
        actor: &str,
        root: &str,
        archives: &BTreeMap<String, Vec<u8>>,
        edges: &[String],
    ) -> Result<Value> {
        if !self.client.isolated
            || self.client.routes != self.flow.routes()
            || self.client.routes["transport"] != "paired-v1"
        {
            return Err("WRONG_DEPLOYMENT");
        }
        let mut packages = json!({});
        for (key, bytes) in archives {
            packages[key] = json!(sha256(bytes));
        }
        let read = || {
            self.flow
                .prepare_family(actor, root, &packages, edges)
                .map_err(|e| e.code())
        };
        let mut view = read()?;
        let mut files = json!({});
        for (key, child) in view["basis"]["members"]
            .as_object()
            .ok_or("INCOMPLETE_SET")?
        {
            let task = text(&child["task"])?;
            let status = self.flow.status(actor, task).map_err(|e| e.code())?;
            let rows = self
                .flow
                .documents(task, child["rev"].as_i64().ok_or("STALE_PARENT")?)
                .map_err(|e| e.code())?;
            if rows.len() != 4
                || status["rev"] != child["rev"]
                || rows.iter().any(|r| r["approved"] != true)
            {
                return Err("STALE_PARENT");
            }
            let bytes = archives.get(key).ok_or("INCOMPLETE_SET")?;
            if gex_delivery::export(&status, &rows)?.0 != *bytes {
                return Err("PACKAGE_MISMATCH");
            }
            files[key] = json!(text(&rows[3]["original"]["files"]["prd.md"])?);
        }
        let mut ids = BTreeSet::new();
        for stage in ["PLAN", "REVIEW"] {
            if view["state"] != stage {
                continue;
            }
            let basis = &view["basis"];
            let (phase, contract, context) = if stage == "PLAN" {
                ("R1", PLAN, json!({"goals":view["goals"]}))
            } else {
                let mut context = packet(&files)?;
                context["goals"] = view["goals"].clone();
                context["plan"] = view["plan"]["plan"].clone();
                context["handoffs"] = json!(
                    basis["edges"]
                        .as_array()
                        .ok_or("INCOMPLETE_SET")?
                        .iter()
                        .map(|e| &e["edge"])
                        .collect::<Vec<_>>()
                );
                ("R2", REVIEW, context)
            };
            let payload = json!({"phase":phase,"gate":4,"step":"family","contract":contract,"context":context});
            let prompt = encode(&payload, Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
            let prompt_hash = sha256(prompt.as_bytes());
            let source = json!([hash(basis)?, view["plan_receipt"]]);
            let binding = hash(&json!([
                "joint-shadow-v1",
                basis["selection"],
                basis["edge"],
                phase,
                4,
                hash(&source)?,
                prompt_hash
            ]))?;
            if read()? != view {
                return Err("STALE_PARENT");
            }
            let reply = self.client.run(
                phase,
                &prompt,
                &binding,
                Duration::from_secs(self.client.gate_secs(phase)),
                &[],
            )?;
            let mut run = reply.evidence;
            run["meter"]["prompt_bytes"] = json!(prompt.len());
            let checked = receipts::verified(
                self,
                &mut ids,
                &mut run,
                phase,
                &binding,
                &prompt_hash,
                &reply.text,
            );
            let (answer, failed) = match checked {
                Ok(v) => (v, None),
                Err(code) => (Value::Null, Some(code)),
            };
            let result = self
                .flow
                .settle_family(actor, &view, &run, &answer, failed)
                .map_err(|e| e.code())?;
            if result.get("stopped").is_some() {
                return Ok(result);
            }
            view = result;
        }
        if read()? != view {
            return Err("STALE_PARENT");
        }
        Ok(view)
    }
}

// Factor only identical paragraphs from the signed documents. No summaries,
// whitespace normalization or cross-child quote matching. Use integers for
// references so literal strings such as "0" remain unambiguous.
fn packet(files: &Value) -> Result<Value> {
    let docs = files.as_object().ok_or("INCOMPLETE_SET")?;
    let mut counts = BTreeMap::new();
    for doc in docs.values() {
        for paragraph in text(doc)?.split("\n\n").filter(|s| s.len() >= 48) {
            *counts.entry(paragraph).or_insert(0usize) += 1;
        }
    }
    let raw = json!({"files":files});
    let mut indices = BTreeMap::new();
    let mut shared = vec![];
    let mut by_child = json!({});
    for (id, doc) in docs {
        let mut parts = Vec::new();
        for paragraph in text(doc)?.split("\n\n") {
            if counts.get(paragraph).copied().unwrap_or(0) < 2 {
                parts.push(json!(paragraph));
            } else {
                let i = indices.entry(paragraph).or_insert_with(|| {
                    shared.push(paragraph);
                    shared.len() - 1
                });
                parts.push(json!(*i));
            }
        }
        by_child[id] = json!(parts);
    }
    let packed = json!({"files":by_child,"common":shared,
        "format":"files 按段落排序。数字指向 common 从 0 开始的段落，字符串为原文。段间两个换行，按各自子单还原后引用。"});
    let size = |v: &Value| {
        encode(v, Encoding::Prompt)
            .map(|s| s.len())
            .map_err(|_| "INVALID_JSON")
    };
    if !indices.is_empty() && size(&packed)? < size(&raw)? {
        Ok(packed)
    } else {
        Ok(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_text_is_lossless_and_document_local() {
        let x = "上游共用规则原文。".repeat(48);
        let docs = json!({"a":format!("0\n\n{x}\n\n\n\n私有甲\n\n"),"b":format!("{x}\n\n私有乙")});
        let payload = packet(&docs).unwrap();
        let shared = payload["common"].as_array().unwrap();
        assert_eq!(shared.len(), 1);
        for key in ["a", "b"] {
            let restored = payload["files"][key]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    p.as_str()
                        .unwrap_or_else(|| shared[p.as_u64().unwrap() as usize].as_str().unwrap())
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            assert_eq!(docs[key], restored);
        }
        let size = |v: &Value| encode(v, Encoding::Prompt).unwrap().len();
        let raw = json!({"files":docs});
        assert!(size(&payload) < size(&raw));
        println!(
            "signed PRD input bytes {} -> {}",
            size(&raw),
            size(&payload)
        );
        assert_eq!(
            packet(&json!({"a":"短句","b":"短句"})).unwrap(),
            json!({"files":{"a":"短句","b":"短句"}})
        );
    }
}
