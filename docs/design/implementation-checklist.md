# Implementation Plan & Delivery Checklist (`open-skydive`)

<!-- Last verified: 2026-12-15 -->

This document is the end-to-end delivery checklist for `open-skydive` (Stage 0 through Stage 11), cross-checked against [architecture.md](./architecture.md), [protocol-and-host-integration.md](./protocol-and-host-integration.md), [implementation-roadmap.md](./implementation-roadmap.md), and [CLAUDE.md](../../CLAUDE.md).

---

## Completed Baseline (Stages 0–4)

### Stage 0 — Research, Architecture & Workspace Charter (`9621afe`, `f40260c`)
- [x] **0.1 Upstream Research**: Completed [openai-skydive-investigation.md](../research/openai-skydive-investigation.md).
- [x] **0.2 System Architecture**: Completed [architecture.md](./architecture.md) (latency budget, dual-plane topology, `SkyLink v1` vs. WebRTC, 5 core engines, multi-DPI coordinate contract).
- [x] **0.3 Protocol & Multi-Host Spec**: Completed [protocol-and-host-integration.md](./protocol-and-host-integration.md) (21-command streaming DSL, 8-byte binary mux framing, `ServerEvent`/`ClientEvent`, 5 MCP tools, PM Studio Host RPC).
- [x] **0.4 Roadmap & Engineering Charter**: Completed [implementation-roadmap.md](./implementation-roadmap.md), [CLAUDE.md](../../CLAUDE.md), and [README.md](../../README.md).
- [x] **0.5 Cargo Workspace Scaffold**: Configured root `Cargo.toml`, `clippy.toml`, `rustfmt.toml`, and 8 crate stubs.

### Stage 0.5 — MVP Core Crates & CLI Entrypoints (`b10043e`, `131e964`)
- [x] **`skydive-proto`**: 21-command streaming action/annotation DSL parser/formatter + incremental `DslLineStream`, `SkyLink v1` 8-byte binary envelope + media payload codecs, `ServerEvent`/`ClientEvent`, `HostRpc` (with `[REDACTED]` token `Debug`), and `proptest` round-trip tests.
- [x] **`skydive-transport`**: Backpressure-safe `LatestFrameSlot`, ordered lossless control channels, generation-checked `SharedFrameRing`, and async `StreamMux`.
- [x] **`skydive-guardian`**: `< 2 ms` synchronous Tier-1 policy engine (protected-app denylist, password-field blocker, destructive command rules, external/irreversible UI confirmation) and `GuardianEngine` (`once`/`session` grants + `revoke_all`).
- [x] **`skydive-platform` (core)**: 64-bit `SyntheticEventTag` + `YieldDetector` (`< 5 ms` human yield & `1000 ms` double-`Esc`), multi-monitor/high-DPI `CoordinateMapper` + `< 1 ms` `magnetic_snap_logical`, `16x16` `SettlementDetector`, Win32 `SendInput` + `KEYEVENTF_UNICODE` CJK/Emoji injection + `WDA_EXCLUDEFROMCAPTURE`.
- [x] **`skydive-copilot`**: Request-scoped `TokenProvider`, append-only `ConversationPrefix` (historical image eviction, 3-image tail temporal vision bundle, adaptive `reasoning.effort`), incremental SSE parser, and warm HTTP/2 `/responses` client (`Copilot-Vision-Request: true`).
- [x] **`skydive-server`**: `SessionActor` (line-streamed dispatch, mid-flight `steer` cancellation, `nack -> inspect` escalation, approval suspend/resume), Axum `/healthz` + `/v1/skylink` WebSocket router, and standalone binary.
- [x] **`skydive-mcp`**: JSON-RPC 2.0 dispatcher for all 5 MCP tools, PM Studio `<= 480x300` PiP frame validation, and standalone `stdio` binary.
- [x] **`skydive-lab`**: Initial automated acceptance benchmarks.
- [x] **`apps/skydive-desktop` (shell)**: Tauri v2 dual-window config, `hud.html`/`hud.css`/`hud.js`, `overlay.html`/`overlay.js`, and Windows `WDA_EXCLUDEFROMCAPTURE` hook.

### Stage 1 — Windows Native Capture, Topology, Accessibility & Input Hook (`2ec4efc`)
- [x] **1.1** `ScreenCaptureProvider` trait, RGBA-to-WebP encoder, downscaler, `2x` cursor crop builder, and `ScreenFramePayload` builder (`crates/skydive-platform/src/capture.rs`).
- [x] **1.2** `Win32DisplayTopology` (`EnumDisplayMonitors` + `GetDpiForMonitor`) and `Win32DesktopCapture` honoring `WDA_EXCLUDEFROMCAPTURE` (`crates/skydive-platform/src/windows_capture.rs`).
- [x] **1.3** `Win32AccessibilityProvider` (`< 1 ms` `WindowFromPoint` hit-test, frontmost `inspect`, `ES_PASSWORD` detection, `crates/skydive-platform/src/windows_accessibility.rs`).
- [x] **1.4** `Win32PhysicalInputMonitor` (`WH_MOUSE_LL` + `WH_KEYBOARD_LL` low-level hooks wired to `YieldDetector`, `crates/skydive-platform/src/windows_hook.rs`).

### Stage 2 — Copilot Auth Flows & Live MCP Execution (`2daba21`)
- [x] **2.1** `GitHubDeviceAuthClient` (OAuth Device Code + Copilot v2 token exchange) and `HostRpcTokenProvider` (proactive 60 s refresh + immediate `revoke_generation`, `crates/skydive-copilot/src/device_auth.rs`).
- [x] **2.2** `SidecarMcpBackend` wiring all 5 MCP tools to embedded `SessionActor` and native capture/accessibility providers (`crates/skydive-mcp/src/sidecar_backend.rs`, `crates/skydive-mcp/src/main.rs`).

### Stage 3 — Desktop Runtime Controller & Win32 Window Styles (`dd8b73e`)
- [x] **3.1** `apply_non_activating_hud_styles` (`WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`) and `apply_click_through_overlay_styles` (`WS_EX_TRANSPARENT | WS_EX_LAYERED`) with `WDA_EXCLUDEFROMCAPTURE`.
- [x] **3.2** `DesktopSessionController` bridging HUD commands, `DesktopUiEvent` overlay updates, `GuardianPrompt`, and `< 5 ms` `YieldAction` interrupts to `SessionActor`.
- [x] **3.3** `platter`/`label` Canvas rendering in `overlay.js` and full workspace lint/test integration for `apps/skydive-desktop/src-tauri`.

### Stage 4 — Live Validation Benchmarks & macOS Trait Contracts (`03863d2`)
- [x] **4.1** Complete `InputInjector`, `AccessibilityProvider`, `DisplayTopologyProvider`, and `ScreenCaptureProvider` trait contracts on `MacOsPlatform`.
- [x] **4.2** Live Windows capture + WebP + settlement test, remote Axum `/healthz` smoke test, and standalone `skydive-lab` benchmark report CLI.

---

## Remaining Phase 1 (MVP) Delivery (Stages 5–9)

### Stage 5 — Multi-Step Client Execution Loop (`ClientExecutor`)
> Connect `capture -> SessionActor -> line-streamed execution -> speculative guards/yield -> adaptive settlement -> results -> next turn -> done`.

- [ ] **5.1 Core Client Executor**
  - [ ] Consume `ServerEvent::ComputerCommands` (`begin` / `delta` / `ready` / `cancelled`).
  - [ ] Map normalized `[0, 1000]` / `LogicalPx` coordinates through `CoordinateMapper`.
  - [ ] Apply `< 1 ms` AX/UIA magnetic click snapping (`element_at_point` + `magnetic_snap_logical`) prior to `click`.
  - [ ] Execute all pointer/keyboard/control commands (`move`, `click`, `drag`, `scroll`, `text`, `press`, `hotkey`, `hold`, `release`, `sleep`).
  - [ ] Respond to `CommandBody::Inspect` with `ClientEvent::ComputerInspectResult` + `2x` cursor crop.
  - [ ] Flush a final verification frame and terminate cleanly upon `CommandBody::Done`.
- [ ] **5.2 Guarded Speculative Micro-Batches & Fast `nack`**
  - [ ] Check `(active_window_pid == expected_pid) && (dirty_ratio < 0.35) && (!modal_detected)` before each sub-step.
  - [ ] Abort remaining queued commands immediately on invariant violation or human takeover and emit `ClientEvent::ComputerInputNack`.
  - [ ] Guarantee `InputInjector::release_all()` on session stop, error, or double-`Esc`.
- [ ] **5.3 Mid-Stream Interruption Watermark Resume**
  - [ ] On unexpected upstream `/responses` SSE disconnect mid-batch, report exact executed command watermark via `ClientEvent::ComputerCommandResults` so the server resumes without duplicate clicks.
- [ ] **5.4 Adaptive Visual Settlement Wait**
  - [ ] Run `SettlementDetector::reset_wait()` after each batch (initial wait up to `120 ms`, settle after 2 consecutive frames with `<= 1` dirty tile, hard cap `1,500 ms`).
  - [ ] Support early wakeup when an AX/UIA focus or value-change event fires.
  - [ ] Emit `ClientEvent::ComputerCommandResults { batch_seq, settled_in_ms, results }` and push the next observation frame.
- [ ] **5.5 Multi-Step `SidecarMcpBackend::run_task`**
  - [ ] Drive the full multi-step loop until `done` / `needs_confirmation` / `paused_by_user` / `max_steps` and return 1 bounded final verification WebP image.
- [ ] **5.6 End-to-End Executor Tests**
  - [ ] Multi-step `move -> click -> text -> done` loop test.
  - [ ] Mid-batch window change / modal transition triggering `nack -> inspect -> reasoning.effort` escalation.
  - [ ] Physical yield pause and double-`Esc` forced `release_all` test.

### Stage 6 — Windows High-Performance Perception (`WGC + D3D11` & `IUIAutomation`)
> Reduce capture acquisition to `0–4 ms` and unlock semantic hit-testing across modern Chromium/Electron/Office apps.

- [ ] **6.1 Persistent 30 fps GPU Capture Ring** (`crates/skydive-platform/src/windows_capture.rs`)
  - [ ] Run a dedicated 30 fps capture thread feeding a zero-cold-start latest-frame ring.
  - [ ] Implement `Windows.Graphics.Capture` (`Direct3D11CaptureFramePool` + `ID3D11Texture2D`) / `DXGI` with automatic fallback to `Win32DesktopCapture` in headless/Session 0 environments.
  - [ ] Preserve `WDA_EXCLUDEFROMCAPTURE` zero self-occlusion invariant.
  - [ ] Integrate `16x16` dirty-tile hashing, fast downscale, and `256x256` HiDPI `2x` cursor crop.
- [ ] **6.2 `IUIAutomation` COM Semantic Layer** (`crates/skydive-platform/src/windows_accessibility.rs`)
  - [ ] Initialize `IUIAutomation` on a dedicated MTA thread with `< 1 ms` timeout-guarded `ElementFromPoint`.
  - [ ] Extract `ControlType`, `Name`, `BoundingRectangle`, `IsEnabled`, and `IsPassword` across Win32, Chromium, Electron, and Office apps.
  - [ ] Traverse bounded interactive control trees for `inspect_frontmost` and subscribe to focus/value-change events for early settlement wakeup.
  - [ ] Support background-first dispatch (`InvokePattern` / `ValuePattern` / `ScrollPattern`) when available.
- [ ] **6.3 Atomic Clipboard Fallback for Text Injection**
  - [ ] Provide an atomic clipboard fallback (`save prior clipboard -> write text -> paste -> instant restore`) for controls that ignore `KEYEVENTF_UNICODE`.
- [ ] **6.4 Live Display Reconfiguration Listener**
  - [ ] Listen to `WM_DISPLAYCHANGE` to refresh `CoordinateMapper` dynamically on monitor attach/detach or DPI changes.

### Stage 7 — MCP Streamable HTTP, PM Studio Host RPC IPC, Remote WS Client & Tier-2 Guardian
> Complete all host integration transports, remote deployment mode, and two-tier safety stack.

- [ ] **7.1 MCP Streamable HTTP & Daemon Attachment**
  - [ ] Expose `POST /mcp` on `skydive-server` (`http://127.0.0.1:19420/mcp`).
  - [ ] Support `skydive-mcp --stdio --connect-or-spawn-daemon` for Codex CLI, Claude Desktop / Claude Code, and DeepSeek Harness.
- [ ] **7.2 PM Studio Bidirectional `HostRpc` Local IPC**
  - [ ] Implement bidirectional JSON-RPC framing over Windows `NamedPipe` / macOS `UnixStream`.
  - [ ] Wire `host.get_auth` into `HostRpcTokenProvider` (zero disk persistence).
  - [ ] Wire `host.revoke_generation` to abort in-flight HTTP/2 streams, call `release_all()`, clear annotations, and revoke approvals immediately.
  - [ ] Wire `host.request_approval` to delegate `Guardian` `confirm_required` prompts to PM Studio approval cards.
  - [ ] Stream bounded `host.activity_frame` thumbnails (`<= 480x300` WebP, throttled to `<= 2 fps`).
- [ ] **7.3 Remote Mode Client WebSocket Transport & OS Shared-Memory Ring** (`crates/skydive-transport/`)
  - [ ] Implement `RemoteWsClientTransport` connecting to remote `skydive-server /v1/skylink` with binary multiplexing and reconnect handling.
  - [ ] Upgrade `SharedFrameRing` with OS shared-memory backing (`CreateFileMappingW` on Windows / `mmap` on macOS) for cross-process Sidecar zero-copy frames.
- [ ] **7.4 Tier-2 `Guardian` & First-Time App Approval** (`crates/skydive-guardian/`)
  - [ ] Implement parallel minimal-effort `gpt-6.1-terra` Tier-2 safety classifier for escalated actions (`SafetyTier::Tier2`).
  - [ ] Add configurable first-time target app access approval gate (honoring `ApprovalScope::Session`).
- [ ] **7.5 Periodic KV-Cache Compaction** (`crates/skydive-copilot/src/kv_cache.rs`)
  - [ ] Implement deterministic sliding-window compaction every `K = 24` turns (`should_compact()`) without mutating recent prefix items.

### Stage 8 — Tauri v2 Dual-Window Desktop Runtime (`apps/skydive-desktop`)
> Deliver a runnable desktop shell with global hotkey, non-activating HUD, and 60/120 fps click-through overlay.

- [ ] **8.1 Tauri v2 Application Entrypoint** (`apps/skydive-desktop/src-tauri/src/main.rs`)
  - [ ] Wire `tauri::Builder` + `tauri-plugin-global-shortcut` (`Ctrl/Opt + Space` toggle).
  - [ ] Apply `configure_hud_window` and `configure_overlay_window` to real native window handles on startup.
  - [ ] Attach `Win32PhysicalInputMonitor` to `DesktopSessionController` for `< 5 ms` pause and double-`Esc` abort.
- [ ] **8.2 Frontend HUD & Overlay UX** (`apps/skydive-desktop/src/`)
  - [ ] Bind all Tauri commands (`submit_instruction`, `set_cursor_speed`, `pause_session`, `resume_session`, `stop_session`, `clear_annotations`, `approve_safety_check`).
  - [ ] Render `DesktopUiEvent` stream on the 60/120 fps Canvas overlay (spring cursor, glowing boxes, pulsing circles, arrows, markdown platters, tapered ink).
  - [ ] Display `Paused — move finished to resume` pill on physical human yield.
  - [ ] Implement near-target interactive `GuardianCard` (`Approve Once` / `Approve Session` / `Cancel`) and per-annotation hover `x` dismiss buttons.
- [ ] **8.3 Standalone Device Code Login UX**
  - [ ] Present GitHub Device Code `user_code` and one-click `verification_uri` launch when running standalone without host-delegated auth.

### Stage 9 — `skydive-lab` Six Real-OS Acceptance Benchmarks & macOS Native Backend
> Pass all six objective acceptance criteria in [implementation-roadmap.md](./implementation-roadmap.md) against real OS windows.

- [ ] **9.1 `skydive-lab` Deterministic GUI Target App & Acceptance Suite**
  - [ ] **Benchmark 1 (Multi-DPI Grid Hit Accuracy)**: `100%` hit rate on `8x8 px` real targets across `100%`, `125%`, `150%`, `200%` scaling & secondary monitors.
  - [ ] **Benchmark 2 (Zero Self-Occlusion)**: `0` overlay pixels present in captured `ScreenFrameWebP` while full-screen neon boxes & platters render.
  - [ ] **Benchmark 3 (Zero Focus-Steal Under Active Steering)**: `100%` of continuous 60 WPM user keystrokes land in HUD/Host input while target window is clicked 20 times.
  - [ ] **Benchmark 4 (CJK & Emoji Instant Injection)**: `500`-char mixed Chinese/English/Emoji/code string injected in `< 15 ms` with `100%` byte match while OS Pinyin IME is active.
  - [ ] **Benchmark 5 (Human Priority Yield & Double-`Esc`)**: Untagged physical input halts pending batch in `< 5 ms`; double-`Esc` aborts and releases all held keys.
  - [ ] **Benchmark 6 (End-to-End Warm TTFA)**: Median `capture -> Copilot gpt-6.1-terra -> first cursor move` `<= 450 ms` on warm HTTP/2 connection.
- [ ] **9.2 macOS Native Backend** (`crates/skydive-platform/src/macos.rs`, verified on macOS hardware)
  - [ ] `ScreenCaptureKit` (`SCStream` + `IOSurface`) excluding own `CGWindowID`s via `SCContentFilter`.
  - [ ] `CGEventPostToPid` / `CGEventPost` stamped with `CGEventSourceUserData` magic tag.
  - [ ] `AXUIElementCopyElementAtPosition` `< 1 ms` magnetic snap, `AXValue` Unicode text injection, and `inspect_frontmost`.
  - [ ] `NSPanel` `.nonactivatingPanel` focus guard, `CGEventTap` `< 5 ms` physical yield, `CGDisplayRegisterReconfigurationCallback`, and macOS TCC onboarding helper.

---

## Post-MVP Expansion & Production Release (Stages 10–11)

### Stage 10 — Phase 2 Streaming Voice & Extended Capabilities
- [ ] **10.1 Streaming Voice Input ("Act While You Speak")**
  - [ ] Add optional `partial: bool` to `ClientEvent::InputTextAppend`.
  - [ ] Integrate low-latency local VAD + streaming STT (Whisper/Moonshine or pluggable cloud realtime STT) feeding incremental clauses into `SessionActor`.
  - [ ] Bind `Cmd/Ctrl + D` instant voice/text toggle, `0x05 AudioOpusFrame`, and 48 kHz UI sound cues.
- [ ] **10.2 Optional `webrtc-compat` Transport Adapter**
  - [ ] Implement feature-gated H.264 + Opus + DataChannel `RealtimeTransport` adapter for third-party WebRTC cloud sandboxes or mobile remote viewing.
- [ ] **10.3 Multi-Window Parallel Background Sandboxes**
  - [ ] Support offscreen virtual desktop / parallel background session multiplexing where OS compositors permit.
- [ ] **10.4 Guide Mode Replay & Export**
  - [ ] Export recorded action + screen-annotation sessions as reproducible interactive walkthroughs.

### Stage 11 — CI/CD, Security Audit, Signed Installers & Ecosystem Distribution
- [ ] **11.1 Cross-Platform GitHub Actions CI**
  - [ ] `windows-latest` + `macos-latest` matrix running `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `skydive-lab` latency regression gates.
- [ ] **11.2 Security & Compliance Audit**
  - [ ] End-to-end credential-hygiene audit verifying zero OAuth/Copilot tokens in logs, telemetry, MCP outputs, or disk files.
  - [ ] Verify clean-room open-source license compliance (`cargo-deny`) and minimal OS permission prompts (macOS TCC / Windows UAC).
- [ ] **11.3 Signed Release Artifacts**
  - [ ] Windows: signed Tauri v2 MSI/NSIS installer + standalone `skydive-mcp.exe` and `skydive-server.exe`.
  - [ ] macOS: Universal (`arm64` + `x86_64`) `.dmg` with Apple Developer ID signing and Notarization.
- [ ] **11.4 Multi-Host Integration Guides**
  - [ ] Publish verified setup guides and templates for **PM Studio**, **Codex CLI**, **Claude Desktop / Claude Code**, and **DeepSeek Harness**.
