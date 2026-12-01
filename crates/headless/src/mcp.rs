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

use crate::dispatch::{Dispatcher, OriginKind, ToolDef};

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
            match d.call_as(&name, args, OriginKind::Agent) {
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

/// The MCP view of a tool, kept small (every fresh agent loads all of
/// them): the description's first paragraph plus its example — the
/// rest is one `describe_tool` call away — and only the `$defs` this
/// schema actually reaches.
fn mcp_tool(def: &ToolDef) -> Tool {
    let mut schema = match &def.input_schema {
        Value::Object(map) => map.clone(),
        // The schema generator guarantees objects; keep a safe fallback.
        _ => serde_json::Map::new(),
    };
    if let Some(Value::Object(defs)) = schema.remove("$defs") {
        let mut used = std::collections::BTreeSet::new();
        let mut todo = vec![Value::Object(schema.clone())];
        while let Some(v) = todo.pop() {
            refs(&v, &mut |name| {
                if used.insert(name.to_owned()) {
                    if let Some(d) = defs.get(name) {
                        todo.push(d.clone());
                    }
                }
            });
        }
        let kept: serde_json::Map<_, _> =
            defs.into_iter().filter(|(k, _)| used.contains(k)).collect();
        if !kept.is_empty() {
            schema.insert("$defs".into(), Value::Object(kept));
        }
    }
    let summary = def.description.split("\n\n").next().unwrap_or_default();
    let description = if def.example.is_empty() {
        summary.to_owned()
    } else {
        format!("{summary}\n\nExample: `{}`", def.example)
    };
    Tool::new(def.name.clone(), description, schema)
}

/// Calls `f` with the def name of every `"$ref":"#/$defs/<name>"` in `v`.
fn refs(v: &Value, f: &mut impl FnMut(&str)) {
    match v {
        Value::Object(m) => {
            if let Some(name) = m.get("$ref").and_then(Value::as_str) {
                f(name.trim_start_matches("#/$defs/"));
            }
            m.values().for_each(|x| refs(x, f));
        }
        Value::Array(a) => a.iter().for_each(|x| refs(x, f)),
        _ => {}
    }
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

/// `listen` answers `{mime, wav_base64, ...}` — for MCP the WAV becomes
/// real audio content (an audio-capable client hears the snippet itself)
/// with the rest of the JSON metadata as a text block. `None` for any
/// other tool or a result without `wav_base64`.
pub fn audio_tool_result(name: &str, value: &Value) -> Option<CallToolResult> {
    if name != "listen" {
        return None;
    }
    let wav = value.get("wav_base64")?.as_str()?;
    let mime = value
        .get("mime")
        .and_then(Value::as_str)
        .unwrap_or("audio/wav");
    let mut rest = value.clone();
    rest.as_object_mut()?.remove("wav_base64");
    Some(CallToolResult::success(vec![
        ContentBlock::audio(wav.to_owned(), mime.to_owned()),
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
                 project document; each description is a short summary ending with an \
                 Example call. Call describe_tool {\"name\":\"<tool>\"} for a tool's full \
                 rules and return shape. Call get_context for a compact state snapshot.",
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
            Ok(value) => image_tool_result(&request.name, &value)
                .or_else(|| audio_tool_result(&request.name, &value))
                .unwrap_or_else(|| {
                    CallToolResult::success(vec![ContentBlock::text(value.to_string())])
                }),
            // A rejected call is a tool result, not a protocol error: the
            // message tells the caller how to fix the arguments.
            Err(e) => CallToolResult::error(vec![ContentBlock::text(e.message)]),
        };
        Ok(CallToolResponse::Complete(result))
    }
}

#[cfg(test)]
mod tests {
    use rdaw_core::Core;
    use serde_json::json;

    use super::*;

    /// The app's dispatcher defaults to `user:` (the UI's transport);
    /// an MCP edit through it must still be credited to the agent, and
    /// plain `undo` must still revert it.
    #[tokio::test]
    async fn mcp_edits_are_agent_origin_on_a_user_dispatcher() {
        let d = Arc::new(Mutex::new(Dispatcher::new(
            Core::new(),
            None,
            OriginKind::User,
        )));
        let mcp = tokio_backend(Arc::downgrade(&d));
        let added = mcp("add_track".into(), json!({"kind": "audio"}))
            .await
            .unwrap();
        let track = added["track_id"].as_str().unwrap().to_owned();

        let history = mcp("list_history".into(), json!({})).await.unwrap();
        let last = &history["entries"][0];
        assert_eq!(last["message"], json!("Add track \"Audio\""), "{history}");
        assert!(
            last["origin"].as_str().unwrap().starts_with("agent:"),
            "{history}"
        );

        d.lock().await.call("undo", json!({})).unwrap();
        let ctx = d.lock().await.call("get_context", json!({})).unwrap().value;
        assert!(
            !ctx.to_string().contains(&track),
            "undo kept the agent's track: {ctx}"
        );
    }

    /// `tools/list` stays small for a fresh agent, every `$ref` still
    /// resolves, and the full text stays reachable via `describe_tool`.
    #[test]
    fn mcp_tool_list_is_small_and_self_contained() {
        let tools = crate::dispatch::tool_list();
        let mcp: Vec<Tool> = tools.iter().map(mcp_tool).collect();
        let bytes = serde_json::to_string(&mcp).unwrap().len();
        // 119 KiB since set_performance (Rami, 2026-12-01; a dynamic tool list
        // is the later fix); 117 after preview_param, 114 after listen.
        assert!(bytes < 119 * 1024, "MCP tools/list grew to {bytes} bytes");
        for t in &mcp {
            let schema = Value::Object((*t.input_schema).clone());
            refs(&schema, &mut |name| {
                assert!(
                    schema["$defs"].get(name).is_some(),
                    "{}: dangling $ref {name}",
                    t.name
                )
            });
            assert!(
                t.description.as_deref().unwrap_or("").contains("Example:"),
                "{}",
                t.name
            );
        }
        assert!(mcp.iter().any(|t| t.name == "describe_tool"));
    }

    #[tokio::test]
    async fn describe_tool_returns_the_full_description() {
        let d = Arc::new(Mutex::new(Dispatcher::new(
            Core::new(),
            None,
            OriginKind::Agent,
        )));
        let mcp = tokio_backend(Arc::downgrade(&d));
        let v = mcp("describe_tool".into(), json!({"name": "begin_tx"}))
            .await
            .unwrap();
        assert!(
            v["description"].as_str().unwrap().contains("tx_open"),
            "{v}"
        );
        let e = mcp("describe_tool".into(), json!({"name": "nope"}))
            .await
            .unwrap_err();
        assert!(e.message.contains("add_notes"), "{}", e.message);
    }
}
