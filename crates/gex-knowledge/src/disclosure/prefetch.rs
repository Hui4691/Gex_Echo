//! Preload small, explicitly relevant bundles inside the existing authority.
//! No outside lookup, no model turn, no reduction in the model's READ budget.
use super::*;

impl Scope {
    pub(super) fn prepare(&mut self, ctx: &Value) {
        if self.delayed || ctx["library"]["frame_trial"] == true {
            return;
        }
        // Only W with feedback has draft resources. Keep large drafts on demand.
        let drafts = self.index.iter().filter(|r| r.kind == "draft");
        if drafts.clone().map(|r| r.body.len()).sum::<usize>() <= 12 * 1024 {
            self.prefetched.extend(drafts.map(|r| r.id.clone()));
        }
        let Some(rows) = ctx["entries"].as_object() else {
            return;
        };
        let Some(entries) = ctx["library"]["entries"].as_object() else {
            return;
        };
        let mut facts = Set::new();
        let mut chars = 0;
        let mut bytes = 0;
        let mut count = 0;
        // Start from role- and gate-filtered resources. Keep each evidence
        // chain intact. If too many match, let the model choose the subset.
        for r in &self.index {
            let Some(src) = &r.source else { continue };
            let Some(item) = src["id"].as_str().and_then(|id| entries.get(id)) else {
                continue;
            };
            if r.delayed
                || r.implementation
                || item["type"] != "fact"
                || item["status"] != "valid"
                || present(&item["detail"])
                || !present(&item["summary"])
                || !item["prefetch_on"].as_array().is_some_and(|terms| {
                    terms.iter().filter_map(Value::as_str).any(|term| {
                        !term.is_empty()
                            && rows
                                .values()
                                .filter_map(Value::as_str)
                                .any(|s| s.contains(term))
                    })
                })
            {
                continue;
            }
            count += usize::from(src["level"] == "summary");
            chars += r.body.chars().count();
            bytes += src.to_string().len() + r.body.len();
            if count > 2 || chars > 300 || bytes > 4096 {
                return;
            }
            facts.insert(r.id.clone());
        }
        self.prefetched.extend(facts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context(gate: u8, phase: &str) -> Value {
        let cat = Catalog::new(gate, phase, "v2").unwrap();
        let dir = cat.list();
        let methods: Vec<_> = dir
            .iter()
            .map(|r| {
                cat.read(r["id"].as_str().unwrap(), r["version"].as_str().unwrap())
                    .unwrap()
            })
            .collect();
        json!({"workflow":"v2","scoped_reads":true,"gate":gate,"phase":phase,"scope":"test","required":"task","contract":"contract","entries":{"row1":"change booking"},
          "clarifications":[],"effective_decisions":{},"prior_rules":[],"media":[],"references":{},"skill_directory":dir,"methods":methods,
          "feedback":"fix","returned":{"files":{"draft.md":"old draft"}},
          "library":{"frame_trial":false,"project":"test","pack":{"methods":{},"version":hash(&json!({})).unwrap()},
          "entries":{"fact":{"id":"fact","type":"fact","summary":"summary","evidence":"quote","title":"title","status":"valid","roles":["W","R"],"gates":[1,2,3,4],"prefetch_on":["booking"]}}}})
    }
    fn scope(mut ctx: Value) -> Scope {
        ctx["library"]["version"] = json!(crate::library::version(&ctx["library"]).unwrap());
        Scope::new(&ctx).unwrap()
    }
    #[test]
    fn relevant_short_evidence_keeps_provenance_and_read_budget() {
        for gate in 1..=4 {
            for phase in ["W", "R1"] {
                let s = scope(context(gate, phase));
                let p = s.render();
                assert_eq!(p["knowledge"][1]["text"], "quote");
                assert!(!p.to_string().contains("prefetch_on"));
                assert_eq!(p.get("returned").is_some(), phase == "W");
                assert_eq!(s.reads, 0);
                assert_eq!(s.usage()["round"], 1);
                assert_eq!(
                    s.trace
                        .iter()
                        .filter(|r| r["origin"] == "host" && r["hash"] == sha256(b"quote"))
                        .count(),
                    1
                );
            }
        }
    }
    #[test]
    fn automatic_reads_cannot_widen_scope_or_shortcut_a_frame() {
        for (key, v) in [
            ("status", json!("pending")),
            ("roles", json!(["R"])),
            ("gates", json!([2])),
            ("type", json!("implementation")),
            ("type", json!("history")),
            ("type", json!("preference")),
            ("summary", json!("x".repeat(300))),
            ("prefetch_on", json!(["unrelated"])),
            ("detail", json!("rule")),
        ] {
            let mut ctx = context(1, "W");
            ctx["library"]["entries"]["fact"][key] = v;
            assert!(!scope(ctx).render().to_string().contains("quote"), "{key}");
        }
        let mut ctx = context(1, "W");
        ctx["library"]["frame_trial"] = json!(true);
        assert!(scope(ctx).prefetched.is_empty());
        let mut ctx = context(1, "W");
        ctx["returned"]["files"]["draft.md"] = json!("x".repeat(12289));
        assert!(scope(ctx).render().get("returned").is_none());
    }
    #[test]
    fn overload_falls_back_to_manual_reads_with_the_original_ids() {
        let mut ctx = context(2, "W");
        for key in ["b", "c"] {
            let mut row = ctx["library"]["entries"]["fact"].clone();
            row["id"] = json!(key);
            ctx["library"]["entries"][key] = row;
        }
        let mut s = scope(ctx);
        assert!(s.render().get("knowledge").is_none());
        let ids: Vec<_> = s
            .index
            .iter()
            .filter(|r| r.kind == "knowledge" && r.previous.is_none())
            .map(|r| r.id.clone())
            .collect();
        assert_eq!(ids.len(), 3);
        s.expand(&json!({"verdict":"READ","ids":ids})).unwrap();
        assert_eq!(s.render()["knowledge"].as_array().unwrap().len(), 3);
    }
}
