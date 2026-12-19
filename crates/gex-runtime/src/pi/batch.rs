//! A Pi assistant turn may request several reads. Bind each to its own
//! invocation and host reply. Only an isolated call may stage a submission.
use super::*;

#[derive(Default)]
pub(super) struct Batch {
    calls: Vec<Value>,
    started: std::collections::BTreeSet<String>,
    pub(super) pending: Option<Value>,
    outputs: BTreeMap<String, (String, bool)>,
    delivered: usize,
}

impl Batch {
    pub(super) fn declare(parts: &[Value], ids: &mut Vec<String>) -> Result<Self> {
        let calls: Vec<_> = parts
            .iter()
            .filter(|c| c["type"] == "toolCall")
            .cloned()
            .collect();
        check(!calls.is_empty() && ids.len() + calls.len() <= 14)?;
        let mut new_ids = Vec::new();
        for (i, call) in calls.iter().enumerate() {
            let name = call["name"]
                .as_str()
                .and_then(|s| s.strip_prefix("mcp__gex__"))
                .ok_or(BAD)?;
            let id = call["id"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or(BAD)?
                .to_owned();
            check(
                TOOLS.contains(&name)
                    && (name != "submit_gate" || calls.len() == 1)
                    && call["arguments"].is_object()
                    && !calls[..i]
                        .iter()
                        .any(|c| c["name"] == call["name"] && c["arguments"] == call["arguments"])
                    && !ids.contains(&id)
                    && !new_ids.contains(&id),
            )?;
            new_ids.push(id);
        }
        ids.extend(new_ids);
        Ok(Self {
            calls,
            ..Self::default()
        })
    }
    pub(super) fn start(&mut self, event: &Value) -> Result<()> {
        let id = event["toolCallId"].as_str().ok_or(BAD)?;
        let call = self.calls.iter().find(|c| c["id"] == id).ok_or(BAD)?;
        check(
            event["toolName"] == call["name"]
                && event["args"] == call["arguments"]
                && self.started.insert(id.to_owned()),
        )
    }
    pub(super) fn outstanding(&self) -> bool {
        self.started.len() > self.outputs.len()
    }
    // The helper has an MCP request ID, not Pi's toolCallId. Only an
    // unambiguous declaration with identical arguments can authorize it.
    pub(super) fn identify(&self, wire: &Value) -> Result<Option<String>> {
        let name = format!("mcp__gex__{}", wire["name"].as_str().ok_or(BAD)?);
        let call = self
            .calls
            .iter()
            .find(|c| c["name"] == name && c["arguments"] == wire["args"])
            .ok_or(BAD)?;
        let id = call["id"].as_str().ok_or(BAD)?;
        check(!self.outputs.contains_key(id))?;
        Ok(self.started.contains(id).then(|| id.to_owned()))
    }
    pub(super) fn bind(&mut self, id: String, digest: String) -> Result<()> {
        check(self.started.contains(&id) && !self.outputs.contains_key(&id))?;
        self.outputs.insert(id, (digest, false));
        Ok(())
    }
    pub(super) fn end(&mut self, event: &Value) -> Result<()> {
        let id = event["toolCallId"].as_str().ok_or(BAD)?;
        let (digest, done) = self.outputs.get_mut(id).ok_or(BAD)?;
        check(
            !*done
                && event["isError"] == false
                && event["result"]["details"]["server"] == "gex"
                && self
                    .calls
                    .iter()
                    .any(|c| c["id"] == id && c["name"] == event["toolName"])
                && *digest == content(&event["result"])?,
        )?;
        *done = true;
        Ok(())
    }
    pub(super) fn message(&mut self, m: &Value) -> Result<()> {
        let call = self.calls.get(self.delivered).ok_or(BAD)?;
        let (digest, done) = self
            .outputs
            .get(call["id"].as_str().ok_or(BAD)?)
            .ok_or(BAD)?;
        check(
            *done
                && m["toolCallId"] == call["id"]
                && m["toolName"] == call["name"]
                && m["isError"] == false
                && *digest == content(m)?,
        )?;
        self.delivered += 1;
        Ok(())
    }
    pub(super) fn finish(&self, messages: &[Value], event: &Value) -> Result<()> {
        check(self.delivered == self.calls.len() && self.delivered > 0)?;
        let i = messages.len().checked_sub(self.delivered).ok_or(BAD)?;
        check(
            i > 0
                && messages[i - 1] == event["message"]
                && event["toolResults"]
                    .as_array()
                    .is_some_and(|rows| rows == &messages[i..]),
        )
    }
}
fn content(item: &Value) -> Result<String> {
    let [row] = item["content"].as_array().ok_or(BAD)?.as_slice() else {
        return Err(BAD);
    };
    check(row["type"] == "text")?;
    Ok(sha256(row["text"].as_str().ok_or(BAD)?.as_bytes()))
}
fn check(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(BAD) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn call(id: &str, name: &str) -> Value {
        json!({"type":"toolCall","id":id,"name":format!("mcp__gex__{name}"),"arguments":{}})
    }
    #[test]
    fn reverse_arrival_requires_start_and_exact_reply() -> Result<()> {
        let calls = [call("a", "read_skill"), call("b", "search_code")];
        let mut batch = Batch::declare(&calls, &mut vec![])?;
        let start =
            |i: usize| json!({"toolCallId":calls[i]["id"],"toolName":calls[i]["name"],"args":{}});
        batch.start(&start(0))?;
        assert!(batch.start(&start(0)).is_err());
        let wire = json!({"name":"search_code","args":{}});
        assert_eq!(batch.identify(&wire)?, None);
        batch.start(&start(1))?;
        assert!(
            batch
                .identify(&json!({"name":"search_code","args":{"id":"new"}}))
                .is_err()
        );
        assert_eq!(batch.identify(&wire)?.as_deref(), Some("b"));
        batch.bind("b".into(), sha256(b"answer"))?;
        assert!(batch.identify(&wire).is_err());
        let mut end = json!({"toolCallId":"b","toolName":calls[1]["name"],"isError":false,
            "result":{"details":{"server":"gex"},"content":[{"type":"text","text":"changed"}]}});
        assert!(batch.end(&end).is_err());
        end["result"]["content"][0]["text"] = json!("answer");
        batch.end(&end)?;
        assert!(batch.end(&end).is_err());
        assert!(batch.finish(&[], &json!({})).is_err());
        Ok(())
    }
    #[test]
    fn reject_ambiguous_mixed_and_over_budget() {
        let a = call("a", "read_skill");
        for b in [
            call("b", "read_skill"),
            call("a", "search_code"),
            call("b", "submit_gate"),
            call("b", "bash"),
        ] {
            assert!(Batch::declare(&[a.clone(), b], &mut vec![]).is_err());
        }
        assert!(Batch::declare(&[a], &mut vec!["prior".into(); 14]).is_err());
    }
}
