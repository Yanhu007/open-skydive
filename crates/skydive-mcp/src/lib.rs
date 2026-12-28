//! Standard MCP Server (`stdio` + Streamable HTTP) and bidirectional Host RPC bridge.

pub mod host_rpc_bridge;
pub mod http;
pub mod server;
pub mod sidecar_backend;
pub mod tools;

pub use host_rpc_bridge::{
    HostRpcIpc, HostSettingsStore, IdleUpgradeGate, MIN_PIP_INTERVAL, PipFrameThrottler,
};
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
    fn validates_host_pip_activity_frame_bounds() {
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
    fn sidecar_mcp_backend_does_not_downgrade_buttons_to_text_without_an_injector() {
        use skydive_platform::ButtonSequence;
        use skydive_server::ScriptedTurnRunner;
        use std::sync::Arc;

        let rt = tokio::runtime::Runtime::new().unwrap();
        let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![
            skydive_proto::CommandBody::Done {
                summary: "Text only".into(),
            },
        ]]));
        let backend =
            SidecarMcpBackend::spawn(rt.handle().clone(), "text-only", runner, None, None);
        let buttons = ButtonSequence {
            app: "Review",
            first: "Advance",
            then: Some(("Advance", 100)),
        };
        assert_eq!(backend.run_local_buttons(buttons, 4)["status"], "failed");
        let result = backend.run_task(ComputerTaskArgs {
            goal: buttons.instruction(),
            mode: skydive_proto::ExecutionMode::Act,
            speed: skydive_proto::CursorSpeed::Balanced,
            target_app: None,
            max_steps: 4,
        });
        assert_eq!(result["status"], "completed");
        assert!(result.get("button_progress").is_none());
    }

    #[test]
    fn sidecar_mcp_backend_rejects_steering_a_finished_task() {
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
        assert_eq!(steer_payload["status"], "failed");
        assert_eq!(steer_payload["error"], "task is no longer active");
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn http_task_streams_id_and_accepts_a_steer_before_first_delta() {
        use std::sync::Arc;
        use std::time::Duration;

        use skydive_copilot::{ConversationPrefix, StreamedTurnItem, TemporalVisionBundle};
        use skydive_proto::CommandBody;
        use skydive_server::{ScriptedTurnRunner, TurnFuture, TurnRunner};
        use tokio::sync::{Notify, mpsc};

        #[derive(Debug)]
        struct BlockUntilSteered(Notify);
        impl TurnRunner for BlockUntilSteered {
            fn stream_turn<'a>(
                &'a self,
                prefix: &'a ConversationPrefix,
                tail: &'a TemporalVisionBundle,
                tx: mpsc::Sender<StreamedTurnItem>,
            ) -> TurnFuture<'a> {
                Box::pin(async move {
                    if prefix.prefix_len() == 2 {
                        self.0.notify_one();
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    assert!(
                        prefix
                            .build_responses_payload(tail)
                            .0
                            .to_string()
                            .contains("Use Tab")
                    );
                    ScriptedTurnRunner::new(vec![vec![CommandBody::Press { key: "Tab".into() }]])
                        .stream_turn(prefix, tail, tx)
                        .await
                })
            }
        }

        let runner = Arc::new(BlockUntilSteered(Notify::new()));
        let backend = SidecarMcpBackend::spawn(
            tokio::runtime::Handle::current(),
            "http",
            runner.clone(),
            None,
            None,
        );
        let app = build_mcp_http_router(Arc::new(McpDispatcher::new(backend)));
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", socket.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let call = |id, name: &str, arguments: Value| {
            http.post(&endpoint).json(&json!({
                "id":id, "jsonrpc":"2.0", "method":"tools/call", "params":{"name":name,"arguments":arguments}
            }))
        };
        let mut response = call(1, "computer_task", json!({"goal":"Wait for input"}))
            .header("accept", "application/json, text/event-stream")
            .send()
            .await
            .unwrap();
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\n\n") {
            bytes.extend_from_slice(&response.chunk().await.unwrap().unwrap());
        }
        let first = std::str::from_utf8(&bytes)
            .unwrap()
            .strip_prefix("data:")
            .unwrap();
        let notification: Value = serde_json::from_str(first).unwrap();
        assert_eq!(notification["method"], "notifications/skydive/task_started");
        assert_eq!(notification["params"]["request_id"], 1);
        let task_id = &notification["params"]["task_id"];
        tokio::time::timeout(Duration::from_secs(2), runner.0.notified())
            .await
            .unwrap();
        let stale: Value = call(
            2,
            "computer_steer",
            json!({"task_id":"expired","instruction":"Wrong goal"}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(stale["result"]["isError"], true);
        let busy: Value = call(3, "computer_task", json!({"goal":"Overlapping task"}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(busy["result"]["isError"], true);
        let steer: Value = call(
            4,
            "computer_steer",
            json!({"task_id":task_id,"instruction":"Use Tab"}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(steer["result"]["isError"], false);
        let rest = response.text().await.unwrap();
        let result: Value = serde_json::from_str(rest.strip_prefix("data:").unwrap()).unwrap();
        let payload: Value =
            serde_json::from_str(result["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["task_id"], *task_id);
        assert_eq!(payload["steps_executed"], 1);
        assert_eq!(payload["status"], "completed");
        server.abort();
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

    #[test]
    fn sidecar_mcp_backend_executes_live_injector_via_client_executor() {
        use std::sync::{Arc, Mutex};

        use skydive_platform::{
            CoordinateMapper, DisplayInfo, InputInjector, PlatformError, SyntheticEventTag,
        };
        use skydive_proto::{CommandBody, MouseButton, Point};
        use skydive_server::ScriptedTurnRunner;

        #[derive(Default)]
        struct MockInjector {
            moves: Mutex<usize>,
        }
        impl InputInjector for MockInjector {
            fn event_tag(&self) -> SyntheticEventTag {
                SyntheticEventTag::from_nonce(7)
            }
            fn move_cursor(&self, _x: f32, _y: f32) -> Result<(), PlatformError> {
                *self.moves.lock().unwrap() += 1;
                Ok(())
            }
            fn click(&self, _b: MouseButton, _at: Option<(f32, f32)>) -> Result<(), PlatformError> {
                Ok(())
            }
            fn scroll(&self, _dy: i32, _dx: i32) -> Result<(), PlatformError> {
                Ok(())
            }
            fn inject_unicode_text(&self, _text: &str) -> Result<(), PlatformError> {
                Ok(())
            }
            fn press_key(&self, _key: &str) -> Result<(), PlatformError> {
                Ok(())
            }
            fn hotkey(&self, _keys: &[String]) -> Result<(), PlatformError> {
                Ok(())
            }
            fn release_all(&self) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        let rt = tokio::runtime::Runtime::new().unwrap();
        let injector = Arc::new(MockInjector::default());
        let mapper = CoordinateMapper::new(vec![DisplayInfo {
            id: 0,
            origin_x: 0,
            origin_y: 0,
            logical_width: 1920,
            logical_height: 1080,
            scale_factor: 1.0,
            is_primary: true,
        }]);
        let runner = Arc::new(ScriptedTurnRunner::new(vec![
            vec![CommandBody::Move {
                point: Point::new(500.0, 500.0),
            }],
            vec![CommandBody::Done {
                summary: "Moved cursor".to_owned(),
            }],
        ]));

        let backend = SidecarMcpBackend::spawn(rt.handle().clone(), "mcp-exec", runner, None, None)
            .with_live_executor(Arc::clone(&injector) as Arc<dyn InputInjector>, mapper);
        let res = backend.run_task(ComputerTaskArgs {
            goal: "Move cursor".to_owned(),
            mode: skydive_proto::ExecutionMode::Act,
            speed: skydive_proto::CursorSpeed::Balanced,
            target_app: None,
            max_steps: 5,
        });
        assert_eq!(res["status"], "completed");
        assert_eq!(res["steps_executed"], 1);
        assert_eq!(*injector.moves.lock().unwrap(), 1);
    }

    #[test]
    fn host_settings_store_and_idle_upgrade_gate_validate_and_defer_when_busy() {
        let store = HostSettingsStore::new();
        let schema = store.schema();
        assert!(schema.controls.iter().any(|c| c.key == "cursor_speed"));
        assert!(schema.controls.iter().any(|c| c.key == "click_pacing_ms"));

        let mut ok_updates = serde_json::Map::new();
        ok_updates.insert("cursor_speed".to_owned(), json!("fast"));
        ok_updates.insert("click_pacing_ms".to_owned(), json!(1200.0));
        let applied = store.apply_updates(&ok_updates).unwrap();
        assert_eq!(applied.len(), 2);

        let mut bad_updates = serde_json::Map::new();
        bad_updates.insert("click_pacing_ms".to_owned(), json!(99_999.0));
        assert!(store.apply_updates(&bad_updates).is_err());

        let gate = IdleUpgradeGate::new();
        assert!(gate.enter_task());
        assert_eq!(
            gate.try_begin_upgrade("0.2.0", "/tmp/staged"),
            skydive_proto::UpgradeOutcome::DeferredBusy { active_tasks: 1 }
        );
        gate.leave_task();
        assert_eq!(
            gate.try_begin_upgrade("0.2.0", "/tmp/staged"),
            skydive_proto::UpgradeOutcome::ReadyToSwap
        );
        // Once latched for atomic swap, new tasks cannot enter.
        assert!(!gate.enter_task());
    }
}
