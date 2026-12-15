//! Standard MCP Server (`stdio` + Streamable HTTP) and PM Studio Host RPC bridge.

pub mod server;
pub mod tools;

pub use server::{
    JsonRpcError, JsonRpcRequest, JsonRpcResponse, MAX_PIP_HEIGHT, MAX_PIP_WIDTH, McpBackend,
    McpDispatcher, validate_activity_frame,
};
pub use tools::{
    ComputerAnnotateArgs, ComputerInspectArgs, ComputerSteerArgs, ComputerTaskArgs,
    McpToolDescriptor, tool_catalog,
};

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use skydive_proto::HostRpcNotification;

    use super::*;

    struct DummyBackend;

    impl McpBackend for DummyBackend {
        fn run_task(&self, args: ComputerTaskArgs) -> Value {
            json!({ "status": "completed", "summary": format!("Ran: {}", args.goal) })
        }

        fn steer_task(&self, args: ComputerSteerArgs) -> Value {
            json!({ "steered": args.task_id, "instruction": args.instruction })
        }

        fn annotate(&self, args: ComputerAnnotateArgs) -> Value {
            json!({ "drawn": args.drawings.len() })
        }

        fn clear_annotations(&self) -> Value {
            json!({ "cleared": true })
        }

        fn inspect(&self, args: ComputerInspectArgs) -> Value {
            json!({ "screenshot": args.include_screenshot, "ax_tree": args.include_ax_tree })
        }
    }

    #[test]
    fn mcp_dispatcher_lists_all_five_tools_and_executes_calls() {
        let dispatcher = McpDispatcher::new(DummyBackend);

        let list_resp = dispatcher
            .handle(JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(1)),
                method: "tools/list".to_owned(),
                params: json!({}),
            })
            .unwrap();
        let tools = list_resp.result.unwrap()["tools"].as_array().unwrap().len();
        assert_eq!(tools, 5);

        let call_resp = dispatcher
            .handle(JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(2)),
                method: "tools/call".to_owned(),
                params: json!({
                    "name": "computer_task",
                    "arguments": { "goal": "Open Calculator" }
                }),
            })
            .unwrap();
        assert!(call_resp.error.is_none());
        let text = call_resp.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(text.contains("Open Calculator"));
    }

    #[test]
    fn validates_pm_studio_pip_activity_frame_bounds() {
        let ok_frame = HostRpcNotification::ActivityFrame {
            session_id: "s1".to_owned(),
            capture_ntp_ms: 1,
            width: 480,
            height: 300,
            webp_base64: String::new(),
        };
        assert!(validate_activity_frame(&ok_frame));

        let too_large = HostRpcNotification::ActivityFrame {
            session_id: "s1".to_owned(),
            capture_ntp_ms: 1,
            width: 1920,
            height: 1080,
            webp_base64: String::new(),
        };
        assert!(!validate_activity_frame(&too_large));
    }
}
