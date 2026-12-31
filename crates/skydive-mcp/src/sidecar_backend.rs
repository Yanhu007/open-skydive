//! Live Sidecar [`McpBackend`] wiring MCP tools directly to `SessionActor`,
//! `ClientTransport`, `ScreenCaptureProvider`, and `AccessibilityProvider`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::{Value, json};
use skydive_platform::{
    AccessibilityProvider, ButtonSequence, ClientExecutor, CoordinateMapper, ExecutorConfig,
    ExecutorGoal, ExecutorOutcome, ExecutorStatus, InputInjector, ScreenCaptureProvider,
    SettlementDetector, build_screen_frame_payload,
};
use skydive_proto::{ClientEvent, ExecutionMode, HostRpcNotification, ServerEvent};
use skydive_server::{SessionActor, SessionConfig, TurnRunner};
use skydive_transport::{
    ClientTransport, DEFAULT_CONTROL_CAPACITY, TaskControls, TaskLease, in_memory_pair,
};
use tokio::runtime::Handle;

use crate::host_rpc_bridge::{MIN_PIP_INTERVAL, PipFrameThrottler};
use crate::server::{MAX_PIP_HEIGHT, MAX_PIP_WIDTH, McpBackend};
use crate::tools::{
    ComputerAnnotateArgs, ComputerInspectArgs, ComputerSteerArgs, ComputerTaskArgs,
};

/// Callback invoked whenever a throttled `<= 480x300 / <= 2 fps` `PiP` preview frame is ready.
pub type ActivityFrameSink = Arc<dyn Fn(Value) + Send + Sync>;

/// Live MCP backend running an embedded `SessionActor` over zero-copy in-memory Sidecar transport.
pub struct SidecarMcpBackend {
    rt: Handle,
    session_id: String,
    runner: Arc<dyn TurnRunner>,
    controls: TaskControls,
    capture: Option<Arc<dyn ScreenCaptureProvider>>,
    accessibility: Option<Arc<dyn AccessibilityProvider>>,
    injector: Option<Arc<dyn InputInjector>>,
    mapper: Option<CoordinateMapper>,
    activity_frame_sink: Option<ActivityFrameSink>,
    human_interrupted: Arc<AtomicBool>,
    settlement: Mutex<SettlementDetector>,
    annotations: Mutex<Vec<Value>>,
    event_seq: AtomicU64,
}

impl std::fmt::Debug for SidecarMcpBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SidecarMcpBackend")
            .field("has_capture", &self.capture.is_some())
            .field("has_accessibility", &self.accessibility.is_some())
            .field("has_injector", &self.injector.is_some())
            .finish_non_exhaustive()
    }
}

impl SidecarMcpBackend {
    /// Each task gets an isolated actor; the upstream runner and its connection pool are shared.
    pub fn spawn(
        rt: Handle,
        session_id: impl Into<String>,
        runner: Arc<dyn TurnRunner>,
        capture: Option<Arc<dyn ScreenCaptureProvider>>,
        accessibility: Option<Arc<dyn AccessibilityProvider>>,
    ) -> Self {
        Self {
            rt,
            session_id: session_id.into(),
            runner,
            controls: TaskControls::default(),
            capture,
            accessibility,
            injector: None,
            mapper: None,
            activity_frame_sink: None,
            human_interrupted: Arc::new(AtomicBool::new(false)),
            settlement: Mutex::new(SettlementDetector::default()),
            annotations: Mutex::new(Vec::new()),
            event_seq: AtomicU64::new(0),
        }
    }

    /// Attaches a sink that receives throttled `notifications/skydive/activity_frame` JSON-RPC notifications.
    #[must_use]
    pub fn with_activity_frame_sink(mut self, sink: ActivityFrameSink) -> Self {
        self.activity_frame_sink = Some(sink);
        self
    }

    /// Attaches a real OS [`InputInjector`] and [`CoordinateMapper`] so `computer_task` executes
    /// the full multi-step [`ClientExecutor`] loop on the live desktop.
    #[must_use]
    pub fn with_live_executor(
        mut self,
        injector: Arc<dyn InputInjector>,
        mapper: CoordinateMapper,
    ) -> Self {
        self.injector = Some(injector);
        self.mapper = Some(mapper);
        self
    }

    /// Returns the shared physical-input yield interrupt flag (wired to `PhysicalInputMonitor`).
    pub fn human_interrupt_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.human_interrupted)
    }

    pub fn task_controls(&self) -> TaskControls {
        self.controls.clone()
    }

    fn spawn_task_actor(&self, task_id: &str) -> ClientTransport {
        let (client, server) = in_memory_pair(DEFAULT_CONTROL_CAPACITY);
        let config = SessionConfig::sidecar(format!("{}-{task_id}", self.session_id));
        let actor = SessionActor::new(config, server, self.runner.clone());
        self.rt.spawn(async move {
            if let Err(err) = actor.run().await {
                tracing::debug!(%err, "MCP task actor closed");
            }
        });
        client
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

    fn inspect_reply(&self, id: String) -> ClientEvent {
        let snapshot = self
            .accessibility
            .as_ref()
            .and_then(|a| a.inspect_frontmost().ok())
            .unwrap_or_default();
        ClientEvent::ComputerInspectResult {
            id,
            frontmost_app: snapshot.frontmost_app,
            window_bounds: snapshot.window_bounds,
            focused_element: snapshot.focused_element,
            interactive_nodes: skydive_proto::compact_accessibility_nodes(
                &snapshot.interactive_nodes,
                snapshot.window_bounds,
            ),
        }
    }

    async fn dispatch_and_collect_turn(
        &self,
        client: &mut ClientTransport,
        text: String,
        mode: ExecutionMode,
        lease: &TaskLease,
        started: &dyn Fn(&str),
    ) -> Value {
        let event_id = self.next_id("mcp-ev");
        let task_id = lease.id();
        self.push_latest_frame_if_available(client);

        if let Err(err) = client
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: event_id,
                submission_id: task_id.to_owned(),
                text,
                mode,
                steer: false,
                partial: false,
                visual_control: false,
                target_os: Some(std::env::consts::OS.to_owned()),
                desktop_state: None,
                max_steps: None,
            })
            .await
        {
            return json!({
                "status": "failed",
                "task_id": task_id,
                "error": err.to_string(),
            });
        }

        lease.connect(client.control_sender());
        started(task_id);
        let mut commands_emitted = 0usize;
        let mut status = "failed";
        let mut summary = "Task disconnected before completing a turn.".to_owned();
        let mut ttfa_ms = 0u64;

        while let Some(ev) = client.recv_event().await {
            if ev.cancelled_batch().is_some() {
                commands_emitted = 0;
                status = "failed";
                "Task interrupted before completing a turn.".clone_into(&mut summary);
                continue;
            }
            match ev {
                ServerEvent::ComputerInspectStarted { id, .. } => {
                    self.push_latest_frame_if_available(client);
                    if let Err(err) = client.send_event(self.inspect_reply(id)).await {
                        return json!({"status":"failed", "task_id": task_id, "error":err.to_string()});
                    }
                }
                ServerEvent::ComputerCommands { updates, .. } => {
                    commands_emitted += updates
                        .iter()
                        .filter(|u| u.op == skydive_proto::CommandUpdateOp::Ready)
                        .count();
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
                    frame_id,
                    capture_to_first_action_ms,
                    ..
                } => {
                    if frame_id <= client.cancelled_through() {
                        continue;
                    }
                    if status == "failed" {
                        status = "completed";
                        summary.clear();
                    }
                    ttfa_ms = capture_to_first_action_ms;
                    break;
                }
                ServerEvent::Error { message, .. } | ServerEvent::SessionClosed { message, .. } => {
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

    fn spawn_pip_frame_streamer(
        &self,
        task_id: String,
        stop: Arc<AtomicBool>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let cap = self.capture.as_ref().map(Arc::clone)?;
        let sink = self.activity_frame_sink.as_ref().map(Arc::clone)?;
        Some(self.rt.spawn(async move {
            let mut throttler = PipFrameThrottler::new();
            let mut det = SettlementDetector::default();
            let mut sent_any = false;
            let mut last_sent = Instant::now();
            while !stop.load(Ordering::Acquire) {
                let cap_clone = Arc::clone(&cap);
                let frame_res = tokio::task::spawn_blocking(move || cap_clone.capture_display(0))
                    .await
                    .ok()
                    .and_then(Result::ok);
                if stop.load(Ordering::Acquire) {
                    break;
                }
                if let Some(raw) = frame_res {
                    let max_w = if raw.height > 0 && raw.width > 0 {
                        let by_height = (u64::from(raw.width) * u64::from(MAX_PIP_HEIGHT))
                            / u64::from(raw.height);
                        u32::try_from(by_height.min(u64::from(MAX_PIP_WIDTH)))
                            .unwrap_or(u32::from(MAX_PIP_WIDTH))
                            .max(1)
                    } else {
                        u32::from(MAX_PIP_WIDTH)
                    };
                    if let Ok((payload, diff)) = build_screen_frame_payload(&raw, &mut det, max_w) {
                        let now = Instant::now();
                        let heartbeat_due =
                            now.saturating_duration_since(last_sent) >= MIN_PIP_INTERVAL * 5;
                        if !sent_any || diff.dirty_tiles > 0 || heartbeat_due {
                            let notif = HostRpcNotification::ActivityFrame {
                                session_id: task_id.clone(),
                                capture_ntp_ms: payload.capture_ntp_ms,
                                width: payload.width,
                                height: payload.height,
                                webp_base64: BASE64_STANDARD.encode(&payload.webp_bytes),
                            };
                            if throttler.allow(&notif, now)
                                && let HostRpcNotification::ActivityFrame {
                                    width,
                                    height,
                                    webp_base64,
                                    ..
                                } = notif
                            {
                                sent_any = true;
                                last_sent = now;
                                sink(json!({
                                    "jsonrpc": "2.0",
                                    "method": "notifications/skydive/activity_frame",
                                    "params": {
                                        "task_id": task_id,
                                        "mime_type": "image/webp",
                                        "width": width,
                                        "height": height,
                                        "data_base64": webp_base64,
                                    }
                                }));
                            }
                        }
                    }
                }
                for _ in 0..10 {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    tokio::time::sleep(MIN_PIP_INTERVAL / 10).await;
                }
            }
        }))
    }

    /// Trusted local callers only. This is not a tool or a field in MCP arguments.
    pub fn run_local_buttons(&self, request: ButtonSequence<'_>, max_steps: u32) -> Value {
        self.execute_task(request.into(), ExecutionMode::Act, None, max_steps, &|_| {})
    }

    fn execute_task(
        &self,
        goal: ExecutorGoal<'_>,
        mode: ExecutionMode,
        target_app: Option<String>,
        max_steps: u32,
        started: &dyn Fn(&str),
    ) -> Value {
        let task_id = self.next_id("task");
        let lease = match self.controls.claim(task_id.clone(), mode) {
            Ok(lease) => lease,
            Err(error) => return json!({ "status": "busy", "error": error }),
        };
        let mut client = self.spawn_task_actor(&task_id);
        // Clear any physical-input interrupt latched while the pooled MCP server was idle
        // (e.g. the user typing/sending the next chat prompt in PM Studio).
        if matches!(goal, ExecutorGoal::Text(_)) {
            self.human_interrupted.store(false, Ordering::Release);
        }
        if let (Some(injector), Some(mapper)) = (&self.injector, &self.mapper) {
            let config = ExecutorConfig {
                expected_app: target_app,
                ..ExecutorConfig::default()
            };
            let mut executor = ClientExecutor::new(
                config,
                mapper.clone(),
                Arc::clone(injector),
                self.accessibility.clone(),
                self.capture.clone(),
            )
            .with_human_interrupt_flag(Arc::clone(&self.human_interrupted));
            if let Ok(logger) = skydive_platform::SessionTraceLogger::create_default(&task_id) {
                executor = executor.with_trace_logger(Arc::new(logger));
            }
            let overlay_udp = OverlayUdpForwarder::new();
            match goal {
                ExecutorGoal::Text(text) => overlay_udp.send_start(text),
                ExecutorGoal::Buttons(_) => overlay_udp.send_start("Button sequence"),
            }
            let overlay_for_cmd = overlay_udp.clone();
            let sink_for_cmd = self.activity_frame_sink.clone();
            let tid = task_id.clone();
            executor = executor.with_command_observer(Arc::new(move |cmd| {
                overlay_for_cmd.send_command(cmd);
                if let Some(sink) = &sink_for_cmd
                    && let Some(params) = serialize_overlay_command(&tid, cmd)
                {
                    sink(json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/skydive/overlay_command",
                        "params": params,
                    }));
                }
            }));
            let pip_stop = Arc::new(AtomicBool::new(false));
            let outcome = self.rt.block_on(async {
                let mut pip_handle = None;
                let res = executor
                    .run_goal_with_start(&mut client, goal, mode, max_steps, |sender| {
                        lease.connect(sender);
                        started(&task_id);
                        if matches!(goal, ExecutorGoal::Text(_)) {
                            pip_handle = self
                                .spawn_pip_frame_streamer(task_id.clone(), Arc::clone(&pip_stop));
                        }
                    })
                    .await;
                drop(client);
                pip_stop.store(true, Ordering::Release);
                if let Some(handle) = pip_handle {
                    let _ = handle.await;
                }
                res
            });
            overlay_udp.send_end();
            return task_result(&task_id, outcome);
        }
        let ExecutorGoal::Text(text) = goal else {
            return json!({"status": "failed", "error": "Button sequences require a live executor."});
        };
        self.rt.block_on(self.dispatch_and_collect_turn(
            &mut client,
            text.to_owned(),
            mode,
            &lease,
            started,
        ))
    }
}

fn task_result(task_id: &str, outcome: ExecutorOutcome) -> Value {
    let status = match outcome.status {
        ExecutorStatus::Completed => "completed",
        ExecutorStatus::NeedsConfirmation => "needs_confirmation",
        ExecutorStatus::Blocked => "blocked",
        ExecutorStatus::PausedByUser => "paused_by_user",
        ExecutorStatus::MaxStepsReached => "max_steps_reached",
        ExecutorStatus::Failed => "failed",
    };
    let mut result = json!({
        "status": status,
        "task_id": task_id,
        "summary": outcome.summary,
        "steps_executed": outcome.steps_executed,
        "duration_ms": outcome.duration_ms,
        "trace": outcome.trace,
        "trace_log_path": outcome.trace_log_path,
        "verification_webp_base64": outcome.final_frame_webp.map(|b| BASE64_STANDARD.encode(&b)),
    });
    if let Some(progress) = outcome.button_progress {
        result["button_progress"] = json!(progress);
    }
    result
}

impl McpBackend for SidecarMcpBackend {
    fn run_task(&self, args: ComputerTaskArgs) -> Value {
        self.run_task_with_start(args, &|_| {})
    }

    fn run_task_with_start(&self, args: ComputerTaskArgs, started: &dyn Fn(&str)) -> Value {
        self.execute_task(
            ExecutorGoal::Text(&args.goal),
            args.mode,
            args.target_app,
            args.max_steps,
            started,
        )
    }

    fn steer_task(&self, args: ComputerSteerArgs) -> Value {
        match self.controls.steer(&args.task_id, args.instruction) {
            Ok(()) => json!({ "status": "accepted", "task_id": args.task_id }),
            Err(error) => json!({ "status": "failed", "task_id": args.task_id, "error": error }),
        }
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
        if let Some(id) = self.controls.active_id()
            && let Err(error) = self.controls.send(&id, ClientEvent::AnnotationsClear)
        {
            return json!({ "status": "failed", "error": error });
        }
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

fn serialize_overlay_command(task_id: &str, cmd: &skydive_proto::CommandBody) -> Option<Value> {
    use skydive_proto::CommandBody;
    match cmd {
        CommandBody::Move { point } => Some(json!({
            "task_id": task_id, "kind": "move", "x": point.x, "y": point.y
        })),
        CommandBody::Click { point: Some(p), .. } => Some(json!({
            "task_id": task_id, "kind": "click", "x": p.x, "y": p.y
        })),
        CommandBody::Drag { from, to } => Some(json!({
            "task_id": task_id, "kind": "drag", "x": to.x, "y": to.y, "x0": from.x, "y0": from.y
        })),
        CommandBody::Label { title, at } => Some(json!({
            "task_id": task_id, "kind": "label", "label": title,
            "x": at.map(|p| p.x), "y": at.map(|p| p.y)
        })),
        CommandBody::Box { rect, color } => Some(json!({
            "task_id": task_id, "kind": "box",
            "x0": rect.x1, "y0": rect.y1,
            "x1": rect.x2, "y1": rect.y2,
            "color": color
        })),
        CommandBody::Circle {
            center,
            radius,
            color,
        } => Some(json!({
            "task_id": task_id, "kind": "circle",
            "x": center.x, "y": center.y, "radius": radius, "color": color
        })),
        CommandBody::Arrow { from, to, color } => Some(json!({
            "task_id": task_id, "kind": "arrow",
            "x0": from.x, "y0": from.y, "x1": to.x, "y1": to.y, "color": color
        })),
        CommandBody::OpenApp { target } => Some(json!({
            "task_id": task_id, "kind": "status", "label": format!("Opening {target}...")
        })),
        CommandBody::FocusApp { title } => Some(json!({
            "task_id": task_id, "kind": "status", "label": format!("Focusing {title}...")
        })),
        CommandBody::OpenUri { uri } => Some(json!({
            "task_id": task_id, "kind": "status", "label": format!("Opening {uri}...")
        })),
        CommandBody::Text { .. } => Some(json!({
            "task_id": task_id, "kind": "status", "label": "Typing..."
        })),
        CommandBody::Clear => Some(json!({
            "task_id": task_id, "kind": "clear"
        })),
        CommandBody::Done { summary } => Some(json!({
            "task_id": task_id, "kind": "done", "label": summary
        })),
        CommandBody::Fail { reason } => Some(json!({
            "task_id": task_id, "kind": "fail", "label": reason
        })),
        _ => None,
    }
}

/// Non-blocking UDP forwarder to the sibling `skydive-desktop --overlay-daemon` process.
#[derive(Clone)]
struct OverlayUdpForwarder {
    socket: Option<Arc<std::net::UdpSocket>>,
    target: String,
}

impl OverlayUdpForwarder {
    fn new() -> Self {
        if std::env::var("SKYDIVE_NO_OVERLAY")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        {
            return Self {
                socket: None,
                target: String::new(),
            };
        }
        let target = std::env::var("SKYDIVE_OVERLAY_ADDR")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "127.0.0.1:19425".to_owned());
        ensure_overlay_daemon_spawned(&target);
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").ok().map(|s| {
            let _ = s.set_nonblocking(true);
            Arc::new(s)
        });
        Self { socket, target }
    }

    fn send_json(&self, val: &Value) {
        if let Some(sock) = &self.socket
            && let Ok(bytes) = serde_json::to_vec(val)
        {
            let _ = sock.send_to(&bytes, &self.target);
        }
    }

    fn send_start(&self, goal: &str) {
        self.send_json(&json!({ "event": "start", "goal": goal }));
    }

    fn send_command(&self, cmd: &skydive_proto::CommandBody) {
        self.send_json(&json!({ "event": "cmd", "command": cmd }));
    }

    fn send_end(&self) {
        self.send_json(&json!({ "event": "end" }));
    }
}

fn ensure_overlay_daemon_spawned(target_addr: &str) {
    // If binding the daemon port fails, a daemon is already listening on it.
    let Ok(probe) = std::net::UdpSocket::bind(target_addr) else {
        return;
    };
    drop(probe);

    let bin_name = if cfg!(target_os = "windows") {
        "skydive-desktop.exe"
    } else {
        "skydive-desktop"
    };
    let candidate = std::env::var("SKYDIVE_DESKTOP_PATH")
        .ok()
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|dir| dir.join(bin_name)))
        });
    let Some(desktop_bin) = candidate.filter(|p| p.is_file()) else {
        return;
    };
    let port = target_addr
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(19425);
    let _ = std::process::Command::new(desktop_bin)
        .args(["--overlay-daemon", "--overlay-port", &port.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}
