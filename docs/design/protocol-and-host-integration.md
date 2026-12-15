# Wire Protocol, Streaming DSL & Multi-Host Integration Specification

<!-- Last verified: 2026-12-15 -->

## 1. Line-Streamed Action & Annotation DSL (`skydive-proto::dsl`)

To minimize Time-to-First-Action (TTFA) on `POST /responses`, `gpt-6.1-terra` outputs one atomic command per line. Every DSL command has a 1-to-1 lossless bidirectional mapping to the structured JSON `CommandBody` AST transmitted over `SkyLink v1`.

### 1.1 Pointer, Keyboard & Control Grammar

| DSL Line Syntax | Semantics | Execution Notes |
| --- | --- | --- |
| `move <x>,<y>` | Glide virtual/target cursor to normalized `(x, y)` in `[0, 1000]` | Animates at configured `Deliberate` / `Balanced` / `Fast` speed |
| `click [left\|right\|middle\|double] [<x>,<y>]` | Click at current or specified point | Applies `< 1 ms` AX/UIA magnetic sub-pixel snap when enabled |
| `drag <x1>,<y1> <x2>,<y2>` | Smooth press-drag-release gesture | Automatically releases on physical user interruption or abort |
| `scroll <dy>[,<dx>]` | Pixel/wheel scroll at current cursor location | Uses smooth wheel deltas (`CGScrollEventUnitPixel` / `MOUSEEVENTF_WHEEL`) |
| `text <json_or_raw_string>` | Instant IME-immune Unicode text entry | Blocked automatically if focused element is a secure password field |
| `press <Key>` | Single key tap (e.g., `Return`, `Tab`, `Escape`, `ArrowDown`) | Normalizes cross-platform key names (`CmdOrCtrl` -> `Cmd` / `Ctrl`) |
| `hotkey <Mod+Key>` | Shortcut chord (e.g., `cmd+k`, `ctrl+shift+p`) | Checked by `Guardian` Tier-1 before injection |
| `hold <KeyOrButton>` / `release` | Hold modifier/button across commands; `release` clears all holds | Guaranteed `release` on session close, error, or double-`Esc` |
| `sleep <ms>` | Explicit bounded wait (`0..5000 ms`) | Prefer automatic visual settlement over manual `sleep` |
| `inspect` | Request immediate AX/UIA interactive element tree + `2×` crop | Escalates next turn reasoning effort if previous action failed |
| `confirm "<reason>"` | Pause and surface `GuardianCard` / Host approval before next action | Required before irreversible external sends, deletions, or purchases |
| `done "<summary>"` | Mark current user/host goal complete with concise outcome summary | Flushes final verification frame to caller |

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
- `0x02` `ScreenFrameWebP`: `[u64 capture_ntp_ms][u16 display_id][u16 width][u16 height][u8[32] dirty_grid_256bit][webp_bytes...]`.
- `0x03` `CursorCropWebP`: `[u64 capture_ntp_ms][u16 center_x][u16 center_y][u16 crop_px][webp_bytes...]`.
- `0x04` `SharedMemoryDescriptor` (Local Sidecar only): `[u64 slot_generation][u32 ring_slot_index][u32 byte_len]` referencing pre-mapped OS shared memory (`mmap` / `CreateFileMappingW`).
- `0x05` `AudioOpusFrame` (Reserved for Phase 2 Voice): `[u64 capture_ntp_ms][opus_48k_packet...]`.

### 2.2 Core Control Events (`skydive-proto::events`)

#### Server -> Client (`ServerEvent`)
- `session.created`: `{ session_id, server_mode: "sidecar" | "remote", model: "gpt-6.1-terra", capabilities }`
- `input.accepted`: `{ client_event_id, submission_id }`
- `computer.commands`: `{ batch_seq, updates: [{ op: "begin" | "delta" | "ready" | "cancelled", id, input_video_capture_ntp_ms, command }] }`
- `computer.label.updated`: `{ label_id, title }`
- `computer.safety.started` / `computer.safety.finished`: `{ check_id, tier: 1 | 2, outcome: "allowed" | "blocked" | "confirm_required" | "cancelled", explanation }`
- `computer.inspect.started`: `{ id, scope: "focused" | "frontmost_window" | "point" }`
- `telemetry.frame`: `{ frame_id, capture_to_first_action_ms, ttft_ms, cached_input_tokens, input_tokens, output_tokens }`
- `error` / `session.closed`: `{ code, reason, message }`

#### Client -> Server (`ClientEvent`)
- `input.text.append`: `{ client_event_id, submission_id, text, mode: "act" | "guide", steer: bool }` (supports both initial goals and mid-flight steering!)
- `computer.command.results`: `{ batch_seq, settled_in_ms, results: [{ command_id, ok, snapped_point?, error?, timing }] }`
- `computer.input.nack`: `{ batch_seq, aborted_from_command_id, reason: "human_takeover" | "window_changed" | "modal_detected" | "guardian_denied" | "stale_frame" }`
- `computer.inspect.result`: `{ id, frontmost_app, window_bounds, focused_element, interactive_nodes[] }`
- `computer.safety.decision`: `{ check_id, approved: bool, scope: "once" | "session" }`
- `annotations.clear` / `session.pause` / `session.resume` / `session.stop`

---

## 3. Multi-Host Desktop Agent Integration (`skydive-mcp`)

A core design goal of `open-skydive` is enabling **any** Desktop Agent app to gain Skydive-speed Computer Use and on-screen visual guidance with zero proprietary lock-in.

### 3.1 Mode A: Standard MCP Server (`Codex` / `Claude` / `DeepSeek Harness`)

`skydive-mcp` runs over `stdio` (`skydive-mcp --stdio`) or attaches to the running local desktop daemon (`http://127.0.0.1:19420/mcp`).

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

### 3.2 Mode B: Deep Host RPC Bridge (`PM Studio` Native Integration)

For first-party hosts like **PM Studio** (`max-studio`) that manage their own authenticated GitHub Copilot lifecycle, `open-skydive` exposes a typed bidirectional JSON-RPC socket (`skydive-host-rpc`):

1. **Zero-ReAuth Per-Request Credential Delegation**:
   - `skydive-server` never writes PM Studio tokens to disk. Before each upstream `/responses` call (or via short-lived in-memory lease), `skydive-copilot` requests a validity-checked Copilot bearer token + active `profile_generation` from PM Studio's `MainAuthManager.getCopilotAuthForRequest()`.
   - Profile switch, sign-out, or project deletion in PM Studio sends `host.revoke_generation`, immediately aborting in-flight HTTP/2 streams, releasing held keys, and clearing overlays.
2. **Unified Approval & PiP Forwarding**:
   - When `Guardian` flags a `confirm_required` action (or first-time target app access), `open-skydive` can either show its native near-cursor `GuardianCard` or delegate the prompt to PM Studio's chat approval card (`host.request_approval`).
   - Bounded settled observation thumbnails (`<= 480×300` WebP, max 2 fps) stream over `host.activity_frame` to populate PM Studio's in-chat Picture-in-Picture preview without opening a duplicate OS screen-capture session.
