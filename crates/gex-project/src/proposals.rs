//! Interoperable, versioned Markdown proposals. Never mix with the task database.
use super::*;
use gex_core::{Encoding, encode};
use similar::TextDiff;
mod change;
const INVALID: &str = "INVALID_CANDIDATE";
const STALE: &str = "STALE_CANDIDATE";
fn field(v: &Value, max: usize) -> Result<&str> {
    let v = string(v)?.trim();
    check(!v.is_empty() && v.len() <= max, INVALID)?;
    Ok(v)
}
fn revision(c: &Value) -> Result<String> {
    let v = json!({"layer":c["layer"],"target":c["target"],"title":c["title"],"content":c["proposed_content"],
        "cases":c["independent_cases"],"before":c["before_example"],"after":c["after_example"],
        "regression":c["regression_notes"],"signoff":c["signoff"]});
    Ok(sha256(
        encode(&v, Encoding::Document)
            .map_err(|_| INVALID)?
            .as_bytes(),
    ))
}
fn stamp(with_time: bool) -> String {
    let now = OffsetDateTime::now_utc();
    let date = now.date().to_string().replace('-', "");
    if with_time {
        format!(
            "{date}T{:02}{:02}{:02}Z",
            now.hour(),
            now.minute(),
            now.second()
        )
    } else {
        date
    }
}
fn signoff(body: &str, q: &str) -> Result<Value> {
    let state = gate::parse(body)?;
    check(
        gate::summary(&state)?["final_signed_off"] == true,
        "FORMAL_SIGNOFF_REQUIRED",
    )?;
    let mut found = false;
    let mut lines = vec![];
    for (i, line) in body
        .lines()
        .enumerate()
        .filter(|(_, line)| line.contains(q))
    {
        lines.push(i + 1);
        if PATTERNS["SIGNOFF_RE"].is_match(line) && gate::signed_line(line) {
            found = true;
        }
    }
    check(found, "FORMAL_SIGNOFF_REQUIRED")?;
    Ok(json!({"quote":q,"lines":lines,"kind":"formal"}))
}
fn validate_skill(target: &str, content: &str) -> Result<()> {
    let front = content
        .strip_prefix("---")
        .and_then(|v| v.split_once("---"))
        .ok_or(INVALID)?
        .0;
    let fields: BTreeMap<_, _> = front
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k, v.trim()))
        .collect();
    check(
        target.split('/').next() == fields.get("name").copied()
            && fields.get("description").is_some_and(|v| !v.is_empty())
            && content.lines().count() <= 500,
        INVALID,
    )
}
fn test(name: &str, pass: bool, detail: impl AsRef<str>) -> Value {
    json!({"name":name,"passed":pass,"detail":detail.as_ref()})
}
fn checks(c: &Value) -> Result<Vec<Value>> {
    let lines = array(&c["signoff"]["lines"])?
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let mut rows = vec![
        test(
            "confirmed_signoff",
            true,
            format!("已确认签发行：[{lines}]"),
        ),
        test(
            "user_quote_in_checkpoint",
            true,
            "用户批注已在该需求断点留痕",
        ),
        test("scope_and_counterexample", true, "已声明适用条件与失效情形"),
    ];
    if c["layer"] == "core" {
        let cases = array(&c["independent_cases"])?
            .iter()
            .map(|v| field(v, 1000))
            .collect::<Result<BTreeSet<_>>>()?
            .len();
        rows.push(test(
            "independent_cases>=2",
            cases >= 2,
            format!("独立案例 {cases} 个；至少 2 个，建议来自不同项目"),
        ));
        if c["target"] == "core:个人产品判断准则.md" {
            let n = string(&c["proposed_content"])?
                .lines()
                .filter(|line| {
                    line.strip_prefix("##")
                        .is_some_and(|s| s.starts_with(char::is_whitespace))
                })
                .count();
            rows.push(test(
                "criteria_sections<=15",
                n <= 15,
                format!("二级准则/章节 {n} 个，上限 15；优先合并而非堆叠"),
            ));
        }
    } else {
        let ready = ["before_example", "after_example", "regression_notes"]
            .iter()
            .all(|k| c[*k].as_str().is_some_and(|s| !s.trim().is_empty()));
        rows.push(test(
            "before_after_and_regression",
            ready,
            "须提供修改前失败样例、修改后检查方式与回归结果",
        ));
    }
    if c["is_new"] == true {
        rows.push(test(
            "new_skill_package_test",
            false,
            "新增外围工具技能须先完成脚本封装与实测；本候选仅登记，暂不合入",
        ));
    }
    Ok(rows)
}
fn ready(rows: &[Value]) -> bool {
    rows.iter().all(|v| v["passed"] == true)
}

impl Projects {
    fn checkpoint(&self, c: &Value) -> Result<PathBuf> {
        let entry = self.project(&self.config()?, string(&c["project"])?)?;
        scoped(
            &entry.demands,
            &format!("{}/{CHECKPOINT}", string(&c["task"])?),
        )
    }
    fn target(&self, c: &Value) -> Result<PathBuf> {
        static SKILL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*/SKILL\.md$").unwrap());
        let layer = string(&c["layer"])?;
        let (kind, name) = string(&c["target"])?.split_once(':').ok_or(INVALID)?;
        check(layer == kind, INVALID)?;
        let dir = match kind {
            "skill" if SKILL.is_match(name) => "skills",
            "standard" if !name.eq_ignore_ascii_case("readme.md") => {
                piece(name)?;
                "standards"
            }
            "core" if array(&RULES["core"])?.iter().any(|s| s == name) => "core",
            _ => return Err(INVALID),
        };
        scoped(&self.root.join(dir), name)
    }
    fn propose(&self, args: &Value, n: usize) -> Result<Value> {
        for k in [
            "title",
            "signal",
            "action",
            "applicability",
            "counterexample",
            "verification",
        ] {
            field(&args[k], 4000)?;
        }
        let mut c = args.clone();
        c["task"] = json!(id(string(&args["task"])?)?);
        let checkpoint = self.checkpoint(&c)?;
        let raw = bytes(&checkpoint)?;
        let body = utf8(&raw)?;
        let q = field(&args["user_quote"], 4000)?;
        check(body.contains(q), "MISSING_QUOTE")?;
        let evidence = signoff(body, field(&args["signoff_quote"], 4000)?)?;
        let cases = array(&args["independent_cases"])?
            .iter()
            .map(string)
            .collect::<Result<Vec<_>>>()?;
        let cases: Vec<_> = cases
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        for k in ["before_example", "after_example", "regression_notes"] {
            c[k] = json!(string(&args[k])?.trim());
        }
        let layer = string(&args["layer"])?;
        let name = id(string(&args["target"])?.trim_end_matches(['/', '\\']))?;
        let key = format!("{layer}:{name}");
        c["target"] = json!(key);
        let path = self.target(&c)?;
        let base = old(&path)?;
        check(
            base.is_some() || layer == "skill" && args["allow_new"] == true,
            INVALID,
        )?;
        let old = utf8(base.as_deref().unwrap_or_default())?.replace("\r\n", "\n");
        let text = format!(
            "{}\n",
            field(&args["proposed_content"], MAX)?.replace("\r\n", "\n")
        );
        check(text.len() <= MAX && old.trim() != text.trim(), INVALID)?;
        if layer == "skill" {
            validate_skill(&name, &text)?;
        }
        let patch = TextDiff::from_lines(&old, &text)
            .unified_diff()
            .header(&format!("a/{key}"), &format!("b/{key}"))
            .to_string();
        for key in ["allow_new", "signoff_quote"] {
            c.as_object_mut().ok_or(INVALID)?.remove(key);
        }
        c.as_object_mut().ok_or(INVALID)?.extend(map(&json!({"created_at":now(),"checkpoint_path":checkpoint,
           "checkpoint_revision":sha256(&raw),"signoff":evidence,"user_quote":q,"independent_cases":cases,
           "is_new":base.is_none(),"base_revision":rev(base.as_deref()),"proposed_content":text,"patch":patch}))?.clone());
        let rows = checks(&c)?;
        let digest = revision(&c)?;
        c["id"] = json!(format!(
            "EVO-{}-{n:04}-{}",
            stamp(false),
            digest[..8].to_uppercase()
        ));
        c["revision"] = json!(digest);
        c["checks"] = json!(rows);
        c["status"] = json!(if ready(&rows) {
            "ready_for_approval"
        } else {
            "blocked"
        });
        Ok(c)
    }
    fn list(&self, args: &Value, ledger: &Value) -> Result<Value> {
        let id = string(&args["candidate_id"])?;
        let mut rows = vec![];
        for c in array(&ledger["candidates"])?
            .iter()
            .filter(|c| id.is_empty() || c["id"] == id)
        {
            let mut row = c.clone();
            let current = rev(old(&self.target(c)?)?.as_deref());
            row["target_current_revision"] = json!(current);
            row["is_stale"] = json!(
                c["base_revision"] != current
                    && sha256(string(&c["proposed_content"])?.as_bytes()) != current
            );
            if args["include_content"] != true {
                row.as_object_mut()
                    .ok_or(INVALID)?
                    .remove("proposed_content");
            }
            rows.push(row);
        }
        check(id.is_empty() || !rows.is_empty(), "UNKNOWN_CANDIDATE")?;
        let changes = array(&ledger["changes"])?
            .iter()
            .filter(|c| id.is_empty() || c["candidate_id"] == id)
            .collect::<Vec<_>>();
        Ok(json!({"candidates":rows,"changes":changes}))
    }
}
