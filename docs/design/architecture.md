# System Architecture & Core Engines (`open-skydive`)

<!-- Last verified: 2026-12-17 -->

## 1. Architectural Goals & Latency Budget

`open-skydive` is engineered to deliver real-time, cooperative Computer Use across **macOS and Windows** using **GitHub Copilot API (`gpt-6.1-terra` over persistent `wss://api.githubcopilot.com/responses` with warm HTTP/2 `POST /responses` SSE fallback)**, while serving both standalone desktop users and external Desktop Agent hosts (**Codex CLI**, **Claude Desktop / Claude Code**, **DeepSeek Harness**, and custom **Host RPC** apps).

### 1.1 End-to-End Latency Target (Per Interactive Step)

| Pipeline Stage | Turn-Based Legacy CUA | `open-skydive` Target | Key Mechanism |
| --- | ---: | ---: | --- |
| Screen capture acquisition | 180–400 ms | **0–4 ms** | Persistent 30 fps GPU ring buffer (`DXGI Desktop Duplication + D3D11` on Win; `CoreGraphics` -> `ScreenCaptureKit` on macOS) |
| Post-action UI wait | 1,000–2,000 ms (fixed) | **66–150 ms** (adaptive) | Zero-WebP RGBA `16×16` tile perceptual settlement detector (`diff_rgba_frame`) |
| Frame resize & encoding | 40–90 ms (PNG + Base64) | **4–8 ms** | Fast downscale (`1280px` default) + WebP (`mmap`/in-memory locally, binary mux remotely) |
| Client -> Server transport | 30–120 ms | **< 0.5 ms** (local) / **10–25 ms** (remote) | Zero-transcode `SkyLink v1` (in-memory/`UDS`/`NamedPipe` or HTTP/2 WS) |
| Upstream LLM TTFT + 1st action | 1,200–3,500 ms (full JSON) | **220–360 ms** *(target)* / **~615–1,420 ms** *(measured Copilot models)* | Persistent `ws:/responses` + 95% KV-cache prefix (`prompt_cache_key`) + `effort: "none"` + 1st `\n` DSL line |
| Tier-1 safety probe + dispatch | 100–600 ms | **< 2 ms** | Synchronous in-memory policy & focused-element guard |
| **Total Time-to-First-Action (TTFA)** | **~2,600–6,700 ms** | **~290–550 ms** *(fast models)* | **5×–12× faster loop cadence on standard Copilot `/responses` API** |

---

## 2. Dual-Plane System Topology

`open-skydive` strictly separates the **Host Integration Plane** (how external AI apps invoke, steer, and govern tasks) from the **SkyLink Realtime Media & Control Plane** (high-frequency frame delivery, line-streamed micro-actions, and 60/120 fps GPU overlays):

```text
+---------------------------------------------------------------------------------------------------+
| External Desktop Agent Hosts                                                                      |
| - Custom Desktop Hosts (Host RPC Bridge: per-request Copilot auth delegation, approval cards, PiP)|
| - Codex CLI / Claude Desktop / Claude Code / DeepSeek Harness (MCP: stdio & Streamable HTTP)      |
| - Standalone User HUD (Tauri v2 non-activating top pill: Ctrl/Opt+Space, mid-flight text steer)   |
+-------------------------------------------------+-------------------------------------------------+
                                                  | Host Integration Plane (MCP + JSON-RPC)
                                                  v
+---------------------------------------------------------------------------------------------------+
| Client Runtime (`skydive-client`: Rust Native Core + Tauri v2 Dual-Window Shell)                  |
|  +---------------------------+  +----------------------------+  +------------------------------+  |
|  | Persistent GPU Capture    |  | Cooperative Input Engine   |  | Click-Through GPU Overlay    |  |
|  | - Win: DXGI+D3D11 (+GDI)  |  | - Native open/focus/verify |  | - 60/120fps spring cursor    |  |
|  | - macOS: CG -> SCK ring   |  | - <1ms AX/UIA magnetic snap|  | - Box/Circle/Arrow/Label/Ink |  |
|  | - 16x16 dirty-tile hash   |  | - IME-safe instant Unicode |  | - `--overlay-daemon` UDP     |  |
|  | - MultiDisplay + Fence    |  | - Tagged events (<5ms yield|  | - Excluded from OS capture!  |  |
|  +---------------------------+  +----------------------------+  +------------------------------+  |
+-------------------------------------------------+-------------------------------------------------+
                                                  | SkyLink v1 Realtime Plane (`RealtimeTransport`)
                                                  |  * Mode A (Local Sidecar): in-memory / IPC + ring
                                                  |  * Mode B (Remote Server): HTTP/2 WS Binary Mux
                                                  |  * Optional Feature: `webrtc-compat`
                                                  v
+---------------------------------------------------------------------------------------------------+
| Orchestrator Server (`skydive-server`: Rust Axum + Tokio — Embedded Sidecar or Remote Deployment) |
|  +---------------------------+  +----------------------------+  +------------------------------+  |
|  | Temporal Vision & Memory  |  | Line-Streamed DSL Engine   |  | Two-Tier Realtime Guardian   |  |
|  | - Single-img normal turns |  | - 25-cmd zero-copy parser  |  | - Tier-1 (<2ms rule/AX probe)|  |
|  | - Prev+2x crop on nack    |  | - Immediate per-line emit  |  | - Tier-2 (Terra check +      |  |
|  | - Append-only KV + VFS    |  | - Mid-flight steer & nack  |  |   ClickPacing / GuardianCard)|  |
|  +---------------------------+  +----------------------------+  +------------------------------+  |
+-------------------------------------------------+-------------------------------------------------+
                                                  | Persistent `wss://.../responses` (default)
                                                  |  + transparent warm HTTP/2 POST SSE fallback
                                                  | Headers: `Copilot-Vision-Request: true`,
                                                  |          `Editor-Version`, `Copilot-Integration-Id`
                                                  v
+---------------------------------------------------------------------------------------------------+
| GitHub Copilot API — `gpt-6.1-terra` (default; `SKYDIVE_MODEL` override; `effort: "none"->"low"`) |
+---------------------------------------------------------------------------------------------------+
```

### 2.1 Why `SkyLink v1` Binary Multiplexing Beats H.264 WebRTC for Copilot `/responses`

OpenAI's upstream `Skydive.app` uses WebRTC (`H.264` + `Opus` + `DataChannel`) because OpenAI's private cloud server ingests RTP video frames directly into a proprietary multimodal transceiver. In our architecture, the upstream model endpoint is **GitHub Copilot's `POST https://api.githubcopilot.com/responses`**, which accepts discrete image buffers (`input_image`).

Forcing H.264 WebRTC between our client and server would introduce severe penalties:
1. **45 ms+ Unnecessary Transcode & Jitter Penalty**: `GPU RGBA -> NV12 -> H.264 Encode (~6 ms) -> WebRTC Pacer/Jitter Buffer (~25 ms) -> Server H.264 Decode (~6 ms) -> WebP Re-encode (~8 ms)`.
2. **YUV 4:2:0 Chroma Subsampling Degradation**: Standard real-time H.264 uses 4:2:0 chroma subsampling, smearing 1 px colored text, subtle disabled-button states, and IDE/spreadsheet gridlines in Dark Mode—directly hurting `gpt-6.1-terra` grounding accuracy.
3. **High Multi-Tenant Server CPU Cost**: Decoding H.264 streams per concurrent remote client wastes server compute.

With **`SkyLink v1`**:
- **Local Sidecar Mode** shares raw/WebP frame buffers via OS shared memory (`mmap`) signaled over Unix Domain Sockets (macOS) or Named Pipes (Windows) in **< 0.3 ms**.
- **Remote Server Mode** multiplexes crisp, GPU-downscaled WebP frames + dirty-tile metadata + JSON control events over a single persistent HTTP/2 WebSocket connection. The server performs **zero image decoding or re-encoding**, forwarding validated image buffers directly into the `/responses` request payload.
- **Pluggable Trait**: `skydive-transport` defines `RealtimeTransport`, keeping an optional `webrtc-compat` feature flag ready if upstream Copilot ever exposes a native WebRTC endpoint.

---

## 3. The Five Core Performance & UX Engines

### Engine 1: Line-Streamed Action DSL & Dynamic Reasoning Escalation

Traditional JSON tool-calling blocks action execution until the entire tool-call JSON payload is closed and validated. `open-skydive` instructs `gpt-6.1-terra` to emit a strict, line-delimited micro-action stream:

```text
label "Selecting Q4 Revenue sheet"
move 318,942
click left
move 512,340
click left
text "=SUM(B2:B48)"
press Return
```

- **Immediate Per-Line Dispatch**: As `skydive-copilot` reads `response.output_text.delta` events over persistent `ws:/responses` (or HTTP/2 SSE fallback), every completed `\n` line is parsed into a strongly typed `CommandBody` (25 commands, including native OS fast-paths `open_app`, `focus_app`, `open_uri`, and single-turn local assertion `verify_uia`), checked by `Guardian` Tier-1 (`< 2 ms`), and pushed to the client as `computer.commands` (`op: "ready"`). By the time the model emits `text "=SUM(B2:B48)"`, the client's virtual cursor has already glided to `(318, 942)` and switched sheets.
- **Adaptive Effort Tiers**:
  - **Routine visual navigation (`90%+` of steps)**: `reasoning: { effort: "none" }` (mapped internally from `ReasoningEffort::Minimal`, with `reasoning.summary` omitted for lowest TTFT) and single-image current-frame turns.
  - **Ambiguity / `nack` / error / empty-turn escalation**: Automatically escalates the retry turn to `reasoning: { effort: "low" }` or `"medium"`, attaches `prev_keyframe` + bounded AX/UIA element table, and guards against consecutive `inspect` loops and premature same-turn `done` without `verify_uia`.

### Engine 2: Persistent GPU Capture Ring, Settlement Detection & Zero Self-Occlusion

1. **Zero-Cold-Start Capture**:
   - **Windows (Implemented)**: `DXGI Desktop Duplication + D3D11` (`IDXGIOutputDuplication` -> reusable staging `ID3D11Texture2D`, `DxgiD3d11Capture`) feeding a dedicated 30 fps `PersistentCaptureRing`, with automatic `LastPresentTime`/black-frame/`DXGI_ERROR_ACCESS_LOST` fallback to `Win32DesktopCapture` (GDI); optional `Windows.Graphics.Capture` (`WGC`) fallback planned for HDR/per-window scenarios.
   - **macOS (Implemented -> Planned Upgrade)**: Currently uses `CoreGraphics` excluded-window capture (`CGWindowListCreateImageFromArray` + `NSWindowSharingNone`); upgrading to continuous 30 fps `ScreenCaptureKit` (`SCStream` + `IOSurface` + `SCContentFilter`) is scheduled in Stage 10.
2. **Hardware Self-Occlusion Exclusion (Critical Invariant)**:
   - On macOS, HUD and Overlay windows set `NSWindowSharingNone` (`sharingType = 0`) and register their `CGWindowID`s in the excluded capture list (and `SCContentFilter` once upgraded).
   - On Windows, both HUD and Overlay `HWND`s call `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` (including the standalone `skydive-desktop --overlay-daemon` UDP bridge auto-spawned by `skydive-mcp`).
   - Result: Users see rich glowing boxes, arrows, ink, and the animated virtual cursor on screen, while `gpt-6.1-terra` always sees an unoccluded desktop.
3. **Zero-WebP Perceptual Visual Settlement Detector (`16×16` Grid)**:
   - Divides each captured RGBA frame into a `16×16` grid (256 tiles) and computes luma/edge hashes directly on raw RGBA (`diff_rgba_frame`) without paying WebP encode costs during settlement polling.
   - After an action batch completes:
     - Waits briefly (`initial_settle_wait_ms = 50 ms`, skipping early if an AX value/focus change event fires).
     - As soon as 2 consecutive frames (~66 ms) exhibit `<= 1` dirty tile (ignoring blinking text carets or single-tile spinners), encodes one WebP frame (`1280px` default width) and triggers the next turn.
     - Caps maximum wait (`max_settle_wait_ms = 800 ms`, configurable up to `1,500 ms`) so video playback or infinite spinners never stall the loop.

### Engine 3: Temporal Vision Bundle, Persistent `ws:/responses` & Local VFS Memory

To give `/responses` **temporal awareness and long-horizon memory** while keeping token cost and prefill latency minimal:

1. **Append-Only Text Prefix (95% KV-Cache Hit Rate)**:
   - Historical turns in `input[]` are **never** mutated and **never** retain old `input_image` blobs, paired with a stable `prompt_cache_key: "open-skydive-v1"`.
   - Once step $t$ finishes, its images are evicted from the rolling context and replaced by a deterministic compact record (e.g., `[Step 4 | app=Excel | executed: click(318,942), text("=SUM(B2:B48)") -> settled in 92ms]`).
   - System instructions (OS-specific for Windows/macOS/Linux), DSL grammar, Turn 0 `[Desktop state]` (visible window list), and steps $1 \dots t-1$ form an **immutable byte-identical prefix**, maximizing `gpt-6.1-terra`'s automatic prompt cache. Periodic sliding-window compaction (`compact_if_due()`) runs every `K = 24` turns.
2. **Adaptive Tail Vision Bundle**:
   - Only the final user observation item in `input[]` carries `input_image` parts (accompanied by HTTP/WS header `Copilot-Vision-Request: true`):
     - **Normal fast-loop turns (`effort = none`)**: Sends only `curr_screen` (`detail: "high"`, `1280px` WebP) + optional `cursor_crop_2x` (`256×256` HiDPI crop on `inspect`) to minimize prefill latency and token cost.
     - **Escalated / `nack` recovery turns (`effort = low/medium`)**: Attaches `prev_keyframe` (`detail: "low"`) alongside `curr_screen` and bounded AX/UIA `inspect_summary` so the model verifies state transitions and recovers accurately.
3. **Copilot `ws:/responses` Primary Transport + Pre-Warming & Fallback**:
   - `CopilotResponsesClient` maintains a persistent **`wss://api.githubcopilot.com/responses`** WebSocket connection sending `type: "response.create"` frames (opt-out via `SKYDIVE_TRANSPORT=http`), sending `Editor-Version`, `Copilot-Integration-Id`, and `Copilot-Vision-Request: true` headers.
   - If the WebSocket connection or send fails **before any executable command delta is emitted**, `stream_turn` falls back transparently to warm HTTP/2 `POST /responses` SSE (with single transient HTTP/2 retry); mid-stream interruptions resume cleanly from the client's exact `computer.command.results` watermark.
   - **Planned (Stage 10)**: Eager `ws:/responses` pre-warming and idle keepalive/health checks (adapting the fast-fail fallback pattern of `WebRTCReservation`) so turn 0 avoids cold TLS/WS handshake latency.
4. **Local Encrypted SQLite VFS & Paginated Long-Horizon Memory (Planned — Stage 11)**:
   - Sliding-window compaction at `K = 24` turns discards older step details on 100–500 step L3 workflows (e.g., OSWorld 2.0).
   - Adding a local SQLite store (optimistic-lock `state`/`pending` tables + encrypted `files` VFS supporting `list`/`read`/`write`/`append`/`search`/`patch` on `notes.md`/`memory.md`/`preferences.md` + paginated `history_blobs` retrieval) preserves long-horizon facts without bloating the KV-cache prefix.

### Engine 4: Native Semantic Acceleration & Compact AX/UIA Diffing

1. **Magnetic Sub-Pixel Click Snapping (`< 1 ms`)**:
   - Before dispatching `click(x, y)`, `skydive-platform` queries OS accessibility hit-testing (`AXUIElementCopyElementAtPosition` on macOS; `IUIAutomation::ElementFromPoint` on Windows) restricted to small interactive controls (`<= 160×64 px`) within `4 px` snap radius so large container panes never hijack intended coordinates.
2. **Proactive AX Activation, 9-Pass Compaction & Incremental Diffs (Planned — Stage 10)**:
   - **Electron/Chromium Activation (`AXEnablementAssertion`)**: On macOS, explicitly set `AXManualAccessibility` / `AXEnhancedUserInterface` on target Electron/Chromium apps (`VS Code`, `Chrome`, `Slack`, etc.) prior to `inspect` so lazy accessibility trees are populated instead of returning empty shells.
   - **9-Pass Structural Compaction + Incremental Diff**: Unify macOS `AXUIElement` and Windows `IUIAutomation` post-processing to associate labels/titles with controls, flatten redundant layout containers, prune invisible/offscreen subtrees, render links as concise Markdown, and emit **incremental AX diffs** against the prior snapshot to minimize prompt tokens.
3. **IME-Immune Instant Unicode Text Injection (`< 10 ms`) & OS Fast-Paths**:
   - `skydive-platform` injects `text` commands via `KEYEVENTF_UNICODE` (Win32, with VK codes for digits/math and atomic clipboard save/paste/restore fallback) or 20-unit chunked `CGEventKeyboardSetUnicodeString` with stale-modifier clearing (macOS), achieving 500+ mixed CJK/Emoji/ASCII characters in `< 15 ms` with zero IME candidate interception.
   - Native OS fast-path primitives (`open_app`, `focus_app` with Z-order promotion, `open_uri` via `ShellExecuteW`, and `verify_uia`) bypass fragile multi-turn launcher clicks.
4. **Guarded Speculative Micro-Batches & Fast `nack`**:
   - Before each sub-step, `ClientExecutor` checks `(active_window_pid == expected_pid) && (dirty_ratio < 0.35) && (!modal_alert_appeared)` and enforces `DisplayFrameFence` generation checks (Stage 10), aborting remaining commands immediately via `computer.input.nack`.

### Engine 5: Human-First Cooperative Control, Input Guards & Two-Tier Realtime `Guardian`

1. **Non-Activating HUD, Overlay Daemon & Background-First Dispatch**:
   - The Tauri HUD pill uses `NSApplicationActivationPolicyAccessory` + `NSPanel` `.nonactivatingPanel` (macOS) and `WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` + `SW_SHOWNOACTIVATE` + startup foreground focus restoration (Windows).
   - External MCP hosts (e.g. Codex / Claude / PM Studio) automatically receive a live click-through desktop overlay via `skydive-desktop --overlay-daemon` (UDP `127.0.0.1:19425`, auto-hiding after 15 s idle).
   - Planned upgrades: UIA `InvokePattern`/`ValuePattern` and macOS `CGEventPostToPid`/`AXPress` background-first dispatch, plus **`InkTracking`** (anchoring screen annotations to target window bounds so boxes/platters move with dragged windows).
2. **Magic-Tagged Synthetic Input & `< 5 ms` Physical Yield**:
   - Every synthetic event carries a 64-bit session magic tag (`0x534B5944_49564531` XOR per-boot nonce) in `CGEventSourceUserData` (macOS) or `dwExtraInfo` (Windows).
   - `PhysicalInputMonitor` (`WH_MOUSE_LL`/`WH_KEYBOARD_LL` on Windows with 6 px jitter deadzone and post-injection cursor rebound filtering; `CGEventTap` on macOS) ignores tagged/injected events, pauses execution in `< 5 ms` on untagged physical motion/keystrokes, and unconditionally aborts + runs `release_all()` on double-`Esc` within `1,000 ms`.
3. **Real-Desktop OS Input Guards (Planned — Stage 10)**:
   - **`SecureInputFocus`**: Check macOS system-wide `IsSecureEventInputEnabled()` alongside per-control `AXSecureTextField` / UIA `IsPassword` / `ES_PASSWORD` before injecting any text or hotkey.
   - **`PeriodSubstitutionGuard`**: Guard against macOS system text-substitution interference ("double-space to period", smart quotes/dashes) during synthetic typing.
4. **Decoupled Cursor Speeds & Two-Tier Synchronous `Guardian` + `ClickPacing`**:
   - Users independently pick `Deliberate`, `Balanced`, or `Fast` cursor speeds without slowing inference.
   - **Tier 1 (`< 2 ms`, deterministic rules)**: Blocks self-control of `open-skydive` / password managers / OS keychain / destructive shell commands, blocks password-field text injection, and flags external send/delete/payment triggers.
   - **Tier 2 (Classifier + `ClickPacing` + `GuardianCard`)**:
     - **Lightweight `ClickPacing` (Planned — Stage 10)**: For medium-risk clicks, displays a brief near-cursor countdown ring/pill before committing; any physical mouse movement or `Esc` cancels immediately without requiring a full dialog click.
     - **Full `GuardianCard` / Host RPC Approval**: High-impact irreversible actions pause at the target coordinate and surface a 1-click `Approve Once` / `Session` / `Cancel` card (or delegate to `host.request_approval`).

---

## 4. Multi-DPI, Multi-Display Composition & Frame-Generation Fence

To prevent Retina (`2x`) and Windows fractional scaling (`125%`, `150%`, `175%`, `200%`) coordinate drift—and eliminate cross-monitor misclicks when switching displays:

1. **Canonical Model Coordinate Space**:
   - Every captured display frame sent to `gpt-6.1-terra` uses **normalized `[0.0, 1000.0] × [0.0, 1000.0]` coordinates** scoped to the active `display_id` (with pixel-space fallback accepted by the DSL parser when `coord_mode = "logical_px"`).
2. **Exact Per-Display Transform Table**:
   - `skydive-platform` maintains thread-safe `LiveCoordinateMapper` backed by live display topology (`CGGetActiveDisplayList` + `CGDisplayRegisterReconfigurationCallback` on macOS; `EnumDisplayMonitors` + `GetDpiForMonitor` + `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` on Windows).
   - Converts `(display_id, norm_x, norm_y)` -> exact global logical/physical desktop coordinates (`CGPoint` on macOS; `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` `0..65535` virtual-desktop space on Windows).
3. **`MultiDisplayComposition` + `DisplayFrameFence` (Planned — Stage 10)**:
   - **Active + Side-Strip Composition**: On multi-monitor setups, compose the pointer's active monitor at high resolution alongside secondary displays compressed into a compact side thumbnail strip inside the same WebP observation frame. Clicking a secondary thumbnail switches active `display_id` without wasting extra turns or duplicating full-res vision tokens.
   - **Monotonic Frame-Generation Fence**: Maintain a monotonic `frame_generation: u64` counter incremented whenever the active `display_id` switches or display DPI/topology changes. Each `ScreenFrameWebP` carries its `frame_generation`, and server `CommandUpdate` messages echo it back; `ClientExecutor` immediately drops any command whose `frame_generation` lags the current local generation and emits `ClientEvent::ComputerInputNack { reason: NackReason::StaleFrame }`, eliminating cross-display coordinate hazards.

---

## 5. Observability, Host Engineering & Clean-Room Boundaries

1. **12-Stage End-to-End Latency Telemetry (`AVASTiming`-style, Planned — Stage 10)**:
   - Anchor every observation frame with `capture_ntp_ms` and break down per-turn latency across capture, encode, queue, transport, `first_token`, `between_tokens`, `line_ready`, `wait_to_inject`, `exec`, and `settle` inside `telemetry.frame` and `.skydive-local/traces/*.jsonl`.
2. **Desktop Host Lifecycle & Unified Remote Execution (Planned — Stage 11)**:
   - **Dynamic Settings Schema & `update-if-idle`**: Allow desktop hosts to render settings controls from a schema served by `open-skydive` and perform atomic idle-safe daemon upgrades without aborting active tasks.
   - **Guided TCC Onboarding (`SkyPermissions`-style)**: Observe macOS System Settings via Accessibility to display a side-docked arrow guide during first-time Screen Recording / Accessibility setup.
   - **Unified `RemoteInputExecutor`**: Share the `InputInjector` / `ScreenCaptureProvider` abstraction across local execution and TLS-fingerprint-paired remote desktop targets (e.g., VMs, OSWorld/WAA sandboxes, or secondary machines).
3. **Explicit Clean-Room Anti-Patterns Rejected**:
   - `open-skydive` deliberately does **not** adopt runtime private-SPI symbol hashing (`SoftLink` into `WindowServerSPI`/`AccessibilitySPI`), compile-time log-string hash obfuscation, or macOS 26-only API lock-in, keeping the codebase auditable, MIT clean-room, and maintainable across macOS and Windows.
