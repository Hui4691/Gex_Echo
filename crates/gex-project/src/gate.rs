use super::*;
const INVALID: &str = "INVALID_GATE";
const PENDING: &str = "待拍板";
const DONE: &str = "已通过";
const REOPEN: &str = "需复核";
const QUOTE: &str = "APPROVAL_QUOTE_REQUIRED";
fn track(input: &str) -> Result<&'static str> {
    RULES["aliases"][input.trim().to_lowercase()]
        .as_str()
        .ok_or(INVALID)
}
fn maximum(track: &str) -> u64 {
    if track == "fast" { 2 } else { 4 }
}
fn fields(v: &Value) -> Result<(&'static str, u64, &str)> {
    let t = track(string(&v["track"])?)?;
    let gate = v["gate"]
        .as_u64()
        .filter(|n| (1..=maximum(t)).contains(n))
        .ok_or(INVALID)?;
    let status = string(&v["status"])?.trim();
    check(
        matches!(status, "进行中" | PENDING | DONE | REOPEN),
        INVALID,
    )?;
    Ok((t, gate, status))
}
pub(super) fn parse(raw: &str) -> Result<Value> {
    if let Some(m) = PATTERNS["TRAILING_STATE_COMMENT_RE"].captures(raw.trim()) {
        let mut v = decode(m[1].as_bytes())?;
        let (t, gate, status) = fields(&v)?;
        let approvals = &v["approved_gates"];
        let count = if status == DONE { gate } else { gate - 1 };
        let valid = v["version"] == 1
            && (v.get("workflow").is_none() || v["workflow"] == "v2")
            && map(approvals)?.len() == count as usize
            && (1..=count).all(|n| {
                let row = &approvals[n.to_string()];
                row["waived"].is_boolean()
                    && (n != maximum(t) || row["waived"] == false)
                    && (row["legacy"] == true
                        || (row["quote_len"].as_u64().is_some_and(|length| length >= 2)
                            && row["quote_sha256"].as_str().is_some_and(|digest| {
                                digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit())
                            })))
            });
        check(valid, "INVALID_GATE_STATE")?;
        v["track"] = json!(t);
        v["legacy_inferred"] = json!(false);
        map(&v["approved_gates"])?;
        array(&v["reopened_history"])?;
        return Ok(v);
    }
    // A damaged metadata block cannot turn its own text into a legacy sign-off.
    check(!raw.contains("pm-gate-state:"), "INVALID_GATE_STATE")?;
    let head = raw.lines().take(25).collect::<Vec<_>>().join("\n");
    let t = if head.contains("快速通道") {
        "fast"
    } else {
        "full"
    };
    let signed = if PATTERNS["LEGACY_SIMULATED_RE"].is_match(&head) {
        0
    } else if head
        .lines()
        .any(|line| PATTERNS["LEGACY_SIGNOFF_RE"].is_match(line) && signed_line(line))
    {
        maximum(t)
    } else if PATTERNS["LEGACY_GATE1_APPROVED_RE"].is_match(&head) {
        1
    } else {
        0
    };
    let mut approvals = json!({});
    for k in 1..=signed {
        approvals[k.to_string()] = json!({"approved_at":null,"quote_sha256":null,"quote_len":0,"waived":false,"legacy":true});
    }
    Ok(
        json!({"version":1,"track":t,"gate":signed.max(1),"status":if signed>0{DONE}else{PENDING},
        "last_submitted_at":null,"approved_gates":approvals,"reopened_history":[],"legacy_inferred":true}),
    )
}
fn approved(v: &Value) -> Result<Vec<u64>> {
    let mut keys = map(v)?
        .keys()
        .map(|k| k.parse::<u64>().map_err(|_| INVALID))
        .collect::<Result<Vec<_>>>()?;
    keys.sort();
    Ok(keys)
}
pub(super) fn summary(v: &Value) -> Result<Value> {
    if v.is_null() {
        return Ok(RULES["initial"].clone());
    }
    let (t, gate, status) = fields(v)?;
    let gates = &RULES["initial"]["tracks"][t];
    let n = maximum(t);
    let next = if gate == n {
        Value::Null
    } else {
        json!({"gate":gate+1,"name":gates[(gate+1).to_string()]})
    };
    Ok(
        json!({"is_new":false,"track":t,"track_label":RULES["tracks"][t],"total_gates":n,
        "gates":gates,"current_gate":gate,"current_gate_name":gates[gate.to_string()],
        "status":status,"approved_gates":approved(&v["approved_gates"])?,"final_signed_off":status==DONE && gate==n,
        "next_gate":next,"legacy_inferred":v["legacy_inferred"]==true,
        "hard_stop_rule":RULES["instructions"][format!("{t}/{gate}/{status}")]}),
    )
}
// Never reinterpret the approvals of an unversioned, in-flight task.
pub(super) fn workflow(state: &Value, installed: bool) -> Result<Value> {
    let mut out = summary(state)?;
    let modern = if state.is_null() {
        installed
    } else {
        state["workflow"] == "v2"
    };
    if modern {
        check(installed, "WORKFLOW_V2_REQUIRED")?;
        fn labels(v: &mut Value) {
            match v {
                Value::String(s) => {
                    *s = s
                        .replace("页面设计与结构骨架", "详细产品设计与场景验证")
                        .replace("功能地图与可交互原型", "页面结构、功能地图与交互验证")
                }
                Value::Object(m) => m.values_mut().for_each(labels),
                _ => {}
            }
        }
        labels(&mut out);
        out["workflow"] = json!("v2");
    } else if installed {
        out["workflow"] = json!("legacy");
    }
    Ok(out)
}
pub(super) fn signed_line(line: &str) -> bool {
    ![
        "SIGNOFF_PENDING_RE",
        "SIGNOFF_PROVISIONAL_RE",
        "FAKE_APPROVAL_RE",
    ]
    .iter()
    .any(|p| PATTERNS[*p].is_match(line))
        && ![
            "不签发",
            "不予签发",
            "不正式签发",
            "不予正式签发",
            "尚无正式签发",
            "计划签发",
        ]
        .iter()
        .any(|s| line.contains(s))
}
pub(super) fn valid_quote(q: &str) -> bool {
    q.chars().filter(|c| !c.is_whitespace()).count() >= 2
        && !PATTERNS["BARE_CONTINUE_RE"].is_match(q)
        && !PATTERNS["FAKE_APPROVAL_RE"].is_match(q)
        && !["不通过", "未通过", "不同意", "不批准", "不签发", "拒绝批准"]
            .iter()
            .any(|s| q.contains(s))
}
fn approve(old: &Value, info: &mut Value, at: &str, body: &str, q: &str) -> Result<()> {
    let cool = std::env::var("PM_GATE_MIN_REVIEW_SECONDS")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(5)
        .max(0);
    if cool > 0
        && let Some(ts) = old["last_submitted_at"].as_str()
    {
        let current = OffsetDateTime::parse(at, &Rfc3339).map_err(|_| INVALID)?;
        let started = OffsetDateTime::parse(ts, &Rfc3339).map_err(|_| INVALID)?;
        check(
            (current - started).whole_seconds() >= cool,
            "REVIEW_COOLDOWN",
        )?;
    }
    check(valid_quote(q) && body.contains(q), QUOTE)?;
    let hash = sha256(q.as_bytes());
    let key = old["gate"].to_string();
    let length = q.chars().count();
    check(
        length < 8
            || !map(info)?
                .iter()
                .any(|(k, v)| k != &key && v["quote_sha256"] == hash),
        "REUSED_APPROVAL",
    )?;
    info[key] = json!({"approved_at":at,"quote_sha256":hash,"quote_len":length,"waived":false});
    Ok(())
}
fn invalidate(
    approvals: &mut Value,
    history: &mut Vec<Value>,
    from: u64,
    reason: &str,
    mut entry: Value,
) -> Result<()> {
    let invalid: Vec<_> = approved(approvals)?
        .into_iter()
        .filter(|v| *v >= from)
        .collect();
    if !invalid.is_empty() {
        check(!reason.is_empty(), "REOPEN_REASON_REQUIRED")?;
        for k in &invalid {
            approvals
                .as_object_mut()
                .ok_or(INVALID)?
                .remove(&k.to_string());
        }
        entry["reason"] = json!(reason);
        entry["invalidated_gates"] = json!(invalid);
        history.push(entry);
    }
    Ok(())
}
fn advance(prev: &Value, args: &Value, body: &str, at: &str) -> Result<Value> {
    let (t, gate, status) = fields(args)?;
    let q = string(&args["approval_quote"])?.trim();
    let waiver = string(&args["waiver_quote"])?.trim();
    let why = string(&args["reopen_reason"])?.trim();
    let mut approvals = default(prev, "approved_gates", json!({}));
    let mut history = array(&prev["reopened_history"])?.to_vec();
    let mut submitted = if status == PENDING {
        json!(at)
    } else {
        Value::Null
    };
    if prev.is_null() {
        check(
            gate == 1 && matches!(status, "进行中" | PENDING) && q.is_empty() && waiver.is_empty(),
            "FIRST_GATE_REQUIRED",
        )?;
    } else {
        let (old, last, stage) = fields(prev)?;
        if t != old {
            invalidate(
                &mut approvals,
                &mut history,
                2,
                why,
                json!({"at":at,"from_track":old,"to_track":t}),
            )?;
        }
        if status == REOPEN {
            check(gate <= last, "FUTURE_GATE")?;
            invalidate(
                &mut approvals,
                &mut history,
                gate,
                why,
                json!({"at":at,"reopened_gate":gate}),
            )?;
        } else if gate == last {
            let recorded = approvals.get(gate.to_string()).is_some();
            if status != PENDING {
                submitted = prev["last_submitted_at"].clone();
            }
            if status == DONE {
                if !(recorded && stage == DONE && q.is_empty()) {
                    check(stage == PENDING, "REVIEW_REQUIRED")?;
                    approve(prev, &mut approvals, at, body, q)?;
                }
            } else {
                check(!recorded, "REOPEN_REQUIRED")?;
            }
        } else {
            check(gate > last, "REOPEN_REQUIRED")?;
            check(status != DONE, "REVIEW_REQUIRED")?;
            let mut missing: Vec<_> = (1..gate)
                .filter(|n| approvals.get(n.to_string()).is_none())
                .collect();
            if missing.contains(&last)
                && stage == PENDING
                && !q.is_empty()
                && (missing.len() == 1 || !waiver.is_empty())
            {
                approve(prev, &mut approvals, at, body, q)?;
                missing.retain(|n| *n != last);
            }
            if !missing.is_empty() {
                check(!waiver.is_empty(), QUOTE)?;
                check(
                    !missing.contains(&maximum(t))
                        && waiver.chars().filter(|c| !c.is_whitespace()).count() >= 4
                        && PATTERNS["WAIVER_INTENT_RE"].is_match(waiver)
                        && valid_quote(waiver)
                        && !["不要跳过", "不跳过", "不同意跳过", "不能跳过", "禁止跳过"]
                            .iter()
                            .any(|s| waiver.contains(s))
                        && body.contains(waiver),
                    "INVALID_WAIVER",
                )?;
                for k in missing {
                    approvals[k.to_string()] = json!({"approved_at":at,"quote_sha256":sha256(waiver.as_bytes()),"quote_len":waiver.chars().count(),"waived":true});
                }
            }
        }
    }
    Ok(
        json!({"version":1,"track":t,"gate":gate,"status":status,"last_submitted_at":submitted,
        "approved_gates":approvals,"reopened_history":history}),
    )
}

impl Projects {
    pub(super) fn save_progress(&self, args: &Value) -> Result<Value> {
        let entry = self.project(&self.config()?, string(&args["project"])?)?;
        check(entry.demands.is_dir(), BAD)?;
        let key = id(string(&args["task_id"])?)?;
        let path = scoped(&entry.demands, &key)?.join(CHECKPOINT);
        let expected = string(&args["expected_revision"])?;
        check(
            expected == "new"
                || (expected.len() == 64
                    && expected
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())),
            "BAD_REVISION",
        )?;
        let markdown = PATTERNS["ANY_STATE_COMMENT_RE"].replace_all(string(&args["markdown"])?, "");
        let clean = markdown.trim_end();
        check(
            !clean.is_empty() && clean.len() <= MAX && !clean.contains("pm-gate-state:"),
            "BAD_MARKDOWN",
        )?;
        let _lock = self.lock(&sha256(path.as_os_str().as_encoded_bytes()))?;
        let data = old(&path)?;
        let current = rev(data.as_deref());
        if current != expected {
            return Ok(
                json!({"saved":false,"reason":"版本已变化，请重新读取并合并。","current_revision":current}),
            );
        }
        let prev = data
            .as_deref()
            .map(utf8)
            .transpose()?
            .map(parse)
            .transpose()?
            .unwrap_or_default();
        let mut state = advance(&prev, args, clean, &now())?;
        if (prev.is_null() && self.workflow_v2) || prev["workflow"] == "v2" {
            state["workflow"] = json!("v2");
        }
        let result = workflow(&state, self.workflow_v2)?;
        let stop = state["status"] == PENDING;
        let final_text = format!("{clean}\n\n<!-- pm-gate-state: {state} -->\n");
        check(final_text.len() <= MAX, "BAD_MARKDOWN")?;
        write(&path, data.as_deref(), final_text.as_bytes())?;
        Ok(
            json!({"saved":true,"id":key,"revision":sha256(final_text.as_bytes()),"path":path,
            "hard_stop":stop,"must_stop_now":stop,"workflow_gate":result,"next_instruction":result["hard_stop_rule"]}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_approvals_are_not_relabelled() {
        let mut s = json!({"track":"full","gate":2,"status":"待拍板","approved_gates":{"1":{}}});
        let old = workflow(&s, true).unwrap();
        assert_eq!(old["current_gate_name"], "页面设计与结构骨架");
        assert_eq!(old["workflow"], "legacy");
        s["workflow"] = json!("v2");
        let new = workflow(&s, true).unwrap();
        assert_eq!(new["current_gate_name"], "详细产品设计与场景验证");
        assert_eq!(new["approved_gates"], old["approved_gates"]);
        assert_eq!(new["next_gate"]["name"], "页面结构、功能地图与交互验证");
        assert!(
            new["hard_stop_rule"]
                .as_str()
                .unwrap()
                .contains("详细产品设计与场景验证")
        );
        assert!(workflow(&s, false).is_err());
    }
}
