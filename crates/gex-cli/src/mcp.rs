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
    let (kind, dispatch): (&str, Arc<Dispatch>) = match mode {
        Mode::Project => {
            let registry = gex_project::Projects::open(root)?;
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
    let spec = &contracts[kind];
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
