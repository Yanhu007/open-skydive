# Workspace Layout, Implementation Roadmap & Validation Lab

<!-- Last verified: 2026-12-17 -->

## 1. Cargo Workspace & Application Layout

```text
open-skydive/
├── Cargo.toml                      # Workspace root (shared lints, release LTO, tokio/serde/tracing versions)
├── crates/
│   ├── skydive-proto/              # Zero-IO wire types, 25-command streaming DSL parser, Host RPC schemas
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

### Targeted convergence: goal completion and recovery

**Closed 2026-12-27.** Retain [policy A](../../benchmarks/osworld_adapter/baseline.json).
The [closeout](evaluation-and-benchmarks.md#6-osworld-and-waa-closeout) supersedes
the earlier iteration plan. The 90 tasks that never earned full credit are
archived regression cases, not a queue to retry or a release requirement.

Starting point after `conv8d`: 112/154 WAA and 293/368 OSWorld full scores
across accumulated attempts, not fresh Pass@1. Only the 117 remaining cases
were eligible, including nine previously blocked by external dependencies.
The campaign used the production model and 50-step budget as a control for
[separate comparisons](../../benchmarks/osworld_adapter/README.md#controlled-budget-and-model-comparisons).
Safety checks and official scoring remain unchanged. The work covered:

1. **P0 - Evidence.** Link the goal, issued commands, receipts and next
   observation. Never count a missing receipt as a successful action. Challenge
   completion after an uncertain outcome without replaying the input. Compare
   final screenshots and persisted state against the evaluator readout.
2. **P0 - Progress.** Track outstanding subgoals and the last observed change.
   Switch methods on repeated lack of progress, not simply repeated clicks.
   Verify that read-only navigation and already-satisfied goals still terminate.
3. **P1 - Recovery.** Reserve time for saving and checking outputs. Separate
   unsupported requirements from temporary obstacles or a failed strategy.
   Compare false completion and false refusal together.
4. **P2 - Output fidelity.** Compare content, structure, location and rendering
   separately; preserve partial scores and report evaluator exceptions separately.

Keep the full historical inventory separate from any future, explicitly
approved regression check. Freeze only the affected tasks and controls for
that check, keyed by suite, domain and full task ID. Record each attempt's
deployed version, terminal state, score delta and first divergence. Report
exclusions, interruptions and blockers separately. Do not replay uncertain
actions or pass evaluator rules or reference outputs to the agent.

**Acceptance is by outcome, not implementation.** Before changing a mechanism,
identify the affected task IDs, reproduce the first observable divergence and
state which independently observable outcome should change. Test that the
mechanism fires and corrects that divergence on the same failure fixture, with
a passing control where available. A successful receipt, `done`, a save shortcut
or fewer steps does not establish that the requested result persisted.

Implement only general behaviors. Keep task IDs, fixture-specific filenames,
expected answers, evaluator labels and score thresholds out of the runtime.
Check unrelated positive and negative controls (including intentional copies,
permitted navigation and already-satisfied goals). Diagnose differences in
reference dates or scoring separately; never change the environment or the
requested scope to match an answer.

The [strict outcome comparison](../../benchmarks/osworld_adapter/README.md#measuring-the-unresolved-set)
requires a complete unresolved manifest, not a targeted subset. Only a first
valid official full score removes a task. Show partial gains, regressions,
errors, blockers and untested cases separately. A newly passing task is not
proof that a particular change
caused it: require the matching trigger, changed behavior and independent output
evidence before crediting that mechanism. If an expected result is unchanged,
keep the issue open and investigate the first mismatch. Do not repeat the same
attempt without new evidence; pause a direction after two unproductive rounds.

### Phase 1 (Completed Core MVP — Visual + Streaming Actions + Dual-OS Native + `ws:/responses` + GPU Overlay + Multi-Host MCP)

All nine Phase 1 tracks plus PR #10 latency & realtime upgrades (`439b095`) are implemented and verified across Windows 11, macOS (`arm64`), and Ubuntu KVM (`OSWorld-Verified`):

1. **`skydive-proto` & `skydive-transport`**: 25-command streaming DSL (including `open_app`, `focus_app`, `open_uri`, `verify_uia`), 8-byte `SkyLink v1` binary mux, newest-frame replacement slot, Sidecar channels, and remote WS client.
2. **`skydive-copilot` & `skydive-server`**: Device Code + Host RPC auth, persistent **`ws:/responses`** transport with transparent HTTP/2 POST SSE fallback, append-only KV-cache (`prompt_cache_key`, `K=24` compaction), single-image normal turns + `prev_keyframe`/`2×` crop on `nack`, Turn 0 desktop state injection, `SessionActor` `steer` preemption, and empty-turn / `inspect`-loop / same-turn-`done` guards.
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
  - Local privacy-first STT (`whisper.cpp` loopback-only with redirect/proxy rejection + ONNX Runtime Parakeet/Canary/Whisper), noise-escaping VAD with mid-utterance trigger (`partial: bool`), `Cmd/Ctrl + D` toggle, `0x05 AudioOpusFrame`, optional realtime multimodal full-duplex lane (variable FPS + dirty-region crops + barge-in + `speech_end -> first_action` negative-latency metric), feature-gated `webrtc-compat`, parallel background sandboxes, and Guide Mode walkthrough export.
- **Production Release (Stage 12)**: Cross-platform GitHub Actions CI (`windows-latest` + `macos-latest`), credential-hygiene & `cargo-deny` audit, signed Windows MSI/NSIS + macOS Universal notarized `.dmg` installers, and multi-host integration guides.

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
