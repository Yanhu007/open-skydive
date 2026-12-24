# Workspace Layout, Implementation Roadmap & Validation Lab

<!-- Last verified: 2026-12-17 -->

## 1. Cargo Workspace & Application Layout

```text
open-skydive/
├── Cargo.toml                      # Workspace root (shared lints, release LTO, tokio/serde/tracing versions)
├── crates/
│   ├── skydive-proto/              # Zero-IO wire types, streaming DSL parser, Host RPC schemas
│   ├── skydive-transport/          # RealtimeTransport: local channels + StreamMux & remote HTTP/2 WS binary mux
│   ├── skydive-platform/           # OS abstraction traits + ClientExecutor + 16x16 settlement + DPI + Trace/Recorder
│   │   ├── src/macos*.rs           # CoreGraphics excluded capture, CGEvent+UserData, AXUIElement, CGEventTap
│   │   └── src/windows*.rs         # DXGI+D3D11 + GDI fallback, WDA_EXCLUDEFROMCAPTURE, SendInput, IUIAutomation, hooks
│   ├── skydive-guardian/           # Tier-1 (<2ms deterministic probe) & Tier-2 (classifier + approvals)
│   ├── skydive-copilot/            # Device Code / Host RPC auth, persistent ws:/responses + HTTP/2 SSE fallback, KV-cache
│   ├── skydive-server/             # Axum + Tokio orchestrator (embedded Sidecar or standalone remote server)
│   ├── skydive-mcp/                # MCP Server (stdio + Streamable HTTP), Host RPC bridge, overlay UDP bridge, skydive-cli
│   └── skydive-lab/                # Cross-platform deterministic GUI harness + eval-grounding/safety/waa benchmarks
├── apps/
│   └── skydive-desktop/            # Tauri v2 shell: non-activating HUD pill + 60/120fps overlay + --overlay-daemon
├── benchmarks/
│   └── osworld_adapter/            # Universal Python Agent adapter for OSWorld, OSWorld 2.0, and WindowsAgentArena
└── docs/
    ├── research/
    │   ├── openai-skydive-investigation.md
    │   ├── miniskydive-realtime-comparison.md
    │   └── fast-loop-model-benchmark.md
    └── design/
        ├── architecture.md
        ├── protocol-and-host-integration.md
        ├── implementation-roadmap.md
        ├── implementation-checklist.md
        └── evaluation-and-benchmarks.md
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

### Phase 1 (Completed Core MVP — Visual + Streaming Actions + Dual-OS Native + `ws:/responses` + GPU Overlay + Multi-Host MCP)

All nine Phase 1 tracks plus PR #10 latency & realtime upgrades (`439b095`) are implemented and verified across Windows 11, macOS (`arm64`), and Ubuntu KVM (`OSWorld-Verified`):

1. **`skydive-proto` & `skydive-transport`**: 25-command streaming DSL (including `open_app`, `focus_app`, `open_uri`, `verify_uia`), 8-byte `SkyLink v1` binary mux, newest-frame replacement slot, Sidecar channels, and remote WS client.
2. **`skydive-copilot` & `skydive-server`**: Device Code + Host RPC auth, persistent **`ws:/responses`** transport with transparent HTTP/2 POST SSE fallback, append-only KV-cache (`prompt_cache_key`, `K=48` compaction), current frame with optional previous keyframe and `2×` crop, Turn 0 desktop state injection, `SessionActor` `steer` preemption, and empty-turn / `inspect`-loop / same-turn-`done` guards.
3. **`skydive-platform` (Windows 11 + macOS Native)**:
   - Windows: `DXGI Desktop Duplication + D3D11` in 30 fps `PersistentCaptureRing` (with GDI fallback), `WDA_EXCLUDEFROMCAPTURE`, zero-WebP RGBA settlement (`diff_rgba_frame`), `IUIAutomation` COM + Win32 fallback, magic-tagged `SendInput` + atomic clipboard fallback, `WH_MOUSE_LL`/`WH_KEYBOARD_LL` `< 5 ms` yield with rebound filtering.
   - macOS: `CoreGraphics` excluded-window capture (`NSWindowSharingNone`), magic-tagged `CGEvent` with 20-unit UTF-16 CJK chunking, `AXUIElement`, `CGEventTap` `< 5 ms` yield, and `NSApplicationActivationPolicyAccessory`.
4. **`skydive-guardian`, `skydive-desktop`, `skydive-mcp` & `skydive-lab`**: Two-tier safety engine + `GuardianCard`, Tauri v2 HUD + 60/120 fps click-through overlay + `--overlay-daemon` UDP bridge, 5-tool MCP (`stdio` + Streamable HTTP + `host/update_auth` + PiP/overlay notifications), `benchmarks/osworld_adapter/`, JSONL trace auditor + `--record-video` HTML5 replay, and `eval-grounding`/`eval-safety`/`eval-waa`.

### Phase 1.5 (Stage 10 — High-Value Multi-Display Safety, Proactive AX/Diff, Real-Desktop Guards & 12-Stage Telemetry)

Directly absorbs high-leverage architectural insights from comparative Skydive analysis while remaining clean-room and cross-platform:

1. **`MultiDisplayComposition` + `DisplayFrameFence`**: Compose active display at full resolution with secondary displays as a compact side thumbnail strip; gate in-flight commands with a monotonic `frame_generation` counter (`NackReason::StaleFrame` on display/DPI switch).
2. **`AXEnablementAssertion` + 9-Pass AX/UIA Compaction & Incremental Diffs**: Proactively enable lazy macOS AX trees on Electron/Chromium apps (`AXManualAccessibility` / `AXEnhancedUserInterface`), compact redundant containers & prune invisible subtrees, and send incremental diffs.
3. **Real-Desktop Input Guards & Lightweight `ClickPacing`**: Add macOS `IsSecureEventInputEnabled()` (`SecureInputFocus`), `PeriodSubstitutionGuard` (preventing double-space-to-period / smart-quote interference), and lightweight near-cursor `ClickPacing` countdowns for medium-risk actions.
4. **12-Stage Latency Telemetry (`AVASTiming`-style) & `ws:/responses` Pre-Warming**: Decompose `capture_ntp_ms` -> `settle` into 12 granular spans in `telemetry.frame`/JSONL traces, and add eager `ws:/responses` pre-warming + idle keepalive probes.
5. **Remaining Phase-1 Platform & Shell Polish**: Upgrade macOS capture to 30 fps `ScreenCaptureKit` (`SCStream` + `IOSurface` + `CGDisplayRegisterReconfigurationCallback`), optional Windows `WGC` + OS `mmap`/`CreateFileMappingW` frame slots, global hotkey (`Ctrl/Opt + Space`) with clean restore, `skydive-mcp --connect-or-spawn-daemon`, and background-first UIA `InvokePattern`/`ValuePattern` & macOS `CGEventPostToPid`/`AXPress`.

### Phase 2 (Stages 11–12 — Long-Horizon Memory, Privacy Masking, Multi-Provider Ecosystem, Voice & Production Distribution)

- **Completed (Stages 11.1 – 11.3)**:
  - Local encrypted SQLite VFS (`PRAGMA user_version = 4`, AES-256-GCM `files`, optimistic-lock `state`, durable `pending` queue, paginated history & `<= 8 MiB` chunked attachments);
  - `InkTracking` window-anchored annotations & `SkyPermissions`-style guided TCC onboarding;
  - Dynamic Settings Schema RPC (`host.get_settings_schema`/`host.update_settings`), `host.update_if_idle` atomic upgrade gate, and SHA-256 TLS-fingerprint-paired `RemoteInputExecutor`.
- **Stage 11.4 — Privacy Redaction, Instant Fast Path, Indexed AX Commands, `StreamGuard` & On-Demand Tier-2 Classifier**:
  - `SecureFieldMask` (fail-closed pre-encode password-field pixel redaction) + Private Mode (single-app capture masking);
  - `InstantRouter` (`< 25 ms` zero-model deterministic commands with `is_browser()` shortcut gating);
  - Indexed AX/UIA element commands (`click #N`, `text #N "..."`, `focus #N`) backed by background-first dispatch;
  - `StreamGuard` reconnect deduplication & divergence detection;
  - On-demand same-provider fast `Tier2SafetyClassifier` (with `SKYDIVE_GUARDIAN_MODEL` override and fail-safe `ConfirmRequired` fallback).
- **Stage 11.5 — Multi-Provider Adapters (Global + CN Market), Dynamic Screen Throttling, Diagnostics & Offline Clock Benchmarks**:
  - Zero-SDK `vendor:model` HTTP/SSE adapters (`copilot:` default, `openai:`, `openrouter:`, `anthropic:`, `gemini:`, `ollama:`, `lmstudio:`, `vllm:`, `openai-compatible:`, plus China-market presets `qwen:`, `zhipu:`, `kimi:`, `minimax:`, `deepseek:` with automatic WebP -> JPEG negotiation, `supports_vision` capability checks, and non-thinking fast-loop defaults);
  - Busy-screen animated-region throttling, Target-First virtual cursor preview during safety checks, `skydive-cli doctor [--ping]` + `readiness.json`, Per-App Notes, visual `Dry-run` mode, macOS stable local signing script, and `skydive-lab bench-speed` 6-clock offline regression suite.
- **Stage 11.6 — Streaming Voice Input ("Act While You Speak") & Realtime Full-Duplex Extensions**:
  - Desktop speech uses opt-in native microphone capture, VAD, loopback `whisper.cpp`, interim previews and final-only commitment. ONNX model discovery, the `0x05 AudioOpusFrame` codec and feature-gated `webrtc-compat` mapping are not connected streaming audio providers.
- **Production Release (Stage 12)**: Cross-platform GitHub Actions CI (`windows-latest` + `macos-latest`), credential-hygiene & `cargo-deny` audit, signed Windows MSI/NSIS + macOS Universal notarized `.dmg` installers, and multi-host integration guides.

### Realtime control plan

The [MiniSkydive investigation](../research/miniskydive-realtime-comparison.md) separates
streaming output from interruptible execution. The five implementation milestones below
are wired through the application and [matched replay](evaluation-and-benchmarks.md#matched-realtime-replay).
The [offline evidence](../research/miniskydive-realtime-comparison.md#matched-replay-in-open-skydive)
covers scheduling and request composition, not live speech recognition, model quality
or native device acceptance. The adaptive policy remains opt-in.

| Priority | Scope and prerequisite | Acceptance gate |
| --- | --- | --- |
| P0.1 - preempt a running turn | `SessionActor`, `ClientExecutor`, SkyLink and Copilot. Prioritize controls over model output, retire the old `batch_seq` independently of the display fence, invalidate outstanding approvals and discard unfinished upstream streams. | With the runner blocked before or between commands, acknowledge interruption **before releasing the runner**. No queued action, delayed click, terminal, result or approval from the retired batch may advance its replacement. A new turn must not read old socket bytes. |
| P0.2 - connect real control producers | After P0.1, give the HUD and MCP one control sender per active task and one receiver owner. Route HUD controls to the actual executor, keep stdio/HTTP responsive during `computer_task`, publish the task ID early and reject stale IDs. | A concurrent HUD or `computer_steer` request reaches a blocked live task. No second collector, cross-task input or hung caller. Measure local control-to-fence P50/P95 separately from network time. |
| P1.1 - listen and prepare | After P0.2, connect opt-in mic capture, local VAD and ASR. Use utterance and revision IDs, coalesce interim text, freeze on speech onset and reconcile with the final transcript. Advertise only connected capabilities. | Test continuous speech without pauses, corrections, false onsets, late finals and double Esc. No duplicate commits. Limit speculation to previews, prewarming and explicitly authorized reversible preparation; never permit generic clicks, text or sends on a partial. Keep Guardian in every dispatch path. |
| P1.2 - observe changes | After P0.1, start observing after injection while generation finishes. Wake on scoped changes, keep a bounded onset/motion history in the active tail, back off on no-ops, require fresh post-action evidence and pull a frame on timeout. | A delayed toggle is not repeated. No stale action after a target moves. Verify quiet and animated screens, capture exclusion and persistent text-only history; no default desktop archive. |
| P2 - measure and tune | Establish the matched replay below before changing model defaults. Compare one vs two frames, effort, routing and selective verification independently. Consider native streaming providers only if the remaining bottleneck requires them. | Report failures, retries, P50/P95 and cost per successful task. Do not ship a speedup bought with extra unsafe actions or lower success. |

**Matched replay.** Use an advancing world clock, fixed seeds, model, resolution, network
and audio track. Deliver only played audio and rendered pixels; do not add DOM hints.
Cover onset and corrections (B1), selective stop (C1), shared editing (C2), spoken
spreadsheet revisions (E2) and a local delayed toggle. Separate cold, warm and zero-model
paths. Timestamp speech onset/end, first *correct* injection, visible cue to click,
interrupt to fence, decision-frame age, ACK and confirmed state. Count stale injections
after cancellation (must be zero), duplicate actions and task completion. Keep the
[existing system and real-device gates](evaluation-and-benchmarks.md#4-local-development--dual-os-real-device-evaluation-workflow).

**Visual follow-up.** Keep the [one-step watch](protocol-and-host-integration.md#one-step-watch)
and visual controls off by default. Compare the watch on and off at the same
revision. Judge correct picks, verified manipulation and total time, not
faster first tokens or [shorter waits in isolation](../research/miniskydive-realtime-comparison.md#position-feedback-and-repeat-waits).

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
