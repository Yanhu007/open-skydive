# Fast-Loop Vision Model Benchmark & Latency Roadmap

**Date:** 2026-12-16 (Audited & updated: 2026-12-17)  
**Endpoints:** `wss://api.githubcopilot.com/responses` (`ws:/responses`, default) with automatic fallback to `POST https://api.githubcopilot.com/responses` (warm HTTP/2 streaming SSE)  
**Test Payload:** Real desktop screenshot (`1280x720` WebP, 22,248 bytes) + `open-skydive` system prompt + single-line DSL task (`Open Calculator and compute 15 * 24.`).

**Follow-up, 2026-12-27:** the [first-input study](miniskydive-realtime-comparison.md#first-input-request-timing)
separates first response, first text, complete mutation and executor
receipt. It compares matched Terra requests, not the historical model
ranking below. The default remains WS. The SSE client no longer waits for
HTTP EOF after an explicit `response.completed`.

**Follow-up, 2026-12-28:** [prewarmed versus previously used sockets](miniskydive-realtime-comparison.md#socket-history-without-desktop-input)
separates connection setup from first-request latency. Two independent
used sockets beat fresh prewarm on nine common correct proposals, but
only two triples matched on cached tokens. No task-level speed claim or
change to the connection policy.

**After integrating independent review:** the [two-window repeat](miniskydive-realtime-comparison.md#socket-history-and-long-tails)
directly counted prior responses on the serving socket. On eight cache-matched
triples, median time to the first parsed mutation was 2,164 ms on new prewarm
and 1,332 / 1,453 ms on two used sockets. Only one of six end-to-end tasks
completed in both arms. Keep the transport default. A separate fix releases
an abandoned stream without waiting for another upstream delta.

---

## 1. Model TTFT & DSL Compliance Benchmark

All vision-capable `/responses` models available on the tested GitHub Copilot account were benchmarked with standard Copilot headers (`Editor-Version: vscode/1.100.0`, `Copilot-Integration-Id: vscode-chat`, `Copilot-Vision-Request: true`):

| Model | Reasoning Effort | HTTP | TTFT | First DSL Line | Total Turn | DSL Compliance | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **`gpt-5.4-nano`** | `none` | 200 | **615 ms** (warm) / 900 ms (cold) | 900 ms | **689 ms** (warm) | Valid single-line DSL | Fastest overall; `800x450 low` reaches **560 ms TTFT / 647 ms total**. |
| **`gpt-6-sol`** | `none` | 200 | **827 ms** (warm) / 880 ms (cold) | 880 ms | **875 ms** (warm) | Valid single-line DSL | Fast optional override (`SKYDIVE_MODEL=gpt-6-sol`); `800x450 low` reaches **741 ms TTFT / 797 ms total**. |
| `gpt-5.6-luna` | `none` | 200 | 1,111 ms | 1,166 ms | 1,166 ms | Valid single-line DSL | Strong alternative. |
| **`gpt-6.1-terra`** | `low` / `none` | 200 | 1,420 ms (warm) / 1,932 ms (cold) | 1,463 ms / 2,085 ms | 1,460 ms / 2,085 ms | Valid single-line DSL | **Default model**: purpose-built for heavy visual understanding, high-frequency Computer Use, and desktop automation; `/models` advertises `low..max` reasoning tiers. |
| `gpt-5.6-sol-fast` | `none` | 200 | 1,462 ms | 1,463 ms | 1,515 ms | Valid single-line DSL | Requires `Editor-Version` + `Copilot-Integration-Id` headers; slower than `gpt-6-sol`. |
| `gpt-6-luna` | `none` | 200 | 701 ms | 950 ms | 950 ms | Non-compliant (prose) | Emits natural-language prose instead of atomic DSL lines at `effort: "none"`. |
| `mai-code-2-flash` | `low` | 200 | 2,602 ms | 2,669 ms | 2,669 ms | Valid single-line DSL | Mandatory `low` reasoning overhead makes it ~3x slower than `gpt-6-sol`. |
| `mai-code-1.1-flash` | `low` | 200 | 3,996 ms | 3,996 ms | 4,223 ms | Valid single-line DSL | Mandatory `low` reasoning overhead (~4.5x slower). |
| `grok-4.7` | `low` | 400 | — | — | 295 ms | N/A | Rejects `image/webp` media type on `/responses`. |

---

## 2. Key Architectural Findings

1. **Default Model Decision:**
   - Default model remains **`gpt-6.1-terra`**, as it is purpose-built for visual grounding, high-frequency Computer Use, and desktop automation.
   - Lower-TTFT alternatives **`gpt-6-sol`** (`~827 ms` warm TTFT) and **`gpt-5.4-nano`** (`~615 ms` warm TTFT) remain verified opt-in overrides via `SKYDIVE_MODEL=<model-id>`.
2. **Required Copilot Headers:**
   - Adding `Editor-Version` and `Copilot-Integration-Id: vscode-chat` to `CopilotResponsesClient` unlocks the full set of Copilot `/responses` models without gateway rejections.
3. **Persistent WebSocket `/responses` (`ws:/responses`) — Implemented (`439b095`):**
   - `/models` confirms that `gpt-6-sol`, `gpt-5.4-nano`, `gpt-6.1-terra`, `gpt-6.2-sol`, and `gpt-5.6-*` all advertise **`ws:/responses`**.
   - `CopilotResponsesClient` (`crates/skydive-copilot/src/client.rs`) now defaults to persistent **`wss://.../responses`** (`response.create` wire framing, `SKYDIVE_TRANSPORT=http` opt-out) with automatic transparent fallback to warm HTTP/2 POST SSE whenever a WS connect/send fails before the first command is emitted.
   - Next transport hardening step: **eager connection pre-warming + idle keepalive/health probes** (inspired by `WebRTCReservation` pre-warmed fallback semantics) paired with **12-stage `AVASTiming`-style telemetry** to isolate remaining TTFT vs. client-pipeline bottlenecks.

---

## 3. Parity Roadmap Status (Toward & Beyond Official `Skydive.app`)

### Track 1: Latency Blueprint
- **Implemented (`439b095`):**
  - Persistent **`ws:/responses`** transport with transparent zero-command fallback to warm HTTP/2 POST SSE;
  - **`DXGI Desktop Duplication + D3D11`** GPU capture (`crates/skydive-platform/src/windows_dxgi.rs`) inside a 30 fps `PersistentCaptureRing` with automatic `LastPresentTime`/black-frame/`ACCESS_LOST` fallback to GDI;
  - Zero-WebP RGBA settlement diff (`diff_rgba_frame`), `1280px` default frame width, single-image normal turns (`prev_keyframe` attached on `nack`/escalated turns), `prompt_cache_key: "open-skydive-v1"`, Turn 0 `[Desktop state]` injection, and native OS fast-path DSL primitives (`open_app`, `focus_app`, `open_uri` via `ShellExecuteW`, `verify_uia` single-turn macro);
  - Default **`gpt-6.1-terra`** Computer Use model with verified lower-TTFT `SKYDIVE_MODEL` overrides (`gpt-6-sol`, `gpt-5.4-nano`) and required Copilot headers (`Editor-Version`, `Copilot-Integration-Id`, `Copilot-Vision-Request`).
- **Next Phase (Stage 10):**
  - Eager `ws:/responses` connection pre-warming & idle keepalive, 12-stage end-to-end latency span telemetry (`AVASTiming`-style), active-window / `MultiDisplayComposition` + `DisplayFrameFence` framing, macOS 30 fps `ScreenCaptureKit` (`SCStream` + `IOSurface`) upgrade from CoreGraphics polling, and optional Windows `WGC` + OS `mmap`/`CreateFileMappingW` shared-memory frame slots.

### Track 2: Cooperative UX & Platform Parity
- **Implemented (`efaa025` .. `439b095`):**
  - **macOS native backend** (`CoreGraphics` excluded-window capture + `NSWindowSharingNone`, magic-tagged `CGEvent` with UTF-16 CJK chunking, `AXUIElement`, `CGEventTap` `< 5 ms` yield, `NSApplicationActivationPolicyAccessory`), passing 15/15 WAA + 5/5 pure-GUI + 94.0% ScreenSpot-Pro;
  - Live desktop click-through 60/120 fps Overlay daemon (**`skydive-desktop --overlay-daemon`** UDP bridge on `127.0.0.1:19425`, auto-spawned by `skydive-mcp` with 15 s idle auto-hide) + `notifications/skydive/overlay_command` and dirty-frame-deduplicated `<= 2 fps` `notifications/skydive/activity_frame` PiP streaming;
  - Dynamic `host/update_auth` JSON-RPC lease refresh, `< 5 ms` physical input yield with post-injection cursor rebound filtering (`paused_by_user`), and `GuardianCard` / Host RPC approval bridge.
- **Next Phase (Stages 10–11):**
  - `AXEnablementAssertion` (Electron/Chromium lazy AX activation) + 9-pass AX/UIA compaction & incremental diffs;
  - Real-desktop guards (`SecureInputFocus`, `PeriodSubstitutionGuard`, lightweight pre-click `ClickPacing`);
  - UIA `InvokePattern`/`ValuePattern` & macOS `CGEventPostToPid`/`AXPress` background-first dispatch, global hotkey (`Ctrl/Opt + Space`) with clean restore, `InkTracking` window-anchored annotations, local encrypted SQLite VFS long-horizon memory, `SkyPermissions`-style macOS TCC onboarding, dynamic Settings Schema + `update-if-idle` host upgrades, unified `RemoteInputExecutor`, and Phase 2 streaming voice.
