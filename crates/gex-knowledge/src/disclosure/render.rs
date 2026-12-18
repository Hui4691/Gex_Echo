use super::*;
use crate::library::timestamp;
use std::time::SystemTime;

impl Scope {
    /// Build the entire batch before mutating this scope. A bad key, version or
    /// oversize prompt never grants a partial read or spends a turn.
    pub(super) fn commit(&mut self, extra: Set, purpose: &str, submission: Value) -> Result<()> {
        let mut payload = self.base.clone();
        let submitted = submission.as_object().ok_or("INVALID_SCOPE")?;
        for (key, value) in submitted {
            payload[key] = value.clone();
        }
        payload["methods"] = json!([]);
        payload["references"] = json!({});
        payload["directory"] = json!([]);
        let mut available = Available::new();
        let shown: Set = self
            .index
            .iter()
            .filter(|r| r.mandatory || self.prefetched.contains(&r.id))
            .map(|r| r.id.clone())
            .chain(extra.iter().cloned())
            .collect();
        let mut visible = vec![];
        for (idx, r) in self.index.iter().enumerate() {
            if r.delayed && payload.get("frame").is_none()
                || r.previous.as_ref().is_some_and(|key| !shown.contains(key))
            {
                continue;
            }
            if !shown.contains(&r.id) {
                let row = if self.table {
                    json!([r.id, r.title, r.version])
                } else {
                    json!({"id":r.id,"title":r.title,"version":r.version})
                };
                append(&mut payload, "directory", row)?;
                available.insert(r.id.clone(), r.version.clone());
                continue;
            }
            visible.push(idx);
            match r.kind {
                "method" => append(&mut payload, "methods", json!(r.body))?,
                "knowledge" => {
                    let mut item = r.source.clone().ok_or("BAD_SOURCE")?;
                    item["text"] = json!(r.body);
                    let group = if r.implementation {
                        "implementation_facts"
                    } else {
                        "knowledge"
                    };
                    append(&mut payload, group, item)?;
                }
                "draft" => payload["returned"]["files"][&r.name] = json!(r.body),
                "approved" => payload["upstream"]["files"][&r.name] = json!(r.body),
                _ => {
                    if payload["references"].get(&r.name).is_some() {
                        return Err("DUPLICATE_RESOURCE");
                    }
                    payload["references"][&r.name] = json!(r.body);
                }
            }
        }
        let remaining = self
            .limit()
            .checked_sub(self.reads + usize::from(extra != self.granted))
            .ok_or("DISCLOSURE_BUDGET")?;
        let mut contract = if remaining > 0 && (!available.is_empty() || self.research.is_some()) {
            let table = if self.table {
                "目录行 [id,标题,version]。"
            } else {
                ""
            };
            format!(
                r#"{table}补读只回 {{"verdict":"READ","ids":["目录中的实际id"]}}。只从本轮 directory 选需要的 id，勿重复，无需抄写版本。每轮至多{BATCH}项，余{remaining}轮。资料足够直接提交。"#
            )
        } else {
            "本轮直接按本关约定提交，必要资料不足时说明缺口。".to_owned()
        };
        if self.v2 && remaining > 0 {
            if self.delayed && payload.get("frame").is_none() {
                contract.push_str(r#"如需查阅现行设计或历史方案，先回 {"verdict":"FRAME","frame":"独立问题判断或初步机制"}，查阅后说明取舍变化。"#);
            }
            if !available.is_empty() {
                contract.push_str("可增加 purpose 字段写明查证目的。");
            }
        }
        if remaining > 0
            && let Some(r) = &self.research
        {
            contract.push_str(r.contract());
        }
        payload["read_contract"] = json!(contract);
        // Automatic context must never push an otherwise valid first
        // projection over the host limit. save() is atomic on error.
        match self.save(payload, available, extra.clone()) {
            Err("DISCLOSURE_BUDGET")
                if self.trace.is_empty() && (self.drop_reuse() || !self.prefetched.is_empty()) =>
            {
                self.prefetched.clear();
                return self.commit(extra, purpose, submission);
            }
            result => result?,
        }
        for (key, value) in submitted {
            self.base[key] = value.clone();
        }
        if self.v2 {
            self.record_reuse();
            let seen: Set = self
                .trace
                .iter()
                .filter(|v| v["origin"] != "research")
                .filter_map(|v| v["id"].as_str().map(str::to_owned))
                .collect();
            for i in visible {
                let r = &self.index[i];
                if seen.contains(&r.id) {
                    continue;
                }
                let purpose = if self.prefetched.contains(&r.id) {
                    "宿主预取"
                } else {
                    purpose
                };
                let mut record = json!({"id":r.id,"kind":r.kind,"name":r.name,"hash":r.pin,"turn":self.metrics["round"],
                    "purpose":purpose,"read_at":timestamp(SystemTime::now())});
                if self.prefetched.contains(&r.id) {
                    record["origin"] = json!("host");
                }
                if let Some(source) = &r.source {
                    record["source"] = source.clone();
                }
                self.trace.push(record);
            }
        }
        Ok(())
    }
    pub(super) fn save(&mut self, payload: Value, available: Available, extra: Set) -> Result<()> {
        let serialized = encode(&payload, Encoding::Prompt).map_err(|_| "INVALID_JSON")?;
        let size = serialized.len() as u64;
        if size > MAX_BYTES as u64 {
            return Err("DISCLOSURE_BUDGET");
        }
        let count = serialized.chars().count() as u64;
        self.metrics = json!({"round":self.metrics["round"].as_u64().unwrap_or(0)+1,
            "expanded":extra.len(),"prompt_chars":count,"prompt_bytes":size,
            "first_chars":self.metrics["first_chars"].as_u64().unwrap_or(count),
            "cumulative_chars":self.metrics["cumulative_chars"].as_u64().unwrap_or(0)+count,
            "cumulative_bytes":self.metrics["cumulative_bytes"].as_u64().unwrap_or(0)+size,
            "soft_limit_chars":4000,"over_target":count>4000,"hard_limit_bytes":MAX_BYTES});
        self.available = available;
        self.payload = payload;
        self.reads += usize::from(extra != self.granted);
        self.granted = extra;
        Ok(())
    }
}
