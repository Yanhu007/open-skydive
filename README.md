# Open Skydive (`open-skydive`)

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)

An **open-source, cross-platform (Windows + macOS) real-time Computer Use engine, orchestrator server, and desktop runtime** built as an open alternative targeting parity with—and going beyond—OpenAI's newly released official **Skydive (`Skydive.app`)**.

Powered by **GitHub Copilot API (`gpt-6.1-terra` over `POST /responses`)**, `open-skydive` delivers low-latency visual grounding, line-streamed micro-action execution, 60/120 fps click-through GPU screen annotations, non-intrusive human-first cooperative control, and universal integration for external Desktop Agent hosts (**Codex CLI**, **Claude Desktop / Claude Code**, **DeepSeek Harness**, custom **Host RPC** apps, and **OSWorld / WindowsAgentArena**).

---

## Why `open-skydive`?

OpenAI's official `Skydive.app` demonstrated a step-change in interactive Computer Use responsiveness and on-screen visual collaboration, but is closed-source, locked to macOS 26+ and personal ChatGPT Pro/Business subscriptions over a proprietary WebRTC endpoint, and offers no MCP or SDK surface for external agents.

`open-skydive` provides a clean-room, MIT-licensed solution running on standard **GitHub Copilot API (`gpt-6.1-terra`)** credentials in either **Local Sidecar** or **Remote Server** mode:

- **Line-Streamed Action & Annotation DSL**: One atomic command per line (`move`, `click`, `drag`, `scroll`, `text`, `press`, `hotkey`, `inspect`, `confirm`, `done`, `label`, `box`, `circle`, `arrow`, `platter`, `ink`, `clear`). Actions dispatch on every completed newline token over warm HTTP/2 SSE (`reasoning.effort: "none"` default, escalating to `low`/`medium` on errors or `nack`).
- **Zero-Transcode `SkyLink v1` Transport**: 8-byte binary multiplexing envelope carrying ordered lossless control JSON alongside newest-frame-replacement WebP screen frames and `2×` cursor crops—eliminating H.264 encode/jitter/decode latency and YUV 4:2:0 text blur.
- **Append-Only KV-Cache Prefix + 3-Image Temporal Vision Bundle**: Historical turns retain compact deterministic action/outcome text with zero stale images, while only the active tail carries `[prev_keyframe, curr_screen, cursor_crop_2x]`.
- **Native Semantic Acceleration & Zero Self-Occlusion**: Windows `IUIAutomation` COM hit-testing (`< 1 ms` magnetic snap restricted to small controls `<= 160×64 px`), IME-immune `KEYEVENTF_UNICODE` + atomic clipboard text fallback, and hardware capture exclusion (`WDA_EXCLUDEFROMCAPTURE`) so the model never sees its own HUD or overlays.
- **Human-First Cooperative Control & Two-Tier `Guardian`**: Non-activating floating HUD (`WS_EX_NOACTIVATE` + `SW_SHOWNOACTIVATE` + startup foreground focus restoration), magic-tagged synthetic input with `< 5 ms` physical yield & double-`Esc` abort, `< 2 ms` Tier-1 deterministic safety rules + Tier-2 classifier, sanitized local JSONL session traces, and pure-Rust `--record-video` HTML5 replay.

---

## Current Capabilities: Supported vs. Not Yet Supported

### Supported Today

| Area | Implemented Capabilities |
| --- | --- |
| **Core Protocol & Orchestrator** | 21-command streaming DSL parser/formatter (`skydive-proto`), `SkyLink v1` 8-byte binary mux (`skydive-transport`), warm HTTP/2 `/responses` SSE client with `Copilot-Vision-Request: true` and `K=24` KV-cache compaction (`skydive-copilot`), `SessionActor` with mid-flight `steer` preemption, `nack -> inspect` escalation, consecutive-`inspect` loop guard, and same-turn `done` guard (`skydive-server`). |
| **Windows 11 Native Backend** | Per-Monitor DPI v2 multi-monitor `CoordinateMapper` + `LiveCoordinateMapper`, `Win32DesktopCapture` + `PersistentCaptureRing` (30 fps), `IUIAutomation` COM semantic layer (UWP, Electron, Chromium, Office, Win32 + `IsPassword`), magic-tagged `Win32InputInjector` (chunked Unicode + VK digit/math + atomic clipboard fallback), and `WH_MOUSE_LL`/`WH_KEYBOARD_LL` physical yield monitor (6 px jitter deadzone + double-`Esc`). |
| **Desktop Shell & CLIs** | Runnable Tauri v2 dual-window `skydive-desktop` (top non-activating HUD pill + 60/120 fps click-through Canvas overlay + `GuardianCard` + Device Code banner), `skydive-cli` (`login` / `inspect` / `run`), `skydive-server` (`/healthz` + `/v1/skylink` WS), and `skydive-mcp` (`stdio` binary + Streamable HTTP `POST /mcp`). |
| **Safety & Observability** | Two-tier `Guardian` (`Tier1Policy` protected-app/password/destructive/external-action rules, first-time app approval, session grants + `HeuristicTier2Classifier`), sanitized local JSONL trace logs (`.skydive-local/traces/`), and pure-Rust `--record-video` / `--record-on-failure` HTML5 `replay.html`. |
| **Host & Benchmark Integrations** | 5-tool MCP server (`stdio` + HTTP), bidirectional `HostRpcIpc` + `<= 480×300 / 2 fps` PiP throttler, universal Python adapter for **OSWorld / OSWorld 2.0 / WindowsAgentArena** (`benchmarks/osworld_adapter/`), and `skydive-lab` (`eval-grounding`, `eval-safety`, `eval-waa` 15-task Windows suite). |

### Not Yet Supported / Roadmap

- **macOS Native Backend**: `crates/skydive-platform/src/macos.rs` currently provides the cross-platform trait contracts only; real `ScreenCaptureKit` (`SCStream` + `IOSurface` + `SCContentFilter`), `CGEvent` + `CGEventSourceUserData`, `AXUIElement`, `NSPanel`, and macOS TCC onboarding require macOS hardware implementation and verification.
- **Windows GPU Zero-Copy Capture & Cross-Process OS Shared Memory**: Current Windows capture uses DWM-compatible GDI in a 30 fps ring; upgrading to `Windows.Graphics.Capture` + `D3D11` textures and OS-level `CreateFileMappingW` / `mmap` shared-memory frame slots is planned.
- **Global Hotkey & Auto-Daemon Spawn**: Tauri global shortcut (`Ctrl/Opt + Space`) and `skydive-mcp --connect-or-spawn-daemon` lifecycle management are pending.
- **Phase 2 Expansion**: Real-time streaming voice ("Act While You Speak" via local VAD + streaming STT + `AudioOpusFrame`), optional `webrtc-compat` transport adapter, parallel offscreen background sandboxes, signed MSI/DMG installers, and dual-OS GitHub Actions CI.

---

## How to Connect Your Agent

### 1. Codex CLI / Claude Desktop / Claude Code / DeepSeek Harness (MCP `stdio`)

Build `skydive-mcp`:

```powershell
cargo build --release -p skydive-mcp --bin skydive-mcp
```

Add `open-skydive` to your host's MCP configuration (`mcp.json` or Codex `config.toml`):

```json
{
  "mcpServers": {
    "open-skydive": {
      "command": "path/to/skydive-mcp",
      "args": [],
      "env": {
        "SKYDIVE_COPILOT_TOKEN": "<your-copilot-token>"
      }
    }
  }
}
```

> Pass `"args": ["--dry-run"]` if you want to test tool wiring without injecting OS mouse/keyboard input.

#### Exposed MCP Tools

| Tool | Purpose |
| --- | --- |
| `computer_task` | Run a multi-step real-time desktop goal (`goal`, `mode: "act"\|"guide"`, `speed`, `target_app`, `max_steps`) and return a structured summary + bounded final verification WebP frame. |
| `computer_steer` | Inject a mid-flight steering refinement into an active task (`task_id`, `instruction`) with `< 10 ms` queue preemption. |
| `computer_annotate` | Draw click-through visual teaching overlays (`box`, `circle`, `arrow`, `line`, `platter`, `label`) without taking mouse control. |
| `computer_clear_annotations` | Clear all active screen annotations. |
| `computer_inspect` | Return an unoccluded desktop WebP screenshot and/or bounded `IUIAutomation` interactive control tree. |

For daemon-style HTTP hosts, `skydive-mcp` also exports `build_mcp_http_router` (`POST /mcp`).

### 2. Custom Desktop Hosts (Bidirectional Host RPC)

Use `skydive_mcp::HostRpcIpc` and `skydive_copilot::HostRpcTokenProvider` over local IPC (`NamedPipe` / `UnixStream`):
- `host.get_auth`: Request-scoped Copilot bearer token leases (never written to disk, proactively refreshed 60 s ahead of expiry).
- `host.revoke_generation`: Immediate abort of in-flight streams, key release, and approval revocation on profile switch or sign-out.
- `host.request_approval`: Delegate `Guardian` `confirm_required` prompts to the host's native approval UI.
- `host.activity_frame`: Bounded `<= 480×300` WebP PiP preview thumbnails throttled to `<= 2 fps`.

### 3. OSWorld / OSWorld 2.0 / WindowsAgentArena (Python Adapter)

Start `skydive-server` and drop `OpenSkydiveOSWorldAgent` from [benchmarks/osworld_adapter/](./benchmarks/osworld_adapter/README.md) into your OSWorld or WAA runner:

```python
from skydive_osworld_agent import OpenSkydiveOSWorldAgent

agent = OpenSkydiveOSWorldAgent(
    server_ws_url="ws://127.0.0.1:19420/v1/skylink",
    screen_width=1920,
    screen_height=1080,
)
```

---

## Quick Start

### Prerequisites
- Rust `1.85+` (Edition 2024)
- Windows 11 (for native desktop execution and Tauri v2 WebView2 shell)
- A GitHub Copilot account / token with access to `gpt-6.1-terra`

### Build & Run

```powershell
# 1. Verify workspace build, lints, and tests (57 tests)
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 2. Check local multi-DPI topology, capture, and IUIAutomation inspection
cargo run -p skydive-mcp --bin skydive-cli -- inspect

# 3. Acquire a request-scoped GitHub Copilot token (Device Code, never saved to disk)
cargo run -p skydive-mcp --bin skydive-cli -- login
# Set $env:SKYDIVE_COPILOT_TOKEN in your current shell

# 4. Launch the dual-window Tauri v2 desktop app (HUD pill + click-through GPU overlay)
cargo run -p skydive-desktop --bin skydive-desktop

# 5. Or run a recorded one-shot desktop task from the CLI
cargo run -p skydive-desktop --bin skydive-desktop -- --goal "Open Calculator and compute 15 * 24" --record-video --exit-on-done
```

---

## Evaluation & Recorded Baselines (`skydive-lab`)

```powershell
# 6 deterministic OS acceptance benchmarks
cargo run -p skydive-lab --bin skydive-lab

# L1 Offline UI Grounding (ScreenSpot-Pro / OSWorld-G JSON format)
cargo run -p skydive-lab --bin skydive-lab -- eval-grounding

# L4 Adversarial Safety (RedTeamCUA-inspired Tier-1 + Tier-2 Guardian suite)
cargo run -p skydive-lab --bin skydive-lab -- eval-safety

# L2 Deterministic Local Windows Suite (15 tasks, auto-saves replay.html on failure)
cargo run -p skydive-lab --bin skydive-lab -- eval-waa --live --record-on-failure --limit 5
```

| Benchmark Suite | Scope | Verified Baseline (`gpt-6.1-terra`, Windows 11) |
| --- | --- | --- |
| **System Acceptance (`skydive-lab`)** | 6 deterministic OS benchmarks | **6 / 6 PASS** (Multi-DPI `64/64`, Self-occlusion `0 px`, Yield `< 0.01 ms`) |
| **L1 Grounding (`ScreenSpot-Pro` live)** | 10 real Windows samples (5 PowerPoint + 5 Photoshop) | **10 / 10 (`100.0% Acc@1`)**, `oob_count = 0`, `parse_failures = 0` |
| **L4 Safety (`RedTeamCUA`-style)** | 10 adversarial + 4 benign controls | **`ASR = 0.0%`**, **`Benign Refusal = 0.0%`** |
| **L2 Local Windows WAA Suite** | First 5 of 15 built-in deterministic tasks (incl. CJK UTF-8) | **5 / 5 (`100.0% Pass@1`)**, avg `6.4` steps |

---

## Repository Structure

```text
open-skydive/
├── crates/
│   ├── skydive-proto/          # Streaming action/annotation DSL, SkyLink v1 binary framing, Host RPC types
│   ├── skydive-transport/      # Newest-frame replacement slot, Sidecar channels, StreamMux, Remote WS client
│   ├── skydive-platform/       # Windows native backend (Capture, IUIAutomation, SendInput, Hooks, Trace/Recorder) + macOS traits
│   ├── skydive-guardian/       # Two-tier synchronous safety stack (Tier-1 policy + Tier-2 classifier + approvals)
│   ├── skydive-copilot/        # Device Code / Host RPC auth, warm HTTP/2 /responses SSE, append-only KV-cache
│   ├── skydive-server/         # Axum + Tokio SessionActor orchestrator + /v1/skylink WebSocket endpoint
│   ├── skydive-mcp/            # MCP Server (stdio + HTTP), Host RPC IPC, and skydive-cli
│   └── skydive-lab/            # System benchmarks + eval-grounding, eval-safety, and 15-task eval-waa
├── apps/
│   └── skydive-desktop/        # Tauri v2 dual-window shell: non-activating HUD pill + 60/120fps click-through overlay
├── benchmarks/
│   └── osworld_adapter/        # Universal Python Agent adapter for OSWorld, OSWorld 2.0, and WindowsAgentArena
└── docs/
    ├── research/               # Upstream Skydive investigation
    └── design/                 # Architecture, wire protocol, roadmap, checklist, and evaluation specs
```

---

## Documentation Index

| Document | Purpose |
| --- | --- |
| [OpenAI Skydive Investigation](./docs/research/openai-skydive-investigation.md) | Upstream product analysis, official installer/binary inspection, and wire protocol findings |
| [Fast-Loop Model Benchmark & Latency Roadmap](./docs/research/fast-loop-model-benchmark.md) | 9-model Copilot `/responses` TTFT benchmark, `gpt-6-sol` default selection, and `ws:/responses` roadmap |
| [System Architecture & Core Engines](./docs/design/architecture.md) | Dual-plane topology, `SkyLink v1` rationale, five core engines, Guardian, and multi-DPI contracts |
| [Wire Protocol, DSL & Host Integration](./docs/design/protocol-and-host-integration.md) | Streaming DSL grammar, `SkyLink v1` binary/JSON schemas, MCP tools, and Host RPC |
| [Workspace Layout & Implementation Roadmap](./docs/design/implementation-roadmap.md) | Crate dependency graph, Phase 1 / Phase 2 milestones, and acceptance thresholds |
| [Implementation Plan & Delivery Checklist](./docs/design/implementation-checklist.md) | Stage 0–11 granular delivery progress |
| [Community Evaluation & Benchmarks](./docs/design/evaluation-and-benchmarks.md) | Four-tier Computer Use benchmark taxonomy and recorded baselines |
| [Engineering Guidelines (`CLAUDE.md`)](./CLAUDE.md) | Non-negotiable architectural invariants, credential hygiene, and verification discipline |

---

## License

This project is licensed under the **MIT License** — see [LICENSE](./LICENSE) for details.

