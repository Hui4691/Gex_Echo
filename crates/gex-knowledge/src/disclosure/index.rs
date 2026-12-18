use super::*;
use crate::{
    catalog::{builtins, guidance},
    library::version,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

impl Scope {
    fn register(
        &mut self,
        kind: &'static str,
        name: &str,
        body: &str,
        needed: bool,
        title: &str,
    ) -> Result<&mut Resource> {
        if body.trim().is_empty() {
            return Err("MISSING_CONTENT");
        }
        let id = if kind == "method" {
            name.to_owned()
        } else {
            format!("{}{}", &kind[..1], self.index.len() + 1)
        };
        if self.index.iter().any(|r| r.id == id) {
            return Err("DUPLICATE_RESOURCE");
        }
        let pin = sha256(body.as_bytes());
        let binding = encode(&json!([self.pin, id, kind, name, pin]), Encoding::Ledger)
            .map_err(|_| "INVALID_JSON")?;
        let version = URL_SAFE_NO_PAD.encode(Sha256::digest(binding));
        self.index.push(Resource {
            id,
            kind,
            name: name.to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
            pin,
            version,
            mandatory: needed,
            delayed: false,
            implementation: false,
            previous: None,
            source: None,
        });
        self.index.last_mut().ok_or("INVALID_SCOPE")
    }

    pub(super) fn register_all(
        &mut self,
        ctx: &Value,
        cat: Catalog,
        gate: u8,
        phase: &str,
    ) -> Result<()> {
        let library = &ctx["library"];
        let delay = self.v2
            && present(library)
            && library.get("frame_trial").is_none_or(|v| v == true)
            && gate <= 2
            && phase != "R2"
            && !present(&ctx["revision"]);
        let directory = cat.list();
        let methods = ctx["methods"].as_array().ok_or("STALE_BINDING")?;
        if ctx["skill_directory"] != json!(directory) || methods.len() != directory.len() {
            return Err("STALE_BINDING");
        }
        for (i, (row, body)) in directory.iter().zip(methods).enumerate() {
            let id = text(&row["id"])?;
            let body = text(body)?;
            if row["version"] != sha256(body.as_bytes()) {
                return Err("STALE_BINDING");
            }
            let needed = phase != "W" || i == 0 || id == "pm-handoff" && present(&ctx["feedback"]);
            self.register("method", id, body, needed, text(&row["title"])?)?;
        }
        if self.v2 && present(library) {
            self.library(ctx, gate, &phase[..1], delay)?;
        }
        for (key, value) in ctx["references"].as_object().ok_or("MISSING_CONTEXT")? {
            if key.ends_with("#whole") || key == "ui" && (gate, phase) != (3, "W") {
                continue;
            }
            let needed = key == "ui";
            let title = key
                .split('#')
                .next()
                .unwrap_or("")
                .rsplit('/')
                .next()
                .unwrap_or("");
            self.register("reference", key, text(value)?, needed, title)?
                .delayed = delay && !needed;
        }
        if phase == "W" && present(&ctx["feedback"]) && ctx.get("returned").is_some() {
            for (file, body) in ctx["returned"]["files"]
                .as_object()
                .ok_or("INVALID_FILES")?
            {
                self.register(
                    "draft",
                    file,
                    text(body)?,
                    false,
                    &format!("本关上版稿 {file}"),
                )?;
            }
        }
        if phase == "R1" {
            return Ok(());
        }
        if self.v2 && present(&ctx["prior"]) {
            let prior = ctx["prior"].as_array().ok_or("INVALID_FILES")?;
            let approvals = ctx
                .get("prior_approved")
                .cloned()
                .unwrap_or_else(|| json!(vec![true; prior.len()]));
            if !approvals
                .as_array()
                .is_some_and(|v| v.len() == prior.len() && v.iter().all(Value::is_boolean))
            {
                return Err("INVALID_FILES");
            }
            for (i, draft) in prior.iter().enumerate() {
                let status = if approvals[i] == true {
                    "已批 "
                } else {
                    "待合并确认 "
                };
                for (file, body) in draft["files"].as_object().ok_or("INVALID_FILES")? {
                    // The full G1 document is already present. Do not advertise
                    // an identical copy as an additional chargeable READ.
                    if i == 0
                        && ctx["deduplicate_scope"] == true
                        && ctx["scope_context"].get(file) == Some(body)
                    {
                        continue;
                    }
                    // G4 R2 already has the verified package and its source map.
                    // Leave the approved original available for any difference.
                    if gate == 4
                        && phase == "R2"
                        && ctx["scoped_reads"] == true
                        && approvals[i] == true
                        && ctx["candidate"]["files"].get(file) == Some(body)
                    {
                        continue;
                    }
                    let path = format!("G{}/{file}", i + 1);
                    self.register(
                        "approved",
                        &path,
                        text(body)?,
                        gate == 3 && path == "G2/scenarios.md",
                        &format!("{status}{path}"),
                    )?;
                }
            }
            self.base["prior_approved"] = approvals;
        } else if gate >= 2 && ctx.get("upstream").is_some() {
            for (file, body) in ctx["upstream"]["files"]
                .as_object()
                .ok_or("INVALID_FILES")?
            {
                self.register(
                    "approved",
                    file,
                    text(body)?,
                    false,
                    &format!("上关已批 {file}"),
                )?;
            }
        }
        Ok(())
    }

    fn library(&mut self, ctx: &Value, gate: u8, role: &str, delay: bool) -> Result<()> {
        let lib = &ctx["library"];
        let pack = &lib["pack"];
        if lib["version"] != version(lib)? || pack["version"] != hash(&pack["methods"])? {
            return Err("STALE_BINDING");
        }
        self.pin = hash(&json!([self.pin, lib["version"]]))?;
        self.pins =
            json!({"project":lib["project"],"library":lib["version"],"methods":pack["version"]});
        let modern = lib.get("frame_trial").is_some();
        let guide = if gate == 1 {
            "按需 READ 授权的手册、观察记录和实现资料，核对与需求相关的系统现状。查实现时用 purpose 写明问题。区分已知事实、推断与建议，设计资料和代码不能单独证明线上行为。核实直接影响方向的前提，区分产品可行性与尚未核实的技术条件。检查方法不产生新需求。".to_owned()
        } else {
            "先辨明真实对象与行为，歧义影响范围先提问。仅在触发条件成立时补读专项，核对不适用条件。知识按摘要、规则、原始依据逐层补读。标明引文位置、日期和环境，冲突并列。过期或待核内容不能作结论。关键证据不足说明缺失、影响和补证动作。".to_owned()+if modern{guidance()}else{""}
        };
        self.base["guidance"] = json!(guide);
        if let Some(info) = lib.get("research") {
            self.enable_research(info, gate, role)?;
        }
        let deferred = if gate == 1 && lib.get("research").is_none() {
            builtins()?
        } else {
            json!({})
        };
        for (name, method) in pack["methods"].as_object().ok_or("STALE_BINDING")? {
            if !name.starts_with(&format!("{role}/")) || method == &deferred[name] {
                continue;
            }
            let title = format!(
                "{} · {}（排除{}）",
                text(&method["title"])?,
                text(&method["trigger"])?,
                text(&method["exclude"])?
            );
            let body = format!("{title}。{}", text(&method["detail"])?);
            self.register(
                "method",
                &format!("special-{}", &name[2..]),
                &body,
                false,
                &title,
            )?;
        }
        for (name, item) in lib["entries"].as_object().ok_or("STALE_BINDING")? {
            if !item["gates"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == gate))
                || !item["roles"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == role))
            {
                continue;
            }
            if item["type"] == "preference" && role != "W" {
                return Err("BAD_SCOPE");
            }
            let label_title = if item["status"] == "valid" {
                text(&item["title"])?
            } else {
                "待补有效来源"
            };
            let baseline = matches!(item["type"].as_str(), Some("design" | "history"));
            let mut needed = item["type"] == "constraint" || baseline && present(&ctx["revision"]);
            let implementation = item["type"] == "implementation" && modern;
            let mut previous = None;
            for (level, label) in [
                ("summary", "摘要"),
                ("detail", "规则"),
                ("evidence", "原始依据"),
            ] {
                let body = if item["status"] != "valid" {
                    if level != "summary" {
                        continue;
                    }
                    needed = true;
                    "待补有效来源"
                } else if present(&item[level]) {
                    text(&item[level])?
                } else {
                    continue;
                };
                let prefix = if implementation {
                    "当前实现事实 · "
                } else {
                    ""
                };
                let mut title = format!(
                    "{prefix}{} · {label} · {}",
                    label_title,
                    text(&item["status"])?
                );
                if item.get("changed_from").is_some() {
                    title.push_str(" · 较上单有变更");
                }
                let r = self.register(
                    "knowledge",
                    &format!("{name}/{level}"),
                    body,
                    needed,
                    &title,
                )?;
                let mut source = item.clone();
                let m = source.as_object_mut().ok_or("BAD_SOURCE")?;
                for key in [
                    "summary",
                    "detail",
                    "evidence",
                    "gates",
                    "roles",
                    "prefetch_on",
                ] {
                    m.remove(key);
                }
                source["title"] = json!(label_title);
                source["level"] = json!(level);
                r.source = Some(source);
                r.implementation = implementation;
                r.delayed = baseline && delay;
                r.previous = previous;
                previous = Some(r.id.clone());
            }
        }
        Ok(())
    }
}
