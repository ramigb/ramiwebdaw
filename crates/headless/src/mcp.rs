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

use std::sync::{Arc, Weak};

use futures_util::future::BoxFuture;
use rdaw_core::CoreError;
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

/// The host-supplied dispatch handle both MCP transports serve
/// through: a tool name plus its args object in, the tool's JSON
/// result (or the [`CoreError`] an `isError` result reports) out.
/// Every built-in host wraps the same shared
/// `Arc<tokio::Mutex<Dispatcher>>` ([`tokio_backend`]); a host holding
/// the dispatcher differently supplies its own closure through
/// `attach_mcp_backend`. The streamable-HTTP server
/// (`set_mcp_server`) takes this exact handle, never the dispatcher
/// itself.
pub type McpBackend =
    Arc<dyn Fn(String, Value) -> BoxFuture<'static, Result<Value, CoreError>> + Send + Sync>;

/// The [`McpBackend`] over a shared `Arc<tokio::Mutex<Dispatcher>>`:
/// the lock is awaited — never a blocking lock on a tokio worker — and
/// calls go through [`Dispatcher::call`] with `Origin::Agent`, exactly
/// like the stdio handler did inline.
pub(crate) fn tokio_backend(this: Weak<Mutex<Dispatcher>>) -> McpBackend {
    Arc::new(move |name, args| {
        let this = this.clone();
        Box::pin(async move {
            let Some(d) = this.upgrade() else {
                return Err(CoreError::new(
                    "unavailable",
                    "the MCP backend's dispatcher is gone — the host dropped it",
                ));
            };
            let mut d = d.lock().await;
            match d.call(&name, args) {
                Ok(ok) => {
                    // A changed edit must reach the clients exactly
                    // like a ws frame does: `change_events` is what
                    // `ws::serve` fans out as `project_changed` and
                    // `host::forward_changes` emits in the app.
                    if ok.changed {
                        let _ = d.change_events().send(());
                    }
                    Ok(ok.value)
                }
                Err(e) => Err(e),
            }
        })
    })
}

/// Serves MCP over newline-delimited JSON-RPC on stdin/stdout until the
/// client disconnects (stdin EOF).
pub async fn serve(dispatcher: Arc<Mutex<Dispatcher>>) -> Result<(), String> {
    let (backend, tools) = {
        let mut d = dispatcher.lock().await;
        d.attach_net(&dispatcher);
        (
            tokio_backend(Arc::downgrade(&dispatcher)),
            d.tools().to_vec(),
        )
    };
    let service = RdawMcp::new(backend, &tools)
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

/// The `ServerHandler` — stateless except for the dispatch handle and
/// the cached tool list, and identical across transports: stdio serves
/// it over stdin/stdout, `set_mcp_server`'s streamable-HTTP server
/// hands one to every request.
pub(crate) struct RdawMcp {
    backend: McpBackend,
    tools: Vec<Tool>,
}

impl RdawMcp {
    /// One handler for the shared tool surface — `tools` is the
    /// dispatcher's [`ToolDef`] list (`tools.json`'s twin).
    pub(crate) fn new(backend: McpBackend, tools: &[ToolDef]) -> Self {
        RdawMcp {
            backend,
            tools: tools.iter().map(mcp_tool).collect(),
        }
    }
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
        let result = (self.backend)(request.name.to_string(), args).await;
        let result = match result {
            Ok(value) => image_tool_result(&request.name, &value).unwrap_or_else(|| {
                CallToolResult::success(vec![ContentBlock::text(value.to_string())])
            }),
            // A rejected call is a tool result, not a protocol error: the
            // message tells the caller how to fix the arguments.
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e.message)]),
        };
        Ok(CallToolResponse::Complete(result))
    }
}
