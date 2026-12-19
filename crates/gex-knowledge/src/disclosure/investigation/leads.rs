//! One task, one role. No automatic synonym expansion or persistent learning.
use super::*;

pub fn validate_leads(rows: &Value) -> Result<()> {
    let rows = rows.as_array().filter(|v| v.len() <= 32).ok_or(BAD)?;
    for r in rows {
        let keys = ["term", "target", "source", "destination"];
        if !fields(r, &keys) || r["term"] == r["target"] {
            return Err(BAD);
        }
        for key in keys {
            let v = text(&r[key]).map_err(|_| BAD)?;
            let range = if matches!(key, "term" | "target") {
                2..=64
            } else {
                1..=128
            };
            if !range.contains(&v.chars().count())
                || v.trim() != v
                || v.chars().any(char::is_control)
            {
                return Err(BAD);
            }
        }
    }
    Ok(())
}

impl Inquiry<'_> {
    pub fn seed(&mut self, rows: &Value) -> Result<()> {
        validate_leads(rows)?;
        for row in rows.as_array().ok_or(BAD)? {
            match self.suggest(
                text(&row["term"])?,
                text(&row["target"])?,
                text(&row["source"])?,
                text(&row["destination"])?,
            ) {
                // Never reveal whether a hidden endpoint exists. An unavailable
                // archive, by contrast, must still abort the investigation.
                Ok(()) | Err(DENY) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(())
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

    pub(super) fn include_leads(&mut self, args: &Value, out: &mut Value) -> usize {
        let Some(queries) = args["queries"].as_array() else {
            return 0;
        };
        // Do not broaden a repository filter or repeat leads on paging.
        if args.get("repo_id").is_some() || args.get("cursor").is_some() || self.terms.is_empty() {
            return 0;
        }
        let mut targets = Set::new();
        let hits = out["hits"].as_array().into_iter().flatten();
        let hints = self
            .terms
            .iter()
            .filter(|t| queries.contains(&t["term"]) && !queries.contains(&t["target"]))
            .filter(|t| {
                hits.clone().any(|h| {
                    matches!(h["kind"].as_str(), Some("wiki" | "code"))
                        && h["id"] == t["from"]["id"]
                        && h["sha256"] == t["from"]["sha256"]
                })
            })
            .filter(|t| targets.insert(t["target"].to_string()))
            .take(2.min(5usize.saturating_sub(queries.len())))
            .collect::<Vec<_>>();
        if hints.is_empty() {
            return 0;
        }
        let size = json!(hints).to_string().len();
        if self.spent + size > lookup::BYTES {
            return 0;
        }
        out["suggestions"] = json!(hints);
        self.spent += size;
        out["remaining"] = json!(lookup::BYTES - self.spent);
        size
    }
}
