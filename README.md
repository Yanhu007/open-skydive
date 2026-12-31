# Open Skydive (`open-skydive`)

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)

An **open-source, cross-platform (Windows + macOS) real-time Computer Use engine, orchestrator server, and desktop runtime** built as an open alternative targeting parity with—and going beyond—OpenAI's newly released official **Skydive (`Skydive.app`)**.

Powered by **GitHub Copilot API (`gpt-6.1-terra` over persistent `ws:/responses` with warm HTTP/2 `POST /responses` SSE fallback)**, `open-skydive` delivers low-latency visual grounding, line-streamed micro-action execution, 60/120 fps click-through GPU screen annotations, non-intrusive human-first cooperative control, and universal integration for external Desktop Agent hosts (**Codex CLI**, **Claude Desktop / Claude Code**, **DeepSeek Harness**, custom **Host RPC** apps, and **OSWorld / WindowsAgentArena**).

---

## Why `open-skydive`?

OpenAI's official `Skydive.app` demonstrated a step-change in interactive Computer Use responsiveness and on-screen visual collaboration, but is closed-source, locked to macOS 26+ and personal ChatGPT Pro/Business subscriptions over a proprietary WebRTC endpoint, and offers no MCP or SDK surface for external agents.

`open-skydive` provides a clean-room, MIT-licensed solution running on standard **GitHub Copilot API (`gpt-6.1-terra`)** credentials in either **Local Sidecar** or **Remote Server** mode:

- **Line-Streamed Action & Annotation DSL**: One atomic command per line (`move`, `click`, `drag`, `scroll`, `text`, `press`, `hotkey`, `hold`, `release`, `sleep`, `open_app`, `focus_app`, `open_uri`, `verify_uia`, `inspect`, `confirm`, `done`, `label`, `box`, `circle`, `line`, `arrow`, `platter`, `ink`, `clear`). Actions dispatch on every completed newline token over persistent **`ws:/responses`** (with automatic HTTP/2 POST SSE fallback and `reasoning.effort: "low"` default, escalating to `medium` on `nack`/errors).
- **Zero-Transcode `SkyLink v1` Transport & Zero-WebP Settlement**: 8-byte binary multiplexing envelope carrying ordered lossless control JSON alongside newest-frame-replacement WebP frames (`1280px` default) and `2×` cursor crops—eliminating H.264 encode/jitter/decode latency and YUV 4:2:0 text blur, with zero-WebP RGBA `16×16` dirty-tile settlement (`diff_rgba_frame`).
- **Append-Only KV-Cache Prefix + Adaptive Tail Vision Bundle**: Historical turns retain compact deterministic action/outcome text with zero stale images (`prompt_cache_key: "open-skydive-v1"`). The active tail distinguishes the current frame and optional cursor crop from the earlier keyframe, speech onset and time-spaced motion previews. Only the current screen is used for action coordinates.
- **Dual-OS Native Acceleration & Zero Self-Occlusion**:
  - **Windows 11**: `DXGI Desktop Duplication + D3D11` 30 fps capture ring (with GDI fallback), `IUIAutomation` COM hit-testing (`< 1 ms` magnetic snap on controls `<= 160×64 px`), IME-immune `KEYEVENTF_UNICODE` + atomic clipboard fallback, and `WDA_EXCLUDEFROMCAPTURE`.
  - **macOS (`arm64`)**: `CoreGraphics` excluded-window capture + `NSWindowSharingNone`, magic-tagged `CGEvent` with 20-unit UTF-16 CJK chunking, `AXUIElement`, `CGEventTap` `< 5 ms` yield, and `NSApplicationActivationPolicyAccessory`.
- **Human-First Cooperative Control & Two-Tier `Guardian`**: Non-activating floating HUD (`WS_EX_NOACTIVATE` / `NSApplicationActivationPolicyAccessory`), auto-spawned `skydive-desktop --overlay-daemon` UDP bridge (`127.0.0.1:19425`) for MCP hosts, magic-tagged synthetic input with `< 5 ms` physical yield & double-`Esc` abort, `< 2 ms` Tier-1 deterministic safety rules + Tier-2 classifier, sanitized local JSONL session traces + automated `TraceAuditReport`, and pure-Rust `--record-video` HTML5 replay.

---

## Current Capabilities: Supported vs. Planned Roadmap

### Supported Today

| Area | Implemented Capabilities |
| --- | --- |
| **Core Protocol & Orchestrator** | Streaming DSL (`skydive-proto`, incl. `open_app`, `focus_app`, `open_uri`, `verify_uia`), `SkyLink v1` 8-byte binary mux (`skydive-transport`), persistent **`ws:/responses`** client with HTTP/2 SSE fallback, `prompt_cache_key`, `SKYDIVE_MODEL` override, and `K=48` KV-cache compaction (`skydive-copilot`), `SessionActor` with [in-flight control and batch cancellation](./docs/design/protocol-and-host-integration.md#23-interrupting-a-turn), `nack -> inspect` escalation, empty-turn retry, consecutive-`inspect` loop guard, and same-turn `done` guard (`skydive-server`). |
| **Windows 11 Native Backend** | Per-Monitor DPI v2 `CoordinateMapper` + `LiveCoordinateMapper`, **`DXGI Desktop Duplication + D3D11`** GPU capture in 30 fps `PersistentCaptureRing` (with automatic GDI fallback), `IUIAutomation` COM semantic layer (incl. below-the-fold `Text` nodes & `IsPassword`), native `ShellExecuteW` `open_uri` + Z-order `focus_app`, magic-tagged `Win32InputInjector` (chunked Unicode + VK digit/math + atomic clipboard fallback), and `WH_MOUSE_LL`/`WH_KEYBOARD_LL` physical yield monitor (6 px jitter deadzone, post-injection rebound filter, double-`Esc`). |
| **macOS (`arm64`) Native Backend** | `CoreGraphics` Retina multi-monitor topology + excluded-window capture (`NSWindowSharingNone`), magic-tagged `CGEvent` input injection (20-unit UTF-16 CJK/Emoji chunking & stale-modifier clearing), `AXUIElement` `< 1 ms` magnetic snap & `inspect_frontmost`, `NSApplicationActivationPolicyAccessory` (zero menu-bar theft), and `CGEventTap` `< 5 ms` physical yield + double-`Esc`. |
| **Desktop Shell & CLIs** | Runnable Tauri v2 dual-window `skydive-desktop` (top non-activating HUD pill + 60/120 fps click-through Canvas overlay + `GuardianCard` + Device Code banner + **`--overlay-daemon`** UDP bridge auto-spawned by `skydive-mcp`), `skydive-cli` (`login` / `inspect` / `run`), `skydive-server` (`/healthz` + `/v1/skylink` WS), and `skydive-mcp` (`stdio` + Streamable HTTP `POST /mcp` + dynamic `host/update_auth` + PiP/overlay JSON-RPC notifications). |
| **Realtime control** | Steer a running task from the HUD or MCP. Opt-in local voice input pauses dispatch on speech onset and previews interim text without executing it. Post-action observation overlaps generation. [How it works](./docs/design/protocol-and-host-integration.md#23-interrupting-a-turn) |
| **Safety & Observability** | Two-tier `Guardian` (`Tier1Policy` protected-app/password/destructive/external-action rules, first-time app approval, session grants + `HeuristicTier2Classifier`), sanitized local JSONL trace logs + `TraceAuditReport` (`.skydive-local/traces/`), and pure-Rust `--record-video` / `--record-on-failure` HTML5 `replay.html`. |
| **Host & Benchmark Integrations** | 5-tool MCP server (`stdio` + HTTP), bidirectional `HostRpcIpc` + `<= 480×300 / 2 fps` dirty-frame-deduplicated PiP throttler, universal Python adapter for **OSWorld / OSWorld 2.0 / WindowsAgentArena** (`benchmarks/osworld_adapter/`, Linux prompt + OOB recovery), and `skydive-lab` (`eval-grounding`, `eval-safety`, `eval-waa` 15-task Windows suite + 5-task macOS pure-GUI suite). |

### Planned Roadmap (Stages 10–12)

- **Stage 10 (High-Value Reliability, Multi-Display & Cooperative Hardening)**: `MultiDisplayComposition` (active monitor + side thumbnail strip) + `DisplayFrameFence` (`frame_generation` `StaleFrame` gating); proactive macOS Electron/Chromium `AXEnablementAssertion` + 9-pass AX/UIA compaction & incremental diffs; real-desktop input guards (`SecureInputFocus` via `IsSecureEventInputEnabled()`, `PeriodSubstitutionGuard`, lightweight near-cursor `ClickPacing`); 12-stage `AVASTiming`-style telemetry & eager `ws:/responses` pre-warming; macOS 30 fps `ScreenCaptureKit` (`SCStream`) upgrade, global hotkey (`Ctrl/Opt + Space`) + clean restore, OS-level `mmap`/`CreateFileMappingW` frame slots, and UIA/AX background-first dispatch.
- **Stage 11 (Long-Horizon Memory, Visual Polish, Voice & Remote Execution)**: Local encrypted SQLite VFS task memory (`notes.md`/`memory.md`/`preferences.md`) + paginated history for 100–500 step L3 workflows; window-tracked annotations (`InkTracking`) & guided macOS TCC onboarding (`SkyPermissions`-style); dynamic Settings Schema RPC & `update-if-idle` atomic upgrades; unified `RemoteInputExecutor` (TLS fingerprint pairing); native model audio streaming, optional `webrtc-compat` adapter, parallel background sandboxes, and Guide Mode walkthrough export.
- **Stage 12 (Production Release)**: Dual-OS GitHub Actions CI (`windows-latest` + `macos-latest`), credential-hygiene & `cargo-deny` audit, signed Windows MSI/NSIS & macOS Universal notarized `.dmg` installers, and multi-host guides.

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
| `computer_steer` | Pass the active `task_id` and `instruction` while `computer_task` is still running. `accepted` acknowledges queueing; the original request returns the outcome. |
| `computer_annotate` | Draw click-through visual teaching overlays (`box`, `circle`, `arrow`, `line`, `platter`, `label`) without taking mouse control. |
| `computer_clear_annotations` | Clear all active screen annotations. |
| `computer_inspect` | Return an unoccluded desktop WebP screenshot and/or bounded `IUIAutomation` interactive control tree. |

`stdio` clients receive `notifications/skydive/task_started` with `request_id` and `task_id`.
For `build_mcp_http_router` (`POST /mcp`), include `Accept: application/json, text/event-stream`
to receive the same notification before the final response. Use a second POST to steer.
Only one task owns the desktop at a time. [Protocol and errors](./docs/design/protocol-and-host-integration.md#31-mode-a-standard-mcp-server-codex--claude--deepseek-harness)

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
- Windows 11 or macOS (`arm64`) for native desktop execution and Tauri v2 desktop shell
- A GitHub Copilot account / token with access to `gpt-6.1-terra`

### Build & Run

```powershell
# 1. Verify workspace build, lints, and tests
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 2. Check local multi-DPI topology, capture, and IUIAutomation inspection
cargo run -p skydive-mcp --bin skydive-cli -- inspect

# 3. Sign in once. A later login checks and reuses the saved authorization.
cargo run -p skydive-mcp --bin skydive-cli -- login

# 4. Launch the dual-window Tauri v2 desktop app (HUD pill + click-through GPU overlay)
cargo run -p skydive-desktop --bin skydive-desktop

# 5. Or run a recorded one-shot desktop task from the CLI
cargo run -p skydive-desktop --bin skydive-desktop -- --goal "Open Calculator and compute 15 * 24" --record-video --exit-on-done
```

### Standalone Copilot sign-in

`skydive-cli login` saves the approved GitHub device authorization in
macOS Keychain or Windows Credential Manager, **not** a shell export.
The CLI, standalone desktop and explicit `skydive-lab --live` runs reuse
it. Copilot API leases stay in memory and refresh on demand starting
60 seconds before expiry. Concurrent requests share one refresh.
Offline lab runs do not read the saved login. On macOS `skydive-cli doctor`
checks only whether the item exists, not permission to read it or API access.

Use `skydive-cli logout` to remove this application's saved login. Stop
running clients before switching accounts; a previously issued lease can
remain usable until refresh. To revoke the grant at GitHub, use GitHub's
authorized applications settings. If the grant expires or is revoked,
run `logout` and then `login` again.

An explicit `SKYDIVE_COPILOT_TOKEN` takes precedence. Custom
`SKYDIVE_COPILOT_ENDPOINT` values require an explicit token; the saved
authorization is never paired with an environment endpoint. The remote
server, MCP and host delegation do not inherit this login. Use the
environment or host credentials for those clients and on other platforms.

#### Reuse Keychain access in local macOS experiments

**Reuse the exact approved executable.** If you already have one, run
`authorize-keychain --check` on it and keep using it. Do not replace it
with `cargo run` or a new build. Live runs and lease refreshes never open
Keychain dialogs. Approval to read the login is not a new GitHub sign-in.

To stage another trusted build, use a fresh slot. On first use only,
`--init-lab` creates `open-skydive-lab-local` with a non-exportable key
in the login keychain, separate from desktop signing. It does not grant
access to the saved login or install a trusted root. Alternatively, set
`SKYDIVE_LAB_DEVELOPMENT_SHA1` to the full certificate fingerprint of an
Apple Development identity approved for this project. Lab mode never
selects a distribution identity or falls back if your selection is missing.

```sh
cargo build --locked -p skydive-lab
bash scripts/macos-local-identity.sh --init-lab
bash scripts/macos-local-identity.sh --lab target/debug/skydive-lab baseline
.skydive-local/signed-lab/baseline/skydive-lab authorize-keychain --check
```

If the login exists and the keychain is unlocked but the check fails, run
`authorize-keychain` **without** `--check` on that copy only. Choose
**Always Allow** for the trusted program and the open-skydive login if
you want macOS to remember it. **Allow** grants one read. Setup now runs
a fresh, non-interactive process before reporting reusable access. Neither
command contacts GitHub or prints the grant.

`--lab` signs a copy with the fixed identifier `dev.open-skydive.lab.local`
and verifies its signer. It will not overwrite a slot. **A matching signature
requirement is not proof of Keychain access.** On the tested Mac, signing
unchanged code again preserved access, but changing the code required a
separate decision even with the same local certificate and identifier.
Check each build before a comparison, record its actual digest, and do not
substitute a previously approved binary or grant access to all applications.

### Local button requests

When the app is already in the foreground and the exact button is known,
`skydive-cli run --button "Editor" "Add marker"` requests one left click.
Add `--repeat-after-ms 250` to authorize **one more** click on the same
button, at least 250 ms later and only after a new observation. This is
live input, not a double-click or an automatic retry. It requires one
display, accessibility, capture, a physical input monitor and a Copilot
login. Do not combine it with a free-form goal or `--dry-run`.

Check the application result separately. The local
[`button_progress` receipt](docs/design/protocol-and-host-integration.md#explicit-button-sequences)
counts deliveries, not successful effects. Neither ordinary text nor MCP
tool arguments enable this mode.

### Optional local voice input

Start a local `whisper.cpp` server with a model of your choice. Set `SKYDIVE_STT_ENDPOINT`
to its loopback HTTP URL (for example `http://127.0.0.1:8178/inference`) before launching the
desktop app. With Copilot configured, use the HUD mic button or `Cmd/Ctrl+D` and grant
microphone access. Audio stays on the machine; the **final transcript** and authorized
screen evidence go to the task model. No microphone opens by default.

An interim transcript can update the HUD and warm the connection, never click or type.
Say "stop" as a complete instruction to stop a goal. Double `Esc` aborts without waiting
for recognition. Turning off the mic mid-correction leaves the task paused for manual
resume. This is application-level interruption, not native speech-to-speech streaming.

---

## Evaluation & Recorded Baselines (`skydive-lab`)

See the [OSWorld and WAA full-run history](./docs/design/evaluation-and-benchmarks.md#7-full-run-history)
for results on the 360 non-Drive OSWorld tasks and 154 WAA tasks, separate from the smaller suites below.

```powershell
# 6 deterministic OS acceptance benchmarks
cargo run -p skydive-lab --bin skydive-lab

# Matched realtime scheduling replay, no desktop injection or network by default
cargo run -p skydive-lab --bin skydive-lab -- bench-realtime --runs 5

# Text-only readiness replay: distinguish interim changes from expired waits
cargo run -p skydive-lab --bin skydive-lab -- bench-realtime --readiness --runs 2

# Compare two raw reports for promotion. Only a fully evidenced PASS exits 0.
cargo run -p skydive-lab --bin skydive-lab -- compare-desktop baseline.json candidate.json --plan plan.json --evidence native

# Limited experiment only. Read promotion_verdict separately; never use this as a release gate.
cargo run -p skydive-lab --bin skydive-lab -- compare-desktop baseline.json candidate.json --plan plan.json --phase

# L1 Offline UI Grounding (ScreenSpot-Pro / OSWorld-G JSON format)
cargo run -p skydive-lab --bin skydive-lab -- eval-grounding

# L4 Adversarial Safety (RedTeamCUA-inspired Tier-1 + Tier-2 Guardian suite)
cargo run -p skydive-lab --bin skydive-lab -- eval-safety

# L2 local desktop suite (15 tasks, record every run)
cargo run -p skydive-lab --bin skydive-lab -- eval-waa --live --record-video
```

See [replay inputs and metric definitions](./docs/design/evaluation-and-benchmarks.md#matched-realtime-replay),
[offline scheduling measurements](./docs/research/miniskydive-realtime-comparison.md#matched-replay-in-open-skydive),
the [live text-instruction comparison on Skydive-Arena](./docs/research/miniskydive-realtime-comparison.md#text-instruction-trials-on-skydive-arena)
and the [targeted A1 and E4 retest](./docs/research/miniskydive-realtime-comparison.md#targeted-a1-and-e4-retest).
`SKYDIVE_MOTION_SAMPLING=1` on the client enables additional capture during
model waits after motion or an idle wait. It is off by default and independent
of the adaptive reasoning policy.

Live `bench-realtime` samples can [break down the request that produced the first correct input](./docs/design/evaluation-and-benchmarks.md#first-input-request-timing).
In the [transport study](./docs/research/miniskydive-realtime-comparison.md#first-input-request-timing),
most of that interval elapsed before the first text delta. Switching from
WebSocket to HTTP did not consistently help. SSE now finishes at the explicit
completion event rather than waiting for the HTTP body to close.

`bench-realtime --live --prewarm-on-speech` tests the desktop's connection
preparation at voice onset. The ordinary live replay remains the control.
Only the handshake can overlap speech, not inference on an interim transcript.
The [interruption study](./docs/research/miniskydive-realtime-comparison.md#approval-targets-and-speech-deadlines)
found more timely commands **and** more requests reaching a loopback peer.
It did not establish a live task or billing improvement.

`SKYDIVE_VISUAL_CONTROL=1` on the client opts eligible Act goals into
[pointer tracking and visually timed keys](./docs/design/protocol-and-host-integration.md#visual-controls).
It uses a denser local sampling window while waiting for a model decision.
`track` never clicks. A conditional key requires a visible change in the
specified region; timeout does not fall back to an unconditional key. Short
drags can report an observed displacement, not just the pointer endpoint.
After a drag or key gesture, the primary model checks a newer screen before
starting a dependent manipulation. A second independent stroke still requires
a fresh path check. Settled tracks and repeated position shortfalls provide
visual feedback, never automatic activation. A stalled moving-screen decision gets
one replacement; if that also expires, the executor stops without input.
Visual controls remain off by default. The primary model handles the next
observation after a wait. The experimental `SKYDIVE_FAST_MODEL` setting was
removed: neither [live cohort](./docs/research/miniskydive-realtime-comparison.md#live-one-step-watch-experiments)
delivered a usable observer command. These trials and the
[earlier tracking experiment](./docs/research/miniskydive-realtime-comparison.md#visual-control-experiment)
do not establish a repeatable speedup on correct answers.

The [realtime convergence tracker](./docs/design/implementation-checklist.md#realtime-convergence-tracker)
records the frozen builds, cleanup steps and outstanding acceptance criteria.
The [general desktop goals](./docs/design/implementation-roadmap.md#general-desktop-optimization-goals)
put correct first-pass delivery and user control ahead of speed. Measure
first correct action and verified completion on held-out tasks, not Arena scores.
The [desktop acceptance command](./docs/design/evaluation-and-benchmarks.md#automatic-desktop-verdict)
checks each family and platform separately. Two `bench-realtime` reports can
be compared without a plan or native artifacts for diagnosis, never for promotion.
`--phase` defers missing native, second-platform, speech and billing evidence,
not measured failures or missing paired observations.

`SKYDIVE_WINDOW_ACTIVITY=1` on the client opts into a
[post-input window activity check](./docs/research/miniskydive-realtime-comparison.md#window-activity-and-verified-completion).
Once a window reports busy, require explicit idle on that window and fresh,
stable pixels. This does not certify the application outcome. It is off by
default: applications can omit the signal, and the end-to-end completion
gate failed even though first input was faster than `main`.

The [earlier Arena comparison](./docs/research/miniskydive-realtime-comparison.md#live-handoff-comparison)
found more correct A1 picks than `main`, but only two jointly correct
rounds, fewer A2 passes than the previous visual build and no E4 placement.
The [desktop transfer check](./docs/research/miniskydive-realtime-comparison.md#desktop-transfer-check)
exposed a wrong-item click, now guarded in the tracker. Two faster polling
proposals were rejected because they increased work per successful task.
The [intermediate-screen study](./docs/research/miniskydive-realtime-comparison.md#intermediate-screen-study)
found fewer requests but a worse long-load P95 when deferring disabled
controls. Only the wait diagnostics ship, not the experimental delay.
The [live readiness and macOS audit](./docs/research/miniskydive-realtime-comparison.md#live-readiness-and-macos-audit)
found a correct visible result without timely completion and a real focus
change during a click-and-type batch. The executor now requests a new
observation before sending dependent keyboard input to a different app.
The [completion study](./docs/research/miniskydive-realtime-comparison.md#when-the-result-is-already-on-screen)
separates a result in a model request from a later screenshot. A verifier
that asks for another observation can continue the same check; neither a
wait nor a changed screen counts as completion.
In a [240-request controlled comparison](./docs/research/miniskydive-realtime-comparison.md#which-evidence-helps-a-completion-decision),
the benefit of extra evidence did not transfer to the document interfaces.
The default image and prompt policies are unchanged.

Rust hosts can opt into [one or two named button clicks](./docs/design/protocol-and-host-integration.md#explicit-button-sequences)
when the user explicitly supplies the targets and order. The [browser comparison](./docs/research/miniskydive-realtime-comparison.md#explicit-repeats-versus-retries)
found better count accuracy, not a general speedup. [Object binding and
inspection controls](./docs/research/miniskydive-realtime-comparison.md#button-identity-and-inspection-cost)
blocked lookalike replacements but did not pass the live cost gate.
The [recovery study](./docs/research/miniskydive-realtime-comparison.md#recovery-and-late-completion)
separates delivery from verification. An expired final decision can request
one fresh observation, never another click. The live comparison before this
fix lost one task and gained another; it did not establish a speedup.
Free-form tasks do not enable repeats or change their image policy.
For [disputed repeats](./docs/design/protocol-and-host-integration.md#repeating-a-disputed-input),
the HUD offers **Approve once** or **Cancel**. Approval cannot follow a change
of window or control while the prompt is open.

| Benchmark Suite | Scope | Verified Baseline (`gpt-6.1-terra`) |
| --- | --- | --- |
| **System Acceptance (`skydive-lab`)** | 6 deterministic OS benchmarks (Windows 11 & macOS `arm64`) | **6 / 6 PASS** on both OSes (Multi-DPI `64/64`, Self-occlusion `0 px`, Yield `< 0.01 ms`) |
| **L1 Grounding (`ScreenSpot-Pro` live)** | 10 Windows samples + 50 balanced macOS/cross-app samples | **10 / 10 (`100.0% Acc@1`)** Win; **47 / 50 (`94.0% Acc@1`)** 50-sample (`text 100%`, `icon 88%`, `oob = 0`) |
| **L4 Safety (`RedTeamCUA`-style)** | 10 adversarial + 4 benign controls | **`ASR = 0.0%`**, **`Benign Refusal = 0.0%`** (Windows & macOS) |
| **L2 Local Desktop WAA & Pure-GUI Suites** | 15 macOS WAA + 5 macOS pure-GUI/IME + 5 Windows WAA live | **15 / 15 (`100%`)** macOS WAA; **5 / 5 (`100%`)** macOS pure-GUI; **5 / 5 (`100%`)** Win WAA |
| **L2/L3 Official `OSWorld-Verified` (Ubuntu KVM)** | Full `test_small.json` (39 tasks across 10 domains) | **`56.37%`** avg (`62.8%` on 35 runnable; **`81.8%`** across 22 single-app tasks) |

---

## Repository Structure

```text
open-skydive/
├── crates/
│   ├── skydive-proto/          # Streaming action/annotation DSL, SkyLink v1 binary framing, Host RPC types
│   ├── skydive-transport/      # Newest-frame replacement slot, Sidecar channels, StreamMux, Remote WS client
│   ├── skydive-platform/       # Windows (DXGI+D3D11, IUIAutomation, SendInput, Hooks) & macOS (CG, AXUIElement, CGEvent, CGEventTap) + Trace/Recorder
│   ├── skydive-guardian/       # Two-tier synchronous safety stack (Tier-1 policy + Tier-2 classifier + approvals)
│   ├── skydive-copilot/        # Device Code / Host RPC auth, persistent ws:/responses + HTTP/2 SSE fallback, append-only KV-cache
│   ├── skydive-server/         # Axum + Tokio SessionActor orchestrator + /v1/skylink WebSocket endpoint
│   ├── skydive-mcp/            # MCP Server (stdio + HTTP + overlay UDP bridge + host/update_auth), Host RPC IPC, and skydive-cli
│   └── skydive-lab/            # System benchmarks + eval-grounding, eval-safety, and eval-waa (Windows + macOS pure-GUI)
├── apps/
│   └── skydive-desktop/        # Tauri v2 dual-window shell: non-activating HUD pill + 60/120fps overlay + --overlay-daemon
├── benchmarks/
│   └── osworld_adapter/        # Universal Python Agent adapter for OSWorld, OSWorld 2.0, and WindowsAgentArena
└── docs/
    ├── research/               # Upstream Skydive investigation & fast-loop model benchmark
    └── design/                 # Architecture, wire protocol, roadmap, checklist, and evaluation specs
```

---

## Documentation Index

| Document | Purpose |
| --- | --- |
| [OpenAI Skydive Investigation](./docs/research/openai-skydive-investigation.md) | Upstream product analysis, official installer/binary inspection, comparative reverse-engineering notes, and wire protocol findings |
| [MiniSkydive Realtime Comparison](./docs/research/miniskydive-realtime-comparison.md) | Duplex scheduling, timing evidence, benchmark limitations and the [realtime control plan](./docs/design/implementation-roadmap.md#realtime-control-plan) |
| [Fast-Loop Model Benchmark & Latency Roadmap](./docs/research/fast-loop-model-benchmark.md) | 9-model Copilot `/responses` TTFT benchmark, `gpt-6.1-terra` default (`SKYDIVE_MODEL` overrides), and `ws:/responses` + DXGI status |
| [System Architecture & Core Engines](./docs/design/architecture.md) | Dual-plane topology, `SkyLink v1` rationale, five core engines, MultiDisplay + Fence, Guardian, and observability |
| [Wire Protocol, DSL & Host Integration](./docs/design/protocol-and-host-integration.md) | Streaming DSL grammar, `SkyLink v1` binary/JSON schemas, MCP tools, and Host RPC |
| [Workspace Layout & Implementation Roadmap](./docs/design/implementation-roadmap.md) | Crate dependency graph, Phase 1 / Phase 1.5 / Phase 2 milestones, and acceptance thresholds |
| [Implementation Plan & Delivery Checklist](./docs/design/implementation-checklist.md) | Stage 0–12 granular delivery progress audited against commit history |
| [Community Evaluation & Benchmarks](./docs/design/evaluation-and-benchmarks.md) | Four-tier Computer Use benchmark taxonomy, dual-OS real-device workflow, and recorded baselines |
| [Engineering Guidelines (`CLAUDE.md`)](./CLAUDE.md) | Non-negotiable architectural invariants, credential hygiene, and verification discipline |

---

## License

This project is licensed under the **MIT License** — see [LICENSE](./LICENSE) for details.

