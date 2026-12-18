use super::*;
impl Scope {
    pub(super) fn read_request(&mut self, request: &Value) -> Result<()> {
        let mut request = request.clone();
        let purpose = if self.v2
            && let Some(value) = request.as_object_mut().and_then(|m| m.remove("purpose"))
        {
            Some(text(&value)?.to_string())
        } else {
            None
        };
        let full = self.research.is_some() && request["full"] == true;
        if full {
            request.as_object_mut().ok_or("BAD_READ")?.remove("full");
        }
        let short = fields(&request, &["verdict", "ids"]);
        if request["verdict"] != "READ" || !(short || fields(&request, &["verdict", "items"])) {
            return Err("BAD_READ");
        }
        let selection = request[if short { "ids" } else { "items" }]
            .as_array()
            .filter(|a| (1..=BATCH).contains(&a.len()))
            .ok_or("BAD_READ")?;
        if self.reads >= self.limit() {
            return Err("DISCLOSURE_BUDGET");
        }
        let mut extra = self.granted.clone();
        for item in selection {
            if !short && !fields(item, &["id", "version"]) {
                return Err("BAD_READ");
            }
            let id = if short { item } else { &item["id"] }
                .as_str()
                .ok_or("NOT_AVAILABLE")?;
            let version = self.available.get(id).ok_or("NOT_AVAILABLE")?;
            if !short && item["version"] != *version || !extra.insert(id.into()) {
                return Err("NOT_AVAILABLE");
            }
        }
        if full {
            for r in &self.index {
                if (!r.delayed || self.base.get("frame").is_some())
                    && r.kind == "knowledge"
                    && r.previous
                        .as_ref()
                        .is_some_and(|id| extra.contains(id) && !self.granted.contains(id))
                {
                    extra.insert(r.id.clone());
                }
            }
        }
        if purpose.is_none()
            && self
                .index
                .iter()
                .any(|r| r.implementation && extra.contains(&r.id) && !self.granted.contains(&r.id))
        {
            return Err("IMPLEMENTATION_QUESTION_REQUIRED");
        }
        self.commit(extra, purpose.as_deref().unwrap_or("按需补读"), json!({}))
    }
}
