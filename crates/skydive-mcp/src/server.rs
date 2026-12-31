//! JSON-RPC 2.0 MCP handler (`stdio` & Streamable HTTP) and `HostRpcBridge`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skydive_proto::HostRpcNotification;

use crate::tools::{
    ComputerAnnotateArgs, ComputerInspectArgs, ComputerSteerArgs, ComputerTaskArgs, tool_catalog,
};

/// Maximum permitted `host.activity_frame` `PiP` thumbnail width.
pub const MAX_PIP_WIDTH: u16 = 480;

/// Maximum permitted `host.activity_frame` `PiP` thumbnail height.
pub const MAX_PIP_HEIGHT: u16 = 300;

/// Incoming JSON-RPC 2.0 request envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    /// Protocol version (`"2.0"`).
    pub jsonrpc: String,
    /// Optional request ID (`None` for notifications).
    #[serde(default)]
    pub id: Option<Value>,
    /// RPC method name.
    pub method: String,
    /// Optional method parameters.
    #[serde(default)]
    pub params: Value,
}

impl JsonRpcRequest {
    pub fn is_computer_task(&self) -> bool {
        self.method == "tools/call" && self.id.is_some() && self.params["name"] == "computer_task"
    }
}

/// Outgoing JSON-RPC 2.0 response envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    /// Protocol version (`"2.0"`).
    pub jsonrpc: String,
    /// Matching request ID.
    pub id: Value,
    /// Result payload on success.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error payload on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

/// JSON-RPC 2.0 error object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    /// Standard JSON-RPC error code.
    pub code: i32,
    /// Human-readable error message.
    pub message: String,
}

/// Backend hooks invoked by [`McpDispatcher`] when an external host calls an MCP tool.
pub trait McpBackend: Send + Sync {
    /// Starts or executes a `computer_task`.
    fn run_task(&self, args: ComputerTaskArgs) -> Value;
    /// Notify the requesting host when the task can accept steering.
    fn run_task_with_start(&self, args: ComputerTaskArgs, _started: &dyn Fn(&str)) -> Value {
        self.run_task(args)
    }
    /// Steers an active task.
    fn steer_task(&self, args: ComputerSteerArgs) -> Value;
    /// Draws screen annotations.
    fn annotate(&self, args: ComputerAnnotateArgs) -> Value;
    /// Clears all screen annotations.
    fn clear_annotations(&self) -> Value;
    /// Inspects the current desktop state.
    fn inspect(&self, args: ComputerInspectArgs) -> Value;
}

/// Stateless JSON-RPC 2.0 MCP dispatcher usable over both `stdio` and Streamable HTTP.
#[derive(Debug)]
pub struct McpDispatcher<B> {
    backend: B,
}

impl<B: McpBackend> McpDispatcher<B> {
    /// Creates a new MCP dispatcher backed by `backend`.
    pub const fn new(backend: B) -> Self {
        Self { backend }
    }

    /// Handles a single JSON-RPC 2.0 request and returns a response (if `id` was present).
    pub fn handle(&self, req: JsonRpcRequest) -> Option<JsonRpcResponse> {
        self.handle_with_progress(req, &|_| {})
    }

    pub fn handle_with_progress(
        &self,
        req: JsonRpcRequest,
        notify: &dyn Fn(Value),
    ) -> Option<JsonRpcResponse> {
        let id = req.id?;
        let resp = match req.method.as_str() {
            "initialize" => ok_response(
                id,
                json!({
                    "protocolVersion": "2025-03-26",
                    "serverInfo": { "name": "open-skydive", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "tools": { "listChanged": false } }
                }),
            ),
            "tools/list" => ok_response(id, json!({ "tools": tool_catalog() })),
            "tools/call" => self.handle_tool_call(id, &req.params, notify),
            other => err_response(id, -32601, format!("method not found: `{other}`")),
        };
        Some(resp)
    }

    fn handle_tool_call(
        &self,
        id: Value,
        params: &Value,
        notify: &dyn Fn(Value),
    ) -> JsonRpcResponse {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return err_response(id, -32602, "missing `name` in tools/call params".to_owned());
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let result_val = match name {
            "computer_task" => match serde_json::from_value::<ComputerTaskArgs>(args) {
                Ok(parsed) => self.backend.run_task_with_start(parsed, &|task_id| {
                    notify(json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/skydive/task_started",
                        "params": { "task_id": task_id, "request_id": id },
                    }));
                }),
                Err(e) => return err_response(id, -32602, e.to_string()),
            },
            "computer_steer" => match serde_json::from_value::<ComputerSteerArgs>(args) {
                Ok(parsed) => self.backend.steer_task(parsed),
                Err(e) => return err_response(id, -32602, e.to_string()),
            },
            "computer_annotate" => match serde_json::from_value::<ComputerAnnotateArgs>(args) {
                Ok(parsed) => self.backend.annotate(parsed),
                Err(e) => return err_response(id, -32602, e.to_string()),
            },
            "computer_clear_annotations" => self.backend.clear_annotations(),
            "computer_inspect" => match serde_json::from_value::<ComputerInspectArgs>(args) {
                Ok(parsed) => self.backend.inspect(parsed),
                Err(e) => return err_response(id, -32602, e.to_string()),
            },
            unknown => return err_response(id, -32602, format!("unknown tool: `{unknown}`")),
        };

        ok_response(
            id,
            json!({
                "isError": matches!(result_val["status"].as_str(), Some("failed" | "busy")),
                "content": [{ "type": "text", "text": result_val.to_string() }]
            }),
        )
    }
}

/// Validates that a `host.activity_frame` `PiP` notification respects the `<= 480x300` bound.
pub fn validate_activity_frame(notif: &HostRpcNotification) -> bool {
    match notif {
        HostRpcNotification::ActivityFrame { width, height, .. } => {
            *width <= MAX_PIP_WIDTH && *height <= MAX_PIP_HEIGHT
        }
        HostRpcNotification::RevokeGeneration { .. } => true,
    }
}

fn ok_response(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".to_owned(),
        id,
        result: Some(result),
        error: None,
    }
}

fn err_response(id: Value, code: i32, message: String) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".to_owned(),
        id,
        result: None,
        error: Some(JsonRpcError { code, message }),
    }
}
