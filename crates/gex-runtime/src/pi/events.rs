use super::*;
pub(super) struct Stream<'a> {
    id: &'a str,
    route: &'a Route<'a>,
    state: u8,
    messages: Vec<Value>,
    rows: BTreeMap<String, Value>,
    result: Option<String>,
    tool: Value,
    ids: Vec<String>,
    pub(super) expected: Option<String>,
}
fn valid(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(BAD) }
}
impl<'a> Stream<'a> {
    pub(super) fn new(id: &'a str, route: &'a Route<'a>) -> Self {
        Self {
            id,
            route,
            state: 0,
            messages: vec![],
            rows: BTreeMap::new(),
            result: None,
            tool: Value::Null,
            ids: vec![],
            expected: None,
        }
    }
    pub(super) fn push(&mut self, v: &Value) -> Result<bool> {
        let m = &v["message"];
        match (self.state, v["type"].as_str().ok_or(BAD)?) {
            (0, "response")
                if v["id"] == self.id
                    && v["command"] == "prompt"
                    && v["success"] == true
                    && v["data"]["disposition"] == "started" =>
            {
                self.state = 1
            }
            (1, "agent_start") => self.state = 2,
            (2, "turn_start") => self.state = 3,
            (3, "message_start" | "message_update") => {}
            (3, "message_end") => {
                match m["role"].as_str() {
                    Some("system" | "user") if self.messages.len() < 2 => {}
                    Some("assistant") => {
                        if m["model"] != self.route.model
                            || m["provider"] != "gex"
                            || m["api"] != "openai-responses"
                            || m["thinkingLevel"] != self.route.thinking
                        {
                            return Err(ID);
                        }
                        let rid = m["responseId"]
                            .as_str()
                            .filter(|s| {
                                !s.is_empty()
                                    && !s.chars().any(|c| c.is_whitespace() || c.is_control())
                            })
                            .ok_or(BAD)?;
                        valid(self.rows.insert(rid.into(), m["usage"].clone()).is_none())?;
                        if m["stopReason"] == "toolUse" {
                            let parts = m["content"].as_array().ok_or(BAD)?;
                            let mut calls = parts.iter().filter(|p| p["type"] == "toolCall");
                            self.tool = calls.next().ok_or(BAD)?.clone();
                            let id = self.tool["id"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .ok_or(BAD)?
                                .to_string();
                            valid(
                                calls.next().is_none()
                                    && self.ids.len() < 14
                                    && !self.ids.contains(&id),
                            )?;
                            self.ids.push(id);
                            self.state = 8;
                            self.messages.push(m.clone());
                            return Ok(false);
                        }
                        valid(m["stopReason"] == "stop")?;
                        let parts = m["content"].as_array().ok_or(BAD)?;
                        valid(
                            parts
                                .iter()
                                .all(|p| matches!(p["type"].as_str(), Some("thinking" | "text"))),
                        )?;
                        let texts: Vec<_> = parts.iter().filter(|p| p["type"] == "text").collect();
                        valid(texts.len() == 1)?;
                        let text = texts[0]["text"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .ok_or(BAD)?;
                        self.result = Some(text.into());
                        self.state = 4;
                    }
                    _ => return Err(BAD),
                }
                self.messages.push(m.clone());
            }
            (8, "tool_execution_start")
                if v["toolCallId"] == self.tool["id"]
                    && v["toolName"] == self.tool["name"]
                    && v["args"] == self.tool["arguments"] =>
            {
                self.state = 9
            }
            (9, "tool_execution_end")
                if v["toolCallId"] == self.tool["id"]
                    && v["toolName"] == self.tool["name"]
                    && v["isError"] == false
                    && v["result"]["details"]["server"] == "gex" =>
            {
                let body = v["result"]["content"][0]["text"].as_str().ok_or(BAD)?;
                valid(self.expected.as_ref() == Some(&sha256(body.as_bytes())))?;
                self.state = 10;
            }
            (10, "message_start") if m["role"] == "toolResult" => {}
            (10, "message_end")
                if m["role"] == "toolResult"
                    && m["toolCallId"] == self.tool["id"]
                    && m["toolName"] == self.tool["name"]
                    && m["isError"] == false =>
            {
                valid(
                    self.expected.take()
                        == Some(sha256(
                            m["content"][0]["text"].as_str().ok_or(BAD)?.as_bytes(),
                        )),
                )?;
                self.messages.push(m.clone());
                self.state = 11;
            }
            (11, "turn_end")
                if self.messages.iter().rev().nth(1) == Some(m)
                    && v["toolResults"] == json!([self.messages.last()]) =>
            {
                self.state = 2
            }
            (4, "turn_end") if self.messages.last() == Some(m) && v["toolResults"] == json!([]) => {
                self.state = 5
            }
            (5, "agent_end")
                if v["willRetry"] == false && v["messages"].as_array() == Some(&self.messages) =>
            {
                self.state = 6
            }
            (6, "agent_settled") if v["aborted"] == false => self.state = 7,
            _ => return Err(BAD),
        }
        Ok(self.state == 7)
    }
    pub(super) fn finish(self) -> Result<(String, Value)> {
        valid(self.state == 7)?;
        let sum = |k: &str| {
            self.rows
                .values()
                .try_fold(0_u64, |n, r| n.checked_add(r[k].as_u64()?))
        };
        let input = sum("input")
            .and_then(|n| n.checked_add(sum("cacheRead")?))
            .and_then(|n| n.checked_add(sum("cacheWrite")?));
        let meter = json!({"model":self.route.model,"reasoning_effort":self.route.thinking,
            "input_tokens":input,"uncached_input_tokens":sum("input"),"cache_read_tokens":sum("cacheRead"),
            "cache_write_tokens":sum("cacheWrite"),"output_tokens":sum("output"),"reasoning_tokens":sum("reasoning"),
            "requests":self.rows.keys().map(|r|sha256(r.as_bytes())).collect::<Vec<_>>(),
            "tools":self.ids.len(),"cost_usd":null});
        Ok((self.result.ok_or(BAD)?, meter))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn route<'a>() -> Route<'a> {
        Route {
            binary: Path::new("/pi"),
            worker: Path::new("/codex"),
            endpoint: Path::new("/endpoint"),
            model: "trial",
            family: "reviewer",
            worker_family: "openai",
            thinking: "off",
            timeout: Duration::from_secs(10),
            images: false,
        }
    }
    fn events() -> Vec<Value> {
        let m = json!({"role":"assistant","provider":"gex","model":"trial","api":"openai-responses","thinkingLevel":"off","stopReason":"stop","responseId":"a","content":[{"type":"text","text":"{}"}],"usage":{"input":3,"output":4,"cacheRead":5,"cacheWrite":1}});
        vec![
            json!({"id":"req","command":"prompt","type":"response","data":{"disposition":"started"},"success":true}),
            json!({"type":"agent_start"}),
            json!({"type":"turn_start"}),
            json!({"type":"message_end","message":m}),
            json!({"type":"turn_end","message":m,"toolResults":[]}),
            json!({"type":"agent_end","messages":[m],"willRetry":false}),
            json!({"type":"agent_settled","aborted":false}),
        ]
    }
    fn parse(items: &[Value]) -> Result<Value> {
        let r = route();
        let mut s = Stream::new("req", &r);
        for v in items {
            s.push(v)?;
        }
        Ok(s.finish()?.1)
    }
    #[test]
    fn require_unique_settled_run_and_exact_identity() {
        let rows = events();
        let m = parse(&rows).unwrap();
        assert_eq!(m["input_tokens"], 9);
        assert!(m["cost_usd"].is_null());
        for i in 0..rows.len() {
            assert!(parse(&rows[..i]).is_err());
            let mut extra = rows.clone();
            extra.insert(i, rows[i].clone());
            assert!(parse(&extra).is_err());
        }
        for (i, key, v) in [
            (0, "id", json!("old")),
            (5, "willRetry", json!(true)),
            (6, "aborted", json!(true)),
            (4, "message", json!({})),
            (3, "type", json!("tool_execution_start")),
        ] {
            let mut bad = rows.clone();
            bad[i][key] = v;
            assert!(parse(&bad).is_err());
        }
        for invalid in ["", " ", "resp 1", "resp\0"] {
            let mut bad = rows.clone();
            bad[3]["message"]["responseId"] = json!(invalid);
            bad[4]["message"]["responseId"] = json!(invalid);
            bad[5]["messages"][0]["responseId"] = json!(invalid);
            assert_eq!(parse(&bad), Err(BAD));
        }
        let mut bad = rows;
        bad[3]["message"]["model"] = json!("unknown");
        assert_eq!(parse(&bad), Err(ID));
    }
    #[test]
    fn reject_same_family_and_cancel_before_spawn() {
        let mut r = route();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gateway");
        let _s = std::os::unix::net::UnixListener::bind(&path).unwrap();
        r.endpoint = &path;
        r.family = " OpenAI ";
        assert_eq!(r.validate(), Err(ID));
        let mut cmd = Command::new("/bin/false");
        assert_eq!(
            transport(&mut cmd, b"", 2, &AtomicBool::new(true)),
            Err("INTERRUPTED")
        );
        assert_eq!(
            transport(&mut cmd, b"", 0, &AtomicBool::new(false)),
            Err("RUNTIME_TIMEOUT")
        );
    }
}
