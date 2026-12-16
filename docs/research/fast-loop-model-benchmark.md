# Fast-Loop Vision Model Benchmark & Latency Roadmap

**Date:** 2026-12-16  
**Endpoint:** `POST https://api.githubcopilot.com/responses` (streaming SSE)  
**Test Payload:** Real desktop screenshot (`1280x720` WebP, 22,248 bytes) + `open-skydive` system prompt + single-line DSL task (`Open Calculator and compute 15 * 24.`).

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
3. **WebSocket `/responses` (`ws:/responses`) Discovery:**
   - `/models` confirms that `gpt-6-sol`, `gpt-5.4-nano`, `gpt-6.1-terra`, `gpt-6.2-sol`, and `gpt-5.6-*` all advertise **`ws:/responses`**.
   - Migrating `skydive-copilot` from per-turn HTTP/2 POST SSE to persistent `ws:/responses` is scheduled as the **next-phase transport optimization**, targeting `290–550 ms` end-to-end TTFA parity with `docs/design/architecture.md`.

---

## 3. Parity Roadmap Status (Toward Official `Skydive.app`)

### Track 1: Latency Blueprint
- **Implemented:** Zero-WebP RGBA settlement diff (`diff_rgba_frame`), `1280px` frame width, single-image normal turns (`prev_keyframe` on `nack` only), `prompt_cache_key`, native `open_app` / `focus_app` / `open_uri` (`ShellExecuteW` + `AttachThreadInput`) / `verify_uia`, `gpt-6-sol` fast-loop default + `gpt-6.1-terra` escalation, and PM Studio text-first host return + warm session process pool.
- **Next Phase:** Persistent `ws:/responses` transport, active-window cropped capture (60–75% fewer image tokens on single-app tasks), and `Windows.Graphics.Capture` + `D3D11` 30 fps GPU ring buffer (`0–4 ms` capture).

### Track 2: Cooperative UX Parity
- **Implemented:** `<= 2 fps` dirty-frame-deduplicated PiP streaming (`notifications/skydive/activity_frame`), `< 5 ms` physical input yield (`paused_by_user`), and PM Studio `confirmationGate` approval bridge.
- **Next Phase:** Live desktop click-through 60/120 fps Overlay + spring virtual cursor wired into PM Studio's `skydive-mcp` stream, UIA `InvokePattern`/`ValuePattern` background-first dispatch, macOS native backend (`ScreenCaptureKit` / `CGEvent` / `AXUIElement`), and Phase 2 streaming voice + global hotkey HUD.
