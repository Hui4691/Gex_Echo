use super::*;
use similar::TextDiff;

impl Evolution<'_> {
    pub fn propose(
        &self,
        feedback: &str,
        key: &str,
        scope: &str,
        invalid_if: &str,
        method: Option<Value>,
        retire: bool,
    ) -> Result<Value> {
        let item = self.get("feedback", feedback)?;
        let role = text(&item["action"])?;
        ensure(matches!(role, "W" | "R"), "NOT_A_METHOD")?;
        let name = format!("{role}/{key}");
        ensure(
            (scope == "*" || scope == self.project) && target(&name),
            SCOPE,
        )?;
        ensure(
            item["source"] == self.closed(text(&item["source"]["task"])?)?,
            "SOURCE_CHANGED",
        )?;
        ensure(!invalid_if.trim().is_empty(), "MISSING_CONTENT")?;
        let records = catalog::active()?;
        let package = catalog::package(&records, scope)?;
        let before = &package["methods"][&name];
        let mut proof = Value::Null;
        let mut method = if retire {
            ensure(!before.is_null() && method.is_none(), "NOT_AVAILABLE")?;
            Value::Null
        } else if let Some(method) = method {
            method
        } else {
            let (proposed,receipt)=self.model("W",&json!({
                "prompt":"只提炼适用于目标角色的方法。保留适用、排除条件及必问问题或独立反例。返回 JSON，四个字段均为字符串，title、trigger、exclude、detail。",
                "role":role,"previous":before,"feedback":item["note"]}))?;
            proof = receipt;
            proposed
        };
        if !retire {
            ensure(
                method.as_object().is_some_and(|m| m.len() == 4),
                "BAD_METHOD",
            )?;
            for key in ["title", "trigger", "exclude", "detail"] {
                method[key] = json!(text(&method[key]).map_err(|_| "BAD_METHOD")?);
            }
            ensure(method["trigger"] != method["exclude"], "BAD_METHOD")?;
            for other in package["methods"].as_object().ok_or(BAD)?.values() {
                ensure(
                    method["detail"] != other["detail"] || method["trigger"] != other["trigger"],
                    "DUPLICATE_METHOD",
                )?;
            }
        }
        let from = format!("{before:#}\n");
        let to = format!("{method:#}\n");
        let diff = TextDiff::from_lines(&from, &to)
            .unified_diff()
            .header(&name, &name)
            .to_string();
        self.save("candidate",json!({"feedback":feedback,"name":name,"scope":scope,"method":method,
          "invalid_if":invalid_if.trim(),"before":before,"base":records[scope][&name],"diff":diff,"worker":proof}))
    }

    fn release(&self, commit: &str) -> Result<Value> {
        ledger(&self.root, &self.project, History::Tasks)?;
        let change = registry::read(commit, true)?;
        ensure(
            change["action"] == "approve"
                && change["project"] == self.project
                && change["owner"] == owner()?
                && (change["scope"] == "*" || change["scope"] == self.project)
                && change["name"].as_str().is_some_and(target),
            "FORBIDDEN",
        )?;
        Ok(change)
    }

    pub fn reverse(&self, commit: &str) -> Result<Value> {
        let change = self.release(commit)?;
        let review = self.get("review", text(&change["review"])?)?;
        let old = self.get("candidate", text(&review["candidate"])?)?;
        let (_, key) = text(&old["name"])?.split_once('/').ok_or(SCOPE)?;
        let method = old.get("before").filter(|m| !m.is_null()).cloned();
        let retire = method.is_none();
        self.propose(
            text(&old["feedback"])?,
            key,
            text(&old["scope"])?,
            "回退目标的适用条件变化",
            method,
            retire,
        )
    }
    pub fn rollback(&self, commit: &str) -> Result<Value> {
        let change = self.release(commit)?;
        let scope = text(&change["scope"])?;
        let name = text(&change["name"])?;
        let (head, mut records) = registry::current()?;
        let original = registry::read(commit, false)?;
        let installed = &original[scope][name];
        ensure(
            installed.is_object() && records[scope][name] == *installed,
            "LATER_EDIT_REQUIRES_NEW_REVIEW",
        )?;
        if change["before"].is_null() {
            records[scope].as_object_mut().ok_or(BAD)?.remove(name);
        } else {
            records[scope][name] = change["before"].clone();
        }
        registry::install(
            &head,
            &records,
            json!({"action":"rollback","project":self.project,"owner":owner()?,
          "scope":scope,"name":name,"reverted":commit}),
        )
    }
}
