//! Live Sidecar [`McpBackend`] wiring MCP tools directly to `SessionActor`,
//! `ClientTransport`, `ScreenCaptureProvider`, and `AccessibilityProvider`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::{Value, json};
use skydive_platform::{
    AccessibilityProvider, ScreenCaptureProvider, SettlementDetector, build_screen_frame_payload,
};
use skydive_proto::{ClientEvent, ExecutionMode, ServerEvent};
use skydive_server::{SessionActor, SessionConfig, TurnRunner};
use skydive_transport::{ClientTransport, DEFAULT_CONTROL_CAPACITY, in_memory_pair};
use tokio::runtime::Handle;

use crate::server::McpBackend;
use crate::tools::{
    ComputerAnnotateArgs, ComputerInspectArgs, ComputerSteerArgs, ComputerTaskArgs,
};

/// Live MCP backend running an embedded `SessionActor` over zero-copy in-memory Sidecar transport.
pub struct SidecarMcpBackend {
    rt: Handle,
    transport: Arc<tokio::sync::Mutex<ClientTransport>>,
    capture: Option<Arc<dyn ScreenCaptureProvider>>,
    accessibility: Option<Arc<dyn AccessibilityProvider>>,
    settlement: Mutex<SettlementDetector>,
    annotations: Mutex<Vec<Value>>,
    event_seq: AtomicU64,
}

impl std::fmt::Debug for SidecarMcpBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SidecarMcpBackend")
            .field("has_capture", &self.capture.is_some())
            .field("has_accessibility", &self.accessibility.is_some())
            .finish_non_exhaustive()
    }
}

impl SidecarMcpBackend {
    /// Spawns a live embedded [`SessionActor`] on `rt` and connects an MCP backend to it.
    pub fn spawn(
        rt: Handle,
        session_id: impl Into<String>,
        runner: Arc<dyn TurnRunner>,
        capture: Option<Arc<dyn ScreenCaptureProvider>>,
        accessibility: Option<Arc<dyn AccessibilityProvider>>,
    ) -> Self {
        let (mut client, server) = in_memory_pair(DEFAULT_CONTROL_CAPACITY);
        let actor = SessionActor::new(SessionConfig::sidecar(session_id), server, runner);
        rt.spawn(async move {
            let _ = actor.run().await;
        });

        // Drain initial `session.created` handshake.
        let _ = rt.block_on(client.recv_event());

        Self {
            rt,
            transport: Arc::new(tokio::sync::Mutex::new(client)),
            capture,
            accessibility,
            settlement: Mutex::new(SettlementDetector::default()),
            annotations: Mutex::new(Vec::new()),
            event_seq: AtomicU64::new(0),
        }
    }

    fn next_id(&self, prefix: &str) -> String {
        let n = self.event_seq.fetch_add(1, Ordering::Relaxed) + 1;
        format!("{prefix}-{n}")
    }

    fn push_latest_frame_if_available(&self, client: &ClientTransport) {
        let Some(cap) = &self.capture else {
            return;
        };
        if let Ok(raw) = cap.capture_display(0) {
            let mut det = self
                .settlement
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Ok((payload, _)) = build_screen_frame_payload(&raw, &mut det, 1440) {
                client.push_screen_frame(payload);
            }
        }
    }

    fn dispatch_and_collect_turn(
        &self,
        text: String,
        mode: ExecutionMode,
        steer: bool,
        task_id: String,
    ) -> Value {
        let event_id = self.next_id("mcp-ev");
        let transport = Arc::clone(&self.transport);

        self.rt.block_on(async move {
            let mut client = transport.lock().await;
            self.push_latest_frame_if_available(&client);

            if let Err(err) = client
                .send_event(ClientEvent::InputTextAppend {
                    client_event_id: event_id,
                    submission_id: task_id.clone(),
                    text,
                    mode,
                    steer,
                })
                .await
            {
                return json!({
                    "status": "failed",
                    "task_id": task_id,
                    "error": err.to_string(),
                });
            }

            let mut commands_emitted = 0usize;
            let mut status = "completed";
            let mut summary = String::new();
            let mut ttfa_ms = 0u64;

            while let Some(ev) = client.recv_event().await {
                match ev {
                    ServerEvent::ComputerCommands { updates, .. } => {
                        commands_emitted += updates.len();
                    }
                    ServerEvent::ComputerSafetyFinished {
                        outcome,
                        explanation,
                        ..
                    } => {
                        if outcome == skydive_proto::SafetyOutcome::ConfirmRequired {
                            status = "needs_confirmation";
                            summary = explanation;
                        } else if outcome == skydive_proto::SafetyOutcome::Blocked {
                            status = "blocked";
                            summary = explanation;
                        }
                    }
                    ServerEvent::TelemetryFrame {
                        capture_to_first_action_ms,
                        ..
                    } => {
                        ttfa_ms = capture_to_first_action_ms;
                        break;
                    }
                    ServerEvent::Error { message, .. } => {
                        status = "failed";
                        summary = message;
                        break;
                    }
                    _ => {}
                }
            }

            json!({
                "status": status,
                "task_id": task_id,
                "steps_executed": commands_emitted,
                "ttfa_ms": ttfa_ms,
                "summary": summary,
                "verification_webp_base64": self.capture_verification_webp_base64(),
            })
        })
    }

    fn capture_verification_webp_base64(&self) -> Option<String> {
        let cap = self.capture.as_ref()?;
        let raw = cap.capture_display(0).ok()?;
        let mut det = self
            .settlement
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (payload, _) = build_screen_frame_payload(&raw, &mut det, 1440).ok()?;
        Some(BASE64_STANDARD.encode(&payload.webp_bytes))
    }
}

impl McpBackend for SidecarMcpBackend {
    fn run_task(&self, args: ComputerTaskArgs) -> Value {
        let task_id = self.next_id("task");
        self.dispatch_and_collect_turn(args.goal, args.mode, false, task_id)
    }

    fn steer_task(&self, args: ComputerSteerArgs) -> Value {
        self.dispatch_and_collect_turn(args.instruction, ExecutionMode::Act, true, args.task_id)
    }

    fn annotate(&self, args: ComputerAnnotateArgs) -> Value {
        let mut guard = self
            .annotations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let added = args.drawings.len();
        guard.extend(args.drawings);
        json!({ "status": "ok", "added": added, "active_annotations": guard.len() })
    }

    fn clear_annotations(&self) -> Value {
        let mut guard = self
            .annotations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.clear();
        let transport = Arc::clone(&self.transport);
        self.rt.block_on(async move {
            let client = transport.lock().await;
            let _ = client.send_event(ClientEvent::AnnotationsClear).await;
        });
        json!({ "status": "cleared" })
    }

    fn inspect(&self, args: ComputerInspectArgs) -> Value {
        let screenshot_webp_base64 = if args.include_screenshot {
            self.capture.as_ref().and_then(|cap| {
                let raw = cap.capture_display(0).ok()?;
                let mut det = self
                    .settlement
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let (payload, _) = build_screen_frame_payload(&raw, &mut det, 1440).ok()?;
                Some(BASE64_STANDARD.encode(&payload.webp_bytes))
            })
        } else {
            None
        };

        let ax_tree = if args.include_ax_tree {
            self.accessibility
                .as_ref()
                .and_then(|a11y| a11y.inspect_frontmost().ok())
                .map(|snap| {
                    json!({
                        "frontmost_app": snap.frontmost_app,
                        "window_bounds": snap.window_bounds,
                        "focused_element": snap.focused_element,
                        "interactive_nodes": snap.interactive_nodes,
                    })
                })
        } else {
            None
        };

        json!({
            "status": "ok",
            "screenshot_webp_base64": screenshot_webp_base64,
            "ax_tree": ax_tree,
        })
    }
}
