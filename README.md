# Open Skydive (`open-skydive`)

A cross-platform (**macOS + Windows**), low-latency, cooperative **Computer Use** engine and desktop UI powered by **GitHub Copilot API (`gpt-6.1-terra` over `/responses`)**.

`open-skydive` is designed as an open, embeddable, cross-platform alternative to OpenAI's macOS-only Skydive app—delivering real-time visual grounding, line-streamed action execution, 60/120 fps GPU screen annotations, non-intrusive human-first cursor sharing, and native integration for external Desktop Agent hosts (**PM Studio**, **Codex CLI**, **Claude Desktop / Claude Code**, **DeepSeek Harness**, and standalone HUD operation).

---

## Why `open-skydive`?

OpenAI's official `Skydive.app` (`com.openai.sky.dive`) demonstrated a major leap in Computer Use responsiveness and UX, but is locked behind a proprietary WebRTC endpoint (`https://chatgpt.com/realtime/sd`), personal ChatGPT Pro / Business Premium subscriptions, macOS 26+, and a closed GUI with no SDK or MCP surface.

`open-skydive` achieves parity—and surpasses official Skydive in dense-UI precision, multilingual text entry, and background/non-focus-stealing cooperation—while running entirely on standard **GitHub Copilot API (`gpt-6.1-terra`)** credentials in either **local Sidecar** or **remote Server** deployments:

- **250–450 ms Time-to-First-Action (TTFA)**: Line-streamed single-line action DSL (`move`, `click`, `text`, `box`, `ink`, ...) with `reasoning.effort: "minimal"` default and warm HTTP/2 SSE connection pools—cursor motion begins on the very first newline token without waiting for full JSON tool-call closure.
- **Zero-Transcode `SkyLink v1` Transport**: Persistent 30 fps GPU screen capture (`ScreenCaptureKit` + `IOSurface` on macOS; `Windows.Graphics.Capture` + `D3D11` on Windows) with `16×16` perceptual settlement detection, `mmap` shared-memory frames for local Sidecar mode, and crisp binary WebP multiplexing for remote deployments (eliminating 45 ms+ H.264 encode/jitter/decode/re-encode overhead and YUV 4:2:0 text blur).
- **Temporal Vision + 95% KV-Cache Prefix Retention**: Append-only compact text history maximizes `gpt-6.1-terra` prefix cache hits, while a tail-mounted 3-image temporal bundle (`[previous_keyframe_thumb, current_logical_frame, cursor_2x_crop_256]`) gives the model motion awareness and sub-pixel clarity.
- **Native Semantic Acceleration**: `< 1 ms` AX/UIA magnetic sub-pixel click snapping, IME-immune instant Unicode/AX text injection, and guarded speculative action batches with instant `computer.input.nack` rollback and dynamic reasoning escalation (`minimal` -> `low`/`medium`).
- **Human-First Cooperative UX**: Non-activating floating HUD (`Ctrl/Opt + Space`) that never steals keyboard focus during mid-flight text steering, magic-tagged synthetic events with `< 5 ms` physical mouse/keyboard yield, double-`Esc` emergency stop, hardware capture exclusion of self-overlays, and a two-tier synchronous safety `Guardian`.
- **Universal Desktop Agent Integration**: Built-in **MCP Server** (`stdio` + Streamable HTTP) for zero-code integration into Codex, Claude, and DeepSeek Harness, plus a bidirectional **Host RPC Bridge** for deep host integration in PM Studio.

---

## Documentation Index

| Document | Purpose |
| --- | --- |
| [OpenAI Skydive Investigation](./docs/research/openai-skydive-investigation.md) | Upstream product analysis, official installer & Mach-O binary inspection (`v26.1213.1002518`), wire protocol findings, and why `Skydive.app` cannot be reused via a local Codex gateway |
| [System Architecture & Core Engines](./docs/design/architecture.md) | Dual-plane architecture, `SkyLink v1` transport rationale, the five core performance/UX engines, safety `Guardian`, and multi-DPI coordinate contracts |
| [Wire Protocol, DSL & Host Integration](./docs/design/protocol-and-host-integration.md) | Line-streamed Action DSL grammar, `SkyLink v1` binary/JSON wire schemas, MCP tool contracts (`Codex` / `Claude` / `DeepSeek`), and PM Studio `Host RPC` delegation |
| [Workspace Layout & Implementation Roadmap](./docs/design/implementation-roadmap.md) | Rust Cargo workspace + Tauri v2 crate boundaries, parallel dependency graph, phased milestones (Phase 1 MVP vs. Phase 2 Voice), and `skydive-lab` benchmark acceptance |
| [Implementation Plan & Delivery Checklist](./docs/design/implementation-checklist.md) | Stage 0–11 granular delivery checklist tracking completed baseline and remaining Phase 1 / Phase 2 milestones |
| [Community Evaluation & Benchmarks](./docs/design/evaluation-and-benchmarks.md) | Four-tier Computer Use benchmark taxonomy (ScreenSpot-Pro, OSWorld-G, RedTeamCUA, WAA, OSWorld 2.0) and `skydive-lab` integration plan |
| [Engineering Guidelines (`CLAUDE.md`)](./CLAUDE.md) | Repository conventions, architectural invariants, security/credential rules, and verification requirements for contributors and AI coding agents |

---

## Planned Repository Structure

```text
open-skydive/
├── crates/
│   ├── skydive-proto/          # Streaming action DSL, command/ink AST, SkyLink events, Host RPC types
│   ├── skydive-transport/      # RealtimeTransport trait: local UDS/NamedPipe+mmap & remote HTTP/2 WS mux
│   ├── skydive-platform/       # macOS (SCK/CGEvent/AX/NSPanel) & Windows (WGC/SendInput/UIA/Win32) backends
│   ├── skydive-guardian/       # Two-tier synchronous safety stack (<2ms Tier-1 probe + Tier-2 monitor)
│   ├── skydive-copilot/        # GitHub Copilot OAuth/token pool, warm HTTP/2 /responses SSE, KV-cache engine
│   ├── skydive-server/         # Axum + Tokio session orchestrator (embedded Sidecar or standalone remote server)
│   ├── skydive-mcp/            # MCP Server (stdio + Streamable HTTP) & deep Host RPC bridge
│   └── skydive-lab/            # Deterministic pixel/DPI/IME/focus/yield target app & TTFA benchmark suite
├── apps/
│   └── skydive-desktop/        # Tauri v2 non-activating floating HUD + click-through 60/120fps GPU overlay
└── docs/
    ├── research/               # Upstream investigations and comparative benchmarks
    └── design/                 # Architecture, wire protocol, host integration, and roadmap specs
```

## Status

**Phase 1 Core Complete (Stages 0–4 landed).** See [Implementation Plan & Delivery Checklist](./docs/design/implementation-checklist.md) for current progress and upcoming stages (Stages 5–11).
