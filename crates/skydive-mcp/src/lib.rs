//! Standard MCP Server (`stdio` + Streamable HTTP) and PM Studio Host RPC bridge.

pub mod host_rpc_bridge;
pub mod http;
pub mod server;
pub mod sidecar_backend;
pub mod tools;

pub use host_rpc_bridge::{HostRpcIpc, MIN_PIP_INTERVAL, PipFrameThrottler};
pub use http::build_mcp_http_router;
pub use server::{
    JsonRpcError, JsonRpcRequest, JsonRpcResponse, MAX_PIP_HEIGHT, MAX_PIP_WIDTH, McpBackend,
    McpDispatcher, validate_activity_frame,
};
pub use sidecar_backend::SidecarMcpBackend;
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

    #[test]
    fn sidecar_mcp_backend_runs_task_and_steer_end_to_end() {
        use std::sync::Arc;

        use skydive_proto::{CommandBody, Point};
        use skydive_server::ScriptedTurnRunner;

        let rt = tokio::runtime::Runtime::new().unwrap();
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            vec![CommandBody::Move {
                point: Point::new(100.0, 200.0),
            }],
            vec![CommandBody::Done {
                summary: "Steered done".to_owned(),
            }],
        ]));
        let backend = SidecarMcpBackend::spawn(rt.handle().clone(), "mcp-live", runner, None, None);
        let dispatcher = McpDispatcher::new(backend);

        let task_resp = dispatcher
            .handle(JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(10)),
                method: "tools/call".to_owned(),
                params: json!({
                    "name": "computer_task",
                    "arguments": { "goal": "Open Excel" }
                }),
            })
            .unwrap();
        let payload: Value = serde_json::from_str(
            task_resp.result.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(payload["status"], "completed");
        assert_eq!(payload["steps_executed"], 1);

        let task_id = payload["task_id"].as_str().unwrap().to_owned();
        let steer_resp = dispatcher
            .handle(JsonRpcRequest {
                jsonrpc: "2.0".to_owned(),
                id: Some(json!(11)),
                method: "tools/call".to_owned(),
                params: json!({
                    "name": "computer_steer",
                    "arguments": { "task_id": task_id, "instruction": "Use blue chart" }
                }),
            })
            .unwrap();
        let steer_payload: Value = serde_json::from_str(
            steer_resp.result.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(steer_payload["status"], "completed");
    }

    #[tokio::test]
    async fn host_rpc_ipc_and_pip_2fps_throttler_work_as_specified() {
        use std::time::{Duration, Instant};

        use skydive_proto::{HostRpcRequest, HostRpcResponse};

        let mut throttler = PipFrameThrottler::new();
        let t0 = Instant::now();
        let frame = HostRpcNotification::ActivityFrame {
            session_id: "s1".to_owned(),
            capture_ntp_ms: 1,
            width: 480,
            height: 300,
            webp_base64: String::new(),
        };
        assert!(throttler.allow(&frame, t0));
        assert!(!throttler.allow(&frame, t0 + Duration::from_millis(200)));
        assert!(throttler.allow(&frame, t0 + Duration::from_millis(500)));

        let (a, b) = tokio::io::duplex(4096);
        let mut client = HostRpcIpc::new(a);
        let mut host = HostRpcIpc::new(b);

        let req = HostRpcRequest::GetAuth {
            session_id: "s1".to_owned(),
        };
        client.send(&req).await.unwrap();
        let got: HostRpcRequest = host.recv().await.unwrap().unwrap();
        assert_eq!(got, req);

        let resp = HostRpcResponse::Error {
            code: "revoked".to_owned(),
            message: "signed out".to_owned(),
        };
        host.send(&resp).await.unwrap();
        let got_resp: HostRpcResponse = client.recv().await.unwrap().unwrap();
        assert_eq!(got_resp, resp);
    }
}
