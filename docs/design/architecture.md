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
| GitHub Copilot API — `gpt-6.1-terra` (default; `SKYDIVE_MODEL` override; `low` baseline) |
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

- **Immediate Per-Line Dispatch**: As `skydive-copilot` reads `response.output_text.delta` events over persistent `ws:/responses` (or HTTP/2 SSE fallback), every completed `\n` line is parsed into a strongly typed `CommandBody` (including native OS fast-paths `open_app`, `focus_app`, `open_uri`, and single-turn local assertion `verify_uia`), checked by `Guardian` Tier-1 (`< 2 ms`), and pushed to the client as `computer.commands` (`op: "ready"`). By the time the model emits `text "=SUM(B2:B48)"`, the client's virtual cursor has already glided to `(318, 942)` and switched sheets.
- **Interruption**: The session owner polls controls before model deltas. A cancellation retires the old batch independently of the display generation and invalidates pending approvals. See [control and speech semantics](protocol-and-host-integration.md#23-interrupting-a-turn).
- **Effort and verification**: The default remains `low`, escalating to `medium` on recovery. `SKYDIVE_ADAPTIVE_LOOP=1` selects `none` on routine requests without temporal previews or inspection context, omits their previous keyframe and challenges an unverified terminal after selected edits or activations. On moving screens it retains temporal evidence and can [refresh a stalled decision once before the first command](protocol-and-host-integration.md#23-interrupting-a-turn). Effort is changed on the request clone, not the stored prefix. `SKYDIVE_INSTANT_ROUTER=1` is independent; the same Guardian gate applies on both paths.
- **[Continuing a result check](protocol-and-host-integration.md#continuing-a-result-check)**: If the verifier asks to wait or inspect, give the primary one deliberate decision on the newer observation instead of first asking for a routine answer and then challenging it again. No timer, observation or model other than the primary can declare success.
- **One command producer**: The primary acts on the new observation after a visual wait. The independent reviewer can challenge a result, not dispatch input. The [second-model experiment](../research/miniskydive-realtime-comparison.md#live-one-step-watch-experiments) is retired.
- **Experimental boundaries**: Only the [replay build](evaluation-and-benchmarks.md#matched-realtime-replay) needs the three isolated turn profiles. The executor negotiates visual control per goal; without that capability it rejects tracking and cue commands. With it, `VisualFeedback` checks frame identity, track loss and gesture order before ordinary dispatch. Neither window activity nor extra motion sampling enables those commands.
- **Adaptive Effort Tiers**:
  - **Acting and review**: The default actor and independent reviewer each request `low`. The standalone service can select their baselines separately using `SKYDIVE_ACTOR_EFFORT` and `SKYDIVE_REVIEW_EFFORT` (`low`, `medium`, `high`). Clients cannot change these settings. `SKYDIVE_MODEL` selects the model advertised by the remote handshake and used in both request paths.
  - **Resident evaluation service**: With `--device-login --eval-pool`, a private Unix control socket adds immutable, separately metered SkyLink lanes without restarting the provider. The operator selects a lane; a benchmark worker owns only the current session and its usage interval. Device authorization remains in the independent process, with a validity-checked lease for each upstream request. See [evaluation service lifecycle](../../benchmarks/osworld_adapter/README.md#adding-policies-without-another-device-grant).
  - **Ambiguity / `nack` / error / empty-turn escalation**: A retry can raise `low` to `medium`; it never reduces `high`. Clean settlement restores the configured actor baseline. An isolated review does not inherit the actor's transient escalation.

### Engine 2: Persistent GPU Capture Ring, Settlement Detection & Zero Self-Occlusion

1. **Zero-Cold-Start Capture**:
   - **Windows (Implemented)**: `DXGI Desktop Duplication + D3D11` (`IDXGIOutputDuplication` -> reusable staging `ID3D11Texture2D`, `DxgiD3d11Capture`) feeding a dedicated 30 fps `PersistentCaptureRing`, with automatic `LastPresentTime`/black-frame/`DXGI_ERROR_ACCESS_LOST` fallback to `Win32DesktopCapture` (GDI); optional `Windows.Graphics.Capture` (`WGC`) fallback planned for HDR/per-window scenarios.
   - **macOS (Implemented -> Planned Upgrade)**: Currently uses `CoreGraphics` excluded-window capture (`CGWindowListCreateImageFromArray` + `NSWindowSharingNone`); upgrading to continuous 30 fps `ScreenCaptureKit` (`SCStream` + `IOSurface` + `SCContentFilter`) is scheduled in Stage 10.
   - A [saturated capture ring](../research/miniskydive-realtime-comparison.md#continuous-capture-and-direct-read-priority) skips background ticks while a cache-bypassing pull or another display's direct read is in progress. An already admitted read may finish. Cached reads remain available and only the last outstanding caller releases priority, including on errors.
2. **Hardware Self-Occlusion Exclusion (Critical Invariant)**:
   - On macOS, HUD and Overlay windows set `NSWindowSharingNone` (`sharingType = 0`) and register their `CGWindowID`s in the excluded capture list (and `SCContentFilter` once upgraded).
   - On Windows, both HUD and Overlay `HWND`s call `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` (including the standalone `skydive-desktop --overlay-daemon` UDP bridge auto-spawned by `skydive-mcp`).
   - Result: Users see rich glowing boxes, arrows, ink, and the animated virtual cursor on screen, while `gpt-6.1-terra` always sees an unoccluded desktop.
3. **Zero-WebP Perceptual Visual Settlement Detector (`16×16` Grid)**:
   - Divides each captured RGBA frame into a `16×16` grid (256 tiles) and hashes six-bit luma directly on raw RGBA (`diff_rgba_frame`) without paying WebP encode costs during settlement polling. Compute the [tile edges once per frame](../research/miniskydive-realtime-comparison.md#settlement-without-changing-the-samples). Sampling starts at the image origin, not at each tile; neither an uneven tile nor a partial last row changes the sampling phase.
   - A successful mutation starts a scoped observation while the model can still be generating. A later mutation replaces that worker. Samples must be newer than the action and the preceding sample; changes wake interruptible waits. An embedding host can signal `ax_wakeup_handle` to wake a poll. The bundled hosts do not connect native AX/UIA listeners. A wake is [not proof of completion](../research/miniskydive-realtime-comparison.md#reduced-core-and-the-settlement-floor).
   - Carry the masked final frame and its settlement thumbnail together into publication. A post-stream refresh replaces both, even when the thumbnails match. Only a distinct older thumbnail can become motion context. Never reuse this pair as a fresh capture, a privacy decision or a target preflight.
   - Polling starts at 33 ms and backs off to four intervals on quiet frames. Require two stable samples after at least 50 ms. Clicks and Space wait for change or the 800 ms deadline. A standalone `sleep` instead observes for the requested wait (capped at 350 ms, with at least one poll); it cannot shorten a pending activation check. On timeout, bypass the cache and require a fresh sample. A pull has its own one-second timeout; a stale or unauthorized capture is not proof of success.
   - **Optional window activity** (`SKYDIVE_WINDOW_ACTIVITY=1`): probe the foreground window immediately after an input and check activity against the window supplying the privacy snapshot. A positive busy reading binds that local identity. Poll only its activity while busy; missing status cannot clear it. Once idle, pull a new frame past the idle timestamp and require visual stability again. Only after observing busy do read costs count toward the polling interval. Changing windows, losing the bound identity, or reaching the deadline without fresh stable evidence fails the observation. A provider without a signal keeps ordinary visual settlement. This does not change explicit button sequences, private mode, visual control, passive sleeps or read-only refreshes.
   - Recheck the target neighborhood after pacing and before dispatch. A moved target or an unconfirmed repeated activation produces `stale_frame` and a fresh inspection. This is a pixel-change guard, not proof of the application's semantic state.
   - For [explicit button sequences](protocol-and-host-integration.md#explicit-button-sequences) only, a trusted caller supplies the ordered button labels and minimum gap. The executor owns the remaining steps and compares the actual hit with the original AX object or UIA runtime ID. Capture workers get only the original app, window identity, bounds and display generation. Validate that scope on the same snapshot used for masking and on each local verification. Never infer permission to repeat from coordinates, elapsed time or a changed image.
   - After a different hit, require a newer decision and the original object. Only confirmed invalidation retires it early; do not use a retry count as evidence. Report dispatch progress locally, marking uncertain delivery as unknown. After the last authorized click, expiry, changed feedback tiles and a busy window share **one** fresh verification, never another activation. Recheck physical takeover before a result or inspection can prompt another turn.
   - With an accessibility provider, bind keyboard input after a pointer selection to the pre-selection foreground application for that batch. A change or loss of application identity triggers `window_changed` and a fresh decision. A stable button image alone cannot establish keyboard focus. This is an application-name check, not a same-application window or field identity guarantee.

### Engine 3: Temporal Vision Bundle, Persistent `ws:/responses` & Local VFS Memory

To give `/responses` **temporal awareness and long-horizon memory** while keeping token cost and prefill latency minimal:

1. **Append-Only Text Prefix (95% KV-Cache Hit Rate)**:
   - Historical turns in `input[]` are **never** mutated and **never** retain old `input_image` blobs, paired with a stable `prompt_cache_key: "open-skydive-v1"`.
   - Once step $t$ finishes, its images are evicted from the rolling context and replaced by a deterministic compact record (e.g., `[Step 4 | app=Excel | executed: click(318,942), text("=SUM(B2:B48)") -> settled in 92ms]`).
   - System instructions (OS-specific for Windows/macOS/Linux), DSL grammar, Turn 0 `[Desktop state]` (visible window list), and steps $1 \dots t-1$ form an **immutable byte-identical prefix**, maximizing `gpt-6.1-terra`'s automatic prompt cache. Periodic sliding-window compaction (`compact_if_due()`) runs every `K = 48` turns.
2. **Adaptive Tail Vision Bundle**:
   - Only the final user observation item in `input[]` carries `input_image` parts (accompanied by HTTP/WS header `Copilot-Vision-Request: true`):
     - **Standard turns**: An available earlier same-display, same-generation keyframe (`detail: "low"`), current WebP (`detail: "high"`, `1280px` default width) and optional matching inspect crop or bounded AX/UIA summary. Byte-identical previous keyframes are omitted; speech and motion evidence is independent. The adaptive policy can omit the earlier keyframe on routine turns.
     - **Temporal cues**: Up to three timestamped low-detail previews (a speech anchor and up to two motion samples) precede the current frame. On a delayed speech notification, prefer an authorized same-generation decision frame up to 100 ms before onset over a late pull. Never append these images to step history or start a desktop archive.
     - **Time-spaced selection**: Pick at most one distinct thumbnail from each half of the last decision interval, nearest the one-third and two-thirds timestamps, with a three-second selection horizon. Exclude duplicate endpoints. Label historical frames relative to the current sensor timestamp and distinguish its crop from a later frame. Only a request containing motion receives tracking guidance.
     - **Optional sampling between decisions**: `SKYDIVE_MOTION_SAMPLING=1` on the executor supplements post-action evidence during model waits after a visible change or idle wait. Incoming commands take priority. Poll again after 200 ms of motion or 400 ms of quiet, without triggering model requests. Keep at most 12 changed thumbnails locally, with a 320 px long edge. Discard the window on cancellation, capture failure or a display change. This is independent of server reasoning policy and off by default.
     - **Opt-in [visual controls](protocol-and-host-integration.md#visual-controls)**: `SKYDIVE_VISUAL_CONTROL=1` replaces the sparse window on eligible goals with up to 60 authorized thumbnails over three seconds, targeting a 50 ms sampling interval. Actual cadence depends on capture and privacy checks. Replay the interval from the decision frame when available. Velocity centers a bounded search; only a new pixel match can move the pointer. Reject weak or ambiguous matches, gaps over 250 ms and expired tracks. During a brief occlusion, the tracker can keep searching without moving, publishing coordinates or accepting an activation. Send only the ordinary bounded preview set and a numeric measurement tied to the current image, never the local buffer.
     - **Late tracking points**: While no object is selected, seed up to six anonymous paths at first changes in previously quiet regions. Match on a CPU worker using the existing authorized thumbnails. A late `track` can use a path only to propose a displacement when the ring no longer covers the original point. Check the seed against the decision image, the requested patch against the last sample and a fresh pull before moving. Discard paths on a major transition or loss of scope. Neither preparation nor a forecast has input authority.
     - **Settled endpoints**: After motion and 200 ms of uninterrupted rest, report a current stationary measurement. Rest never extends input authority. At eight seconds from the original frame, retain only observation until a fresh decision. Before expiry, verify the explicit click against the current position and the item's surrounding visual context after pacing. Identical buttons do not establish identity across reordering. Loss stops pointer output, not the remaining authorized motion previews.
     - **Visual decision budget**: Bound eligible moving-screen decisions by the eight-second tracking lifetime, including same-host queue time. A dedicated replacement state allows one fresh observation, then stops the goal if the replacement also expires before its first command. After a passive wait, two distinct recent motion previews can replace a previous keyframe older than three seconds. Preserve the current image, speech, inspection, verification and repair evidence. See the [decision-age audit](../research/miniskydive-realtime-comparison.md#decision-age-audit).
     - **Motion sampling clock**: [Schedule the next track sample from the measurement](../research/miniskydive-realtime-comparison.md#tracking-after-a-delayed-sensor-read), not time spent queued before it. Credit delivery time but never backdate a cached sample before the read request. Leave input, gap and lifetime checks on the original sensor timestamps.
     - **Position feedback**: With no active track, quiet screens back off to 100 ms polling. For short drags, compare a dense 15x15 patch at the grab point against the settled thumbnail. Refine an unambiguous match locally using a 7x7 center and channel differences to keep a stationary rail from masking small movements. The destination is matched independently. Compare only consecutive validated measurements to flag a persistent gap per axis. Neither the estimates nor local pixels are appended to step history.
     - **Gesture boundaries**: The actor and executor share a [batch-local gesture state](protocol-and-host-integration.md#visual-controls). Require fresh model decisions between dependent movements. Allow at most two disjoint strokes and recheck the whole second path locally after the first release. A drag with a held key can return a cumulative position estimate. Only the primary receives the fresh verification turn; input delivery is not grasp or placement evidence.
     - **Actor turns**: `curr_screen` uses high detail. The previous keyframe (normally low detail), cursor crop and bounded AX/UIA summary are optional and never appended to history. During layout or content repair, the original reference replaces the previous keyframe at high detail. It is labeled as a comparison, never a source of click coordinates.
     - **Independent review**: The current screen and optional bounded pre-edit reference use high detail, without actor history or claims.
3. **Copilot `ws:/responses` Primary Transport + Pre-Warming & Fallback**:
   - [Standalone sign-in](../../README.md#standalone-copilot-sign-in) uses the OS credential store only for the approved GitHub device grant. The CLI, desktop and live lab obtain short-lived Copilot leases through an in-memory cache. Concurrent callers share a refresh, which rereads the store and advances the connection generation. Check for revocation again after the fetch. Environment overrides require their own token. No automatic device prompt, plaintext file, or fallback from host delegation to a local login.
   - On macOS, `doctor` searches the user keychain for metadata only. The [lab executable](../../README.md#reuse-keychain-access-in-local-macos-experiments) disables Keychain interaction for saved-login runs, including renewals. Only `authorize-keychain` without `--check` invites a prompt. A successful interactive read must survive a fresh `--check` process. Matching signing requirements alone do not establish access. macOS owns the decision; no copy of the long-lived grant is shared across executables.
   - `CopilotResponsesClient` maintains a persistent **`wss://api.githubcopilot.com/responses`** WebSocket connection sending `type: "response.create"` frames (opt-out via `SKYDIVE_TRANSPORT=http`), sending `Editor-Version`, `Copilot-Integration-Id`, and `Copilot-Vision-Request: true` headers.
   - If the WebSocket connection or send fails **before any executable command delta is emitted**, `stream_turn` can fall back to HTTP/2 `POST /responses` SSE. Only completed responses return their sockets to the pool. An interrupted stream cannot leave unread commands for a new turn.
   - If the response receiver closes, cancel the request even when there is no upstream data. Do not retry or fall back. Drop an unfinished socket and release the pool lock; the next request may need a new handshake. A receiver deliberately collecting usage stays active. Closing a local receiver does not undo a delivered action or cancel a provider charge.
   - A `response.completed` SSE event ends the response immediately. Flush its final DSL line once and report its usage. Do not wait for an HTTP trailer or append later deltas. A partial text delta alone is not a command boundary.
   - [First-input and request timing](evaluation-and-benchmarks.md#first-input-request-timing) are opt-in, process-local measurements. Join client parse, actor approval and executor receipt for the same input without waiting for provider completion. A separate callback reports attempts on return or cancellation, including turns without a mutation. Neither probe changes a prompt, retry, deadline or approval.
   - Authenticated desktop, MCP and standalone server processes prewarm and keep the connection alive. Voice onset may also prewarm a socket without submitting an interim transcript. A text-only socket cannot carry a later image request without a new vision-enabled handshake. Socket retries reuse one serialized `response.create` message; HTTP fallback preserves the original `stream: true` request.
4. **Local Encrypted SQLite VFS & Paginated Long-Horizon Memory (Planned — Stage 11)**:
   - Four consecutive successful single-click steps alternating between two targets append a progress-check hint to the latest step only. This does not suppress input or declare failure.
   - Compaction retains user steering instructions in order, the latest 16 records and the last acknowledged input batch for the current instruction. A recovery view keeps the same receipt alongside its three recent items. Keep the original item once, never a reconstructed action or an extra screenshot. The checkpoint identifies the most recent save shortcut attempt, not a verified file write.
   - The current observation carries bounded goal state separately from immutable history: reported outstanding work and output counts, transient versus unsupported obstacles, repeated unchanged frames, and recent address-bar host churn. The final fifth of the advertised turn budget prompts saving and verification. No report grants permission or changes official scores.
   - Live Act sessions check terminal proposals in a separate read-only pass using the same model, the original goal and steering, and the current frame. At the first state-changing batch, freeze a reference from the **pre-action** screen. A work-area click or drag gives a title strip plus a crop around its starting point (up to 1024 x 386 pixels total). For keyboard and title-strip actions, use a reduced overview (up to 768 x 512) so the original layout is still visible. If the initial view is unavailable, never substitute a later result. The reference is volatile, never added to history, and cleared on a new goal, steering, barge-in or completion.
   - A layout or content discrepancy keeps the original available across navigation until a subsequent completion check supersedes it. Changing the viewport or passing a progress check does not establish that a misplaced object moved back. Compare document identity and visible labels, not screenshot coordinates. Requested moves, copies and already-satisfied goals do not require a corrective edit.
   - The checker sees neither the proposed answer nor the actor's action transcript. Only one recognized verdict is accepted. Reviewer actions never reach the executor. A contradictory checkpoint blocks completion through any retry on that observation. Omission does not clear an earlier output tally: for multiple items or an outstanding discrepancy, the checker must independently report the count of visibly verified results. A disagreement calls for read-back, never automatic creation or deletion to meet a model estimate.
   - A live Act goal can receive up to two read-only inventories while there is still time to correct and recheck. An acknowledged save or substantial non-URL submission, a stalled tally or unfinished work at the midpoint can prompt the first. A separate opportunity in the final fifth of the planning window catches late omissions. `SKYDIVE_CHECK_WINDOW` can hold these landmarks fixed across different client budgets; actual remaining turns are never inflated or hidden by a fictitious deadline.
   - The inventory can identify missing objects, changes to protected content or layout, a wrong destination or a failed method. A smaller actor estimate does not shrink the scope before independent reconciliation. Returning to a previously reported count after a decline is not new progress and does not postpone the check. Replanning, empty settlements, history compaction and later views cannot silently change the independently established scope. Only user steering resets it.
   - For an explicitly ordered set, an independent partial check can return the missing positions in the user's list. Only a bounded set of validated numbers reaches the actor, never free-form reviewer text or executable actions. The actor must recheck the current destination, preserve correct items and address only confirmed gaps. Neither a count nor a list of gaps can authorize a mutation or approve completion.
   - After an acknowledged save shortcut, substantial non-URL text input, an unresolved batch or a finding of missing objects or outputs, the completion pass requires a [counted read-back](protocol-and-host-integration.md#1-line-streamed-action--annotation-dsl-skydive-protodsl). Later successful navigation does not waive it. A full-looking subset cannot silently replace a larger reported set.
   - If substantial input is submitted with Enter (including Enter in the next batch), the first response can be an echo or an operation receipt. A full read-back on that surface is provisional: withhold completion and the same submission, and request a separate read-only view of the destination. A perceptibly different observation allows independent checking, not automatic approval. If the actor already revealed a separate result, no additional inspection is required. Ordinary typing, saving alone, navigation and already-satisfied goals do not by themselves impose this extra view. No filesystem, evaluator or reference-answer access is granted.
   - Neither `done` nor `fail` can overturn a rejection on the same screen. A stamped rejected frame requires a strictly later observation, even after successful input. An input can change the desktop; a read alone cannot. Keep the rejection alongside AX/UIA context. An unchanged rejected view already uses recovery effort, so the server does not immediately ask the actor again.
   - For a [read after a disputed result](protocol-and-host-integration.md#another-look-after-an-independent-rejection), a small update can matter even if the whole screen still looks similar. Compare changes on the existing 64 by 36 fingerprint grid. Hold only a transient bit mask for one inspection, not another screenshot. Never use the mask to verify success, authorize input or relax a destination read-back.
   - A proposed save to a different name in the same format is deferred. The check recognizes literal destinations and a simple local name bound to a quoted path immediately before the save, without evaluating expressions. Live Act sessions check whether a separate output is requested in an isolated read-only pass. An in-place verdict continues to withhold the same source/destination pair on retries. A copy verdict neither dispatches the proposal nor verifies completion. No path is rewritten.
   - Repeated acknowledged long inputs, navigation runs without edits, and recent host churn can trigger a short recovery context. Address-bar host fingerprints are computed before display truncation and counted only after successful receipts. For acknowledged text followed by Enter, the next settled observation also supplies a bounded, in-memory brightness and edge fingerprint. Three equivalent results for the same submission in the recent window defer another replay for up to five observations, including dependent commands such as Enter. Different results, missing frames and typing alone do not establish a stalled submission. Fingerprints and the initial reference never enter prompt history; steering resets the guard.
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
   - In Act mode the server treats Select All, Shift navigation, drags, double-clicks and context-menu choices as possible selection changes. It withholds replacement input and the dependent tail until a fresh frame, without retrying on the stale view. Copy and ordinary single-click field entry need no extra turn. The actor must check the actual range and propose any edit again; withheld input is never replayed.
   - The native executor can also recognize a menu item through an AX/UIA hit test or indexed node, without matching localized labels. If the server could not see the menu, the executor reports a failed receipt for the withheld edit and skips its tail. A screen-only client cannot distinguish an isolated menu-bar click from ordinary field focus without a preceding menu gesture.
   - Native drags validate both endpoints on the active display before pressing the left button. Each tagged movement checks the physical interrupt flag and display generation. Cancellation, takeover or failure releases the button in place. Injectors without drag support report an error rather than acknowledging two cursor moves as a drag.
   - Before each sub-step, `ClientExecutor` checks `(active_window_pid == expected_pid) && (dirty_ratio < 0.35) && (!modal_alert_appeared)` and enforces `DisplayFrameFence` generation checks (Stage 10), aborting remaining commands immediately via `computer.input.nack`.

### Engine 5: Human-First Cooperative Control, Input Guards & Two-Tier Realtime `Guardian`

1. **Non-Activating HUD, Overlay Daemon & Background-First Dispatch**:
   - The Tauri HUD pill uses `NSApplicationActivationPolicyAccessory` + `NSPanel` `.nonactivatingPanel` (macOS) and `WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW` + `SW_SHOWNOACTIVATE` + startup foreground focus restoration (Windows).
   - External MCP hosts (e.g. Codex / Claude / PM Studio) automatically receive a live click-through desktop overlay via `skydive-desktop --overlay-daemon` (UDP `127.0.0.1:19425`, auto-hiding after 15 s idle).
   - Planned upgrades: UIA `InvokePattern`/`ValuePattern` and macOS `CGEventPostToPid`/`AXPress` background-first dispatch, plus **`InkTracking`** (anchoring screen annotations to target window bounds so boxes/platters move with dragged windows).
2. **Magic-Tagged Synthetic Input & `< 5 ms` Physical Yield**:
   - Every synthetic event carries a 64-bit session magic tag (`0x534B5944_49564531` XOR per-boot nonce) in `CGEventSourceUserData` (macOS) or `dwExtraInfo` (Windows).
   - `PhysicalInputMonitor` (`WH_MOUSE_LL`/`WH_KEYBOARD_LL` on Windows with 6 px jitter deadzone and post-injection cursor rebound filtering; `CGEventTap` on macOS) ignores tagged/injected events, pauses execution in `< 5 ms` on untagged physical motion/keystrokes, and unconditionally aborts + runs `release_all()` on double-`Esc` within `1,000 ms`.
   - A [held key](../../crates/skydive-platform/src/held_key.rs) belongs to the goal future and its current batch. Native injectors retain the exact virtual key code after posting a tagged down event and reject ownership of an already pressed key. An explicit release or interrupted goal posts the matching key-up. The executor monitors holds even between model lines; the watchdog is not a hard real-time OS guarantee.
   - Recheck takeover after the terminal sensor read, before reporting Act success. An interactive host can pause and resume from a fresh inspection; a headless task returns `PausedByUser`. A [retired terminal](protocol-and-host-integration.md#23-interrupting-a-turn) cannot close a later turn.
   - The macOS input monitor reports readiness from a one-shot run-loop entry observer. This lets an immediate shutdown stop the active loop before joining the worker, without polling or waiting for the first physical input.
3. **Real-Desktop OS Input Guards (Planned — Stage 10)**:
   - **`SecureInputFocus`**: Check macOS system-wide `IsSecureEventInputEnabled()` alongside per-control `AXSecureTextField` / UIA `IsPassword` / `ES_PASSWORD` before injecting any text or hotkey.
   - **`PeriodSubstitutionGuard`**: Guard against macOS system text-substitution interference ("double-space to period", smart quotes/dashes) during synthetic typing.
4. **Decoupled Cursor Speeds & Two-Tier Synchronous `Guardian` + `ClickPacing`**:
   - Users independently pick `Deliberate`, `Balanced`, or `Fast` cursor speeds without slowing inference.
   - **Tier 1 (`< 2 ms`, deterministic rules)**: Blocks self-control of `open-skydive` / password managers / OS keychain / destructive shell commands, blocks password-field text injection, and flags external send/delete/payment triggers.
   - **Tier 2 (Classifier + `ClickPacing` + `GuardianCard`)**:
     - **Lightweight `ClickPacing` (Planned — Stage 10)**: For medium-risk clicks, displays a brief near-cursor countdown ring/pill before committing; any physical mouse movement or `Esc` cancels immediately without requiring a full dialog click.
     - **Full `GuardianCard` / Host RPC Approval**: High-impact irreversible actions pause at the target coordinate and surface a 1-click `Approve Once` / `Session` / `Cancel` card (or delegate to `host.request_approval`). [Disputed input repeats](protocol-and-host-integration.md#repeating-a-disputed-input) are single-use. The interactive executor binds the window and actual target before presenting that decision and rechecks them at dispatch. A pending check is not an empty model reply and cannot start an automatic retry.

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

---

## 6. Planned Next-Wave Enhancements (Stages 11.4 – 11.6)

### 6.1 Pre-Encode Privacy Masking (`SecureFieldMask`) & Private Mode (Stage 11.4)
- **Pixel-Level Password Redaction (Fail-Closed)**: Prior to WebP/JPEG encoding in `skydive-platform/src/capture.rs`, query OS AX/UIA (with short per-call timeout and cached TTL) for the focused element and visible password fields (`AXSecureTextField` / UIA `IsPassword` / `ES_PASSWORD`), blacking out their pixel rectangles before any image leaves the client. If Accessibility permissions are missing or a web page (`AXWebArea`) cannot be verified free of password fields, fail closed by holding the frame and displaying a clear overlay notice.
- **Private Mode (Single-App Isolation)**: When scoped to a single `target_app`, mask out all pixels outside that application's window bounds and restrict AX/UIA inspection strictly to that process; never fall back silently to full-display capture.

### 6.2 Zero-Model `InstantRouter`, Indexed AX Commands (`#N`) & `StreamGuard` (Stage 11.4)
- **`InstantRouter` (`< 25 ms`, Zero-Token Fast Path)**: Match high-frequency unambiguous requests (`scroll up/down [N|page]`, `next/prev tab`, `zoom in/out`, `open <app|url>`, `press <chord>`, `click/double/right click`, `again / a little more`) directly into standard DSL lines inside `SessionActor` before invoking any LLM—passing every matched action through the exact same `Guardian` safety gate and execution mode. Browser-specific shortcuts (`find`, `back`, `forward`, `reload`, `new_tab`) are gated by `is_browser(frontmost_app)` so IDE/mail shortcuts are never misfired.
- **Indexed Semantic Element Commands (`click #N`, `text #N "..."`, `focus #N`)**: Assign compact `#N` handles to compacted AX/UIA nodes from Stage 10.2 so models can target controls semantically via background-first OS dispatch (`InvokePattern` / `ValuePattern` / `AXPress`) without pixel drift or window-occlusion failures.
- **`StreamGuard` Exactly-Once Reconnect & Divergence Protection**: Track `(attempt, offset)` and already-dispatched DSL lines across `ws:/responses` reconnects or HTTP/2 fallbacks; emit only new lines beyond the executed prefix, and immediately halt the turn (`diverged`) for fresh observation if a retried stream disagrees with already-executed commands.

### 6.3 On-Demand Same-Provider `Tier2SafetyClassifier` & Multi-Provider Adapter Layer (Stages 11.4 – 11.5)
- **On-Demand Fast `Tier2SafetyClassifier` (Stage 11.4)**: Keep `< 2 ms` Tier-1 deterministic rules as the zero-latency path for routine actions. Trigger the live Tier-2 fast model **only** when Tier-1 flags a medium/high-risk or ambiguous action, sending compact text context (DSL + window title + target control + surrounding text, no redundant full-screen image) for `200–400 ms` classification:
  1. **Explicit override**: `SKYDIVE_GUARDIAN_MODEL=<provider:model>` (e.g., local `ollama:` or dedicated fast model).
  2. **Default same-provider fast tier** (zero extra API keys required): `copilot:` -> `gpt-5.4-nano` (`effort: none`); `openai:` -> nano/mini tier; `anthropic:` -> Haiku tier; `gemini:` -> Flash-Lite/Flash tier; `qwen:` -> `qwen-flash`/`qwen-turbo`; `zhipu:` -> `glm-4-flash`; `kimi:`/`minimax:`/`deepseek:`/`ollama:` -> same-provider fast tier.
  3. **Fail-safe fallback**: Any timeout (`> 1200 ms`), parse failure, or unavailable model defaults to `ConfirmRequired` (`GuardianCard`)—never silently allowing risky actions.
- **Thin Multi-Provider Adapter Layer (`vendor:model`, Stage 11.5)**: Extend `TurnRunner` with zero-SDK HTTP/SSE adapters while preserving GitHub Copilot `ws:/responses` as the default primary path:
  - **Global providers**: `copilot:` (default), `openai:`, `openrouter:`, `anthropic:`, `gemini:`, `ollama:`, `lmstudio:`, `vllm:`, `openai-compatible:`.
  - **China-market OpenAI-compatible presets** (built-in Base URLs with `*_BASE_URL` override for CN/global/enterprise endpoints):
    - `qwen:` (`https://dashscope.aliyuncs.com/compatible-mode/v1`, `DASHSCOPE_API_KEY`) — multimodal vision + GUI grounding; supports `enable_thinking: false` for fast-loop TTFT.
    - `zhipu:` (`https://open.bigmodel.cn/api/paas/v4`, `ZHIPU_API_KEY`) — GLM-V vision planner + `glm-4-flash` Tier-2 classifier.
    - `kimi:` (`https://api.moonshot.cn/v1`, `MOONSHOT_API_KEY`) — multimodal vision planner.
    - `minimax:` (`https://api.minimax.chat/v1`, `MINIMAX_API_KEY`) — multimodal vision planner (CN/global URL override).
    - `deepseek:` (`https://api.deepseek.com/v1`, `DEEPSEEK_API_KEY`) — capability-checked (`supports_vision` flag; surfaces clear diagnostic for text-only models and supports AX-text mode / Tier-2 text safety).
  - **Automatic capability negotiation**: Per-provider capability table handles `supports_webp` (automatic WebP -> JPEG transcode for gateways that reject `image/webp`) and provider-specific non-thinking / low-effort parameters.

### 6.4 Dynamic Screen Throttling, Diagnostics & Offline Clock Benchmarks (Stage 11.5)
- **Busy-Screen Dirty-Region Throttling**: Extend `SettlementDetector` to track persistently animating dirty regions (e.g., playing video, tickers, ad banners) and suppress redundant frame uploads when changes remain confined to known animated regions while the AX/UIA tree is unchanged.
- **Target-First Visual Preview**: Fly the virtual cursor and render a preview halo while Tier-2 safety checks or `ClickPacing` evaluate, cutting perceived time-to-pointer feedback by ~300–400 ms.
- **Diagnostics, Per-App Notes & Visual `Dry-run`**: Add `skydive-cli doctor [--ping]` + secret-free `readiness.json` for external agent self-diagnosis, per-app custom instructions (`~/.open-skydive/app-notes.json`, scoped strictly to the active app and never bypassing safety), first-class visual `Dry-run` mode (full planning + virtual cursor preview without OS input injection), and a local macOS self-signed identity script (`make app-stable`) to preserve TCC grants across dev rebuilds.
- **Offline Deterministic Clock Benchmark (`skydive-lab bench-speed`)**: Measure 6 deterministic clocks (`endpoint`, `feedback`, `pointer`, `action`, `answer`, `done`) plus `frames_to_model` against an offline simulated `FixtureApp` (including busy-screen banner noise) for zero-flakiness latency regression gating.
