# System Architecture & Core Engines (`open-skydive`)

<!-- Last verified: 2026-12-15 -->

## 1. Architectural Goals & Latency Budget

`open-skydive` is engineered to deliver real-time, cooperative Computer Use across **macOS and Windows** using **GitHub Copilot API (`POST https://api.githubcopilot.com/responses` with `gpt-6.1-terra`)**, while serving both standalone desktop users and external Desktop Agent hosts (**Codex CLI**, **Claude Desktop / Claude Code**, **DeepSeek Harness**, and custom **Host RPC** apps).

### 1.1 End-to-End Latency Target (Per Interactive Step)

| Pipeline Stage | Turn-Based Legacy CUA | `open-skydive` Target | Key Mechanism |
| --- | ---: | ---: | --- |
| Screen capture acquisition | 180–400 ms | **0–4 ms** | Persistent 30 fps GPU ring buffer (`ScreenCaptureKit` / `WGC` + `D3D11`) |
| Post-action UI wait | 1,000–2,000 ms (fixed) | **66–150 ms** (adaptive) | `16×16` tile perceptual settlement detector |
| Frame resize & encoding | 40–90 ms (PNG + Base64) | **4–8 ms** | GPU Lanczos downscale + SIMD WebP (`mmap` locally, binary mux remotely) |
| Client -> Server transport | 30–120 ms | **< 0.5 ms** (local) / **10–25 ms** (remote) | Zero-transcode `SkyLink v1` (`UDS`/`NamedPipe` + `mmap` or HTTP/2 WS) |
| Upstream LLM TTFT + 1st action | 1,200–3,500 ms (full JSON) | **220–360 ms** | Warm HTTP/2 pool + 95% KV-cache prefix + `minimal` effort + 1st `\n` DSL line |
| Tier-1 safety probe + dispatch | 100–600 ms | **< 2 ms** | Synchronous in-memory policy & focused-element guard |
| **Total Time-to-First-Action (TTFA)** | **~2,600–6,700 ms** | **~290–550 ms** | **5×–12× faster loop cadence on standard `/responses` API** |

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
|  | - macOS: SCK + IOSurface  |  | - Background-first dispatch|  | - 60/120fps spring cursor    |  |
|  | - Win: WGC/DXGI + D3D11   |  | - <1ms AX/UIA magnetic snap|  | - Box/Circle/Arrow/Label/Ink |  |
|  | - 16x16 dirty-tile hash   |  | - IME-safe instant Unicode |  | - Excluded from OS capture!  |  |
|  | - Settlement detector     |  | - Tagged events (<5ms yield|  | - Non-activating HUD composer|  |
|  +---------------------------+  +----------------------------+  +------------------------------+  |
+-------------------------------------------------+-------------------------------------------------+
                                                  | SkyLink v1 Realtime Plane (`RealtimeTransport`)
                                                  |  * Mode A (Local Sidecar): UDS/NamedPipe + mmap
                                                  |  * Mode B (Remote Server): HTTP/2 WS Binary Mux
                                                  |  * Optional Feature: `webrtc-compat`
                                                  v
+---------------------------------------------------------------------------------------------------+
| Orchestrator Server (`skydive-server`: Rust Axum + Tokio — Embedded Sidecar or Remote Deployment) |
|  +---------------------------+  +----------------------------+  +------------------------------+  |
|  | Temporal Vision Bundler   |  | Line-Streamed DSL Engine   |  | Two-Tier Realtime Guardian   |  |
|  | - [Prev thumb, Curr full, |  | - Zero-copy SSE parser     |  | - Tier-1 (<2ms rule/AX probe)|  |
|  |    2x cursor crop 256px]  |  | - Immediate per-line emit  |  | - Tier-2 (fast Terra check + |  |
|  | - Append-only KV prefix   |  | - Mid-flight steer & nack  |  |   GuardianCard / Host card)  |  |
|  +---------------------------+  +----------------------------+  +------------------------------+  |
+-------------------------------------------------+-------------------------------------------------+
                                                  | Warm HTTP/2 SSE (`POST /responses`)
                                                  | Header: `Copilot-Vision-Request: true`
                                                  v
+---------------------------------------------------------------------------------------------------+
| GitHub Copilot API — `gpt-6.1-terra` (`reasoning.effort: "minimal"` -> `"low"`/`"medium"` on nack)|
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

- **Immediate Per-Line Dispatch**: As `skydive-copilot` reads SSE `response.output_text.delta` chunks from `/responses`, every completed `\n` line is parsed into a strongly typed `CommandBody`, checked by `Guardian` Tier-1 (`< 2 ms`), and pushed to the client as `computer.commands` (`op: "ready"`). By the time the model emits `text "=SUM(B2:B48)"`, the client's virtual cursor has already glided to `(318, 942)` and switched sheets.
- **Adaptive Effort Tiers**:
  - **Routine visual navigation (`90%+` of steps)**: `reasoning: { effort: "minimal" }` (with `reasoning.summary` omitted for lowest TTFT).
  - **Ambiguity / `nack` / `inspect` escalation**: Automatically escalates the retry turn to `reasoning: { effort: "low" }` or `"medium"` and attaches a bounded AX/UIA element table for exact recovery.

### Engine 2: Persistent GPU Capture Ring, Settlement Detection & Zero Self-Occlusion

1. **Zero-Cold-Start Capture**:
   - **macOS**: `ScreenCaptureKit` (`SCStream`) delivering `IOSurface`-backed `CVPixelBuffer`s at 30 fps.
   - **Windows**: `Windows.Graphics.Capture` (`Direct3D11CaptureFramePool`) delivering `ID3D11Texture2D` surfaces on a dedicated capture thread.
2. **Hardware Self-Occlusion Exclusion (Critical Invariant)**:
   - On macOS, `SCContentFilter` explicitly excludes `open-skydive`'s HUD and full-screen Overlay `CGWindowID`s.
   - On Windows, both HUD and Overlay `HWND`s call `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`.
   - Result: Users see rich glowing boxes, arrows, ink, and the animated virtual cursor on screen, while `gpt-6.1-terra` always sees an unoccluded desktop.
3. **Perceptual Visual Settlement Detector (`16×16` Grid)**:
   - Divides each captured frame into a `16×16` grid (256 tiles) and computes SIMD luma/edge hashes per tile against the previous frame.
   - After an action batch completes:
     - Waits up to `120 ms` for initial visual reaction (or skips early if an AX value/focus change event already fired).
     - As soon as 2 consecutive frames (~66 ms) exhibit `< 0.2%` tile delta (ignoring known blinking text carets or 1-tile spinner animations), immediately triggers the next observation snapshot.
     - Caps maximum wait at `1,500 ms` so continuous video playback or infinite spinners never stall the loop.

### Engine 3: Temporal Vision Bundle & Append-Only Copilot KV-Cache Engine

To give a stateless `/responses` endpoint **temporal & motion awareness** while keeping token cost and prefill latency minimal:

1. **Append-Only Text Prefix (95% KV-Cache Hit Rate)**:
   - Historical turns in `input[]` are **never** mutated and **never** retain old `input_image` blobs.
   - Once step $t$ finishes, its images are evicted from the rolling context and replaced by a deterministic compact record (e.g., `[Step 4 | app=Excel | executed: click(318,942), text("=SUM(B2:B48)") -> settled in 92ms]`).
   - System instructions, DSL grammar, user custom rules, and steps $1 \dots t-1$ form an **immutable byte-identical prefix**, maximizing `gpt-6.1-terra`'s automatic prompt cache. Periodic sliding-window compaction runs only every `K` turns (e.g., `K = 24`) to prevent cache thrashing.
2. **Three-Image Tail Temporal Bundle**:
   - Only the final user observation item in `input[]` carries `input_image` parts (accompanied by HTTP header `Copilot-Vision-Request: true`):
     1. `prev_keyframe` (`detail: "low"`, e.g., `720p` WebP): State immediately prior to the last action batch, allowing the model to verify state transitions (e.g., whether a dropdown opened or scrolled).
     2. `curr_screen` (`detail: "high"`, normalized logical grid e.g., `1440×900` or `1536×864` crisp WebP): Full current desktop state.
     3. `cursor_crop_2x` (`256×256` native Retina/HiDPI 1:1 crop around current virtual cursor or active target): Eliminates fine-grained icon/cell misclicks without paying 4K token costs across the entire monitor.
3. **Copilot `/responses` Transport Hardening**:
   - Acquires fresh valid Copilot tokens ahead of expiration; maintains a pre-warmed HTTP/2 TLS connection pool to `https://api.githubcopilot.com`.
   - Implements single-retry recovery on transient `ERR_HTTP2_PROTOCOL_ERROR` **only** before any executable command delta has been emitted; mid-stream interruptions resume cleanly from the client's exact `computer.command.results` watermark.

### Engine 4: Native Semantic Acceleration (Where `open-skydive` Surpasses Upstream)

1. **Magnetic Sub-Pixel Click Snapping (`< 1 ms`)**:
   - Before dispatching `click(x, y)`, `skydive-platform` queries the OS accessibility hit-test (`AXUIElementCopyElementAtPosition` on macOS; `IUIAutomation::ElementFromPoint` on Windows) with a hard `1 ms` deadline.
   - If `(x, y)` lands within `4 px` of a small clickable control (`AXButton`, `AXMenuItem`, `AXCheckBox`, tab close button) or hits a non-interactive border padding, the point snaps to the control's safe clickable center.
2. **IME-Immune Instant Unicode Text Injection (`< 10 ms`)**:
   - Upstream CUA tools often fail or garble text when macOS/Windows CJK Input Method Editors (Pinyin, Japanese, Korean) are active.
   - `skydive-platform` injects `text` commands via direct Unicode/value pathways (`AXValue` attribute write when editable & safe, Win32 `SendInput` `KEYEVENTF_UNICODE` surrogate pairs, or atomic clipboard transaction with instant prior-clipboard restoration), typing 500+ multilingual characters in `< 10 ms` with zero IME candidate-window interference.
3. **Guarded Speculative Micro-Batches & Fast `nack`**:
   - When `gpt-6.1-terra` emits a 3–5 command sequence (e.g., filling three form fields via `Tab`), the client checks a lightweight invariant before each sub-step: `(active_window_pid == expected_pid) && (major_dirty_tiles < 35%) && (!modal_alert_appeared)`.
   - If an unexpected dialog pops up after step 1, steps 2–5 are immediately aborted locally and reported via `computer.input.nack`, triggering an instant fresh observation with zero stray clicks.

### Engine 5: Human-First Cooperative Control & Two-Tier Realtime `Guardian`

1. **Background-First Dispatch & Non-Activating HUD**:
   - Where target apps support targeted event posting (`CGEventPostToPid`, `AXPress`, UIA `InvokePattern` / `ScrollPattern`), actions execute without warping the user's physical OS cursor.
   - The Tauri HUD pill uses `NSPanel` (`.nonactivatingPanel`, macOS) and `WS_EX_NOACTIVATE | WS_EX_TOPMOST` (Windows), preserving keyboard focus so the user can type steering refinements (`"use the blue template instead"`) while `open-skydive` works in another app.
2. **Magic-Tagged Synthetic Input & `< 5 ms` Physical Yield**:
   - Every synthetic event carries a 64-bit session magic tag (`0x534B5944_49564531` XOR per-boot nonce) in `CGEventSourceUserData` (macOS) or `MOUSEINPUT/KEYBDINPUT.dwExtraInfo` (Windows).
   - `PhysicalInputMonitor` inspects incoming low-level HID/event-tap streams:
     - **Tagged event** -> recognized as self-generated; ignored by yield detector.
     - **Untagged physical mouse move or keystroke** -> pauses execution queue in `< 5 ms`, displays `Paused — move finished to resume` pill, and yields pointer ownership cleanly.
     - **Double `Esc` within `1,000 ms`** -> immediate hard stop across all active sessions, releasing any held modifier/mouse buttons (`release`).
3. **Decoupled Cursor Speeds**:
   - Users and hosts independently choose `Deliberate` (easy to follow/teach), `Balanced` (default), or `Fast` (instantaneous workflow execution) without slowing model inference.
4. **Two-Tier Synchronous `Guardian` Safety Stack**:
   - **Tier 1 (`< 2 ms`, deterministic local + server rules)**: Blocks self-control of `open-skydive` / password managers / OS keychain / terminal `sudo rm` patterns, detects `AXSecureTextField` / `IsPassword` password inputs before `text` injection, and flags external send/delete/payment UI buttons (`Send`, `Delete Permanently`, `Pay`, `Submit Order`, `git push --force`).
   - **Tier 2 (`~180–250 ms` parallel minimal-effort Terra check + `GuardianCard`)**: Escalated actions pause at the exact target coordinate and render a non-modal `GuardianCard` right next to the button (or delegate an approval request to the managing host via `Host RPC`) with a 1-click `Approve` / `Cancel` control.

---

## 4. Multi-DPI & Multi-Monitor Coordinate Contract

To prevent Retina (`2x`) and Windows fractional scaling (`125%`, `150%`, `175%`, `200%`) coordinate drift:

1. **Canonical Model Coordinate Space**:
   - Every captured display frame sent to `gpt-6.1-terra` uses **normalized `[0.0, 1000.0] × [0.0, 1000.0]` coordinates** scoped to the active `display_id` (with pixel-space fallback accepted by the DSL parser when `coord_mode = "logical_px"`).
2. **Exact Per-Display Transform Table**:
   - `skydive-platform` maintains live display topology listeners (`CGDisplayRegisterReconfigurationCallback` on macOS; `WM_DISPLAYCHANGE` / `GetScaleFactorForMonitor` + `SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)` on Windows).
   - Converts `(display_id, norm_x, norm_y)` -> exact global logical/physical desktop coordinates (`CGPoint` on macOS; `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` `0..65535` virtual-desktop space on Windows).
