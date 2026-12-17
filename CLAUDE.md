# CLAUDE.md

## Project Overview

`open-skydive` is a cross-platform (**macOS + Windows**) real-time Computer Use client, orchestrator server, and multi-host integration runtime powered by **GitHub Copilot API (`gpt-6.1-terra` via persistent `ws:/responses` with warm HTTP/2 `POST /responses` SSE fallback)**.

- **Stack**: Rust Cargo workspace (`tokio`, `axum`, `reqwest` with HTTP/2, `tokio-tungstenite`, `serde`, platform-native macOS/Windows crates) + **Tauri v2** lightweight desktop shell (`apps/skydive-desktop`) for the non-activating floating HUD, click-through 60/120 fps GPU annotation overlay, and `--overlay-daemon` UDP bridge.
- **Deployment Modes**: Dual-mode architecture—runs either as an all-in-one local desktop daemon/Sidecar (zero external server setup, zero-copy frame ring) or with a standalone remote `skydive-server` over `SkyLink v1` binary WebSocket multiplexing.
- **Host Ecosystem**: Serves standalone users via global hotkey HUD (`Ctrl/Opt + Space`), general Desktop Agents (**Codex CLI**, **Claude Desktop / Claude Code**, **DeepSeek Harness**) via standard **MCP (`stdio` + Streamable HTTP)**, and custom desktop hosts via the bidirectional **Host RPC Bridge**.

## Context Loading Guide

Before implementing or modifying any component, read the corresponding design document:

| Task Area | Read First |
| --- | --- |
| Upstream Skydive behavior, constraints, or parity targets | [docs/research/openai-skydive-investigation.md](docs/research/openai-skydive-investigation.md) |
| Model TTFT benchmarks, `ws:/responses` transport, & latency roadmap | [docs/research/fast-loop-model-benchmark.md](docs/research/fast-loop-model-benchmark.md) |
| Overall system design, capture/settlement, Copilot KV-cache, or UX engines | [docs/design/architecture.md](docs/design/architecture.md) |
| Action DSL, `SkyLink v1` wire frames, MCP tools, or Host RPC | [docs/design/protocol-and-host-integration.md](docs/design/protocol-and-host-integration.md) |
| Crate boundaries, dependency order, milestones, or `skydive-lab` benchmarks | [docs/design/implementation-roadmap.md](docs/design/implementation-roadmap.md) |
| Granular Stage 0–12 delivery checklist and current progress | [docs/design/implementation-checklist.md](docs/design/implementation-checklist.md) |
| Community benchmarks (ScreenSpot-Pro, RedTeamCUA, WAA, OSWorld) & `skydive-lab` evals | [docs/design/evaluation-and-benchmarks.md](docs/design/evaluation-and-benchmarks.md) |

## Non-Negotiable Architectural & Safety Invariants

1. **English-Only Repository Content**: All code, comments, documentation, commit messages, PR descriptions, schemas, and logs must be written in English. Exceptions apply only to test fixtures explicitly validating CJK/multilingual IME text injection.
2. **Credential Hygiene & Per-Request Copilot Auth**:
   - Never log, persist in plaintext, or forward raw GitHub OAuth or Copilot session tokens into child tool outputs, telemetry, or UI logs.
   - In Host-delegated mode, acquire request-scoped credentials over the authenticated local IPC channel and honor host profile/session revocation immediately.
   - Always send `Copilot-Vision-Request: true` when `/responses` payloads include `input_image` items.
3. **Zero Self-Occlusion in Screen Capture**:
   - Both the floating HUD window and the full-screen annotation/cursor overlay **must** be excluded at the OS compositor capture boundary (`SCContentFilter` window exclusion on macOS; `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` on Windows) so model vision never ingests its own bounding boxes, labels, or ink strokes.
4. **Human Input Priority & Zero Focus Stealing**:
   - Every synthetic mouse/keyboard event injected by `skydive-platform` must carry `open-skydive`'s magic source tag (`CGEventSourceUserData` on macOS; `dwExtraInfo` on Windows).
   - Un-tagged physical pointer motion or keystrokes detected by `PhysicalInputMonitor` must pause pending queued commands within `< 5 ms`. Double-pressing `Esc` within `1000 ms` unconditionally aborts the active task.
   - The HUD composer window must remain non-activating (`NSPanel` `.nonactivatingPanel` on macOS; `WS_EX_NOACTIVATE` on Windows) so users can type mid-flight steering instructions while target apps are being operated.
5. **Append-Only Prefix Stability for KV Cache**:
   - Never mutate or re-serialize prior turn items in `skydive-copilot`'s conversation prefix, and never leave stale full-resolution screenshots in historical turns. Historical turns retain compact deterministic action/outcome text; images live only in the active tail temporal bundle.
6. **Clean-Room Implementation**:
   - Never bundle, copy, patch, or redistribute proprietary binaries or assets from OpenAI's `ChatGPT.app` / `Skydive.app`. All crates, shaders, icons, sound cues, and protocol implementations in `open-skydive` are clean-room first-party or permissively licensed open-source works.

## Verification Discipline

- Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` after every Rust change.
- Native capture, coordinate scaling, focus non-interference, CJK Unicode text entry, and `< 5 ms` physical input yield must be verified against `skydive-lab` deterministic targets rather than mocked unit tests alone.
