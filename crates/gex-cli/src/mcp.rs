//! Two stdio servers with distinct schemas. The transport never accepts an actor or a command line.
use crate::local::task::Tasks;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, model::*, service::RequestContext};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(clap::Subcommand)]
pub enum Mode {
    /// 安装目录中的项目服务
    Project,
    /// 本人任务服务。来源文件按编号登记标题和正文
    Task {
        #[arg(long)]
        sources: Option<PathBuf>,
    },
}

type Dispatch = dyn Fn(&str, &Value) -> Result<Value, String> + Send + Sync;

struct Server {
    info: ServerConfig,
    tools: Vec<Tool>,
    dispatch: Arc<Dispatch>,
}
fn accepts(schema: &Value, v: &Value) -> bool {
    if let Some(variants) = schema["anyOf"].as_array() {
        return variants.iter().any(|s| accepts(s, v));
    }
    match schema["type"].as_str() {
        Some("integer") => v.is_i64(),
        Some("string") => v.is_string(),
        Some("boolean") => v.is_boolean(),
        Some("object") => v.is_object(),
        Some("null") => v.is_null(),
        Some("array") => v
            .as_array()
            .is_some_and(|items| items.iter().all(|x| accepts(&schema["items"], x))),
        _ => false,
    }
}
fn validate(tool: &Tool, mut args: JsonObject) -> Result<Value, String> {
    let props = tool.input_schema["properties"]
        .as_object()
        .ok_or("INVALID_SCHEMA")?;
    if args.keys().any(|key| !props.contains_key(key)) {
        return Err("BAD_REQUEST".into());
    }
    for (key, schema) in props {
        if !args.contains_key(key) {
            args.insert(
                key.clone(),
                schema.get("default").cloned().ok_or("BAD_REQUEST")?,
            );
        }
        if !accepts(schema, &args[key]) {
            return Err("BAD_REQUEST".into());
        }
    }
    Ok(Value::Object(args))
}
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        self.info.clone()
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
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(tool) = self.get_tool(&request.name) else {
            return Err(ErrorData::invalid_params("UNKNOWN_TOOL", None));
        };
        let args = validate(&tool, request.arguments.unwrap_or_default());
        let dispatch = self.dispatch.clone();
        let result = tokio::task::spawn_blocking(move || dispatch(&tool.name, &args?))
            .await
            .map_err(|_| ErrorData::internal_error("HOST_ERROR", None))?;
        Ok(match result {
            Ok(Value::Array(rows)) => CallToolResult::success(
                rows.iter()
                    .map(|v| ContentBlock::text(format!("{v:#}")))
                    .collect(),
            ),
            Ok(Value::String(s)) => CallToolResult::success(vec![ContentBlock::text(s)]),
            Ok(v) => CallToolResult::success(vec![ContentBlock::text(format!("{v:#}"))]),
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e)]),
        }
        .into())
    }
}

pub fn serve(root: &Path, mode: Mode) -> Result<(), String> {
    let mut workflow_v2 = false;
    let (kind, dispatch): (&str, Arc<Dispatch>) = match mode {
        Mode::Project => {
            let registry = gex_project::Projects::open(root)?;
            workflow_v2 = registry.workflow_v2;
            (
                "project",
                Arc::new(move |name, args| registry.call(name, args).map_err(String::from)),
            )
        }
        Mode::Task { sources } => {
            let tasks = Tasks::open(root, sources)?;
            ("task", Arc::new(move |name, args| tasks.call(name, args)))
        }
    };
    let contracts: Value = serde_json::from_str(include_str!("../../../mcp/contracts.json"))
        .map_err(|_| "INVALID_SCHEMA")?;
    let mut spec = contracts[kind].clone();
    if workflow_v2 {
        spec["instructions"] = json!(
            "接单或继续先 open_work，按 workflow_gate 的版本、通道与关卡执行。新项目先 read_skill project-onboarding，init_project 先探测、经本人确认再提交。新 full 单依次挖掘真实需求与更简途径、制定详细产品计划并逐场景检验必要性、验证页面结构和交互、按目标验收交付 PRD。fast 两关。旧单沿用原定义，禁止按编号移用批准。每次只推进当前关，save_progress 待拍板后立即停审，不得代签。按场景 read_skill，涉及界面时再读标准和项目插件。签发后才可提演进，合入和回滚须另获本人批准。"
        );
        for tool in spec["tools"].as_array_mut().ok_or("INVALID_SCHEMA")? {
            match tool["name"].as_str() {
                Some("read_standard") => {
                    tool["description"] = json!(
                        "按需读取 UI/UE 设计思路。涉及页面结构、交互、原型或 PRD 页面说明时调用。省略 name 列目录。"
                    )
                }
                Some("save_progress") => {
                    tool["description"] = json!(
                        "按 workflow_gate 原子保存断点。待拍板返回 hard_stop=True 后立即停审。取得本人真实批准原话后携 approval_quote 推进，禁止代签或跳关。"
                    )
                }
                Some("read_skill") => {
                    tool["description"] = json!(
                        "按名读取入口。项目专用技能须传 project。按返回路径用 reference 读一份，已确定多份用 references 合并读取，同版内容在当前上下文已可用时复用。"
                    );
                    tool["inputSchema"]["properties"]["references"] = json!({"type":"array","items":{"type":"string"},"maxItems":8,"uniqueItems":true,"default":[]});
                }
                _ => {}
            }
        }
    }
    let info:ServerConfig=serde_json::from_value(json!({"protocolVersion":"2025-11-25","serverInfo":{"name":spec["name"],"version":env!("CARGO_PKG_VERSION")},
         "capabilities":{"tools":{"listChanged":false}},"instructions":spec["instructions"]})).map_err(|_|"INVALID_SCHEMA")?;
    let tools = serde_json::from_value(spec["tools"].clone()).map_err(|_| "INVALID_SCHEMA")?;
    let app = Server {
        info,
        tools,
        dispatch,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|_| "MCP_START_FAILED")?;
    runtime.block_on(async move {
        let server = app
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|_| "MCP_START_FAILED")?;
        server.waiting().await.map_err(|_| "MCP_STOP_FAILED")?;
        Ok(())
    })
}
