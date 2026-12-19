//! Restricted MCP relay. It has no handle to management APIs or project files.
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, model::*, service::RequestContext};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    sync::Mutex,
};
struct Snapshot {
    tools: Vec<Tool>,
    channel: Mutex<BufReader<UnixStream>>,
}
fn schema(name: &str, phase: &str) -> Value {
    let mut properties = json!({"purpose":{"type":"string","minLength":1,"maxLength":256}});
    let string = json!({"type":"string","minLength":1,"maxLength":128});
    let required = match name {
        "search_code" | "search_knowledge" => {
            properties["queries"] =
                json!({"type":"array","items":string,"minItems":1,"maxItems":5});
            properties["cursor"] = string.clone();
            if name == "search_code" {
                properties["repo_id"] = string.clone()
            } else {
                properties["kind"] =
                    json!({"type":"string","enum":["wiki","directory","decision","fact","history"]})
            }
            json!(["queries", "purpose"])
        }
        "read_skill" | "read_source" => {
            let row = if name == "read_skill" {
                json!({"type":"object","properties":{"id":string,"level":{"type":"string","enum":["L1","L2"]}},"required":["id","level"],"additionalProperties":false})
            } else {
                json!({"type":"object","properties":{"code":string,"id":string,"start":{"type":"integer","minimum":1},"end":{"type":"integer","minimum":1}},"oneOf":[{"required":["id"]},{"required":["code"]}],"additionalProperties":false})
            };
            properties["items"] = json!({"type":"array","items":row,"minItems":1,"maxItems":8});
            json!(["items", "purpose"])
        }
        _ => {
            properties = json!({"submission_id":string,"kind":{"type":"string","enum":[phase]},"payload":{"type":"object"},"evidence_refs":{"type":"array","items":string,"maxItems":12}});
            if phase == "R1" {
                properties["payload"]["description"] = json!(
                    "成功仅含 verdict（值 PASS）、plan 数组及可选 risk。若无法判断，按合同提交 NEEDS_INPUT。"
                );
            }
            json!(["submission_id", "kind", "payload", "evidence_refs"])
        }
    };
    let description = match name {
        "read_skill" => "id 必须为 installed:技能名，L1 查条件，L2 取原文与引用。",
        "read_source" => {
            "目录或已搜到的短代码单项用 id。其他代码和 Wiki 用 id + start + end（含首尾，最多80行）。直读唯一短代码时 code 值只填文件名或关键词。"
        }
        "submit_gate" => {
            "只暂存当前阶段候选。evidence_refs 仅用本阶段有内容的 evidence_ref，最终原样返回 receipt 对象。"
        }
        _ => name,
    };
    json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
}
impl ServerHandler for Snapshot {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult {
            tools: self.tools.clone(),
            ..Default::default()
        })
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let bad = || ErrorData::internal_error("SCOPE_CLOSED", None);
        self.get_tool(&request.name).ok_or_else(bad)?;
        let mut conn = self.channel.lock().map_err(|_| bad())?;
        let req = json!({"request":ctx.id,"name":request.name,"args":request.arguments});
        writeln!(conn.get_mut(), "{req}").map_err(|_| bad())?;
        let mut out = String::new();
        conn.read_line(&mut out).map_err(|_| bad())?;
        if !out.ends_with('\n') {
            return Err(bad());
        }
        out.pop();
        Ok(CallToolResult::success(vec![ContentBlock::text(out)]).into())
    }
}
pub fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let conn = UnixStream::connect("/agent/scope")?;
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 4
        || !matches!(args[3].as_str(), "stage" | "final")
        || !matches!(args[2].as_str(), "R1" | "R2" | "W")
    {
        return Err("WRONG_PHASE".into());
    }
    let count = if args[3] == "stage" { 5 } else { 4 };
    let tools = gex_runtime::pi::TOOLS
        .iter()
        .take(count)
        .map(|n| serde_json::from_value(schema(n, &args[2])))
        .collect::<Result<_, _>>()?;
    let server = Snapshot {
        tools,
        channel: Mutex::new(BufReader::new(conn)),
    };
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(async {
            server
                .serve(rmcp::transport::stdio())
                .await?
                .waiting()
                .await?;
            Ok(())
        })
}
