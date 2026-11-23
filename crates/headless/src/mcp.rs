//! `--mcp-stdio`: the shared tool surface as an MCP stdio server, for
//! Claude Code and other agents (`docs/architecture.md` §10).
//!
//! `tools/list` is built from the same [`tool_list`] the websocket server
//! dispatches and `tools.json` is generated from — never a second
//! hand-written list. `tools/call` dispatches with `Origin::Agent(<peer>)`;
//! a [`CoreError`] comes back as a tool result with `isError:true` (the
//! caller sees the message), never as a JSON-RPC protocol error.
//!
//! Only MCP JSON-RPC goes to stdout; anything else logs to stderr.

use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::stdio;
use rmcp::{ErrorData as McpError, ServerHandler, ServiceExt};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::dispatch::{Dispatcher, ToolDef};

/// Serves MCP over newline-delimited JSON-RPC on stdin/stdout until the
/// client disconnects (stdin EOF).
pub async fn serve(dispatcher: Arc<Mutex<Dispatcher>>) -> Result<(), String> {
    let tools = {
        let mut d = dispatcher.lock().await;
        d.attach_net(&dispatcher);
        d.tools().iter().map(mcp_tool).collect()
    };
    let service = RdawMcp { dispatcher, tools }
        .serve(stdio())
        .await
        .map_err(|e| format!("mcp init failed: {e}"))?;
    service
        .waiting()
        .await
        .map_err(|e| format!("mcp service task failed: {e}"))?;
    Ok(())
}

fn mcp_tool(def: &ToolDef) -> Tool {
    let schema = match &def.input_schema {
        Value::Object(map) => map.clone(),
        // The schema generator guarantees objects; keep a safe fallback.
        _ => serde_json::Map::new(),
    };
    Tool::new(def.name.clone(), def.description.clone(), schema)
}

/// `view_spectrogram` answers `{mime, png_base64, ...}` — for MCP the
/// PNG becomes real image content (a vision-capable client sees the
/// spectrogram itself) with the rest of the JSON as a text block.
/// `None` for any other tool or a result without `png_base64`.
pub fn image_tool_result(name: &str, value: &Value) -> Option<CallToolResult> {
    if name != "view_spectrogram" {
        return None;
    }
    let png = value.get("png_base64")?.as_str()?;
    let mime = value
        .get("mime")
        .and_then(Value::as_str)
        .unwrap_or("image/png");
    let mut rest = value.clone();
    rest.as_object_mut()?.remove("png_base64");
    Some(CallToolResult::success(vec![
        ContentBlock::image(png.to_owned(), mime.to_owned()),
        ContentBlock::text(rest.to_string()),
    ]))
}

/// The `ServerHandler`: stateless except for the shared `Core` and the
/// cached tool list.
struct RdawMcp {
    dispatcher: Arc<Mutex<Dispatcher>>,
    tools: Vec<Tool>,
}

impl ServerHandler for RdawMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("rdaw", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "RamiWebDAW headless project. Every tool is a command or query on the \
                 project document; each description ends with an Example call. Call \
                 get_context for a compact state snapshot.",
            )
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.tools.iter().find(|t| t.name == name).cloned()
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(self.tools.clone()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let args = Value::Object(request.arguments.unwrap_or_default());
        let result = self.dispatcher.lock().await.call(&request.name, args);
        let result = match result {
            Ok(ok) => image_tool_result(&request.name, &ok.value).unwrap_or_else(|| {
                CallToolResult::success(vec![ContentBlock::text(ok.value.to_string())])
            }),
            // A rejected call is a tool result, not a protocol error: the
            // message tells the caller how to fix the arguments.
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e.message)]),
        };
        Ok(CallToolResponse::Complete(result))
    }
}
