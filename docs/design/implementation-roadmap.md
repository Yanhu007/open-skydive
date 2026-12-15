# Workspace Layout, Implementation Roadmap & Validation Lab

<!-- Last verified: 2026-12-15 -->

## 1. Cargo Workspace & Application Layout

```text
open-skydive/
├── Cargo.toml                      # Workspace root (shared lints, release LTO, tokio/serde/tracing versions)
├── crates/
│   ├── skydive-proto/              # Zero-IO wire types, streaming single-line DSL parser, Host RPC schemas
│   ├── skydive-transport/          # RealtimeTransport: local UDS/NamedPipe+mmap & remote HTTP/2 WS binary mux
│   ├── skydive-platform/           # OS abstraction traits + perceptual 16x16 settlement + DPI mapper
│   │   ├── src/macos/              # ScreenCaptureKit+IOSurface, CGEvent+UserData tag, AXUIElement, NSPanel
│   │   └── src/windows/            # WGC/DXGI+D3D11, WDA_EXCLUDEFROMCAPTURE, SendInput+dwExtraInfo, UIA
│   ├── skydive-guardian/           # Tier-1 (<2ms deterministic probe) & Tier-2 (Terra safety check + approvals)
│   ├── skydive-copilot/            # GitHub OAuth / Host token provider, warm HTTP/2 /responses SSE, KV-cache
│   ├── skydive-server/             # Axum + Tokio orchestrator (embedded Sidecar or standalone remote server)
│   ├── skydive-mcp/                # MCP Server (stdio + Streamable HTTP) & Host RPC bridge
│   └── skydive-lab/                # Cross-platform deterministic GUI target app + automated TTFA/DPI benchmarks
├── apps/
│   └── skydive-desktop/            # Tauri v2 shell: non-activating top HUD pill + 60/120fps click-through overlay
└── docs/
    ├── research/
    │   └── openai-skydive-investigation.md
    └── design/
        ├── architecture.md
        ├── protocol-and-host-integration.md
        └── implementation-roadmap.md
```

---

## 2. Parallelizable Module Dependency Graph

Once Milestone 1 (`skydive-proto` + workspace scaffold) lands, four major tracks can execute in parallel across engineers or sub-agents:

```text
                      +-----------------------+
                      | 1. init-rust-workspace|
                      |    (skydive-proto)    |
                      +-----------+-----------+
                                  |
        +-------------------------+-------------------------+-----------------------+
        |                         |                         |                       |
        v                         v                         v                       v
+-------+---------------+ +-------+---------------+ +-------+-------------+ +-------+-------------+
| 2. skydive-transport  | | 4. skydive-platform   | | 5. skydive-platform | | 6. skydive-guardian |
|    (mmap + WS mux)    | |    (Windows backend)  | |    (macOS backend)  | |    (Tier-1 + Tier-2)|
+-------+---------------+ +-----------+-----------+ +-----------+---------+ +----------+----------+
        |                             |                         |                      |
        +--------------+              +------------+------------+                      |
        |              |                           |                                   |
        v              v                           v                                   |
+-------+------+ +-----+-----------------+ +-------+---------------+                   |
| 3. copilot + | | 8. skydive-mcp &      | | 7. skydive-desktop    |                   |
|    server    | |    host-rpc SDK       | |    (Tauri HUD+Overlay)|                   |
+-------+------+ +-----------+-----------+ +-----------+-----------+                   |
        |                    |                         |                               |
        +--------------------+-------------------------+-------------------------------+
                                                       |
                                                       v
                                        +--------------+--------------+
                                        | 9. skydive-lab & benchmarks |
                                        |    (End-to-end acceptance)  |
                                        +-----------------------------+
```

---

## 3. Phased Delivery Plan

### Phase 1 (MVP — Visual + Streaming Actions + GPU Overlay + Mid-Flight Text Steer + Multi-Host MCP)

1. **`init-rust-workspace` (`skydive-proto`)**:
   - Workspace `Cargo.toml`, strict `clippy` / `rustfmt` configuration, GitHub Actions local-ready scripts.
   - Streaming single-line DSL parser (`move`, `click`, `drag`, `scroll`, `text`, `press`, `hotkey`, `hold`, `release`, `sleep`, `inspect`, `confirm`, `done`, `label`, `box`, `circle`, `line`, `arrow`, `platter`, `ink`, `clear`), binary envelope codec, and `ServerEvent` / `ClientEvent` / `HostRpc` schemas with property-based round-trip tests.
2. **`build-skylink-transport` (`skydive-transport`)**:
   - `RealtimeTransport` trait with backpressure-safe newest-frame replacement (dropping stale unconsumed frames rather than building a latency queue) while guaranteeing ordered lossless delivery for `ControlJson` events.
   - Local Sidecar IPC (`NamedPipe` on Windows, `UnixStream` on macOS + shared-memory frame slots) and remote HTTP/2 WebSocket binary multiplexer.
3. **`build-copilot-terra-engine` (`skydive-copilot` + `skydive-server`)**:
   - GitHub Copilot authentication (`Device Code` standalone flow + external Host token callback + proactive token refresh) and pre-warmed HTTP/2 `/responses` SSE stream client (`Copilot-Vision-Request: true`).
   - Append-only KV-cache context engine, 3-image temporal vision bundler (`[prev_thumb, curr_screen, cursor_2x_crop]`), per-line streaming command dispatcher, mid-flight `steer_queue` preemption, and `nack` -> `inspect` reasoning escalation (`minimal` -> `low`/`medium`).
4. **`build-windows-native-backend` (`skydive-platform::windows`)**:
   - `Windows.Graphics.Capture` + `D3D11` persistent capture ring, `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` self-exclusion, SIMD `16×16` settlement detector, per-monitor DPI v2 coordinate mapper, `UIAutomation` `< 1 ms` magnetic click snap & `inspect`, `SendInput` with `dwExtraInfo` magic tag + instant `KEYEVENTF_UNICODE` text injection, and low-level hook `< 5 ms` physical yield + double-`Esc` stop.
5. **`build-macos-native-backend` (`skydive-platform::macos`)**:
   - `ScreenCaptureKit` (`SCStream` + `IOSurface`) excluding own `CGWindowID`s, `CGEventPostToPid` / `CGEventPost` with `CGEventSourceUserData` magic tag, `AXUIElement` magnetic snap & `inspect`, `NSPanel` `.nonactivatingPanel` focus-steal guard, `CGEventTap` `< 5 ms` physical yield, and macOS TCC onboarding helper.
6. **`build-realtime-guardian` (`skydive-guardian`)**:
   - `< 2 ms` synchronous Tier-1 policy engine (self-control denylist, password-field blocker, destructive command/shortcut rules, external communication/payment detectors) + Tier-2 parallel minimal-effort `gpt-6.1-terra` safety classifier and approval state machine.
7. **`build-tauri-hud-overlay` (`apps/skydive-desktop`)**:
   - Top-center draggable non-activating HUD pill (`Ctrl/Opt + Space` toggle, live status label, mid-flight text steering input, `Deliberate`/`Balanced`/`Fast` speed selector, `Pause`/`Stop`) + click-through full-screen 60/120 fps Canvas/WebGL2 overlay (spring-physics virtual cursor, glowing boxes, spotlights, arrows, markdown platters, ink strokes, and near-target `GuardianCard`).
8. **`build-mcp-and-host-sdk` (`skydive-mcp`)**:
   - `stdio` and Streamable HTTP MCP server (`computer_task`, `computer_steer`, `computer_annotate`, `computer_clear_annotations`, `computer_inspect`) verified with Codex CLI / Claude / DeepSeek configs, plus `skydive-host-rpc` adapter for custom desktop hosts.
9. **`build-validation-lab-benchmarks` (`skydive-lab`)**:
   - Deterministic cross-platform GUI harness and automated latency/accuracy verification suite.

### Phase 2 (Post-MVP Expansion — Real-Time Voice & Extended Capabilities)

- **Streaming Voice Input ("Act While You Speak")**: Local low-latency VAD + streaming speech-to-text (local Whisper/Moonshine or pluggable cloud realtime STT) feeding incremental `input.text.append(partial=true)` clauses into `SessionActor` so step 1 starts before the user finishes speaking; `Cmd/Ctrl + D` instant voice/text toggle and 48 kHz UI sound cues.
- **Optional `webrtc-compat` Transport Adapter**: H.264 + Opus + DataChannel adapter if needed for third-party WebRTC cloud sandboxes or mobile remote viewing.
- **Multi-Window Parallel Background Sandboxes**: Virtual offscreen desktop / background window session multiplexing where supported by OS compositors.

---

## 4. `skydive-lab` Acceptance Criteria & Benchmarks

Before declaring Phase 1 complete on Windows or macOS, `skydive-lab` must verify six objective criteria against real OS windows:

| Benchmark | Pass Threshold | What It Proves |
| --- | --- | --- |
| **1. Multi-DPI Grid Hit Accuracy** | `100%` hit rate on `8×8 px` targets across `100%`, `125%`, `150%`, `200%` scaling & secondary monitors | Zero DPI/virtual-desktop coordinate drift + working `< 1 ms` AX/UIA magnetic snap |
| **2. Zero Self-Occlusion Test** | `0` overlay pixels present in captured `ScreenFrameWebP` while full-screen neon boxes & platters are rendered | `WDA_EXCLUDEFROMCAPTURE` (Win) & `SCContentFilter` exclusion (macOS) prevent visual feedback loops |
| **3. Zero Focus-Steal Under Active Steering** | `100%` of continuous 60 WPM synthetic user keystrokes land in HUD/Host input while target window is clicked 20 times | Non-activating HUD & background/focus-restoring dispatch never hijack user typing |
| **4. CJK & Emoji Instant Injection** | `500`-char mixed Chinese/English/Emoji/code string injected in `< 15 ms` with `100%` byte match while OS Pinyin IME is active | Complete immunity to IME candidate interception and slow per-key typing |
| **5. Human Priority Yield & Double-`Esc`** | Physical (untagged) mouse/key event halts pending batch within `< 5 ms`; double-`Esc` aborts session and releases all held keys | Safe, effortless human takeover at high cursor speeds |
| **6. End-to-End TTFA Latency** | Median `capture -> Copilot gpt-6.1-terra -> first cursor move` `<= 450 ms` on warm HTTP/2 connection | Skydive-class interactive responsiveness on standard GitHub Copilot `/responses` API |
