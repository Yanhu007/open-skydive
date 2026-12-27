# Wire Protocol, Streaming DSL & Multi-Host Integration Specification

<!-- Last verified: 2026-12-17 -->

## 1. Line-Streamed Action & Annotation DSL (`skydive-proto::dsl`)

To minimize Time-to-First-Action (TTFA) on Copilot `ws:/responses` (and HTTP/2 `POST /responses` fallback), `gpt-6.1-terra` outputs one atomic command per line. Every DSL command (**25 commands total**) has a 1-to-1 lossless bidirectional mapping to the structured JSON `CommandBody` AST transmitted over `SkyLink v1`.

The model may precede actions with a single non-executable `#progress` JSON
comment (`remaining`, `observed`, `barrier`, optional `outputs` count pair).
It is consumed in the server, never dispatched to an executor. It is an
untrusted report, not an instruction, an evaluator signal or proof of success.
`outputs` means `[required, verified]` in consistent units (files, objects or
entries). The required count must be positive and the verified count cannot
exceed it. A later omission or smaller actor estimate does not erase an
earlier scope. A scope change requests an independent count within the existing
check budget. A smaller count alone cannot reduce a wider estimate. An
explicit revised tally or an independent itemized shortfall can reconcile
an actor estimate; an established inventory still takes precedence.
A retry cannot retract outstanding work on the same observation. Steering
resets the inventory without replenishing the advertised step budget.

During a read-only delivery check, `done "inventory R V"` records a positive
requested count and a visible count between zero and the request, both
canonical decimal integers. This is internal to the reviewer, not a client
command. Neither an inventory nor `done "on_track"` can complete the goal.
A shortfall redirects the actor; a conflicting later count cannot silently
redefine the required set. The reviewer receives no proposed count or action
history. Only the original actor command, checked by Guardian, can be dispatched.

The existing completion review uses `done "readback R V"` after an acknowledged
save shortcut, substantial non-URL input (at least 32 trimmed UTF-8 bytes),
an unresolved batch or a report of missing objects or outputs. The reviewer
independently counts the requested results and the distinct results visible
at the intended destination, in the same units
as an inventory. For a single outcome both counts must be 1. A partial result
updates the inventory without authorizing completion. A bare `verified` is
insufficient. Other completion checks retain `done "verified N"` for a counted
set and `done "verified"` for a directly visible, uncounted goal.

For acknowledged substantial input followed immediately by Enter or Return,
the submission screen is not an independent destination view. A full tally
there is provisional, even during a progress check. A premature completion
yields `unverified` and `terminal_held`, not `verified`. A provisional
multi-item count survives an omitted actor report. The same input and its
dependent tail are withheld on that view. Reveal the actual object or a
read-only listing and check distinct results against the whole request. A
replayed frame or a cursor blink cannot release the hold. The existing
completion pass checks the new view; no new wire command is introduced.

For an ordered list of at most 64 requested items, a partial inventory or
read-back may specify the gaps, for example `done "inventory 4 2 missing 1,3"`
or `done "readback 4 2 missing 1,3"`. The positions are 1-based in the user's
list, **not** screen order. Use exactly `R - V` strictly increasing canonical
decimal positions in range. A counted completion check may also report this
partial read-back, never use it to complete a goal. Omit the suffix if the
order or any position is uncertain; larger sets still use counts. Invalid
lists cannot update the inventory or approve completion. A new inventory
replaces the earlier positions, even if the new report is count-only.

### 1.1 Pointer, Keyboard, Native OS Fast-Path & Control Grammar

| DSL Line Syntax | Semantics | Execution Notes |
| --- | --- | --- |
| `move <x>,<y>` | Glide virtual/target cursor to normalized `(x, y)` in `[0, 1000]` | Animates at configured `Deliberate` / `Balanced` / `Fast` speed |
| `click [left\|right\|middle\|double] [<x>,<y>\|#<id>]` | Click at current point, normalized `(x, y)`, or compacted AX/UIA node `#<id>` *(Stage 11.4)* | Applies `< 1 ms` AX/UIA magnetic sub-pixel snap (`<= 160×64 px`) or background-first semantic invoke on `#<id>` |
| `drag <x1>,<y1> <x2>,<y2>` | Smooth press-drag-release gesture | Automatically releases on physical user interruption or abort |
| `scroll <dy>[,<dx>]` | Pixel/wheel scroll at current cursor location (`negative=down`, `positive=up`) | Auto-centers cursor inside foreground window before scrolling; uses smooth wheel deltas |
| `text [#<id>] <json_or_raw_string>` | Instant IME-immune Unicode text entry (focused element or AX/UIA node `#<id>` *(Stage 11.4)*) | Blocked automatically if focused element is a secure password field or macOS Secure Input is active |
| `focus #<id>` *(Stage 11.4)* | Focus compacted AX/UIA element `#<id>` semantically | Enables reliable background-first field targeting without cursor warping |
| `press <Key>` | Single key tap (e.g., `Return`, `Tab`, `Escape`, `ArrowDown`) | Normalizes cross-platform key names (`CmdOrCtrl` -> `Cmd` / `Ctrl`); clears stale modifiers |
| `hotkey <Mod+Key>` | Shortcut chord (e.g., `cmd+k`, `ctrl+shift+p`, `win+r`) | Checked by `Guardian` Tier-1 before injection |
| `hold <KeyOrButton>` / `release` | Hold modifier/button across commands; `release` clears all holds | Guaranteed `release` on session close, error, or double-`Esc` |
| `sleep <ms>` | Explicit bounded wait (`0..5000 ms`) | Prefer automatic visual settlement over manual `sleep` |
| `open_app "<app>"` | Launch or foreground a desktop application directly via OS shell | Faster and more reliable than visual launcher navigation |
| `focus_app "<window_title>"` | Bring an existing visible window matching substring to foreground | Promotes occluded windows via Z-order (`AttachThreadInput` on Windows) |
| `open_uri "<uri>"` | Open an OS URI or Settings deep-link (`ms-settings:...`, URLs) | Uses native `ShellExecuteW` on Windows without leaking keystrokes; auto-attaches UIA snapshot |
| `verify_uia "<expected_text>"` | Fast local `< 5 ms` AX/UIA text assertion on frontmost app | Permits safe single-turn `action -> verify_uia -> done` completion |
| `inspect` | Request immediate AX/UIA interactive element tree + `2×` crop | Escalates next turn reasoning effort if previous action failed; deduplicated per turn & guarded after 2 consecutive inspect-only turns |
| `confirm "<reason>"` | Pause and surface `GuardianCard` / Host approval before next action | Required before irreversible external sends, deletions, or purchases |
| `done "<summary>"` | Mark current user/host goal complete with concise outcome summary | Blocked in same turn as mutating actions unless preceded by `verify_uia`; flushes final verification frame |

### 1.2 Screen Overlay, Teaching & Ink Grammar

`open-skydive` treats visual communication on the user's screen as a first-class action modality—enabling both **execution transparency** ("what I'm clicking next") and **guided teaching mode** ("circle where the user should click"):

| DSL Line Syntax | Overlay Primitive | Visual Behavior |
| --- | --- | --- |
| `label "<title>" [@<x>,<y>]` | Floating status/callout pill | Updates HUD status or anchors a crisp callout badge near `(x, y)` |
| `box <x1>,<y1> <x2>,<y2> [color=#hex]` | Rounded highlight rectangle | Draws a subtle glowing target frame with hover `×` dismiss button |
| `circle <cx>,<cy> <radius> [color=#hex]` | Circular spotlight/ring | Pulses gently to guide human attention in `guide` mode |
| `line <x1>,<y1> <x2>,<y2>` / `arrow <x1>,<y1> <x2>,<y2>` | Directional pointer | Connects an on-screen `platter` note to a specific control |
| `platter <x>,<y> "<markdown_note>"` | Translucent floating note card | Supports customizable background/text colors and click-through |
| `ink stroke [(x,y)...] [tool=pen] [color=#hex]` | Freehand smooth spline stroke | GPU-rendered tapered ink curve |
| `clear` | `annotations.clear` | Clears all active screen drawings and callouts |

### 1.3 Execution Modes, Zero-Model `InstantRouter` & Per-App Notes (Planned — Stages 11.4–11.5)

- **Execution Modes**: Extends `act` and `guide` with a first-class visual **`dry_run`** mode (full screen capture, planning, and virtual cursor/annotation preview with zero OS input injection) and an optional **Private Mode** flag restricting capture/AX inspection strictly to `target_app` with exterior pixels masked out.
- **Zero-Model `InstantRouter`**: Deterministic pre-LLM matcher translating unambiguous commands (`scroll up/down [N|page]`, `next/prev tab`, `zoom in/out`, `open <app|url>`, `press <chord>`, `click/double/right click`, `again / a little more`, and browser-gated `find`/`back`/`forward`/`reload`/`new_tab`) directly into DSL lines routed through the same `Guardian` safety gate.
- **Diagnostics & Per-App Notes**: `skydive-cli doctor [--ping]` + secret-free `readiness.json` report OS permissions, display topology, and provider health; `~/.open-skydive/app-notes.json` injects per-app instructions strictly when that app is frontmost/targeted without weakening safety confirmations.

---

## 2. `SkyLink v1` Realtime Transport Framing (`skydive-transport`)

### 2.1 Binary Multiplexing Envelope (Remote WebSocket & Local Pipe)

Over HTTP/2 WebSocket (`/v1/skylink`) or local IPC stream, each binary frame uses an 8-byte little-endian header to avoid Base64 bloat:

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
| Magic (0x53)  | Version (0x01)| FrameType (u8)| Flags (u8)    |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
| Payload Length (u32 LE, max 16 MiB)                           |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
| Payload Bytes ...                                             |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- `0x01` `ControlJson`: UTF-8 JSON `ClientEvent` or `ServerEvent` (`<= 64 KiB`).
- `0x02` `ScreenFrameWebP`: `[u64 capture_ntp_ms][u16 display_id][u16 width][u16 height][u8[32] dirty_grid_256bit][webp_bytes...]` *(Stage 10 planned: optional `u64 frame_generation` header extension for `DisplayFrameFence` cross-display gating)*.
- `0x03` `CursorCropWebP`: `[u64 capture_ntp_ms][u16 center_x][u16 center_y][u16 crop_px][webp_bytes...]`.
- `0x04` `SharedMemoryDescriptor` (Local Sidecar only): `[u64 slot_generation][u32 ring_slot_index][u32 byte_len]` referencing pre-mapped OS shared memory (`mmap` / `CreateFileMappingW`).
- `0x05` `AudioOpusFrame` (Reserved for Phase 2 Voice): `[u64 capture_ntp_ms][opus_48k_packet...]`.

### 2.2 Core Control Events (`skydive-proto::events`)

#### Server -> Client (`ServerEvent`)
- `session.created`: `{ session_id, server_mode: "sidecar" | "remote", model: "gpt-6.1-terra", capabilities }`
- `input.accepted`: `{ client_event_id, submission_id }`
- `computer.commands`: `{ batch_seq, updates: [{ op: "begin" | "delta" | "ready" | "cancelled", id, input_video_capture_ntp_ms, frame_generation?, command }] }`
- `computer.label.updated`: `{ label_id, title }`
- `computer.safety.started` / `computer.safety.finished`: `{ check_id, tier: 1 | 2, outcome: "allowed" | "blocked" | "confirm_required" | "cancelled", explanation }` *(Stage 10 planned: lightweight `click_pacing` advisory metadata for medium-risk targets)*
- `computer.inspect.started`: `{ id, scope: "focused" | "frontmost_window" | "point" }`
- `telemetry.frame`: `{ frame_id, capture_to_first_action_ms, ttft_ms, cached_input_tokens, input_tokens, output_tokens, stage_timings?, outcome_signals?, model_calls? }`. `outcome_signals` is an optional list of categorical observations (checkpoint, intervention, verification verdict, held terminal or recovery dispatch). It contains no file paths, screen contents or free-form model output. A dispatch is not a receipt, and a verification verdict is not a benchmark score.
  - `model_calls` lists logical requests in order, including in-turn retries, for example `[{"role":"actor","effort":"low"},{"role":"completion","effort":"high"},{"role":"actor","effort":"medium"}]`. Roles are `actor`, `delivery`, `destination` and `completion`. Transport retries are not new logical requests. Missing metadata does not imply any particular model or effort.
  - `input_held` indicates that the server withheld the proposed input and its dependent tail, not that earlier commands were undone. Selection shortcuts, drags, double-clicks and context-menu activation can all precede a replacement. The actor must check a new nonempty screen frame with a later `capture_ntp_ms` if the original frame was timestamped. A successful gesture receipt alone is insufficient. Only dispatched commands receive command IDs. A scope check about a separate file cannot produce terminal `verified` evidence.
  - A read-only progress check can report `wrong_target` or `incomplete` without any terminal proposal. It cannot emit `verified` to clients. For completion checks, a displaced in-place edit or missing deliverable maps to `incomplete`; an unconfirmed count maps to `unverified`. These are not instructions to overwrite files or repeat mutations.
- `memory.history.request` / `memory.attachment.request` *(Stage 11 planned)*: On-demand paginated local SQLite VFS history & chunked attachment (`<= 8 MiB`) retrieval for 100–500 step L3 workflows.
- `error` / `session.closed`: `{ code, reason, message }`

#### Client -> Server (`ClientEvent`)
- `input.text.append`: `{ client_event_id, submission_id, text, mode: "act" | "guide", steer: bool, max_steps?: u32 }`. The initial optional limit informs planning; clients enforce it and steering does not reset it.
- `computer.command.results`: `{ batch_seq, settled_in_ms, results: [{ command_id, ok, snapped_point?, error?, timing }] }`
  - Match the current batch and command IDs. A missing action receipt is unknown, or skipped after a preceding failure. Neither counts as success. Recheck the observed outcome before accepting completion; do not replay uncertain input automatically.
  - A native menu item may only be identifiable at execution time. In that case an attempted replacement before the next observation gets a failed receipt, not `input_held`. A native drag remains one command; a physical interruption or display change aborts it with `computer.input.nack`.
  - When an observation produces no commands, send an empty results list with the next observation, not a synthetic steering instruction. The native executor stops after three consecutive empty observations. A retry must not clear prior rejections, original references or output counts.
- `computer.input.nack`: `{ batch_seq, aborted_from_command_id, reason: "human_takeover" | "window_changed" | "modal_detected" | "guardian_denied" | "stale_frame" }` *(used by `DisplayFrameFence` on cross-display generation mismatch)*
- `computer.inspect.result`: `{ id, frontmost_app, window_bounds, focused_element, interactive_nodes[], ax_diff? }`
- `computer.safety.decision`: `{ check_id, approved: bool, scope: "once" | "session" }`
- `annotations.clear` / `session.pause` / `session.resume` / `session.stop`

---

## 3. Multi-Host Desktop Agent Integration (`skydive-mcp`)

A core design goal of `open-skydive` is enabling **any** Desktop Agent app to gain Skydive-speed Computer Use and on-screen visual guidance with zero proprietary lock-in.

### 3.1 Mode A: Standard MCP Server (`Codex` / `Claude` / `DeepSeek Harness`)

`skydive-mcp` runs over `stdio` (`skydive-mcp`, supporting `--dry-run`) or exposes a Streamable HTTP router (`POST /mcp` via `build_mcp_http_router`). During live `computer_task` execution, `skydive-mcp`:
- Accepts dynamic in-place token updates via JSON-RPC method **`host/update_auth`** (`{ bearer_token, endpoint?, profile_generation? }`) without restarting a pooled MCP process;
- Streams dirty-frame-deduplicated `<= 480×300 / <= 2 fps` PiP thumbnails via **`notifications/skydive/activity_frame`** and live visual action updates via **`notifications/skydive/overlay_command`**;
- Auto-spawns the sibling **`skydive-desktop --overlay-daemon`** (UDP `127.0.0.1:19425`, opt-out via `SKYDIVE_NO_OVERLAY=1`, auto-hides after 15 s idle) to render live click-through virtual cursor and annotations on the user's desktop.

#### Exposed MCP Tools

1. **`computer_task`**
   - **Input**:
     ```json
     {
       "goal": "In Excel, format the Q4 revenue table as a clustered bar chart and move the legend to the right.",
       "mode": "act",
       "speed": "balanced",
       "target_app": "Microsoft Excel",
       "max_steps": 30
     }
     ```
   - **Behavior**: Runs the high-speed `30 fps capture -> settlement -> gpt-6.1-terra streaming DSL` loop internally without flooding the outer host agent's context window with dozens of full-screen images.
   - **Output**: Structured JSON `{ status: "completed" | "needs_confirmation" | "paused_by_user" | "failed", summary, steps_executed, duration_ms, verification }` + 1 bounded final verification image (`image/webp`).
2. **`computer_steer`**
   - **Input**: `{ "task_id": "...", "instruction": "Keep the bar chart, but place the legend at the bottom instead." }`
   - **Behavior**: Injects a mid-flight steering update into the active `SessionActor`, cancelling unexecuted queued commands in `< 10 ms` and continuing seamlessly.
3. **`computer_annotate` & `computer_clear_annotations`**
   - **Input**: `{ "drawings": [{ "type": "circle", "x": 842, "y": 118, "radius": 28 }, { "type": "platter", "x": 780, "y": 165, "text": "Click Layer Mask here" }] }`
   - **Behavior**: Lets any external LLM highlight UI elements and teach users directly on their live screen without taking mouse control (`mode = "guide"`).
4. **`computer_inspect`**
   - **Input**: `{ "include_screenshot": true, "include_ax_tree": true }`
   - **Behavior**: Returns an instant zero-cold-start frame from the persistent ring buffer (with overlays excluded) plus a concise AX/UIA interactive element list.

#### Host Configuration Examples

- **Codex CLI (`config.toml`) / Claude Code / Claude Desktop / DeepSeek Harness (`mcp.json`)**:
  ```json
  {
    "mcpServers": {
      "open-skydive": {
        "command": "skydive-mcp",
        "args": ["--stdio", "--connect-or-spawn-daemon"]
      }
    }
  }
  ```

### 3.2 Mode B: Deep Host RPC Bridge (Native Host Integration)

For desktop hosts that manage their own authenticated GitHub Copilot lifecycle, `open-skydive` exposes a typed bidirectional JSON-RPC socket (`skydive-host-rpc`):

1. **Zero-ReAuth Per-Request Credential Delegation**:
   - `skydive-server` never writes host tokens to disk. Before each upstream `/responses` call (or via short-lived in-memory lease), `skydive-copilot` requests a validity-checked Copilot bearer token + active `profile_generation` from the host over `host.get_auth`.
   - Profile switch, sign-out, or session reset in the managing host sends `host.revoke_generation`, immediately aborting in-flight HTTP/2 streams, releasing held keys, and clearing overlays.
2. **Unified Approval & PiP Forwarding**:
   - When `Guardian` flags a `confirm_required` action (or first-time target app access), `open-skydive` can either show its native near-cursor `GuardianCard` or delegate the prompt to the host's native approval card (`host.request_approval`).
   - Bounded settled observation thumbnails (`<= 480×300` WebP, max 2 fps) stream over `host.activity_frame` to populate the host's in-app Picture-in-Picture preview without opening a duplicate OS screen-capture session.
3. **Dynamic Settings Schema & Idle-Safe Upgrades (Planned — Stage 11)**:
   - `host.get_settings_schema` / `host.update_settings`: Allows desktop hosts to render `open-skydive` controls (cursor speed, ClickPacing, display composition, safety gates) dynamically from native metadata rather than hardcoding UI schemas.
   - `host.update_if_idle`: Allows hosts to stage and atomically upgrade the native daemon/overlay binary once active tasks settle.
