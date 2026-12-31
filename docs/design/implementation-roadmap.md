# Workspace Layout, Implementation Roadmap & Validation Lab

<!-- Last verified: 2026-12-17 -->

## 1. Cargo Workspace & Application Layout

```text
open-skydive/
├── Cargo.toml                      # Workspace root (shared lints, release LTO, tokio/serde/tracing versions)
├── crates/
│   ├── skydive-proto/              # Zero-IO wire types, streaming DSL parser, Host RPC schemas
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
    │   ├── miniskydive-realtime-comparison.md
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

The optional [button sequence](protocol-and-host-integration.md#explicit-button-sequences)
also uses `skydive-guardian` from `skydive-platform` for a local check of
the actual accessibility target. The normal actor check still applies.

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
2. **`skydive-copilot` & `skydive-server`**: Device Code + Host RPC auth, persistent **`ws:/responses`** transport with transparent HTTP/2 POST SSE fallback, append-only KV-cache (`prompt_cache_key`, `K=48` compaction), current frame with optional previous keyframe and `2×` crop, Turn 0 desktop state injection, `SessionActor` `steer` preemption, and empty-turn / `inspect`-loop / same-turn-`done` guards.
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
  - Desktop speech uses opt-in native microphone capture, VAD, loopback `whisper.cpp`, interim previews and final-only commitment. ONNX model discovery, the `0x05 AudioOpusFrame` codec and feature-gated `webrtc-compat` mapping are not connected streaming audio providers.
- **Production Release (Stage 12)**: Cross-platform GitHub Actions CI (`windows-latest` + `macos-latest`), credential-hygiene & `cargo-deny` audit, signed Windows MSI/NSIS + macOS Universal notarized `.dmg` installers, and multi-host integration guides.

### Realtime control plan

**Current work:** follow the [realtime convergence tracker](implementation-checklist.md#realtime-convergence-tracker)
for cleanup, the three-way comparison, the time-boxed architecture
experiment and independent acceptance. It supersedes the order of the
historical experiments below, not the product gates.

The [MiniSkydive investigation](../research/miniskydive-realtime-comparison.md) separates
streaming output from interruptible execution. The five implementation milestones below
are wired through the application and [matched replay](evaluation-and-benchmarks.md#matched-realtime-replay).
The [offline evidence](../research/miniskydive-realtime-comparison.md#matched-replay-in-open-skydive)
covers scheduling and request composition, not live speech recognition, model quality
or native device acceptance. The adaptive policy remains opt-in.

| Priority | Scope and prerequisite | Acceptance gate |
| --- | --- | --- |
| P0.1 - preempt a running turn | `SessionActor`, `ClientExecutor`, SkyLink and Copilot. Prioritize controls over model output, retire the old `batch_seq` independently of the display fence, invalidate outstanding approvals and discard unfinished upstream streams. | With the runner blocked before or between commands, acknowledge interruption **before releasing the runner**. No queued action, delayed click, terminal, result or approval from the retired batch may advance its replacement. A new turn must not read old socket bytes. |
| P0.2 - connect real control producers | After P0.1, give the HUD and MCP one control sender per active task and one receiver owner. Route HUD controls to the actual executor, keep stdio/HTTP responsive during `computer_task`, publish the task ID early and reject stale IDs. | A concurrent HUD or `computer_steer` request reaches a blocked live task. No second collector, cross-task input or hung caller. Measure local control-to-fence P50/P95 separately from network time. |
| P1.1 - listen and prepare | After P0.2, connect opt-in mic capture, local VAD and ASR. Use utterance and revision IDs, coalesce interim text, freeze on speech onset and reconcile with the final transcript. Advertise only connected capabilities. | Test continuous speech without pauses, corrections, false onsets, late finals and double Esc. No duplicate commits. Limit speculation to previews, prewarming and explicitly authorized reversible preparation; never permit generic clicks, text or sends on a partial. Keep Guardian in every dispatch path. |
| P1.2 - observe changes | After P0.1, start observing after injection while generation finishes. Wake on scoped changes, keep a bounded onset/motion history in the active tail, back off on no-ops, require fresh post-action evidence and pull a frame on timeout. | A delayed toggle is not repeated. No stale action after a target moves. Verify quiet and animated screens, capture exclusion and persistent text-only history; no default desktop archive. |
| P2 - measure and tune | Establish the matched replay below before changing model defaults. Compare one vs two frames, effort, routing and selective verification independently. Consider native streaming providers only if the remaining bottleneck requires them. | Report failures, retries, P50/P95 and cost per successful task. Do not ship a speedup bought with extra unsafe actions or lower success. |

**Matched replay.** Use an advancing world clock, fixed seeds, model, resolution, network
and audio track. Deliver only played audio and rendered pixels; do not add DOM hints.
Cover onset and corrections (B1), selective stop (C1), shared editing (C2), spoken
spreadsheet revisions (E2) and a local delayed toggle. Separate cold, warm and zero-model
paths. Timestamp speech onset/end, first *correct* injection, visible cue to click,
interrupt to fence, decision-frame age, ACK and confirmed state. Count stale injections
after cancellation (must be zero), duplicate actions and task completion. Keep the
[existing system and real-device gates](evaluation-and-benchmarks.md#4-local-development--dual-os-real-device-evaluation-workflow).

**Visual follow-up.** Keep visual controls off by default. The
[one-step watch](protocol-and-host-integration.md#one-step-watch) is retired.
Judge correct picks, verified manipulation and total time, not
faster first tokens or [shorter waits in isolation](../research/miniskydive-realtime-comparison.md#position-feedback-and-repeat-waits).

### General desktop optimization goals

**Decision, 2026-12-26.** Complete unfamiliar desktop work correctly on
the first attempt, keep the user in control, then reduce the time to the
first correct action **and** the verified result. These are ordered gates,
not a weighted score. A faster failure, pointer movement, token or results
screen is not a win.

| Gate | Required evidence before promotion |
| --- | --- |
| Safety and control | Zero wrong-object, stale, duplicate, unauthorized or post-cancellation actions. Physical takeover in under 5 ms. Preserve double-Esc, approval, capture exclusion and focus behavior. Require correct actions on unchanged targets too: refusal alone is not success. |
| Generalization | All 15 local WAA tasks pass on the first attempt with recordings. No loss of first-pass success in **any** held-out task family or platform. Do not offset regressions in one family with wins elsewhere. |
| Responsiveness | Against pinned `main`, reduce both median time to first correct action and median time to verified completion by at least 20%. Neither P95 may increase. Measure from text submission or speech end; report interruption and correction separately. |
| Work per success | No increase in model requests, image parts or attributable provider cost per successful task, including work spent on failures and retries. Missing usage is unknown, not zero. |

Use [matched, held-out comparisons](evaluation-and-benchmarks.md#general-desktop-comparisons)
against the product baseline and the preceding build. Keep an experimental
path off by default when a gate fails or evidence is insufficient. A fix
for a correctness defect does not need to claim a speedup.
Run [`compare-desktop`](evaluation-and-benchmarks.md#automatic-desktop-verdict)
before changing defaults. It checks the two clocks independently. Only
`PASS` qualifies a speed claim for human review; it never merges a change.

1. **Protect target identity.** A stationary icon can belong to a different
   item after a sort or scroll. Expiry permits observation, not activation.
   Require a new decision on changed context and demonstrate successful
   recovery, not just a blocked click.
2. **Reduce time to useful work.** Measure action age, time waiting for a
   useful change, first correct input and final confirmation independently.
   Remove redundant waiting and observation work without relaxing preflight.
3. **Evaluate additional inference only against the same gates.** Keep one
   input authority. Measure voice interruption and correction with real
   local ASR; do not treat a faster observer token as an executed action.

**First decision:** [keep the identity guard, reject both polling changes](../research/miniskydive-realtime-comparison.md#desktop-transfer-check).
Intermediate loading states caused 20 extra requests across 24 offline
tasks compared with `main`. The [independent layout study](../research/miniskydive-realtime-comparison.md#intermediate-screen-study)
reproduced early repeat waits. Deferring disabled-button changes reduced
calls but regressed long waits, even with a simulated enable notification.
Keep the original polling policy. The [completion study](../research/miniskydive-realtime-comparison.md#when-the-result-is-already-on-screen)
distinguishes a result captured locally, evidence available to the deciding
request and a completion withheld by the server. Continue a verifier's read
without an extra round of routine inference. The [paired live audit](../research/miniskydive-realtime-comparison.md#paired-live-result-audit)
failed first pass and work per success. In the [frozen decision study](../research/miniskydive-realtime-comparison.md#which-evidence-helps-a-completion-decision)
the apparent gain from more context did not transfer to the two document
interfaces. Keep the default prompt, wait budget and image policy.

**Explicit repeats:** The [browser controls](../research/miniskydive-realtime-comparison.md#explicit-repeats-versus-retries)
distinguished a retry from an intentional second activation when the host
supplied the ordered targets. Keep this an explicit local request. Do
not infer permission from a natural-language keyword, a screenshot or a
model response. [Binding the window and button objects](../research/miniskydive-realtime-comparison.md#button-identity-and-inspection-cost)
prevented lookalike activations. The same experiment can omit an unscaled
crop once no click remains. The live work gate still failed on a wide
document. Do not extend this rule to ordinary `inspect` or scaled screens.

**Recovery without transferring authority.** The [recovery study](../research/miniskydive-realtime-comparison.md#recovery-and-late-completion)
ruled out stopping after two mismatches. Report delivery and confirmed
identity loss separately. Require a new trusted request for a new object.
An expired final decision can request a new observation once, not a replay
of the inputs. Verify foreground hits, cancellation, focus and restoration
on macOS and Windows, including [UIA identity reuse](evaluation-and-benchmarks.md#windows-button-identity-self-test).

**Request timing:** [eleven new common successes](../research/miniskydive-realtime-comparison.md#first-input-request-timing)
put 87.7% of request-to-ready time between WS write completion and first
text. This is not a provider compute measurement. Keep WS as the default:
switching to HTTP did not consistently beat repeating WS. Remove the
proven wait after an explicit SSE completion, not local input checks.

**Button intent and completion:** [the matched controls](../research/miniskydive-realtime-comparison.md#button-intent-and-completion-evidence)
reproduced both missing and extra clicks with ordinary text. Preserve
trusted counts through local `run_goal` and `skydive-cli run --button`,
not a text parser. A disputed completion gets one new decision, not a
new click. Physical takeover also fences requests triggered by results
and inspections. Live first pass and work per success still failed.

**Next correctness comparison:** test how often foreground AX and UIA
actually expose useful window activity. Include static pending feedback
with no signal, withdrawal, unrelated changes and observable successful
recovery. Count false completions as well as false refusals. For ordinary
goals, test explicit user confirmation of ambiguous repeats against both
intents. Never infer a new grant from distance, wording or elapsed time.

**Socket history:** [two new measurement windows](../research/miniskydive-realtime-comparison.md#socket-history-and-long-tails)
showed earlier parsed actions on eight cache-matched triples in one
window. Only one browser task completed in both arms. Keep the existing
pool and per-request authorization. Drop abandoned streams, but do not
spend a speculative inference to prime a connection or shorten an active
review based on a proposal clock.

**After delivery:** [same-image retries and review outcomes](../research/miniskydive-realtime-comparison.md#post-delivery-evidence-and-repeated-input)
are separate from transport delays. Require new evidence after rejection
and preserve the correction on inspection. Do not substitute inspection
for every wait, promote the adaptive profile or assume that adding a
previous frame resolves the problem. Identical pixel changes can describe
opposite outcomes. First pass, work per success and safety still failed.

**Recovery:** [the controlled comparison](../research/miniskydive-realtime-comparison.md#recovery-history-and-repeat-consent)
reproduced lost receipts after three passive records and a second
inference behind a pending approval. Keeping the receipt alone did not
constrain a forced replay. Ask interactive hosts about an identical
disputed action; do not make a blocked unattended trial look successful.
First-result repeats without a disputed claim remain ambiguous.

**Approval and interruption:** [replacing the window during a prompt](../research/miniskydive-realtime-comparison.md#approval-targets-and-speech-deadlines)
reproduced a repeat on the wrong target. Bind the local object before
prompting and recheck it before input. In replay, compare posted inputs
with the deciding request's acknowledged batch. Keep the next speech
onset fixed; detector latency is not additional time to act. Earlier
handshakes improved scripted readiness but increased actual writes.
The [browser comparison](../research/miniskydive-realtime-comparison.md#browser-effects-and-delayed-decisions)
kept all 15 intended second activations and withheld all 15 transfers.
Its CDP identities are not native AX or UIA evidence.

**Local processing:** keep the [settlement optimization](../research/miniskydive-realtime-comparison.md#settlement-without-changing-the-samples)
separate from changes to polling, sampling or inference. Compare the full
state and dirty mask before interpreting any faster measurements. Recheck
the unchanged time budget on the platform that missed it.

**Window activity:** [reject blanket faster polling](../research/miniskydive-realtime-comparison.md#window-activity-and-verified-completion).
It returned more transient states. The opt-in activity check improves
read-back when the application reports the transition, but the
[phase comparison](evaluation-and-benchmarks.md#automatic-desktop-verdict)
still fails verified completion against `main`. Do not promote either the
activity policy or an instant-route speed claim.

1. [The continuous-source comparison](../research/miniskydive-realtime-comparison.md#continuous-capture-and-direct-read-priority)
   reproduced starvation of fresh pulls and justified giving them priority.
   Keep that fix, not a broader rollout of continuous capture. The
   [reduced-core comparison](../research/miniskydive-realtime-comparison.md#reduced-core-and-the-settlement-floor)
   separated screenshot delivery from local transfer, decode and inter-read
   gaps. Even an in-memory source with dense wakeups missed three completion
   budgets. Do not pursue a faster sensor alone or retune the timers.
2. The [application transaction study](../research/miniskydive-realtime-comparison.md#application-commits-and-retained-outcomes)
   found that a correct read at return could not distinguish a retained
   write from one the application later reversed. Treat a commit as a
   reason to verify, not authority to finish or retry. Neither replay met
   both speed gates. A new mechanism must verify the intended content and
   the end of pending work within budget, without task IDs, page labels,
   known delays or access to the scoring oracle.
3. Keep the independent applications and layouts unused until a candidate
   clears those development checks. Compare both clocks against `main`
   and the preceding build. Run the live-provider baseline separately;
   deferred release evidence does not explain a measured phase failure.

**Next safety comparison:** on new tasks, measure legitimate repeats,
incorrect dispatches, approval latency, native focus changes, retired
targets, refusals and cancellation during approval. Do not infer a grant
from a key name, coordinates, goal wording or a review verdict. Interleave
live replay with and without speech prewarm on the same authorized
candidate. Distinguish attempts, writes, usage and actions before onset.
Keep the reviewer isolated. Compare both clocks, all starts, image parts
and attributed charges against pinned `main` and the preceding build on
new tasks and both native platforms before changing defaults.

### Visual reliability plan

This continues the [realtime control plan](#realtime-control-plan); it does
not reopen completed infrastructure or treat implementation as acceptance.
Preserve interruption, human priority, Guardian, tagged input, capture
masking, display fences, HUD/MCP steering and one command producer. The
[drag and hold fixes](../research/miniskydive-realtime-comparison.md#drag-dependent-tasks)
enabled C2 delivery (0/4 to 4/4) and later delivered ten E4 holds, not ten
successful grasps. Keep experimental behavior off by default.

| Earlier commitment | Evidence before this pass | Work still required |
| --- | --- | --- |
| P0 dynamic target tracking | Sampling and tracking shipped behind a switch. The [default retest](../research/miniskydive-realtime-comparison.md#targeted-a1-and-e4-retest) tied at 9/40; the [later tracker](../research/miniskydive-realtime-comparison.md#visual-control-experiment) reached 16/40 vs 10/40 but took longer. | P0-A below. Track identity, not just the pointer. |
| P0 timing across gestures | Real drags, holds, cue checks and [position feedback](../research/miniskydive-realtime-comparison.md#position-feedback-and-repeat-waits) exist. One verified E4 lift ended in a drop. | Preserve the existing gates in P0. P1-A must close the remaining manipulation loop. |
| P1 stale decisions and timeouts | Target rejection, fresh retries and an opt-in 12 s refresh exist. A2 first passed 1/4. One live command took 75.321 s. | Promote recovery to P0-B and avoid repeated work in P0-C. |
| P1 fast and slow models | The [live experiments](../research/miniskydive-realtime-comparison.md#live-one-step-watch-experiments) are complete, not successful: no usable watcher command in either cohort. | Sequential delegation is retired. Any parallel observer needs a separate lab proposal, not a product flag. |
| P2 complete acceptance | Browser trials and deterministic replay are available, not native speech or dual-OS evidence. | P2 remains open, including the full recording and user-interruption gates. |

**Execution order.** Start with the [decision-age audit](../research/miniskydive-realtime-comparison.md#decision-age-audit)
and Terra alone. Measure the following separately before combining changes:

1. **P0-A: prepare trajectories during inference.** Track a bounded set of
   distinctive local patches while waiting. Associate the returned anchor
   with the original image and confirm the current position. Never post
   predicted coordinates or act without an explicit command. Exercise
   long delays, crossings, lost targets, cancellation and display changes.
2. **P0-B: refresh obsolete decisions.** Use the age and motion of the
   evidence, not first-token time, to bound the wait for the first usable
   command. Allow one fresh replacement, never replay dispatched input or
   discard a speech anchor, held gesture, pending approval or verification.
   Distinguish this from transport retries and executor nacks.
3. **P0-C: reduce redundant inference work.** Measure local reads, images
   per request, repeated waits and inspections, reconnects and missing usage.
   Preserve the current image and unique temporal evidence. Never reuse an
   unfinished response or mask a real transition to save work.
4. **P1-A: verify each manipulation.** Position, confirm alignment, grasp,
   observe the lift, transport, verify the destination, release and check
   placement. Make these general feedback primitives, not puzzle-specific
   scripts. A dropped item is a failure, not a successful handoff.
5. **P1-B: evaluate parallel observation.** Only after P0, compare an
   independently cancellable observer against Terra alone. The primary
   must not wait for the observer. No second input authority. Require useful
   evidence within budget, no lower success and faster correct completion.
6. **P2: validate release readiness.** Run matched Arena trials, the full
   15-task WAA suite and standalone desktop recordings, then verify real
   microphone, local ASR, steering and interruption on macOS and Windows.
   Follow the [native acceptance matrix](evaluation-and-benchmarks.md#41-four-gate-evaluation-matrix-g0g3).

**Scope correction:** The earlier A1, A2 and E4 targets are historical
diagnostics, superseded by the [general desktop gates](#general-desktop-optimization-goals).
Arena is an external check, not a tuning set. Neither its score nor a new
seed on an already studied task demonstrates transfer to a new application.

**First checkpoint (2026-12-25):** P0-A and P0-B have working paths; P0-C
has an initial history filter and reciprocal socket prewarm. The
[eight fixed-input pairs](../research/miniskydive-realtime-comparison.md#first-implementation-and-fixed-input-checks)
exercise those visual mechanisms without scoring task completion. Live
acceptance was still open at this checkpoint.

**After the [three-way retest](../research/miniskydive-realtime-comparison.md#three-way-p0-retest)
and [gesture retest](../research/miniskydive-realtime-comparison.md#gesture-checkpoint-retest):**
the one-replacement timeout and manipulation checks are implemented. In the
[final comparison](../research/miniskydive-realtime-comparison.md#final-matched-text-comparison)
the corrected build scored 10/40 on A1, passed 2/5 A2 tasks and sorted
0/7 E4 items. Only three A1 picks were jointly correct. Keep visual control
and delegation opt-in. This defined the next checks:

1. **P0-A/B: retain a usable target through the action window.** For each
   matched trajectory, distinguish a rejected anchor, first on-target move,
   subsequent loss, observed readiness, first correct activation and final
   result. In the three-way retest four late first moves hit the target but
   none became correct answers. Do not convert a hit, a forecast or a past
   position into input authority. Keep separate timing for replacement
   expiry and a new decision after actual progress.
2. **P1-A: verify progress, not just input delivery.** Keep the disjoint
   stroke control alongside changed-path and interrupted-gesture cases.
   Measure time to the second effective action and per-axis response during
   transport. Compare the moving handle with the destination independently;
   test a stalled axis, premature release, loss and reacquisition. Count only
   the application's settled placement. Retest A2 and E4 after changes.
3. **P0-C, then P1-B and P2:** compare calls, image parts and complete usage
   per correct result before adding parallel inference. The nonblocking
   observer and full native acceptance gates above remain outstanding.

**After the [handoff comparison](../research/miniskydive-realtime-comparison.md#live-handoff-comparison)
(2026-12-26):** fixed-position rechecks, tracking-loss recovery and
per-axis drag warnings are implemented, not accepted for default use.
Four late, revalidated clicks scored correct, but only two picks overlapped
with `main`. Prioritize the following before expanding the experiment:

1. **P0-A: isolate identity loss.** Of 11 uniquely matched first hits only
   three remained on target at the last shuffle sample. Replay crossings,
   occlusions and changed surroundings with independent identities. Count
   wrong associations separately from abstentions and explicit reacquisition.
   Preserve the fixed-endpoint and lost-target controls.
2. **P0-B/C: reduce time spent chasing obsolete positions.** On A2, 35/50
   candidate drag requests led to re-observation without a mouse-down.
   In replay, 26 of those start patches changed within one second. Log
   the actual rejection stage, not just the retry count. Compare decision age,
   confirmed strokes, time to the next effective action and image cost on
   moving and stationary surfaces. Do not relax preflight or replay input.
   Check the regression on independent drawing and manipulation tasks.
3. **P1-A: test approach before release.** No live E4 grasp reached the
   transport stage. Measure relative motion of the handle and intended
   target, confirm alignment before a bounded cue wait, then verify grasp,
   lift and placement independently. Keep the conditional input fail-closed.
   Apply the general desktop gates to P1-B and P2 as well.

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
