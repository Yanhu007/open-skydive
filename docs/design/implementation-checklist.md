# Implementation Plan & Delivery Checklist (`open-skydive`)

<!-- Last verified: 2026-12-17 (audited against git HEAD `439b095` / PRs #1–#10) -->

This document is the end-to-end delivery checklist for `open-skydive` (Stage 0 through Stage 12), audited against actual commit history (`9b74521`..`439b095`) and cross-checked with [architecture.md](./architecture.md), [protocol-and-host-integration.md](./protocol-and-host-integration.md), [implementation-roadmap.md](./implementation-roadmap.md), [evaluation-and-benchmarks.md](./evaluation-and-benchmarks.md), [fast-loop-model-benchmark.md](../research/fast-loop-model-benchmark.md), and [CLAUDE.md](../../CLAUDE.md).

## Realtime convergence tracker

**2026-12-31 | [PR #24](https://github.com/Yanhu007/open-skydive/pull/24) | Core frozen; speed verdict: FAIL.**
Neither [faster capture alone](../research/miniskydive-realtime-comparison.md#reduced-core-and-the-settlement-floor)
nor the [scoped application commit](../research/miniskydive-realtime-comparison.md#application-commits-and-retained-outcomes)
met the measured targets. The prototype is not a product option.
Stop adding features to the realtime loop. This is the active order of work;
the milestone history below records what was tried, not what should ship.
Check an item only with its revision and evidence. Record failures separately
from missing results. A correctness fix is reviewable on its own; it is not
a product speedup or authorization to merge. Keep PR #24 open for manual
review; do not enable auto-merge.

At the freeze, the PR changed 91 files (+29,757 / -2,406). Documentation
and `skydive-lab` accounted for 13,716 added lines. Remove unnecessary
runtime paths, not the evidence or tests that expose their limits.

| Reference | Purpose |
| --- | --- |
| [Pinned `main` (`4159b98`)](https://github.com/Yanhu007/open-skydive/tree/4159b98ca512a7c20124530ee3d4456c18f56158) | Product comparison. Never move this reference to make a timing target easier. |
| [Full experiment (`259d2d9`)](https://github.com/Yanhu007/open-skydive/tree/259d2d9f13182af0104a3f56cc151ccdef42147c) | Pre-cleanup source, all flags, historical studies and negative controls. Reproduce retired experiments here. |
| [Reduced core (`c9a640f`)](https://github.com/Yanhu007/open-skydive/tree/c9a640ffd1aecc7951951df52b48d046fe9090e4) | Attribute cleanup effects against the full experiment, not instead of `main`. Local ARM lab SHA-256 prefixes: `16a010e79b14` before and `22dad5d9cc39` after. No environment overrides. |

**Starting decision: FAIL.** The [isolated browser panel](../research/miniskydive-realtime-comparison.md#window-activity-and-verified-completion)
at `cc67d35` retained 96/128 effects on `main`, 107 on `d188390`, 106 with
window activity off and 115 with it on. First input improved against `main`;
verified completion missed both latency gates in all four families. The
13 unannounced misses and the default-path loss remain failures. This is
not a live-model score or a new run of `259d2d9`.

### 1. Reduce and separate

- [x] **C1.0 Freeze.** Preserve the full experiment above and its [research record](../research/miniskydive-realtime-comparison.md). Keep Core Realtime, Safety & Reliability, Evaluation and Experimental changes separately reviewable.
- [x] **C1.1 Retire failed delegation (`a3540e8`).** Removed the one-step model, socket, deadline, prompts and counters. The runner matches `main`. Retain [both negative cohorts](../research/miniskydive-realtime-comparison.md#live-one-step-watch-experiments), primary wait/expiry, interruption, recovery and independent review.
- [x] **C1.2 Remove repeated work (`44a14f3`).** Reuse only the authorized settlement thumbnail. The final control matched 54 packets with 30 fewer thumbnail calls and no skipped captures.
- [x] **C1.3 Consolidate control (`b89a5c9`).** One embedded command implementation, both public APIs. HUD/MCP control-plane tests cover steering, approvals, delayed speech and cancellation. The executor remains the only receiver for a live task; physical UX is a release check.
- [x] **C1.4 Isolate experiments (`1719769`).** Separate product builds omit the three [lab ablations](evaluation-and-benchmarks.md#matched-realtime-replay). Keep adaptive, visual, motion and window policies opt-in. Check track identity, cue order and drag feedback before dispatch.
- [x] **C1.5 Bound responsibilities (`c9a640f`).** Share Guardian events across dispatch paths. Separate result evidence, post-input observation and cancellation previews. Actor and executor loops fell from 1,328/1,269 to 1,148/1,184 lines; these are still large. Keep drag/hold release, uncertain receipts, single-use approval, capture exclusion, operator priority, connection retirement and direct-read regressions.
- [x] **C1.6 Close hosted G0.** [All three jobs completed on `e914826`](https://github.com/Yanhu007/open-skydive/actions/runs/52753058264), a documentation-only follow-up to the frozen core. No test, timeout or workflow changes. Local ARM: 312 tests, strict Clippy, fmt, six system probes and 14 Guardian controls passed. G0 is not product acceptance.

Retain the [Intel tracking failures](../research/miniskydive-realtime-comparison.md#tracking-after-a-delayed-sensor-read)
and [two incomplete Clippy runs](https://github.com/Yanhu007/open-skydive/actions/runs/52528321186).
On [`c9a640f`](https://github.com/Yanhu007/open-skydive/actions/runs/52745243844), Intel and Windows completed G0;
[ARM](https://github.com/Yanhu007/open-skydive/actions/runs/52745243844/job/163248246739) and its
[capacity-only retry](https://github.com/Yanhu007/open-skydive/actions/runs/52745243844/job/163259137750)
acquired no runner. Locally, three timed gesture tests failed across runs in a
directory with over 458,000 entries. The identical test executable passed
all three together from a small directory. A separate semantic-input
timeout coincided with macOS Secure Input active on recheck. Neither
observation establishes every timeout's cause. The final workspace run
used an isolated `CARGO_TARGET_DIR` and unchanged protections and deadlines.

### 2. Re-establish baselines

- [x] **C2.1 Development baseline (`c9a640f`).** Freeze three release builds, instant router only, all 128 old inputs and six arm orders. Initial images matched on all 384 starts. The full and reduced builds retained identical outcomes including the same 23 misses. Keep [continuous capture](../research/miniskydive-realtime-comparison.md#continuous-capture-and-direct-read-priority) and the 118 tracking controls separate.
- [x] **C2.2 Local decomposition (`c9a640f`).** Measure screenshot delivery, bridge, decode and gaps separately. Replay masking and encoding off the task clock. Verified completion failed in all four families, even without inference.
- [x] **C2.3a Access on the frozen pair.** [Separate signed copies](../../README.md#reuse-keychain-access-in-local-macos-experiments) of `259d2d9` and `c9a640f` passed silent checks in fresh processes before and after the first report. Each required its own approval. Matching local signatures alone did not transfer access. Do not replace these copies or infer access for a rebuild.
- [ ] **C2.3b Live comparison: [baseline safety stop](../research/miniskydive-realtime-comparison.md#live-cleanup-comparison-and-keychain-access).** The first `259d2d9` report passed 38/72 with two extra clicks. Stopped at the first observable boundary; 456 starts remain unrun. There is no live result for `c9a640f` and no paired verdict. Preserve the failed baseline; do not rerun the same plan or substitute another executable.
- [x] **C2.3c [Repeat controls](../research/miniskydive-realtime-comparison.md#repeat-intent-and-local-feedback).** Separate scripted panels on four existing layouts: changing position within one button escaped exact confirmation. A trusted button sequence retained the requested order and count. Neither a changed pixel nor an approval alone proved success.

### 3. Test feasibility before expanding scope

- [x] **C3.0 Stop the capture-only hypothesis (`c9a640f`).** A memory source with 120 Hz synthetic wakes still returned intermediate pixels on 32/32 delayed inputs. The unchanged 50 ms minimum exceeds three recomputed family budgets. No native listener or capture rollout.
- [x] **C3.1 Bounded lab prototype (`c9a640f`, patch SHA-256 prefix `ec4f4379ccdf`).** Two [transaction receipt replays](../research/miniskydive-realtime-comparison.md#application-commits-and-retained-outcomes) completed 384/384 starts each. Verified outcomes per 128 starts (A, B): probe 125, 123; reduced core 103, 108; pinned `main` 96, 95. B retained the 356-start prefix including the Secure Input failure. Only the remaining 28 ran in a new process.
- [x] **C3.2 Decision: stop.** Neither window met both speed gates against `main`. Of 232 separate browser controls, 160 ran on the probe and 72 on the core. The probe reported completion on all eight wrong writes and all eight later reversals. Reading the value at return caught only the first kind of error. Keep calibration, the 512 storage-only cases and 32 cancellation checks separate. Do not change defaults or shorten timers.

**Next:** require a trusted source of recipient and repeat intent before
testing a broader policy. Keep ordinary clicks, intentional repeats,
neighboring controls, replacement and cancellation as separate controls.
Do not widen a distance threshold. Keep the independent holdout unused.
Reopen C3 only for a mechanism that can verify the intended content and
the end of application work within the measured latency budgets.

### 4. Independent acceptance

- [ ] **C4.1** Freeze unseen applications and layouts. Move every tuning sample to regression only. Keep Arena external; never branch on task IDs, layouts, labels, seeds, known delays or oracle data. Run [paired phase comparisons](evaluation-and-benchmarks.md#automatic-desktop-verdict) with at least 20 joint successes per timed cohort.
- [ ] **C4.2** Require zero wrong, duplicate, stale, unauthorized or post-cancellation input; no first-pass loss per family and platform; at least 20% lower P50 for **both** first correct input and verified completion versus pinned `main`; neither P95 higher; no extra requests, images or known charges per success including failures.
- [ ] **C4.3 Release only.** Complete recorded WAA 15/15 and desktop checks on macOS and Windows, physical takeover under 5 ms, real speech and attributable cost per success. Missing evidence here is deferred for the phase only. Known failures still veto it. Run the full promotion verdict before changing defaults; require human review.

---

## Completed Baseline (Stages 0–4)

### Stage 0 — Research, Architecture & Workspace Charter (`9621afe`, `f40260c`)
- [x] **0.1 Upstream Research**: Completed [openai-skydive-investigation.md](../research/openai-skydive-investigation.md).
- [x] **0.2 System Architecture**: Completed [architecture.md](./architecture.md) (latency budget, dual-plane topology, `SkyLink v1` vs. WebRTC, 5 core engines, multi-DPI coordinate contract).
- [x] **0.3 Protocol & Multi-Host Spec**: Completed [protocol-and-host-integration.md](./protocol-and-host-integration.md) (21-command streaming DSL, 8-byte binary mux framing, `ServerEvent`/`ClientEvent`, 5 MCP tools, Host RPC).
- [x] **0.4 Roadmap & Engineering Charter**: Completed [implementation-roadmap.md](./implementation-roadmap.md), [CLAUDE.md](../../CLAUDE.md), and [README.md](../../README.md).
- [x] **0.5 Cargo Workspace Scaffold**: Configured root `Cargo.toml`, `clippy.toml`, `rustfmt.toml`, and 8 crate stubs.

### Stage 0.5 — MVP Core Crates & CLI Entrypoints (`b10043e`, `131e964`)
- [x] **`skydive-proto`**: 21-command streaming action/annotation DSL parser/formatter + incremental `DslLineStream`, `SkyLink v1` 8-byte binary envelope + media payload codecs, `ServerEvent`/`ClientEvent`, `HostRpc` (with `[REDACTED]` token `Debug`), and `proptest` round-trip tests.
- [x] **`skydive-transport`**: Backpressure-safe `LatestFrameSlot`, ordered lossless control channels, generation-checked `SharedFrameRing`, and async `StreamMux`.
- [x] **`skydive-guardian`**: `< 2 ms` synchronous Tier-1 policy engine (protected-app denylist, password-field blocker, destructive command rules, external/irreversible UI confirmation) and `GuardianEngine` (`once`/`session` grants + `revoke_all`).
- [x] **`skydive-platform` (core)**: 64-bit `SyntheticEventTag` + `YieldDetector` (`< 5 ms` human yield & `1000 ms` double-`Esc`), multi-monitor/high-DPI `CoordinateMapper` + `< 1 ms` `magnetic_snap_logical`, `16x16` `SettlementDetector`, Win32 `SendInput` + `KEYEVENTF_UNICODE` CJK/Emoji injection + `WDA_EXCLUDEFROMCAPTURE`.
- [x] **`skydive-copilot`**: Request-scoped `TokenProvider`, append-only `ConversationPrefix` (historical image eviction, 3-image tail temporal vision bundle, adaptive `reasoning.effort`), incremental SSE parser, and warm HTTP/2 `/responses` client (`Copilot-Vision-Request: true`).
- [x] **`skydive-server`**: `SessionActor` (line-streamed dispatch, mid-flight `steer` cancellation, `nack -> inspect` escalation, approval suspend/resume), Axum `/healthz` + `/v1/skylink` WebSocket router, and standalone binary.
- [x] **`skydive-mcp`**: JSON-RPC 2.0 dispatcher for all 5 MCP tools, `<= 480x300` PiP frame validation, and standalone `stdio` binary.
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

## Completed Phase 1 (MVP) & Realtime Upgrades (Stages 5–9.5)

### Stage 5 — Multi-Step Client Execution Loop (`ClientExecutor`)
> Connect `capture -> SessionActor -> line-streamed execution -> speculative guards/yield -> adaptive settlement -> results -> next turn -> done`.

- [x] **5.1 Core Client Executor**
  - [x] Consume `ServerEvent::ComputerCommands` (`begin` / `delta` / `ready` / `cancelled`).
  - [x] Map normalized `[0, 1000]` / `LogicalPx` coordinates through `CoordinateMapper`.
  - [x] Apply `< 1 ms` AX/UIA magnetic click snapping (`element_at_point` + `magnetic_snap_logical`) prior to `click`.
  - [x] Execute `move`, `click`, cancellable `drag`, `scroll`, `text`, `press`, `hotkey`, `release` and `sleep`.
  - [x] Support [batch-scoped `hold` and `release`](protocol-and-host-integration.md#11-pointer-keyboard-native-os-fast-path--control-grammar) with tagged key-down, bounded waits, interruption cleanup and rejection of split keyboard chords.
  - [x] Respond to `CommandBody::Inspect` with `ClientEvent::ComputerInspectResult` + `2x` cursor crop.
  - [x] Flush a final verification frame and terminate cleanly upon `CommandBody::Done`.
- [x] **5.2 Guarded Speculative Micro-Batches & Fast `nack`**
  - [x] Check `(active_window_pid == expected_pid) && (dirty_ratio < 0.35) && (!modal_detected)` before each sub-step.
  - [x] Abort remaining queued commands immediately on invariant violation or human takeover and emit `ClientEvent::ComputerInputNack`.
  - [x] Guarantee `InputInjector::release_all()` on session stop, error, or double-`Esc`.
- [x] **5.3 Mid-Stream Interruption Watermark Resume**
  - [x] On unexpected upstream `/responses` SSE disconnect mid-batch, report exact executed command watermark via `ClientEvent::ComputerCommandResults` so the server resumes without duplicate clicks.
- [x] **5.4 Adaptive Visual Settlement Wait**
  - [x] Run `SettlementDetector::reset_wait()` after each batch (initial wait up to `120 ms`, settle after 2 consecutive frames with `<= 1` dirty tile, hard cap `1,500 ms`).
  - [x] Expose an early wakeup handle for host focus or value-change events. Native AX/UIA listeners are not connected.
  - [x] Emit `ClientEvent::ComputerCommandResults { batch_seq, settled_in_ms, results }` and push the next observation frame.
- [x] **5.5 Multi-Step `SidecarMcpBackend::run_task`**
  - [x] Drive the full multi-step loop until `done` / `needs_confirmation` / `paused_by_user` / `max_steps` and return 1 bounded final verification WebP image.
- [x] **5.6 End-to-End Executor Tests**
  - [x] Multi-step `move -> click -> text -> done` loop test.
  - [x] Mid-batch window change / modal transition triggering `nack -> inspect -> reasoning.effort` escalation.
  - [x] Physical yield pause and double-`Esc` forced `release_all` test.

### Stage 6 — Windows High-Performance Perception (`30 fps Ring` & `IUIAutomation`)
> Reduce capture acquisition to `0–4 ms` and unlock semantic hit-testing across modern Chromium/Electron/Office apps.

- [x] **6.1 Persistent 30 fps GPU Capture Ring** (`crates/skydive-platform/src/capture_ring.rs`, `windows_capture.rs`)
  - [x] Run a dedicated 30 fps capture thread feeding a zero-cold-start latest-frame ring (`PersistentCaptureRing`).
  - [x] Preserve `WDA_EXCLUDEFROMCAPTURE` zero self-occlusion invariant with automatic fallback in headless/Session 0 environments.
  - [x] Integrate `16x16` dirty-tile hashing, fast downscale, and `256x256` HiDPI `2x` cursor crop.
- [x] **6.2 Semantic Accessibility Layer** (`crates/skydive-platform/src/windows_accessibility.rs`)
  - [x] Extract control role, name, bounding rect, enabled state, and password detection (`ES_PASSWORD` / password class).
  - [x] Traverse bounded interactive control trees for `inspect_frontmost` and support AX early settlement wakeup in `ClientExecutor`.
- [x] **6.3 Atomic Clipboard Fallback for Text Injection** (`crates/skydive-platform/src/windows_clipboard.rs`)
  - [x] Provide an atomic clipboard fallback (`save prior clipboard -> write text -> paste -> instant restore`) for controls that ignore `KEYEVENTF_UNICODE`.
- [x] **6.4 Live Display Reconfiguration Support** (`crates/skydive-platform/src/coordinates.rs`)
  - [x] Implement thread-safe `LiveCoordinateMapper` for atomic topology refresh on monitor attach/detach or DPI changes.

### Stage 7 — MCP Streamable HTTP, Host RPC IPC, Remote WS Client & Tier-2 Guardian
> Complete all host integration transports, remote deployment mode, and two-tier safety stack.

- [x] **7.1 MCP Streamable HTTP Router** (`crates/skydive-mcp/src/http.rs`)
  - [x] Expose `POST /mcp` Axum router (`build_mcp_http_router`) for Codex CLI, Claude Desktop / Claude Code, and DeepSeek Harness daemon attachment.
- [x] **7.2 Bidirectional `HostRpc` Local IPC** (`crates/skydive-mcp/src/host_rpc_bridge.rs`)
  - [x] Implement bidirectional JSON-RPC framing (`HostRpcIpc`) over local IPC streams (`NamedPipe` / `UnixStream`).
  - [x] Enforce bounded `host.activity_frame` thumbnails (`<= 480x300` WebP, throttled to `<= 2 fps` via `PipFrameThrottler`).
- [x] **7.3 Remote Mode Client WebSocket Transport** (`crates/skydive-transport/src/ws_client.rs`)
  - [x] Implement `connect_remote_skylink` returning a standard `ClientTransport` bridged to remote `skydive-server /v1/skylink`.
- [x] **7.4 Tier-2 `Guardian` & First-Time App Approval** (`crates/skydive-guardian/src/tier2.rs`, `approval.rs`)
  - [x] Add async `Tier2SafetyClassifier` trait + `HeuristicTier2Classifier` and configurable first-time target app approval gate (`ApprovalScope::Session`).
- [x] **7.5 Periodic KV-Cache Compaction** (`crates/skydive-copilot/src/kv_cache.rs`)
  - [x] Implement deterministic `compact_if_due()` every `K = 24` turns while preserving immutable system/goal header and recent items.

### Stage 8 — Tauri v2 Dual-Window Desktop Runtime (`apps/skydive-desktop`)
> Deliver a runnable desktop shell with global hotkey, non-activating HUD, and 60/120 fps click-through overlay.

- [x] **8.1 Window Styles & Physical Input Wiring** (`apps/skydive-desktop/src-tauri/src/`)
  - [x] Expose `configure_hud_window` (`WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` + `WDA_EXCLUDEFROMCAPTURE`) and `configure_overlay_window` (`WS_EX_TRANSPARENT | WS_EX_LAYERED` + `WDA_EXCLUDEFROMCAPTURE`).
  - [x] Route `YieldAction` (`PauseForHuman` / `AbortDoubleEsc`) through `DesktopSessionController::handle_yield_action`.
- [x] **8.2 Frontend HUD & Overlay UX** (`apps/skydive-desktop/src/`)
  - [x] Wire HUD controls (`submit_instruction`, `set_cursor_speed`, `pause_session`, `resume_session`, `stop_session`) and dynamic spring stiffness per `CursorSpeed`.
  - [x] Display `Paused — move finished to resume` pill on physical human yield.
  - [x] Implement near-target interactive `GuardianCard` (`Approve Once` / `Session` / `Cancel`) and per-annotation `dismissAnnotation(id)` support.
- [x] **8.3 Standalone Device Code Login UX**
  - [x] Present GitHub Device Code `user_code` and one-click `verification_uri` launch banner in HUD (`DeviceCodePrompt`).
  - [x] Reuse an explicitly approved [standalone login](../../README.md#standalone-copilot-sign-in) through macOS Keychain or Windows Credential Manager. Refresh API leases in memory, refuse endpoint overrides without explicit credentials and support local logout.

### Stage 9 — `skydive-lab` Acceptance Benchmarks, macOS Native Backend & Community Eval Suites (`79c6550` .. `4992e12`)
> Pass all six objective acceptance criteria, deliver real-device macOS native support, and establish Windows / macOS / Linux (`OSWorld-Verified`) baselines.

- [x] **9.1 `skydive-lab` Automated Acceptance Suite (All 6 Criteria + Remote WS E2E)** (`79c6550`)
  - [x] **Benchmark 1 (Multi-DPI Grid Hit Accuracy)**: `100%` hit rate (`64/64`) on `8x8 px` targets across `100%`, `125%`, `150%`, `200%` scaling & secondary monitors.
  - [x] **Benchmark 2 (Zero Self-Occlusion)**: `0` overlay pixels present in captured frame (`WDA_EXCLUDEFROMCAPTURE` on Windows; `NSWindowSharingNone` + excluded `CGWindowID` filtering on macOS).
  - [x] **Benchmark 3 (Zero Focus-Steal Under Active Steering)**: `100%` of continuous steering keystrokes land in HUD input while 20 target clicks dispatch.
  - [x] **Benchmark 4 (CJK & Emoji Instant Injection)**: `500+`-char mixed Chinese/English/Emoji/code string encoded in `< 15 ms` with `100%` byte match.
  - [x] **Benchmark 5 (Human Priority Yield & Double-`Esc`)**: Untagged physical input halts pending batch in `< 5 ms`; double-`Esc` aborts and calls `release_all()`.
  - [x] **Benchmark 6 (Local Sidecar TTFA Overhead & Remote `/v1/skylink` WS E2E)**: Verified sub-millisecond local Sidecar overhead and live WebSocket binary mux handshake.
- [x] **9.2 macOS Native Backend (Core Implementation & Live Real-Device Verification)** (`efaa025` #1, `a111dd5` #3, `b942cef` #4, `a956493` #5)
  - [x] `CoreGraphics` display topology (`CGGetActiveDisplayList` + Retina scale) and excluded-window capture (`CGWindowListCreateImageFromArray` + `NSWindowSharingNone`) (`crates/skydive-platform/src/macos_capture.rs`).
  - [x] Magic-tagged `CGEvent` input injection (`CGEventSourceUserData`) with 20-unit UTF-16 `CGEventKeyboardSetUnicodeString` CJK/Emoji chunking & stale-modifier clearing (`crates/skydive-platform/src/macos.rs`).
  - [x] `AXUIElementCopyElementAtPosition` `< 1 ms` magnetic snap, `AXSecureTextField` detection, and bounded BFS `inspect_frontmost` (`crates/skydive-platform/src/macos_accessibility.rs`).
  - [x] `NSApplicationActivationPolicyAccessory` (zero menu-bar theft), non-activating HUD pill + live click-through virtual cursor overlay, and `CGEventTap` `< 5 ms` physical yield + double-`Esc` (`crates/skydive-platform/src/macos_hook.rs`).
  - [x] Passed all 6 macOS system benchmarks, 15/15 live WAA tasks, 5/5 pure-GUI & active-IME tasks, and 47/50 (`94.0% Acc@1`) live `ScreenSpot-Pro` samples. *(Remaining upgrade from `CoreGraphics` polling to 30 fps `ScreenCaptureKit` `SCStream` + `CGDisplayRegisterReconfigurationCallback` is tracked in Stage 10.5.)*
- [x] **9.3 Community Evaluators, Auditability & OSWorld Adapter** (`54c014e` .. `4992e12`, PRs #6–#9)
  - [x] `eval-grounding` (`ScreenSpot-Pro` / `OSWorld-G` with misses analysis), `eval-safety` (14 RedTeamCUA-style cases, `0.0% ASR` / `0.0%` benign refusal), and `eval-waa` (15 Windows deterministic tasks + `--suite macos-gui` 5 pure-GUI tasks).
  - [x] Sanitized local JSONL `SessionTraceLogger` + automated `TraceAuditReport` (`oob=0`, `errors=0`, `leaks=0`) + pure-Rust `--record-video` / `--record-on-failure` self-contained `replay.html`.
  - [x] Universal Python `OpenSkydiveOSWorldAgent` (`benchmarks/osworld_adapter/`) with Linux system prompt, OOB coordinate recovery, multiline text splitting, unified `max_steps = 30`, and recorded 39-task `OSWorld-Verified` baseline (`56.37%` overall / `81.8%` single-app).

### Stage 9.5 — Realtime `ws:/responses`, DXGI+D3D11 Capture, Overlay Daemon & Fast-Loop Optimizations (`439b095`, PR #10)
> Completed end-to-end latency and live host-overlay upgrades across `skydive-copilot`, `skydive-platform`, `skydive-proto`, `skydive-server`, `skydive-mcp`, and `skydive-desktop`.

- [x] **9.5.1 Persistent `ws:/responses` Transport & Copilot Headers** (`crates/skydive-copilot/src/client.rs`, `kv_cache.rs`, `auth.rs`)
  - [x] Default persistent **`wss://.../responses`** transport (`response.create` wire framing; `SKYDIVE_TRANSPORT=http` opt-out) with transparent fallback to warm HTTP/2 POST SSE if WS connect/send fails before the first emitted command.
  - [x] Added required Copilot headers (`Editor-Version`, `Copilot-Integration-Id`, `Copilot-Vision-Request`), stable `prompt_cache_key: "open-skydive-v1"`, `reasoning.effort = "none"` lowest-TTFT tier, and `SKYDIVE_MODEL` override (default `gpt-6.1-terra`).
- [x] **9.5.2 Windows `DXGI Desktop Duplication + D3D11` GPU Capture** (`crates/skydive-platform/src/windows_dxgi.rs`)
  - [x] Hardware GPU desktop capture via `IDXGIOutputDuplication` + staging `ID3D11Texture2D` wired into 30 fps `PersistentCaptureRing`.
  - [x] Automatic `LastPresentTime`/black-frame/`DXGI_ERROR_ACCESS_LOST` fallback to `Win32DesktopCapture` (GDI).
- [x] **9.5.3 Native Fast-Path DSL Primitives & Low-Latency Observation Pipeline** (`crates/skydive-proto/src/dsl.rs`, `skydive-platform/src/executor.rs`, `capture.rs`, `skydive-server/src/session.rs`)
  - [x] Expanded DSL from 21 to **25 commands** adding `open_app`, `focus_app` (Z-order promotion), `open_uri` (native `ShellExecuteW` without keystroke leakage + auto-attached UIA snapshot), and `verify_uia` (fast `< 5 ms` single-turn verification macro).
  - [x] Implemented zero-WebP RGBA settlement diff (`diff_rgba_frame`), `1280px` default frame width, optional single-image routine turns, Turn 0 `[Desktop state]` visible-window injection, and below-the-fold UIA `Text` node collection.
  - [x] Hardened loop reliability: `goal_completed` deadlock fix on `nack`/command errors, stale server-event drain before new goals, empty-turn retry with effort escalation, same-turn `inspect` deduplication, auto-centering cursor before `scroll`, and post-injection cursor rebound filtering in `WH_MOUSE_LL`.
- [x] **9.5.4 Live Overlay Daemon UDP Bridge & MCP Host Streaming** (`apps/skydive-desktop/src-tauri/src/main.rs`, `crates/skydive-mcp/src/main.rs`, `sidecar_backend.rs`)
  - [x] Added `skydive-desktop --overlay-daemon` UDP bridge (`127.0.0.1:19425`, auto-spawned by `skydive-mcp`, opt-out via `SKYDIVE_NO_OVERLAY=1`, auto-hides after 15 s idle).
  - [x] Streamed dirty-frame-deduplicated `<= 480x300 / <= 2 fps` `notifications/skydive/activity_frame` PiP frames and `notifications/skydive/overlay_command` notifications over MCP `stdio`.
  - [x] Added `host/update_auth` JSON-RPC method for live Copilot token lease rotation without restarting pooled MCP processes, plus pooled `human_interrupted` flag reset per task.

---

## Next Phase — High-Value Reliability, Multi-Display & Cooperative UX Hardening (Stage 10)
> Incorporates high-leverage architectural patterns from comparative Skydive analysis (multi-display safety, proactive AX/diff, real-desktop input guards, 12-stage timing telemetry) plus remaining Phase-1 platform polish.

### Stage 10 — Multi-Display Fence, Proactive AX/Diff, Input Guards & Telemetry
- [x] **10.1 Multi-Display Composition & Frame-Generation Fence (`MultiDisplayComposition` + `DisplayFrameFence`)**
  - [x] Compose the active pointer display at full resolution alongside secondary displays rendered as a compact side thumbnail strip inside one WebP observation frame (clicking a thumbnail switches active `display_id`) (`crates/skydive-platform/src/capture.rs`).
  - [x] Add monotonic `frame_generation: u64` to `ScreenFramePayload` (`skydive-proto::frame` with backward-compatible `FrameFlags::HAS_FRAME_GENERATION`) and `CommandUpdate` (`skydive-proto::events`, echoed by `SessionActor`).
  - [x] Enforce local `DisplayFrameFence` inside `ClientExecutor` so commands carrying a stale `frame_generation` are rejected pre-injection with `ClientEvent::ComputerInputNack { reason: NackReason::StaleFrame }` (`crates/skydive-platform/src/coordinates.rs`, `executor.rs`).
- [x] **10.2 Proactive Electron/Chromium AX Activation, 9-Pass Compaction & Incremental Diffs (`AXEnablementAssertion`)**
  - [x] On macOS (`crates/skydive-platform/src/macos_accessibility.rs`), set `AXManualAccessibility` / `AXEnhancedUserInterface` on target Electron/Chromium apps (`VS Code`, `Chrome`, `Slack`, etc.) prior to `inspect` so lazy AX trees are exposed.
  - [x] Implement shared cross-platform 9-pass AX/UIA compaction pipeline (`crates/skydive-proto/src/ax_compactor.rs`: prune invisible/offscreen, flatten redundant layout containers, normalize roles, associate labels with controls, compact links to Markdown, deduplicate, deterministic order).
  - [x] Compute incremental AX/UIA diffs (`AxDiffTracker` wired into `SessionActor`) against the previous turn snapshot to cut prompt token overhead while keeping KV-cache stability.
- [x] **10.3 Real-Desktop OS Input Guards & Lightweight `ClickPacing`**
  - [x] Add macOS system-level `IsSecureEventInputEnabled()` check (`SecureInputFocus`) alongside existing `AXSecureTextField` / UIA `IsPassword` / `ES_PASSWORD` checks (`crates/skydive-platform/src/input_guards.rs`, `traits.rs`, `executor.rs`).
  - [x] Add macOS RAII `PeriodSubstitutionGuard` (suspends/restores `NSAutomaticPeriod/Quote/DashSubstitutionEnabled` during synthetic text entry) and verify Windows IME/auto-correction preservation (`crates/skydive-platform/src/input_guards.rs`, `macos.rs`).
  - [x] Implement lightweight **`ClickPacing`** near-cursor countdown ring/pill for medium-risk actions (cancels immediately on physical pointer motion or `Esc`), complementing full `GuardianCard` approval cards (`crates/skydive-guardian/src/policy.rs`, `crates/skydive-platform/src/executor.rs`, `apps/skydive-desktop/src/overlay.js`).
- [x] **10.4 12-Stage End-to-End Latency Telemetry (`AVASTiming`-style) & `ws:/responses` Pre-Warming**
  - [x] Extend `ServerEvent::TelemetryFrame` and JSONL traces with 12-stage `StageTimings` anchored to `capture_ntp_ms` (`capture` -> `encode` -> `queue` -> `transport_connect` -> `send_to_first_token` -> `between_tokens` -> `line_ready` -> `capture_to_ready` -> `wait_to_inject` -> `exec` -> `settle`) (`crates/skydive-proto/src/events.rs`, `skydive-copilot/src/client.rs`, `skydive-server/src/session.rs`, `skydive-platform/src/trace_log.rs`, `executor.rs`).
  - [x] Add eager `ws:/responses` connection pre-warming (`prewarm_ws`) and idle WebSocket keepalive (`keepalive_ping` / `spawn_ws_keepalive`) with fast single-retry WS reconnect + zero-command HTTP/2 fallback on server-side expiration (`crates/skydive-copilot/src/client.rs`, `crates/skydive-mcp/src/main.rs`).
- [x] **10.5 Remaining Platform & Shell Upgrades**
  - [x] Wire macOS 30 fps `PersistentCaptureRing` + `is_screencapturekit_available()` + `MacOsDisplayReconfigurationMonitor` (`CGDisplayRegisterReconfigurationCallback` updating `LiveCoordinateMapper` + `DisplayFrameFence`) (`crates/skydive-platform/src/macos_capture.rs`, `crates/skydive-mcp/src/main.rs`). *(Real-Mac hardware `SCStream` delegate verification remains tracked under macOS CI/device testing.)*
  - [x] Add Windows per-window `PrintWindow(PW_RENDERFULLCONTENT)` fallback (`capture_window_rgba`) alongside `DXGI+D3D11`, plus cross-process OS shared-memory frame ring (`OsSharedFrameRing` using `CreateFileMappingW` on Windows / `mmap` on Unix) (`crates/skydive-platform/src/windows_dxgi.rs`, `crates/skydive-transport/src/shm.rs`).
  - [x] Wire global hotkey (`Ctrl/Opt + Space`) with clean unregister/restore on exit (`GlobalHotkeyGuard` in `skydive-platform/src/hotkey.rs` + `skydive-desktop`), and implement `skydive-mcp --connect-or-spawn-daemon` lifecycle management (`crates/skydive-mcp/src/main.rs`).
  - [x] Wire background-first semantic dispatch (`background_first_dispatch` in `ClientExecutor`): Windows UIA `InvokePattern`/`ValuePattern` and macOS `AXPress`/`AXValue`/`CGEventPostToPid` (`crates/skydive-platform/src/windows_accessibility.rs`, `macos_accessibility.rs`, `macos.rs`, `executor.rs`).

---

## Post-MVP Expansion & Production Release (Stages 11–12)

### Stage 11 — Long-Horizon VFS Memory, Visual Polish, Host Engineering, Voice & Remote Execution
- [x] **11.1 Local Encrypted SQLite VFS Task Memory & Paginated History (for L3 / OSWorld 2.0)**
  - [x] Add local SQLite storage (`PRAGMA user_version = 4`, `crates/skydive-server/src/memory_vfs.rs`) with optimistic-lock `state` (`compare_and_swap_state`), durable `pending` queue, and AES-256-GCM encrypted `files` VFS supporting `list`/`read`/`write`/`append`/`search`/`patch` on task notes (`notes.md`) and shared memory (`memory.md`, `preferences.md`).
  - [x] Support on-demand paginated history & chunked attachment (`<= 8 MiB`) retrieval (`memory.history.request` / `memory.history.page` / `memory.attachment.request` / `memory.attachment.chunk` + `AttachmentChunkAssembler`) in `skydive-proto` and `SessionActor`.
- [x] **11.2 Window-Tracked Annotations (`InkTracking`) & Guided Onboarding (`SkyPermissions`-style)**
  - [x] Anchor screen annotations (`box`, `circle`, `arrow`, `platter`, `ink`) to target window geometry (`InkTracker` + `transform_command_for_window` in `crates/skydive-platform/src/ink_tracking.rs` + `DesktopUiEvent::UpdateAnchoredAnnotations` in `overlay.js`) so overlays track window moves and resizes dynamically.
  - [x] Add OS System Settings Accessibility observer + side-docked guide arrow overlay (`detect_system_settings_page` + `build_permission_guide` in `crates/skydive-platform/src/permissions_guide.rs` + `DesktopUiEvent::PermissionGuide` in `overlay.js`) for first-time Screen Recording & Accessibility TCC onboarding.
- [x] **11.3 Host Engineering & Unified Remote Execution (`RemoteInputExecutor`)**
  - [x] Add dynamic Settings Schema discovery (`host.get_settings_schema` / `host.update_settings`, `HostSettingsStore`) and `host.update_if_idle` graceful atomic daemon upgrade gate (`IdleUpgradeGate`) (`crates/skydive-proto/src/host_rpc.rs`, `crates/skydive-mcp/src/host_rpc_bridge.rs`, `crates/skydive-mcp/src/main.rs`).
  - [x] Abstract local and remote desktop execution behind a unified `RemoteInputExecutor` implementing `InputInjector` with constant-time SHA-256 TLS certificate-fingerprint pairing (`crates/skydive-platform/src/remote_executor.rs`).
- [x] **11.4 Privacy Redaction (`SecureFieldMask`), Zero-Model `InstantRouter`, Indexed AX (`#N`), `StreamGuard` & On-Demand Tier-2 Classifier**
  - [x] Implement `SecureFieldMask` pre-encode pixel redaction of password fields (`AXSecureTextField` / UIA `IsPassword` / `ES_PASSWORD`) with fail-closed frame hold when Accessibility is unavailable or web page focus cannot be verified, plus Private Mode single-app capture isolation masking exterior pixels (`crates/skydive-platform/src/secure_mask.rs`, `executor.rs`).
  - [x] Implement `InstantRouter` (`< 25 ms` zero-model deterministic commands: `scroll`, `next/prev tab`, `zoom`, `open`, `press`, `click`, `again / a little more`, with `is_browser()` shortcut gating) routed through the existing `Guardian` gate (`crates/skydive-server/src/instant_router.rs`, `session.rs`).
  - [x] Extend DSL and `ClientExecutor` with indexed AX/UIA element commands (`click #N`, `text #N "..."`, `focus #N`) backed by Stage 10.2 compacted node handles (`#1..#N` in `format_ax_diff`) and Stage 10.5 background-first dispatch (`crates/skydive-proto/src/dsl.rs`, `ax_compactor.rs`, `crates/skydive-platform/src/executor.rs`).
  - [x] Add `StreamGuard` (`(attempt, offset)` deduplication + executed-prefix divergence halt) to prevent duplicate or half-merged actions across `ws:/responses` reconnects and HTTP/2 fallbacks (`crates/skydive-copilot/src/stream_guard.rs`).
  - [x] Implement live on-demand `Tier2SafetyClassifier` routing (`resolve_tier2_model`, `build_tier2_safety_prompt`, `parse_tier2_verdict`, `evaluate_tier2_with_timeout`) defaulting to the active provider's fast tier with `SKYDIVE_GUARDIAN_MODEL` override and fail-safe `ConfirmRequired` fallback (`crates/skydive-guardian/src/tier2.rs`).
- [x] **11.5 Multi-Provider Adapters (Global + CN Market), Dynamic Screen Throttling, Diagnostics & Offline Clock Benchmarks**
  - [x] Build zero-SDK `vendor:model` HTTP/SSE `TurnRunner` adapters alongside default `copilot:` — covering `openai:`, `openrouter:`, `anthropic:`, `gemini:`, `ollama:`, `lmstudio:`, `vllm:`, `openai-compatible:`, and China-market presets `qwen:` (DashScope), `zhipu:` (BigModel), `kimi:` (Moonshot), `minimax:`, and `deepseek:` (with `*_BASE_URL` overrides, `supports_vision` capability checks, automatic WebP -> JPEG transcode when `supports_webp == false`, and fast-loop non-thinking parameter presets) (`crates/skydive-copilot/src/providers.rs`, `crates/skydive-server/src/turn_runner.rs`).
  - [x] Add busy-screen animated-region throttling in `SettlementDetector` (`novel_dirty_tiles`, `should_suppress_busy_upload` suppressing redundant frames inside persistent animated regions with unchanged AX/UIA tree) and Target-First virtual cursor preview (`crates/skydive-platform/src/settlement.rs`, `executor.rs`).
  - [x] Add `skydive-cli doctor [--write-readiness <path>]`, secret-free `ReadinessReport` (`readiness.json`), Per-App Notes (`AppNotesStore`, `skydive-cli notes`), first-class visual `ExecutionMode::DryRun` preview mode, and macOS local self-signed identity script (`scripts/macos-local-identity.sh`) preserving TCC grants across rebuilds (`crates/skydive-platform/src/app_notes.rs`, `crates/skydive-mcp/src/bin/skydive-cli.rs`, `crates/skydive-proto/src/types.rs`).
  - [x] Add `skydive-lab bench-speed` offline 6-clock deterministic latency regression suite (`endpoint`, `feedback`, `pointer`, `action`, `answer`, `done` + `frames_to_model` under quiet & busy-screen fixtures) (`crates/skydive-lab/src/bench_speed.rs`, `main.rs`).
- [ ] **11.6 Streaming Voice Input ("Act While You Speak") & Realtime Full-Duplex Extensions**
  - [x] Add optional `partial: bool` to `ClientEvent::InputTextAppend`, `ClientEvent::VoiceBargeIn`, and `StageTimings.speech_end_to_first_action_ms` (`crates/skydive-proto/src/events.rs`, `crates/skydive-server/src/session.rs`).
  - [x] Provide local `whisper.cpp` loopback STT, ONNX model discovery and `NoiseEscapingVad` primitives (`crates/skydive-platform/src/voice.rs`).
  - [x] Bind `Cmd/Ctrl + D` when local STT is configured and provide the HUD mic toggle. The `0x05 AudioOpusFrame` codec is reserved; `supports_voice` does not advertise raw audio ingestion.
  - [x] Add `FullDuplexController` timing and crop helpers, feature-gated `webrtc-compat` packet mapping, `BackgroundSandboxPool` and `WalkthroughExporter` (`crates/skydive-server/src/duplex.rs`).
  - [x] **P0.1** Preempt in-flight turns, fence retired batches in the executor, invalidate outstanding approvals and discard interrupted Copilot connections. See [SkyLink cancellation semantics](protocol-and-host-integration.md#23-interrupting-a-turn).
  - [x] **P0.2** Connect HUD controls and Guardian decisions to the actual executor. Announce active MCP task IDs over stdio and HTTP SSE; reject overlapping tasks and stale controls.
  - [x] **P1.1** Connect opt-in native microphone capture, periodic VAD hypotheses and bounded loopback STT. Retire the current batch at onset; accept only a current final transcript.
  - [x] **P1.2** Overlap post-input observation with generation, pair scoped motion/onset previews with the current frame, recheck changed targets and suppress unconfirmed repeated activations.
  - [x] Select time-spaced thumbnails and label earlier inputs relative to the current screen without retaining images in the conversation prefix. Extra sampling between decisions is opt-in (`SKYDIVE_MOTION_SAMPLING=1` on the client).
  - [x] Support opt-in [visual controls](protocol-and-host-integration.md#visual-controls): replay the decision gap before following a target, fence stale activations, and gate a key and one dependent hold on separate observed transitions.
  - [x] Return frame-matched drag displacement, shorten unchanged repeat cue waits and require new visual evidence on recovery. [Fixed-input checks](../research/miniskydive-realtime-comparison.md#position-feedback-and-repeat-waits) separate these effects from live success.
  - [x] Test [one-step watch](protocol-and-host-integration.md#one-step-watch) after a passive wait, including an isolated socket and a per-goal deadline limit. Retired after [neither live cohort](../research/miniskydive-realtime-comparison.md#live-one-step-watch-experiments) delivered a usable command.
  - [x] Carry forward all five open outcomes in the [visual reliability plan](implementation-roadmap.md#visual-reliability-plan) using the [decision-age audit](../research/miniskydive-realtime-comparison.md#decision-age-audit).
  - [x] **P0-A implementation** Prepare local candidate paths before the tracking point arrives. Confirm the original patch and current pixels after history eviction.
  - [x] **P0-B implementation** Bound routine moving-screen decisions by the visual evidence lifetime, allow one fresh replacement and stop if that replacement also expires.
  - [x] **P0-C first pass** Trim over-age keyframes on eligible waits. Reciprocal socket prewarm was part of the retired experiment.
  - [x] **P0 measurement** Compare late first movements, official outcomes, repeated waits and inspections, local capture and paired reaction times in the [three-way live retest](../research/miniskydive-realtime-comparison.md#three-way-p0-retest).
  - [x] **P0-A/B handoff** Recheck a previously settled fixed position without extending pointer movement. On loss, preserve motion previews and reject dependent input even if a safety event discards the sample window.
  - [x] Adopt [general desktop optimization goals](implementation-roadmap.md#general-desktop-optimization-goals). Use Arena as external evidence only, not the optimization objective.
  - [x] Reject expired tracked activations and changed item context; do not transfer the pointer to a stationary lookalike. Check valid clicks and explicit recovery on an [independent list fixture](../research/miniskydive-realtime-comparison.md#same-control-different-item).
  - [x] Measure first correct input and verified completion on successful replays by scenario, profile and path. Retain failures in work per success. [Reject polling changes that buy speed with extra calls](../research/miniskydive-realtime-comparison.md#timing-proposals-rejected-on-cost).
  - [x] Add [paired desktop verdicts](evaluation-and-benchmarks.md#automatic-desktop-verdict) for frozen inputs, both user clocks, per-success work, recorded WAA and native review. [Recheck the three archived comparisons](../research/miniskydive-realtime-comparison.md#automatic-verdict-on-frozen-inputs) without promoting synthetic results.
  - [x] Separate waits ending on visual settlement from forced deadline pulls in local telemetry and matched replay. [Exercise intermediate screens](../research/miniskydive-realtime-comparison.md#intermediate-screen-study) with independent rendered layouts, a no-accessibility control and results arriving after the wait budget.
  - [x] Run the [live readiness and macOS audit](../research/miniskydive-realtime-comparison.md#live-readiness-and-macos-audit), stop native WAA on physical takeover, and reproduce cross-app text dispatch in isolation. Withhold dependent keyboard input until a new observation when pointer selection changes apps.
  - [x] [Trace post-result waits](../research/miniskydive-realtime-comparison.md#when-the-result-is-already-on-screen) against the request image rather than the final capture. Continue an edit verification on one acknowledged fresh read without reissuing the edit or synthesizing completion.
  - [x] [Freeze the current screen and compare five evidence variants](../research/miniskydive-realtime-comparison.md#which-evidence-helps-a-completion-decision). Reject the apparent gain confined to the pad layout. Distinguish dispatched from applied inputs in isolated replay.
  - [x] Distinguish retries from an explicitly authorized second click on the [trusted sequence path](protocol-and-host-integration.md#explicit-button-sequences). Exercise both intents, adjacent controls, state changes, recovery and interruption in [paired browser controls](../research/miniskydive-realtime-comparison.md#explicit-repeats-versus-retries).
  - [x] Bind explicit sequences to window and button objects, test lookalike replacements, and [isolate inspection cost](../research/miniskydive-realtime-comparison.md#button-identity-and-inspection-cost) with fixed inputs, live Terra decisions and background AppKit controls. The live work gate failed.
  - [x] Report scoped delivery progress, distinguish a temporary mismatch from a retired identity, and [test recovery without replaying delivered clicks](../research/miniskydive-realtime-comparison.md#recovery-and-late-completion). Reject the two-mismatch cutoff. Recheck an expired final decision at most once on the explicit path.
  - [x] Separate the request that produced the first correct action from earlier waits, local dispatch and verification. Interleave a repeat of the baseline on three new layouts. The live comparison failed first pass and work per success; the later expiry fix has scripted evidence only.
  - [x] [Measure request-to-ready stages](../research/miniskydive-realtime-comparison.md#first-input-request-timing) on the serving attempt, compare identical first requests over WS and SSE, and stop SSE at `response.completed`. No transport default change. The live sequence comparison failed on a pending receipt.
  - [x] Preserve a trusted button count in local Act requests and the CLI. [Recheck disputed completion](../research/miniskydive-realtime-comparison.md#button-intent-and-completion-evidence) without replay, and stop follow-up requests on takeover. The live first-pass and work gates failed.
  - [x] [Separate prewarm from prior socket use](../research/miniskydive-realtime-comparison.md#socket-history-without-desktop-input) on frozen proposals with a repeat control. Do not change transport policy on two cache-matched triples.
  - [x] Integrate independent delivery and completion checks with real-time interruption. Count review work without attributing dispatched actions to the reviewer. Preserve original references, empty settlements and selection guards.
  - [x] [Record each transport attempt](../research/miniskydive-realtime-comparison.md#socket-history-and-long-tails), retire silent streams when their receivers leave and compare socket history in two windows. The six-pair live task comparison failed first pass.
  - [x] [Audit post-delivery decisions](../research/miniskydive-realtime-comparison.md#post-delivery-evidence-and-repeated-input) against the actual runner image. Record live review roles, verdicts and held terminals; do not infer missing historical verdicts. Preserve corrections after inspection and reject stale evidence.
  - [x] [Retain the last input receipt across observation-only recovery](../research/miniskydive-realtime-comparison.md#recovery-history-and-repeat-consent) and stop empty-response retries behind approval. Test both repeat intents and preserve positive read-backs. The broader interactive policy remains opt-in.
  - [x] [Bind one-shot repeats to the approved target](../research/miniskydive-realtime-comparison.md#approval-targets-and-speech-deadlines), record actual receipt matches and distinguish the next audio onset from detection. Compare on-demand and speech-onset preparation on separate loopback timings. No live promotion.
  - [x] [Check actual browser effects](../research/miniskydive-realtime-comparison.md#browser-effects-and-delayed-decisions) on unchanged and replaced recipients. [Remove per-pixel grid division](../research/miniskydive-realtime-comparison.md#settlement-without-changing-the-samples) while preserving the original hashes, dirty grid and 25 ms gate. Do not substitute kernel timing for task timing.
  - [x] Separate [phase and promotion verdicts](evaluation-and-benchmarks.md#automatic-desktop-verdict) without deferring known failures. Recheck the five archived comparisons and the paired, independent zero-model panels.
  - [x] [Check activity and interruption at the terminal read](../research/miniskydive-realtime-comparison.md#window-activity-and-verified-completion). Retire stale terminals, fence unacknowledged repeats, and test busy, missing, idle, swapped and withdrawn states. Keep the window policy opt-in.
  - [x] [Give fresh reads priority on saturated sources](../research/miniskydive-realtime-comparison.md#continuous-capture-and-direct-read-priority), compare the real capture ring against demand reads and check immediate shutdown of the macOS input monitor. Do not extend continuous acquisition to other paths on this evidence.
  - [ ] Reduce sensor time without dropping evidence. Verify unannounced delayed effects independently. The read-back latency gate and the default-path first-pass comparison against the preceding build have not passed.
  - [ ] Distinguish extra input before a completion check from replay after `unverified`. Check explicit repeat intent and successful recovery on unfamiliar controls. Separate missed work before stop from dispatch after the fence. The two live replays did not pass.
  - [ ] Resolve ambiguous ordinary repeats without inferring permission. Verify native window activity coverage and static pending results without a signal. Measure cache-matched task latency, including timeouts and work after the first click.
  - [ ] Verify foreground AX/UIA identity and safe recovery on both platforms, including a control reattached with a new identity. Do not infer fresh authority from matching text or pixels.
  - [ ] Recheck focus changes and intended app handoffs natively after the guard. Separate model-selected waits without any challenge from repeated verification on held-out tasks.
  - [ ] **P0 acceptance** Preserve identity through dispatch, keep valid controls actionable and demonstrate recovery after a stale decision. A first on-target sample is not a correct answer.
  - [x] **P1-A execution** Guard dependent gestures at both ends, retain bounded drag measurements through combined holds, require new pixels and challenge immediate completion after manipulation.
  - [x] **P1-A correction** Preserve a disjoint second stroke only after checking the whole path on a fresh post-release screen. Keep the [blanket-boundary regression](../research/miniskydive-realtime-comparison.md#gesture-checkpoint-retest) separate from the corrected build.
  - [x] Compare the [corrected build against `main`](../research/miniskydive-realtime-comparison.md#final-matched-text-comparison) in a new window, including both unapproved baseline stops and a paired sensitivity check.
  - [x] **P1-A feedback** Refine small handle movements independently of the destination, detect repeated per-axis shortfalls and request fresh verification before premature activation. Separate the [fixed controls](../research/miniskydive-realtime-comparison.md#fixed-action-controls) from the [33-trial live comparison](../research/miniskydive-realtime-comparison.md#live-handoff-comparison).
  - [ ] **P0-B/C recovery** Identify why moving-surface drags return to observation without input and reproduce the A2 pass-rate loss without weakening the target check.
  - [ ] **P1-A acceptance** Verify alignment through final placement, including loss and reacquisition, against the application's own outcome.
  - [ ] **P1-B** Demonstrate nonblocking observation with primary-only input authority and a measurable correct-completion benefit.
  - [ ] Demonstrate [matched generalization, latency and cost](evaluation-and-benchmarks.md#general-desktop-comparisons) before changing defaults. The [paired experiment](../research/miniskydive-realtime-comparison.md#visual-control-experiment) improved correct answers per minute, not verified completion speed.
  - [x] **P2** Implement six matched profiles, timed reference and recorded PCM tracks, and separate cold, warm and zero-model results. [Offline measurements](../research/miniskydive-realtime-comparison.md#matched-replay-in-open-skydive) do not justify changing the production defaults.
  - [x] Compare [live text instructions on Skydive-Arena](../research/miniskydive-realtime-comparison.md#text-instruction-trials-on-skydive-arena) against `main`, separating official success from time to a results screen.
  - [ ] **Release evidence**: Repeat with a live model and actual local speech recognition, then verify microphone, capture exclusion, focus, human takeover and recorded GUI tasks on macOS and Windows. See [acceptance criteria](implementation-roadmap.md#realtime-control-plan).

### Stage 12 — CI/CD, Security Audit, Signed Installers & Ecosystem Distribution
- [ ] **12.1 Cross-Platform GitHub Actions CI**
  - [x] Add the [read-only PR matrix](../../.github/workflows/desktop-g0.yml) running `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `skydive-lab` latency regression gates, Guardian and both offline replays.
  - [ ] Confirm all three scheduled jobs on the same revision. Keep capacity failures separate from test failures; the first two `macos-latest` jobs could not acquire ARM runners.
- [ ] **12.2 Security & Clean-Room Compliance Audit**
  - [ ] End-to-end credential-hygiene audit verifying zero OAuth/Copilot tokens in logs, telemetry, MCP outputs, or disk files.
  - [ ] Verify clean-room open-source license compliance (`cargo-deny`), minimal OS permission prompts, and strict exclusion of closed-source anti-patterns (no private-SPI SipHash `SoftLink`, no compile-time log hash obfuscation, no macOS 26-only lock-in).
- [ ] **12.3 Signed Release Artifacts**
  - [ ] Windows: signed Tauri v2 MSI/NSIS installer + standalone `skydive-mcp.exe` and `skydive-server.exe`.
  - [ ] macOS: Universal (`arm64` + `x86_64`) `.dmg` with Apple Developer ID signing and Notarization.
- [ ] **12.4 Multi-Host Integration Guides**
  - [ ] Publish verified setup guides and templates for **Codex CLI**, **Claude Desktop / Claude Code**, **DeepSeek Harness**, and custom **Host RPC** integrations.
