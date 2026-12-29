# Wire Protocol, Streaming DSL & Multi-Host Integration Specification

<!-- Last verified: 2026-12-17 -->

## 1. Line-Streamed Action & Annotation DSL (`skydive-proto::dsl`)

To minimize Time-to-First-Action (TTFA) on Copilot `ws:/responses` (and HTTP/2 `POST /responses` fallback), `gpt-6.1-terra` outputs one atomic command per line. DSL commands map to the structured JSON `CommandBody` AST transmitted over `SkyLink v1`.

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
| `drag <x1>,<y1> <x2>,<y2>` | One left-button press, interpolated held motion, then release | Both points must be on the active display. Interruption, display changes or errors release in place. Guide and dry-run modes never press the button. |
| `scroll <dy>[,<dx>]` | Pixel/wheel scroll at current cursor location (`negative=down`, `positive=up`) | Auto-centers cursor inside foreground window before scrolling; uses smooth wheel deltas |
| `text [#<id>] <json_or_raw_string>` | Instant IME-immune Unicode text entry (focused element or AX/UIA node `#<id>` *(Stage 11.4)*) | Blocked automatically if focused element is a secure password field or macOS Secure Input is active |
| `focus #<id>` *(Stage 11.4)* | Focus compacted AX/UIA element `#<id>` semantically | Enables reliable background-first field targeting without cursor warping |
| `press <Key>` | Single key tap (e.g., `Return`, `Tab`, `Escape`, `ArrowDown`) | Normalizes cross-platform key names (`CmdOrCtrl` -> `Cmd` / `Ctrl`); clears stale modifiers |
| `hotkey <Mod+Key>` | Shortcut chord (e.g., `cmd+k`, `ctrl+shift+p`, `win+r`) | Checked by `Guardian` Tier-1 before injection |
| `hold <Key>` / `release` | Press one keyboard key until release within the current batch | Act mode only. Use `hotkey` for chords and `drag` for a held left button. |
| `sleep <ms>` | Explicit bounded wait (`0..5000 ms` in the DSL) | Ordinary waits wake on visual change and are capped at 350 ms. During a key hold, motion does not shorten the requested wait; the five-second total hold limit still applies. |
| `open_app "<app>"` | Launch or foreground a desktop application directly via OS shell | Faster and more reliable than visual launcher navigation |
| `focus_app "<window_title>"` | Bring an existing visible window matching substring to foreground | Promotes occluded windows via Z-order (`AttachThreadInput` on Windows) |
| `open_uri "<uri>"` | Open an OS URI or Settings deep-link (`ms-settings:...`, URLs) | Uses native `ShellExecuteW` on Windows without leaking keystrokes; auto-attaches UIA snapshot |
| `verify_uia "<expected_text>"` | Fast local `< 5 ms` AX/UIA text assertion on frontmost app | Permits safe single-turn `action -> verify_uia -> done` completion |
| `inspect` | Request the AX/UIA tree and a fresh screen with an optional native-resolution crop; end the current batch | A response cannot see its own inspection result. Actions after an accepted `inspect` are discarded; the next request uses the refreshed observation. Guarded after 2 consecutive inspect-only turns. |
| `confirm "<reason>"` | Pause and surface `GuardianCard` / Host approval before next action | Required before irreversible external sends, deletions, or purchases |
| `done "<summary>"` | Mark current user/host goal complete with concise outcome summary | Blocked in same turn as mutating actions unless preceded by `verify_uia`; flushes final verification frame |

`drag` remains one guarded DSL action. `ClientExecutor` validates the path before
pressing, then rechecks human takeover, the batch cutoff and display generation
between points. `InputInjector::drag_event` maps `down`, `move` and `up` to tagged
native events or ordered `RemoteControlAction::Drag` messages. Custom injectors
without drag support return an explicit error instead of reporting a hover as a
successful drag. A remote peer must support all three phases and release held
buttons if its connection closes.

For sustained input, emit `hold S`, `sleep 1000`, `release` on separate lines
of **one** response. The executor starts the key-down immediately. Sleep and
pointer operations can follow a hold; a second key, chord, text or application
command requires release first. This prevents building unchecked shortcuts.
The executor releases before a new batch, inspection, approval or terminal
state, on error or cancellation, and when the running future is dropped. It
also checks for human takeover, display changes and a five-second deadline
while waiting for input from the model. The deadline includes generation time.
Held keys use `InputInjector::hold_key` and `release_all` (remote `HoldKey` and
`ReleaseAll`). A backend without hold support returns an error. A remote host
must also release its own keys on disconnect.

#### Explicit button sequences

This is an **opt-in local request**, not a DSL extension. A trusted caller
that knows the exact app, targets and count can start a fresh session and
pass a `ButtonSequence` directly to `ClientExecutor::run_goal`:

```rust
let request = skydive_platform::ButtonSequence {
    app: "Editor",
    first: "Add marker",
    then: Some(("Add marker", 250)),
};
let outcome = executor
    .run_goal(&mut transport, request, skydive_proto::ExecutionMode::Act, 8)
    .await;
```

`run_goal_with_start` accepts the same `ExecutorGoal` variants.
`run_button_sequence` remains the Act-only convenience method. A typed
request in Guide or DryRun fails before submission. Passing
`&request.instruction()` instead selects **ordinary text** and loses the
scope and count. A text goal still has the usual proximity check, not an
exact-count guarantee.

`SidecarMcpBackend::run_local_buttons` requires a live executor and does
not start a PiP stream. The standalone CLI exposes the same-button subset:

```sh
skydive-cli run --button "Editor" "Add marker" --repeat-after-ms 250 --max-steps 8
```

Omit `--repeat-after-ms` for one click. The app must already be foreground.
The CLI requires a physical input monitor and authentication. It rejects
free text mixed with these flags, `--dry-run`, duplicate or malformed
options, and step budgets outside 1 to 200. It does not fall back to the
offline planner. The returned `button_progress`, when present, uses the
fields below with snake-case target diagnostics.

`then: None` authorizes one left click. A second step names the same or a
different button and a minimum gap of 1 to 5,000 ms from successful dispatch.
This is not a double-click or an automatic replay. Each click needs its own
model decision with explicit coordinates. The minimum gap is a precondition,
not a delay that queues a stale command. The actor sees a text instruction;
the local plan is never derived from model output, page content or free text.
It cannot be enlarged by steering or an approval.

Use a single display, normalized coordinates, masked capture, accessibility
and direct pointer dispatch. Both named buttons must already be uniquely
identifiable in the initial snapshot as enabled, non-password `Button` or
`AXButton` nodes inside the foreground window. The executor checks the local
Guardian policy on each target before starting. A confirmation requirement
returns `NeedsConfirmation` without dispatch; a protected app remains blocked.
The actor still checks each command normally.

The accessibility provider must implement `inspect_button_window` and
`identify_button`, even for an isolated desktop. Bind each distinct button
at its center before submitting the goal. A repeat shares the first
object; different labels cannot authorize the same object twice. Neither
an unsupported provider nor a missing identity falls back to a label match.

Keep the original app, window object, bounds and display generation for
captures, inspections, `verify_uia` and the final screen. Recheck the target
before pacing. On a fresh screen, require the same unique role, label,
bounds and enabled state, and identify the object at the actual dispatch
point in that window. Only an allowed click replaces the
ordinary eight-unit proximity check. A second click or terminal needs
a later batch and an observation newer than the last click. The decision
may be at most eight seconds old; the final pointer check uses the
120 ms fresh-sample limit. An out-of-order or extra click prompts
re-observation without restoring consumed steps. No keyboard substitute,
indexed click or second action from the same image is allowed.

After the last delivery, the executor can challenge `done` with
`stale_frame` **once in total** for expiry, disputed pixels or reported
window activity. These checks can invalidate a claim, never prove success:

- Compare masked thumbnails inside the original window. Take the tiles
  that changed from click preflight to the decision **and again** by the
  final read. Ignore tiles already moving before dispatch. Challenge
  overlap beyond the existing settlement tolerance. If none of the
  disputed tiles still differs from preflight on the new decision, fail
  rather than accepting a withdrawn result.
- Check the original window's optional `AXElementBusy` on macOS or
  `STATE_SYSTEM_BUSY` via UIA's legacy accessibility pattern on Windows.
  Busy on the decision or final read requires a new decision. A missing
  signal cannot clear an observed busy state; explicit idle can. Do not
  scan descendants or match status text. A static pending page without
  this signal can still fool the planner.

The new inspection must supply an image captured no earlier than the
challenge. A second challenge fails, even for a different reason. This
does not reset the step budget, restore a click or skip final capture.
Other rejected inputs still follow normal guards. A latched physical
takeover stops the sequence before sending a result or inspection that
would start another turn. It cannot retract an already sent request.

Only in this opt-in path, after the last authorized click is delivered,
an inline `inspect` omits the cursor crop if the high-detail lossless
screen is unscaled and not a display composite. The fresh screen and
accessibility result are still required. A pending click, a server-requested
refresh after a rejection or a downscaled screen keeps the crop. Having no
clicks left says nothing about whether the application has finished.

An uncertain injector error stops the task rather than retrying. A
cancellation or replacement submission retires the sequence. A premature
`done` fails; successful delivery still requires separate verification of
the application's effect. macOS compares retained AX references with
`CFEqual`, checks `AXWindow` and requires a focused window (no main-window
fallback). Windows binds the hit child HWND and opaque UIA runtime ID
inside the foreground process and root window. A Win32-only hit or a cross-process
provider is insufficient. These identities are local and short-lived;
they never enter SkyLink, the model prompt or the trace. They cannot detect
every recycled ID or a change of data behind an unchanged control. Do not
infer row identity across reordering. No HUD, MCP, ordinary Act goal or
remote message opts into this mode.

`ExecutorOutcome::button_progress` is local evidence, not a continuation
token. It is absent for free-form tasks and requests that never bound.
`delivered` counts successful injector returns, not proposals or UI effects.
`remaining` counts outstanding steps in the caller's original order.
`Some(0)` does not imply verification succeeded. `None` means dispatch
was uncertain: reconcile with the application and never assume it is
safe to retry. A pause or cancellation never grants a new action.

`target_change` describes the pending step, not the entire task:

- `Unavailable`: the target check failed, for example after movement.
- `Replaced`: an identical-looking hit had a different object identity.
  A new decision needs a frame newer than the mismatch and the original
  object. The number of mismatches does not prove permanent loss.
- `Retired`: the provider positively identified an invalid original
  reference, so stop instead of requesting more observations. On macOS,
  this requires `kAXErrorInvalidUIElement` on the retained object, not a
  timeout. Providers without this evidence retain normal bounded recovery.

Delivery clears the target diagnostic. If the host independently verifies
the first effect and the user authorizes the outstanding action on a new
object, start a **fresh session** for that one click, honoring the original
minimum gap. Recheck the app and target and run Guardian again. Never
rerun the original pair, rebind automatically or turn `remaining` into input.

#### Visual controls

Set `SKYDIVE_VISUAL_CONTROL=1` **on the executor** to enable this experiment.
The client opts in on a new Act goal with normalized coordinates, authorized
capture, secure masking and a single active image, not a composed display strip.
Native input also requires a known foreground app. An absent capability means
off; steering does not opt a running goal in. Use updated peers at both ends.

| Syntax | Effect |
| --- | --- |
| `track x,y` | Follow a distinctive visible patch with the pointer for up to eight seconds from its decision frame. Emit alone. It never clicks. |
| `press KEY when COLOR x1,y1 x2,y2 timeout_ms` | Tap one key only on a confirmed color transition inside the indicated region. |
| `hold KEY duration_ms when COLOR x1,y1 x2,y2 timeout_ms` | On a confirmed transition, hold one key for 1-3,000 ms, then release automatically. |

`track` uses the decision timestamp, display and generation. No pointer moves
are replayed from old frames. `sleep` and `inspect` can retain a live track.
After at least 200 ms at rest, a large displacement needs a second step
in a consistent direction. Two samples of the same displaced position are
not two steps. A brief occlusion can suppress updates for up to 150 ms; a gap
between measurements longer than 250 ms ends the track. Movement beyond eight
normalized units since the decision, uncertainty or a lost target invalidates
a dependent activation. An implicit cursor click is not permitted on a live
track. Re-observe rather than retargeting a click. The server accepts a
`tracked_target` measurement only on the matching current image. Motion
estimates stay outside the stored prefix.

**From motion to an action.** A measured target may include `stationary_ms`
after at least 200 ms of uninterrupted rest following motion. Any movement
or missed match resets this evidence. Rest alone does not imply the UI is
ready. The primary must still observe the requested state and choose an
explicit coordinate. Every tracked click rechecks the echoed decision frame,
the current application and a fresh match at dispatch, after click pacing.

The eight-second limit runs from the original tracking image, **not**
the last measurement. An expired track is observation-only. It cannot
move the pointer, authorize a click or become an active track on the next
decision. Request fresh evidence instead; never replay the old input.

Within that limit, a tracked click must be explicit and within eight
normalized units of both the decision position and the fresh measurement,
including after magnetic snap. An identical icon can now belong to a
different item. Check for material changes along the item's row for
vertically repeated controls, its column for horizontally repeated controls,
or both for an ambiguous layout. These are local thumbnail checks, not
an application identity oracle. A change rejects the click; it never moves
it to another item. After loss,
keep sampling authorized motion previews without following the pointer.
Discarding that sample window on a capture error or a Guardian check
does not clear the loss. A policy approval cannot replace a new observation.
The next primary observation signals that the track was lost; it cannot
delegate that recovery to a watcher. Cancellation still discards all state.

The local replay buffer still spans at most three seconds. If its oldest
sample can no longer bridge the start of the decision, the executor may
use one of up to six locally prepared paths. The original anchor must
match, nearby paths must agree, and the selected patch must be confirmed
on the last sample and on a fresh pull. A gap, ambiguity, expiry, major
transition or foreground change invalidates this shortcut. Preparation
alone never moves the pointer. No candidate image, path or new wire message
is sent to the server.

For a short `drag` (2-64 thumbnail pixels on the longer axis), the final
successful result may carry `drag_feedback`. Its `from` and `to` are the
requested points; `observed` is where the grab-point patch was found on
the settled image. An optional `destination` is an independent match for
the original endpoint patch. All coordinates use the same normalized space.
The executor requires matching app, geometry, display and generation and a
new sample within two seconds. A missing or ambiguous source omits the
measurement. The server checks the last mutation and current frame identity
before returning a remaining offset to the primary. This does not confirm
success or authorize a corrective gesture.

Two consecutive single drags can signal limited horizontal, vertical or
two-axis progress. Require independent destination matches in both images,
the same display and generation, at most eight seconds between observations
and successive grab and destination points within 16 normalized units of
their respective previous observations. At least one patch must advance
toward its endpoint. For each reported axis both drags must request at
least 16 units in the same direction and leave at least 75% of the requested
distance outstanding. An immediate, otherwise allowed click or Space,
Return or Enter press/hold is then withheld once for a fresh primary
inspection. The proposal is discarded, not queued. A safety release is
never withheld. A missing estimate, new target, intervening action, failed
batch or interruption breaks the comparison. This is an alignment warning,
not a detector of semantic drag success or a command to keep dragging.

**Manipulation checkpoints.** A drag, a sustained key, a key tap or a
cue-triggered action must be followed by a newer screen from the same display,
generation and geometry. A single drag may be combined with one held key
(including a modifier held across the drag). The source estimate then covers
the **whole gesture**, still within the original two-second limit. A release
ends the hold. A connected second drag, a new movement after a tap or
completed hold, or a blind activation after positioning needs a new decision.
The actor discards the dependent line and its tail, not the first gesture's
acknowledgment. An executor receiving such a sequence directly rejects the
dependent input with `stale_frame`. Neither side queues a replay.

Two separate strokes may share one response. The second is eligible only
when the normalized bounding boxes are separated by more than eight units
on at least one axis. The executor requires a fresh sample **after** the
first release, an unexpired decision and unchanged neighborhoods along the
entire second path, not just its endpoints. A third drag needs another
observation. If a gesture is rejected mid-batch, the next primary inspection
must check what already took effect instead of restarting the sequence.

The next primary request carries the acknowledged gesture in its active
tail, not a new wire command. Check alignment, grasp, lift, continued
attachment, destination and settled placement as applicable. An immediate
`done` without local verification is challenged once on another fresh
screen. Reacquire a dropped object from the new image rather than repeating
a toggle or assuming a successful delivery. A failed batch cannot supply a
positive measurement. These checks do not provide an application oracle.

For example, after positioning a control, tap when an indicator turns blue
and hold a different key only if a second indicator then turns yellow:

```text
drag 200,310 260,330
press Space when blue 420,410 475,475 1800
hold Right 400 when yellow 530,410 580,475 700
```

Each region has sides of 1-200 normalized units. Use `red`, `yellow`, `green`,
`cyan`, `blue` or `magenta`, and a timeout of 1-5,000 ms. A color already
present at a pixel in the reference is not evidence of a transition. At least
three pixels and 2% of eligible pixels must match at the same locations on
two fresh samples no more than 150 ms apart. References over eight seconds old
are rejected. This detects colors, not meaning.
Keep the box tight to avoid unrelated changes.

After positioning, unguarded taps, clicks and hotkeys require a new observation.
Only one conditional hold can follow a conditional tap in the same response;
the second condition is checked against the thumbnail that confirmed the tap.
Both commands pass Guardian separately. No chords or overlapping holds. Failure,
timeout, cancellation or takeover prevents the dependent input. The actor allows
up to one second for the optional continuation, not an extra sleep at execution.

After a timeout the executor retains only the last failed region locally
for comparison, valid for 15 seconds. A repeat of the same color covering
at least half of the larger region can fail early after 350 ms and two
fresh observations if the region is still unchanged. A potential first hit
or a significant pixel change cancels the shortcut. A mutation, app change
or cancellation invalidates it. Both timeout paths report an error, never
a synthetic key. The first timeout reports peak consecutive matching pixels
and the required count.

#### One-step watch

With visual controls active, set `SKYDIVE_FAST_MODEL=gpt-6-sol` or
`SKYDIVE_FAST_MODEL=gpt-5.4-nano` on the **Copilot runner**. Other values
warn and disable delegation. This is independent of `SKYDIVE_MODEL`: the
primary must be `gpt-6.1-terra`. Other providers and offline policies do not
participate.

Only a successful standalone `sleep` on a routine primary turn can arm the
watch. Require a newer same-scope screen with temporal evidence. Exclude
speech anchors, inspection context, crops, active target or drag feedback,
pending selective verification and recovery. The watch request uses a
minimal-effort clone, not a change to the stored prefix. It can dispatch
one `sleep` or `track` through the normal guards. `inspect` means handoff.
An out-of-scope line, malformed or empty output, or a 2.5 s decision timeout
also returns to the primary via a fresh inspection, without replaying the
proposal. Provider failures remain explicit errors. A successful watch
returns to the primary on the next settled screen; watches never chain.

The runner maintains a separate watch WebSocket. It may prewarm its
vision-enabled handshake during an eligible primary request or reopen a
missing primary socket during a watch. Neither operation submits a second
prompt or holds up the active turn. Both sockets use the
same request-scoped token provider and generation checks. Dropping an
unfinished watch discards only its socket. Two missed watch deadlines
disable further delegation and watch prewarming for that goal. A normal
handoff does not consume this budget. Steering and resuming do not reset it.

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
- `0x02` `ScreenFrameWebP`: `[u64 capture_ntp_ms][u16 display_id][u16 width][u16 height][u8[32] dirty_grid_256bit][u64 frame_generation if flags & 0x04][webp_bytes...]`. A nonzero generation is echoed on commands and checked before input.
- `0x03` `CursorCropWebP`: `[u64 capture_ntp_ms][u16 center_x][u16 center_y][u16 crop_px][webp_bytes...]`.
- `0x04` `SharedMemoryDescriptor` (Local Sidecar only): `[u64 slot_generation][u32 ring_slot_index][u32 byte_len]` referencing pre-mapped OS shared memory (`mmap` / `CreateFileMappingW`).
- `0x05` `AudioOpusFrame` (reserved): `[u64 capture_ntp_ms][opus_48k_packet...]`. The server does not consume Opus; `session.created.capabilities.supports_voice` is false. Desktop STT uses local PCM and sends controls.
- `0x06` `ContextFrameWebP`: same payload as `0x02`, up to 1 MiB, with `flags & 0x08` indicating speech onset rather than motion. These previews are historical context, not coordinate targets.

Send up to three previews immediately before the corresponding `0x02`, then its
optional `0x03` crop, before the control that opens the turn. A control arriving
before the current frame discards unpaired previews. Sidecar replacement operates on
the current frame and its previews as a unit. Keep distinct chronological previews
with a maximum edge of 320 px, matching display and generation, and a capture time
strictly before the current image. A crop must match the current capture timestamp.
The previous keyframe is suppressed across generation or display changes and
when it would repeat or follow the earliest preview. The model sees ages
relative to the current capture, not the wall clock of the server. A cursor
crop is explicitly labeled as part of the current capture.
`SKYDIVE_MOTION_SAMPLING=1` on the client can include thumbnails captured
while waiting for a decision. It does not increase the three-preview wire
limit, send live media to an in-flight request, or enable the adaptive policy.

### 2.2 Core Control Events (`skydive-proto::events`)

#### Server -> Client (`ServerEvent`)
- `session.created`: `{ session_id, server_mode: "sidecar" | "remote", model: "gpt-6.1-terra", capabilities }`
- `input.accepted`: `{ client_event_id, submission_id }`
- `computer.commands`: `{ batch_seq, updates: [{ op: "begin" | "delta" | "ready" | "cancelled", id, input_video_capture_ntp_ms, frame_generation?, command }] }`
- `computer.label.updated`: `{ label_id, title }`
- `computer.safety.started`: `{ check_id, tier, target_point? }`. `computer.safety.finished`: `{ check_id, tier, outcome: "allowed" | "blocked" | "confirm_required" | "cancelled", explanation, repeat_target? }`. See [one-shot repeat binding](#repeating-a-disputed-input).
- `computer.inspect.started`: `{ id, scope: "focused" | "frontmost_window" | "point" }`
- `telemetry.frame`: `{ frame_id, capture_to_first_action_ms, ttft_ms, cached_input_tokens, input_tokens, output_tokens, stage_timings?, outcome_signals?, model_calls? }`. `outcome_signals` is an optional list of categorical observations (checkpoint, intervention, verification verdict, held terminal or recovery dispatch). It contains no file paths, screen contents or free-form model output. A dispatch is not a receipt, and a verification verdict is not a benchmark score.
  - `model_calls` lists logical requests in order, including in-turn retries, for example `[{"role":"actor","effort":"low"},{"role":"completion","effort":"high"},{"role":"actor","effort":"medium"}]`. Roles are `actor`, `delivery`, `destination` and `completion`. Transport retries are not new logical requests. Missing metadata does not imply any particular model or effort.
  - `input_held` indicates that the server withheld the proposed input and its dependent tail, not that earlier commands were undone. Selection shortcuts, drags, double-clicks and context-menu activation can all precede a replacement. The actor must check a new nonempty screen frame with a later `capture_ntp_ms` if the original frame was timestamped. A successful gesture receipt alone is insufficient. Only dispatched commands receive command IDs. A scope check about a separate file cannot produce terminal `verified` evidence.
  - A read-only progress check can report `wrong_target` or `incomplete` without any terminal proposal. It cannot emit `verified` to clients. For completion checks, a displaced in-place edit or missing deliverable maps to `incomplete`; an unconfirmed count maps to `unverified`. These are not instructions to overwrite files or repeat mutations.
- `memory.history.request` / `memory.attachment.request` *(Stage 11 planned)*: On-demand paginated local SQLite VFS history & chunked attachment (`<= 8 MiB`) retrieval for 100–500 step L3 workflows.
- `error` / `session.closed`: `{ code, reason, message }`

#### Client -> Server (`ClientEvent`)
- `input.text.append`: `{ client_event_id, submission_id, text, mode: "act" | "guide" | "dry_run", steer: bool, partial?: bool, visual_control?: bool, target_os?: string, desktop_state?: string, max_steps?: u32 }`. Optional desktop metadata goes to the model prefix, never to the instant command parser. The initial step limit informs planning; the client enforces it and steering does not reset it.
- `voice.barge_in`: `{ speech_start_ntp_ms }` (a control event, not audio transcription)
- `computer.command.results`: `{ batch_seq, settled_in_ms, results: [{ command_id, ok, snapped_point?, tracked_target?, drag_feedback?, error?, timing }] }`. Only the final result can carry `tracked_target: { capture_ntp_ms, display_id, frame_generation, point, velocity }` in normalized units and units per second.
  - Match the current batch and command IDs. A missing action receipt is unknown, or skipped after a preceding failure. Neither counts as success. Recheck the observed outcome before accepting completion; do not replay uncertain input automatically.
  - A native menu item may only be identifiable at execution time. In that case an attempted replacement before the next observation gets a failed receipt, not `input_held`. A native drag remains one command; a physical interruption or display change aborts it with `computer.input.nack`.
  - When an observation produces no commands, send an empty results list with the next observation, not a synthetic steering instruction. The native executor stops after three consecutive empty observations. A retry must not clear prior rejections, original references or output counts.
- `computer.input.nack`: `{ batch_seq, aborted_from_command_id, reason: "human_takeover" | "window_changed" | "modal_detected" | "guardian_denied" | "stale_frame" }` *(used by `DisplayFrameFence` on cross-display generation mismatch)*
- `computer.inspect.result`: `{ id, frontmost_app, window_bounds, focused_element, interactive_nodes[], ax_diff? }`
- `computer.safety.decision`: `{ check_id, approved: bool, scope: "once" | "session" }`
- `annotations.clear` / `session.pause` / `session.resume` / `session.stop`

### 2.3 Interrupting a turn

`SessionActor` listens for client controls while the model is generating, including
before the first line. The actor owns one generation worker per attempt; an interruption
ends that attempt rather than letting it drain into a replacement. An unfinished Copilot
WebSocket response is discarded with its connection. This does not promise that a remote
provider stops billing immediately.

After dispatching `inspect`, the actor allows 250 ms for normal provider completion
and socket reuse. The same grace applies to an observation-only `sleep` with
motion previews and no speech anchor. By default a wait still permits
an immediate action within the grace period. With visual controls, a leading
`sleep` ends the batch: coalesce duplicate waits and discard speculative input.
Waiting after a mutation (including
a held key) does not start this timer. If the old response is still generating
at expiry, it is dropped rather than blocking fresh evidence. The ordered batch
still requires execution results. On this path `stage_timings.observation_cutoff_ms`
records elapsed time since the turn began; zero TTFT and usage on that telemetry
frame mean **unavailable**, not a zero-cost inference.

The executor adds `stage_timings.passive_wait` to local JSONL telemetry for a
successful, nonzero wait-only Act batch. The optional fields are `budget_ms`
(effective observation limit), `observed_ms` (until the worker selected a
frame), `trigger` (`settled_change` or `deadline`) and `refreshed_after_stream`
(a newer pull replaced that frame). The trigger records the actual branch,
not a comparison of rounded durations. It is distinct from stream cutoff,
the total `settle_ms` and a model timeout. Neither trigger authorizes input
or establishes application readiness. No new message or server capability
is required.

On a routine moving screen, the opt-in adaptive profile can refresh once
after 12 seconds without a first command. Visual control independently
applies the eight-second reference lifetime when motion previews are
present, except during inspection, recovery, speech, pending selective
verification or drag feedback. The sidecar subtracts time since capture
and skips inference entirely if that budget is already spent. Remote mode
times from request start to avoid assuming synchronized clocks; the
executor still checks the source timestamp. The earlier of the visual
deadline and any watch budget wins.

Expiry sends `computer.inspect.started` rather than a command or a completed
batch. The replacement needs a matching newer observation and cannot start
another motion refresh. For visual control it has its own eight-second
evidence deadline even though the inspection normally has no previews. A
second expiry ends the goal with `stale_observation` and reason
`motion_refresh_exhausted`. The budget is per stalled decision, not a
global cap on unrelated actions in a multi-step goal. Normal inspections,
watch handoffs and the non-visual adaptive fallback do not inherit this
deadline. Neither path retries dispatched input.

With visual controls and no speech anchor, an empty or invalid response or
a challenged terminal requests a new observation before the one allowed
retry. Preserve the challenge when attaching the inspection result. A missing,
old or mismatched screen on visual recovery or watch handoff produces
`stale_observation`, not a decision on the old screenshot.

- A replacement input receives `input.accepted` and, for an outstanding batch, a
  `computer.commands` update with `op: "cancelled"` and no command. A committed `steer`
  appends a refinement; a new goal starts a separate prefix. A `partial` can put work
  on hold but cannot enter history, invoke a model or trigger the instant router.
- `voice.barge_in` retires work and waits for input. On a voice cancellation,
  `input_video_capture_ntp_ms` carries the speech onset, not a new grounding frame.
  `session.pause` does not replay work:
  resuming an active goal requests a new `computer.inspect.result` before replanning.
  Cancellation also retires any `done` or `fail` already emitted for that batch.
  Input may have reached the application even if cancellation won the race with
  `computer.command.results`. Keep local replay keys for those unacknowledged
  inputs across read-only turns. An exact repeat of text, a key chord or a
  positioned click still needs a new decision from the user. Resume is not
  consent and a new inspection is not an execution receipt.
  `session.stop` ends the session with `session.closed`.
- A cancellation retires **all batches through `batch_seq`**, including unconsumed `ready`
  and terminal commands. The update ID is informational. Batch numbers start at 1, increase
  across goals, and also identify the corresponding `telemetry.frame.frame_id`. A cancelled
  turn need not produce telemetry. This cutoff is independent of display `frame_generation`.
- Discard late results, nacks, inspect replies and pending approval decisions for retired
  work. An approved session grant remains valid until revoked. A current nack interrupts
  generation and requests a new observation; match its opaque inspection ID. The
  interactive desktop holds batch completion for the current Guardian check, discards
  speculative lines behind it and uses the original frame generation on approval.
  Declining stops the goal. Headless executors return `needs_confirmation`.
- Independent delivery, destination and completion reviews have the same
  interruption boundary as the actor. Discard a pending verdict on barge-in,
  stop, pause or a replacement request. A review cannot dispatch its own
  command. An empty retry cannot release a challenged completion.
- For Act batches with accessibility, the first click, drag or indexed selection
  pins the foreground app for subsequent keyboard input, including the write
  inside indexed text entry. Recheck immediately before dispatch. A different
  or unavailable app yields `window_changed`; discard the dependent tail and
  inspect again. The pointer operation may already have happened. Do not
  replay it automatically or log the withheld text. A new batch can target
  the newly observed app. Keyboard-only launch sequences are unaffected.

The Rust executor checks the cutoff before dispatch and wakes pending asynchronous waits,
including click pacing and settlement. The cutoff is local to a sidecar or takes effect
when the client bridge receives a remote cancellation. Already issued native calls cannot
be undone. Physical input remains an independent local stop path. A hard stop issued
before the task publishes its sender is latched during startup. These are ordering
guarantees, not a network latency bound.

#### Continuing a result check

The adaptive policy and the lab's selective-verification profile still
withhold the first unverified `done` after an edit or activation. The
primary can answer the challenge, correct the edit, or request more
evidence. A leading wait in this check ends the batch even without visual
controls. Discard speculative commands behind it, including `done`.

For a single nonzero `sleep` or `inspect`, require exactly one successful
result matching the issued command ID and, for inspection, its matching
reply. A strictly newer nonempty image on the same display, generation and
dimensions can continue that check **once**. Keep the verification prompt,
any inspection context and `medium` effort on the primary. An explicit
`done` on this request does not need another identical challenge. A read
receipt alone never completes a task.

An interruption, nack, missing or mismatched result, stale frame, speech
anchor, new edit or further read cannot reuse that continuation. Ordinary
waits before a challenge do not qualify. The separate gesture checkpoint,
same-batch mutation guard, Guardian and step limit still apply. This uses
existing command results and observations, not a new wire capability.

#### Another look after an independent rejection

An independent rejection is different from the primary's optional edit
check. Keep the correction visible alongside new AX/UIA data. A result
with the same or an older capture timestamp than a stamped rejection
cannot reopen review or replace the comparison image.

After an acknowledged mutation, a changed screen can warrant a new
review. A successful `inspect` or `verify_uia` is a read, not a mutation.
It normally needs a perceptibly different view, as a passive wait does.
For a direct completion verdict on a changed post-input screen, the first
acknowledged inspection can also show a local update in the area that
changed after input. Compare adjacent observations on the same display,
generation and dimensions. An outstanding inspection, a missing or failed
receipt, a passive wait or a further read cannot reuse that area.
Submission and count holds still require a distinct view.

This only decides whether the independent checker may be asked again.
It neither approves a claim nor repeats an input. A changing indicator
can occupy the same area as a result; see the [counterexamples](../research/miniskydive-realtime-comparison.md#post-delivery-evidence-and-repeated-input).

#### Repeating a disputed input

There are two different uncertainties: whether an input arrived and
whether it accomplished the goal. Neither is authority to repeat it.

- A failed, missing or non-unique command receipt does not establish
  delivery. Keep the affected input fingerprints through passive reads,
  until the next input batch settles or the user changes the instruction.
  Do not include a dependent command skipped after a failure.
- For an interactive actor, a direct `unverified` rejection of `done`
  also puts the last sent input in dispute. While that rejection stands,
  an identical proposal requires a new decision. An inventory, a count
  discrepancy or a request to correct missing work is not this verdict.
  A host without a decision channel does not opt into this additional
  interaction just by enabling independent review.
- A trusted Rust host can opt in to `SessionActor::with_repeat_confirmation()`
  to ask even before a disputed result, on a later batch repeating the last
  input. This is not the default. Only explicit-position clicks (button and
  coordinates), direct text and normalized key chords are compared. Use
  the full arguments before history truncation. A match can restrict
  execution, never identify a UI object or grant access. In particular,
  do not treat a changed coordinate as proof that two controls differ.

Use the existing safety events. The disputed replay check is single-use
even if the host replies with session scope. A policy block still wins.
Do not run an empty-response retry while waiting, release the dependent
tail on approval or advance the batch on an unrelated empty receipt.
An interactive decline or stop releases nothing. Headless executors
return `NeedsConfirmation` if a check is required. Existing local target
and physical input checks still apply after approval.

For these checks only, `computer.safety.finished` includes `repeat_target`:
`{"kind":"focused"}` for keys and direct text, or `{"kind":"click","point":{"x":320,"y":400}}`
for a positioned click. This identifies **what to check**, not a new
command or a grant. The actor still owns the exact pending command.
No key, text, native handle or field value is added to the event.
An ordinary check omits the field and retains its original scope options.

Before showing the prompt, the interactive executor binds the local display
generation, foreground window and keyboard recipient or click target. At
dispatch it rechecks the focused object or the actual hit after snapping
and pacing. On macOS compare retained AX objects; on Windows compare the
foreground HWND and process plus the host HWND and UIA runtime ID. A
replacement, unavailable identity or stale scope stops the attempt instead
of automatically retrying on the new surface. Cancellation discards the
binding. The HUD offers no session grant. The binding covers the approval
interval, not a prior action or an atomic guarantee about future OS focus.

### 2.4 Desktop speech and task ownership

The desktop worker owns the only event receiver. CLI goals, HUD input, microphone
finals and physical controls use its `TaskLease`; the overlay daemon is display-only.
The HUD sends the current task ID with steering, pause, resume and approval decisions.
A new goal gets a new actor, not an event collector competing with the old one.

The opt-in microphone downmixes to 16 kHz mono PCM16 in 20 ms packets. Two consecutive
voiced packets trigger onset. Continuous speech produces a prefix every 320 ms, with
an additional clause trigger at a 280 ms pause. Final silence is 680 ms, measured
from the first quiet packet's start. Recognition has one active request and one
replaceable pending prefix. Finals supersede partials; utterance, revision, task ID
and manual input epoch checks reject obsolete results. A short false onset or empty
transcript can resume only the same suspended task. Stopping recognition mid-utterance
instead leaves the task paused. Missing packets or an oversized utterance stop listening.

The local server must accept multipart WAV at a loopback HTTP `SKYDIVE_STT_ENDPOINT`
and return JSON with `text`. Raw audio is not sent to Copilot. A partial is only a
redacted HUD preview; the socket may be prewarmed. A complete stop directive such as
"Stop." or "Cancel task" stops the current task. "Do not stop" is not a stop directive.

---

## 3. Multi-Host Desktop Agent Integration (`skydive-mcp`)

A core design goal of `open-skydive` is enabling **any** Desktop Agent app to gain Skydive-speed Computer Use and on-screen visual guidance with zero proprietary lock-in.

### 3.1 Mode A: Standard MCP Server (`Codex` / `Claude` / `DeepSeek Harness`)

`skydive-mcp` runs over `stdio` (`skydive-mcp`, supporting `--dry-run`) or exposes a Streamable HTTP router (`POST /mcp` via `build_mcp_http_router`). During live `computer_task` execution, `skydive-mcp`:
- Publishes `{"jsonrpc":"2.0","method":"notifications/skydive/task_started","params":{"request_id":7,"task_id":"task-1"}}` after the initial input is queued. Treat `task_id` as opaque. For HTTP, request `Accept: application/json, text/event-stream` to receive this notification and the final JSON-RPC response in the same SSE stream. JSON-only clients receive the final response only.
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
   - **Output**: The original call returns the final `task_id`, `status`, `summary`, `steps_executed`, `duration_ms` and optional `verification_webp_base64`. A second concurrent goal is rejected as busy; it never shares the receiver.
2. **`computer_steer`**
   - **Input**: `{ "task_id": "...", "instruction": "Keep the bar chart, but place the legend at the bottom instead." }`
   - **Behavior**: While the original call is pending, send a separate JSON-RPC request on stdio or a second HTTP POST. The response `{ "status": "accepted", "task_id": "..." }` means the control was queued, not that the new action succeeded. The original task retains its mode and event receiver. Empty instructions, stale task IDs and unavailable queues produce tool errors.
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
