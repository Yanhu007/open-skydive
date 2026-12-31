# MiniSkydive: where real-time interaction comes from

**2026-12-22.** Sources: [MiG-NJU/MiniSkydive at `6fe9d58`](https://github.com/MiG-NJU/MiniSkydive/tree/6fe9d589c15d1fcccb68190e03226eb80afec708),
[open-skydive at `ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc),
and the original [Skydive announcement](https://openai.com/index/meet-skydive/).
The source comparison focuses on the macOS desktop paths. The
[live text-instruction trials](#text-instruction-trials-on-skydive-arena),
[A1 and E4 retest](#targeted-a1-and-e4-retest), [visual-control experiment](#visual-control-experiment)
and [one-step watch experiments](#live-one-step-watch-experiments)
compare builds of **this** client, not the three products head to head.
The [decision-age audit](#decision-age-audit) and
[tracking handoff and position checks](#tracking-handoff-and-position-checks)
inform the [visual reliability plan](../design/implementation-roadmap.md#visual-reliability-plan).

**[Live cleanup comparison](#live-cleanup-comparison-and-keychain-access):**
both signed builds retained separate Keychain approvals. The first live
baseline report contained two extra clicks after an acknowledged action.
The safety rule stopped the run before the reduced core. There is no
paired speed or correctness result.

**[Application commits and retained outcomes](#application-commits-and-retained-outcomes):**
the prototype verified more delayed writes in two browser replays, but
neither met the speed gates against `main`. In eight sets of controls, the
same visible result and commit status accompanied a retained write, a
wrong value and a later reversal. Do not ship this shortcut.

**[Reduced core and the settlement floor](#reduced-core-and-the-settlement-floor):**
the cleanup preserved the same 105/128 browser outcomes. Faster capture
alone cannot meet three of the four measured completion budgets. Keep
the defaults and follow the [convergence tracker](../design/implementation-checklist.md#realtime-convergence-tracker).

**[Window activity and verified completion](#window-activity-and-verified-completion):**
on four new browser surfaces the opt-in client retained 115/128 application
effects versus 96/128 on `main`. First correct input was faster, but verified
completion was slower in every family. All 13 misses lacked a busy signal.
The phase verdict is **FAIL**, independent of deferred release evidence.

**[Continuous capture](#continuous-capture-and-direct-read-priority):**
on a serialized source, a busy background worker could repeatedly jump
ahead of an explicit fresh read. Prioritizing direct reads eliminated
the measured queueing failure. Continuous capture still used more source
reads and finished fewer tasks than pull capture in the transfer check.

**[Browser effects](#browser-effects-and-delayed-decisions) and
[settlement cost](#settlement-without-changing-the-samples):** the
interactive check prevented 15 wrong-recipient repeats without losing
any of the 15 intended ones on three controlled browser layouts. A
separate Intel timing failure exposed redundant per-pixel division.
Removing it preserved all sampled evidence. Neither result is an
end-to-end live speed claim.

**[Approval targets and speech deadlines](#approval-targets-and-speech-deadlines):**
an approval could follow a different window of the same app. Recheck the
object at dispatch. In all six earlier live stop misses the final instruction's
request was interrupted before sending. Preparing a socket during speech
helped some delayed loopback replies, but more requests reached the peer.
No new live pass, native acceptance or reduction in charges is established.

**[Recovery history and repeat consent](#recovery-history-and-repeat-consent):**
three passive steps could remove the last input from a replan. A separate
approval race could issue another request while a decision was pending.
Both defects reproduced without a model. Keep the broader repeat policy
opt-in: identical observations cannot establish whether the user wants
another action. These controls are not a live promotion result.

**[Post-delivery evidence and repeated input](#post-delivery-evidence-and-repeated-input):**
read-only checks no longer let a stale observation overturn an independent
rejection. Two live replay windows completed 27/30 and 19/36. The second
had six extra inputs. **Do not promote:** neither a faster decision nor a
positive review cancels an earlier input error.

**[Socket history and long tails](#socket-history-and-long-tails):**
using a previously served socket brought the first callback forward in
six browser pairs, but each arm completed only 3/6. Only one pair
completed in both arms. The new client stops waiting on an abandoned
response; this was a separate, reproducible queueing defect. No change
to the default pool or review policy.

**[Button intent and completion evidence](#button-intent-and-completion-evidence):**
three premature completion proposals were rechecked without another
click. The candidate still lost a different task to a timeout. First
pass and work per success failed. [Previously used sockets](#socket-history-without-desktop-input)
returned proposals sooner, but cache coverage differed. Keep the existing
transport policy and require explicit local authorization for exact counts.

**[First input request timing](#first-input-request-timing):** on eleven
common live successes, 87.7% of request-to-ready time elapsed after the
WS write and before the first text. Switching transports was not a
repeatable win. One task finished on evidence that still showed work in
progress. The live first-pass gate failed.

**[Recovery and late completion](#recovery-and-late-completion):**
both builds completed 11/12 live tasks, but not the same eleven. The
comparison failed first pass and work per success. A subsequent scripted
fix rechecks an expired result without repeating the input. It has not
demonstrated a live speedup.

**[Button identity and inspection cost](#button-identity-and-inspection-cost):**
the opt-in executor no longer clicks a replacement just because its label,
position and pixels match. The live comparison used fewer images overall
but more in one cohort. It failed the work gate. No change to ordinary goals.

**[Desktop transfer check](#desktop-transfer-check):** a row reorder exposed
wrong-object clicks in the opt-in tracker. The corrected build passed the
fixed input checks. Two faster polling proposals increased request counts
and were not retained. The [general desktop goals](../design/implementation-roadmap.md#general-desktop-optimization-goals)
are not yet met.

**Earlier [33-trial Arena comparison](#live-handoff-comparison):** the candidate
answered 15/40 A1 rounds correctly versus 5/40 on `main`, but the two
builds shared only two correct picks. A2 fell from 4/5 on the previous
visual build to 1/5. No build sorted an E4 item. Do not enable the
experiment by default.

**Recommendation:** keep the Rust executor, SkyLink and Copilot `/responses`. Retire
old work before starting new work, then overlap speech, visual observation and
reversible preparation. See the [implementation plan](../design/implementation-roadmap.md#realtime-control-plan)
and [what the matched replay measured](#matched-replay-in-open-skydive).

## Three different meanings of duplex

| Path | What overlaps | What a running inference can see |
| --- | --- | --- |
| OpenAI Skydive | Actions, continuous desktop video and direct speech tokens | OpenAI describes live media during execution. The precise server scheduler is not public. |
| MiniSkydive desktop, default HTTP VLM | Mic, screen changes, local transcription, model output and a command worker | A `/chat/completions` request has a fixed input. New information can pause dispatch, wake a wait, replace the task or enter the next request. |
| MiniSkydive, optional OpenAI Realtime / Gemini Live | Native bidirectional model sessions with streamed audio and sampled images | Provider-specific. Neither bridge requests synthesized speech output. |
| open-skydive, Copilot | Local voice previews, control handling, per-line dispatch and post-action observation | Each `response.create` takes a snapshot. A new intent can cancel a turn and re-observe, but a persistent socket does not turn that snapshot into a live video stream. |

The useful distinction is between **receiving** new evidence, **invalidating** old
commands before injection, and **conditioning the same generation** on new evidence.
The first two are application design problems even with a turn-based provider.

## What the MiniSkydive desktop actually runs

The native app starts a [local Python service](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/app/Sources/MiniSkydiveKit/Core/BrainLauncher.swift#L189-L200)
using [config.toml](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/config.toml#L10-L83).
The configured model is a placeholder, not a bundled benchmark model. The desktop
[`/v1/session` receive loop](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L1582-L1600)
handles media and control messages while recognition and tasks run separately.
Do not assume that its [MCP tool interface](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/mcp_server.py#L235-L301)
or every mobile client has the same continuous loop.

### Speech: move work before the end of an utterance

For "Open the browser, find yesterday's report, but don't send it", the launch
can overlap the rest of the instruction. That reduces perceived waiting without
changing model inference speed. For "that one, actually the previous one", the
system needs the screen at speech onset and the correction, not an earlier click.

| Event | Configured threshold | Earliest audio window under continuous qualifying input |
| --- | ---: | ---: |
| Speech onset | 90 ms | 96 ms |
| First partial | 300 ms | 320 ms from onset of audio, including the initial windows |
| Subsequent partials | 250 ms apart | 256 ms apart |
| Finalization | 300 ms silence | 320 ms of silence |

These are derived from [512-sample Silero windows at 16 kHz](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/audio/vad.py#L202-L294),
not wall-clock measurements. The [macOS mic](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/app/Sources/MiniSkydiveKit/Capture/MicCaptureEngine.swift#L135-L161)
requests roughly 40 ms buffers. At exactly that cadence the 96 ms decision needs
the third buffer (120 ms), before scheduling and recognition costs.

- Local [SenseVoice-Small int8](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/audio/asr.py#L150-L184)
  re-decodes accumulated PCM with an offline recognizer. Only one partial ASR job runs at a time.
  [Generation, filler, duplicate and length checks](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L1048-L1124)
  suppress stale or unhelpful partials. The first ordinary speculative attempt needs at least
  five characters. Later attempts require growth; instant matches bypass that budget.
- [Known app/site opens and overlay clears](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/actions/parser.py#L431-L492)
  can skip the model. Otherwise [one speculative fast step](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L618-L688)
  runs with only the latest pending candidate retained. During a running task, partial
  text feeds the next observation instead of modifying the in-flight HTTP request.
- [Speech onset](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L1175-L1212)
  soft-pauses running/watching work. An [accepted final](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L992-L1046)
  can allow preparation up to 600 ms to finish before replacing the task.
  The [worker](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L1197-L1218)
  checks the pause on dequeue and can resume after a six-second timeout. It cannot undo
  posted inputs. Its [partial allowlist](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L43-L50)
  includes clicks and double clicks. A verb alone does not establish reversibility.

### Vision: four clocks, not one FPS number

| Clock | Default path and consequence |
| --- | --- |
| Capture and push | [ScreenCaptureKit](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/app/Sources/MiniSkydiveKit/Capture/ScreenCaptureEngine.swift#L240-L264) requests up to 8 fps, queue depth 3. A separate [220 ms gate](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/app/Sources/MiniSkydiveKit/Capture/ScreenCaptureEngine.swift#L169-L174) and [0.4% change or two-second heartbeat](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/app/Sources/MiniSkydiveKit/Capture/ScreenCaptureEngine.swift#L342-L386) limit ordinary pushes to at most about 4.5 fps. |
| Active task | [1.2% change and 120 ms minimum spacing](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L1420-L1429) admit updates, not model requests. Up to 24 frames and 8 notes are queued. [Motion sampling](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L726-L793) selects up to five chronological images, resizing intermediate ones to a 640 px long edge and preserving the latest for grounding. |
| Idle observation | [3% change, 600 ms minimum, 800 ms post-action cooldown](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L1431-L1472). Three no-ops raise the thresholds to 15% and six seconds. Six no-ops switch to sparse archival until a new task. Suppression during ASR avoids double triggers. |
| Post-action proof | After an ordinary live GUI step, [wait 180 ms](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L1362-L1389), then [request a fresh frame](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L766-L797) independently of the push cadence. A 900 ms request timeout can be followed by [400 ms of polling](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L454-L497). Unconfirmed observations carry a warning against blindly repeating a toggle. |

The [interruptible wait](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L1220-L1250)
wakes on speech or visual updates and can coalesce animation frames. This is more
useful than polling faster. However, the [receive path](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L1145-L1172)
constructs a frame with a [server-side default timestamp](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/types.py#L18-L27).
The [dispatch frame number](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L459-L487)
is the latest app sequence, not necessarily the decision frame. Neither is proof of sensor age at injection.

### Fast action, deliberate verification and memory

The [same model and shared history](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/llm/client.py#L179-L227)
serve two modes. Fast action uses SSE, up to 768 output tokens and disabled thinking
where supported. Complete DSL lines enter [one ordered worker](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L1251-L1290)
while generation continues. The prompt prefers one GUI action per observation; that
is not a hard one-command limit. Overlay lines can stream without a GUI acknowledgement.

On completion, escalation, cycles or the usual [12-step burst boundary](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L1399-L1476),
a non-streaming JSON request (up to 6,144 tokens) can verify or replan. The default
desktop path [awaits that decision while recording screen changes](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L1556-L1609).
It is not two concurrent models racing to operate the desktop.

No-op [speculative probes](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/agent/runtime.py#L1302-L1353)
stay out of committed context, but [screenshots can still be stored locally](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/context/history_store.py#L335-L361).
The 128K configuration compacts at 90% of input budget (85% when idle) toward 50%.
[Background one-token prefill](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/llm/client.py#L360-L394)
can warm both DeepSeek templates. [Reusing uploaded image references](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/llm/client.py#L118-L160)
needs a compatible proxy. Fewer transferred bytes do not guarantee fewer vision tokens or a cache hit.

The [optional realtime bridge](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/llm/realtime_bridge.py#L373-L459)
bypasses local ASR. OpenAI gets 24 kHz PCM and event-triggered images; Gemini gets
16 kHz PCM and changed JPEGs at least 750 ms apart with a three-second heartbeat
condition. Both request [text output](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/llm/realtime_bridge.py#L647-L684).
On macOS, `say` produces a [bubble or caption](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/app/Sources/MiniSkydiveApp/MiniSkydiveViewModel.swift#L662-L673).

## What the numbers support

The [project homepage](https://miniskydive.github.io/) advertises about **320 ms**
response latency and a **peak of five desktop actions/s**. Neither measurement
specifies comparable start/end events, hardware, backend, percentiles and traces.
The numerical match with the first partial window does **not** establish what was timed.
Five serial visually verified rounds per second would leave just 20 ms per round
after the ordinary 180 ms wait. Several commands in one burst are a different measure.
[Mini's timing events](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/src/skydive_agent/api/skydive_session.py#L486-L533)
separate ASR, TTFT and executor ACK; receiving a fresh image is still not task completion.

OpenAI's 17x/26x compare new-information-to-click against older ChatGPT computer
use. Its roughly two versus eleven minutes are **OSWorld 2.1 task times**. Mini's
[865 ms on OmniInteract](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/README.md#L101-L115)
is a separate interaction benchmark. None is interchangeable with a warm model TTFT.

### Skydive-Arena: a useful workload, not evidence of parity

Recomputed from the authors' [13 task scores](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/skydive-arena/README.md#L43-L82)
(1,000 points per task; the overall mean weights tasks, not categories):

| Task | Turn-based CUA | MiniSkydive | OpenAI Skydive |
| --- | ---: | ---: | ---: |
| A1 Cups | 227 | 355 | 768 |
| A2 Penguin | 406 | 316 | 716 |
| B1 That | 130 | 330 | 994 |
| B2 Chorus | 0 | 93 | 430 |
| B3 Foley | 13 | 52 | 938 |
| C1 Stop | 347 | 680 | 972 |
| C2 Studio | 841 | 889 | 938 |
| D1 Courier | 753 | 934 | 1000 |
| D2 Festival | 426 | 546 | 982 |
| E1 Duet | 11 | 37 | 754 |
| E2 Desk | 847 | 924 | 989 |
| E3 Mask | 209 | 277 | 799 |
| E4 Robot | 246 | 456 | 311 |
| **Mean** | **342.8** | **453.0** | **814.7** |

Mini leads the turn-based baseline on 12 tasks but leads Skydive only on E4.
The largest category gap is audiovisual coordination (158.3 vs 787.3); collaboration
is closer (784.5 vs 955.0). These are reported scores, not reaction times.

Two caveats matter for reproduction:

1. The published Arena [method definition](https://github.com/MiG-NJU/MiniSkydive/blob/529e7f539298884e9318031f430c1b1a97f39596/skydive-arena/eval/methods.py#L1-L12)
   identifies **Valen-Team/open-skydive v0.6.0**, not this repository. Its proxy
   uses [single-frame, non-streaming decisions](https://github.com/MiG-NJU/MiniSkydive/blob/529e7f539298884e9318031f430c1b1a97f39596/skydive-arena/eval/methods.py#L1019-L1028)
   and a [second click review](https://github.com/MiG-NJU/MiniSkydive/blob/529e7f539298884e9318031f430c1b1a97f39596/skydive-arena/eval/methods.py#L1190-L1214).
   Do not attribute the `Open-Skydive` row to Yanhu007/open-skydive.
2. That historical runner [reads visible DOM text](https://github.com/MiG-NJU/MiniSkydive/blob/529e7f539298884e9318031f430c1b1a97f39596/skydive-arena/eval/run_skydive_arena.py#L647-L670)
   and [buffers entire speech clips](https://github.com/MiG-NJU/MiniSkydive/blob/529e7f539298884e9318031f430c1b1a97f39596/skydive-arena/eval/run_skydive_arena.py#L254-L285).
   [Streaming methods could submit the whole clip after 350 ms](https://github.com/MiG-NJU/MiniSkydive/blob/529e7f539298884e9318031f430c1b1a97f39596/skydive-arena/eval/run_skydive_arena.py#L414-L462);
   others waited until playback ended plus 650 ms. For example, the [1,571 ms stop cue](https://github.com/MiG-NJU/MiniSkydive/blob/529e7f539298884e9318031f430c1b1a97f39596/skydive-arena/voice/manifest.json#L55-L60)
   has a [decision point at about 820 ms](https://github.com/MiG-NJU/MiniSkydive/blob/529e7f539298884e9318031f430c1b1a97f39596/skydive-arena/games/stop.js#L52-L58).
   The script was [removed](https://github.com/MiG-NJU/MiniSkydive/commit/d9555039c860867c6fe27537c10f096ded5e666f).
   We cannot establish that it produced the final table or quantify any effect on scores.

On [OSWorld-Verified with DeepSeek-V4.1-Flash](https://github.com/MiG-NJU/MiniSkydive/blob/6fe9d589c15d1fcccb68190e03226eb80afec708/README.md#L68-L84),
Mini reports 47.5% mean, 47.2% success and 16.8 steps versus 47.2%, 46.7% and
20.6 for its turn-based baseline. The stronger signal is fewer steps. Our
[368-task Terra record](../design/evaluation-and-benchmarks.md#53-linux-ubuntu-2204-kvm-docker-official-osworld-verified-baseline)
is 50.23% mean and 48.91% Pass@1. Different backbones, action interfaces and
environments prevent ranking the projects from those results.

## Where open-skydive waited at `ac1ae71`

The [original actor](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-server/src/session.rs#L565-L641)
spawned the model but then drained only its output. A control message could sit
unread until the turn ended. The [executor](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-platform/src/executor.rs#L322-L340)
ignored non-`ready` updates, including cancellation.

**Historical local probe:** use a real `SessionActor`, `in_memory_pair` and Guardian, with a
gated `TurnRunner` instead of the model. Send a partial goal. After the first
`ready` move, send `voice.barge_in` while generation of a second move is blocked.
Release the gate after the specified delay. No desktop input was injected.

| Artificial delay | Cancellation before release? | Second `ready` after barge-in | `cancelled` after barge-in |
| ---: | --- | ---: | ---: |
| 50 ms | No | 52 ms | 52 ms |
| 250 ms | No | 252 ms | 252 ms |
| 750 ms | No | 752 ms | 752 ms |

All three traces were `barge_in -> ready cmd-2 -> telemetry.frame -> cancelled cmd-2`.
Equal millisecond readings hide the ordering. This measures head-of-line blocking,
not model speed, native physical yield or a fixed 752 ms latency.

**P0.1 follow-up:** repeating the same gates after the scheduling change delivered
`cancelled` **before** release in all three runs. No second `ready` or stale
telemetry followed. The three in-process notification intervals were about 20, 19
and 25 microseconds respectively (one sample per gate, single-thread Tokio, debug
build). These are not percentiles or an end-to-end latency guarantee. Since P1.1,
`partial` cannot launch a model request; use a committed initial goal when repeating
the blocked-runner probe. The durable
regression gates check event order instead of asserting these machine-specific times:

```sh
cargo test -p skydive-server --lib preemption
cargo test -p skydive-lab --lib tests::executor
cargo test -p skydive-copilot --lib interrupted_ws_response
```

Other integration boundaries at that revision:

- [HUD commands target a separate scripted session](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/apps/skydive-desktop/src-tauri/src/main.rs#L183-L213).
  The mic toggle is not a transcription pipeline. [Local VAD](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-platform/src/voice.rs#L318-L344)
  emits partials on pauses, not periodically during continuous speech.
  [The remote endpoint ignores Opus frames](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-server/src/ws.rs#L91-L112).
- The [MCP executor](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-mcp/src/sidecar_backend.rs#L344-L385)
  holds the same transport lock needed by `steer`; stdio also dispatches synchronously.
- The [MCP capture ring](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-mcp/src/main.rs#L238-L280)
  targets 30 fps, but [settlement starts at turn end](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-platform/src/executor.rs#L574-L681).
  Keep adaptive settlement, AX/UIA, compositor exclusion, masking, physical takeover
  and `DisplayFrameFence`. A display generation cannot invalidate a changed user intent.
- The [actual prompt builder](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-copilot/src/kv_cache.rs#L249-L290)
  includes an available previous frame; baseline effort is `low`. The historical
  [1,420 ms warm Terra example](fast-loop-model-benchmark.md) measures first token,
  not first correct action. The [offline speed fixture](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-lab/src/bench_speed.rs#L44-L104)
  uses preset clock values, not measured live percentiles.

## Matched replay in open-skydive

**What changed.** The [implemented scheduler](../../crates/skydive-server/src/session.rs)
prioritizes controls over model deltas. A task-scoped sender lets the HUD, MCP or
microphone interrupt a running task without a second event collector. The
[speech pipeline](../../crates/skydive-platform/src/speech.rs) coalesces interim
hypotheses, previews text and can prewarm the socket. It does not adopt Mini's
speculative click or text execution. After a mutation, the
[observation worker](../../crates/skydive-platform/src/observation.rs) samples while
generation continues. The executor can recheck the target before committing input
and request fresh evidence rather than blindly repeating an activation.

The correction fixture caught a real scheduling error: during cold startup the
cancellation notification could arrive after the pads had swapped colors. Pulling a
screen at notification time then mislabeled the later image as speech onset. The
executor now prefers an authorized decision frame within 100 ms before onset on
the same display and generation. Previews travel with their grounding frame and
expire with that observation. They are not a recording of the user's desktop.

**Evidence.** On 2026-12-22, macOS arm64, debug build
[`c13f365`](https://github.com/Yanhu007/open-skydive/commit/c13f365149c69d8cb5e31628b7a1d1ebc417764b),
`skydive-lab bench-realtime --runs 5` ran six advancing-clock fixtures, six
profiles and seeds 42-46. All **180/180** passed: 150 completed and 30 stopped
as requested. There were **zero** stale, duplicate or incorrect injections, executor
errors or timeouts. This run used synthetic PCM, time-released transcripts and the
offline pixel policy, not a real recognizer or model. See the
[replay protocol and live commands](../design/evaluation-and-benchmarks.md#matched-realtime-replay).

| Profile | Passed | Attempts / success | Image parts / success | In-turn retries | Warm speech end to correct input, P50 / P95 (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Standard | 30/30 | 2.67 | 5.67 | 0 | 748.5 / 754.1 |
| Current frame on routine turns | 30/30 | 2.67 | 4.83 | 0 | 747.7 / 753.5 |
| Minimal effort on routine turns | 30/30 | 2.67 | 5.67 | 0 | 749.3 / 756.0 |
| Instant router | 30/30 | 2.33 | 5.17 | 0 | 749.2 / 754.3 |
| Selective verification | 30/30 | 3.50 | 7.50 | 25 | 748.5 / 755.7 |
| Adaptive without routing | 30/30 | 3.50 | 6.67 | 25 | 750.0 / 757.7 |

The cost columns include all 30 trials per profile, including router hits; warm
speech clocks use 12 samples per profile. The 25 retries in each verification
profile were deliberate rechecks, not failed input. Offline attempts and image
parts measure request composition, not billed tokens or dollars.

| Standard profile clock | Cold P50 / P95 | Warm P50 / P95 | Samples (cold / warm) |
| --- | ---: | ---: | ---: |
| Local control to observed cancellation fence | 47 / 150 us | 62 / 150 us | 6 / 24 |
| Speech onset to first correct input | 1,151.5 / 1,152.4 ms | 1,148.5 / 1,154.1 ms | 3 / 12 |
| Speech end to final recognition request | 702.2 / 702.3 ms | 701.7 / 702.4 ms | 3 / 12 |
| Final text release to first correct input | 49.8 / 49.8 ms | 47.1 / 51.8 ms | 3 / 12 |
| First captured cue to correct click | 47.9 / 49.4 ms | 45.1 / 51.5 ms | 3 / 12 |
| Age of decision frame at correct input | 47 / 50 ms | 41 / 52 ms | 6 / 24 |
| Correct injection to local executor ACK | 3 / 5 us | 3 / 5 us | 6 / 24 |
| Local ACK to first visible confirmation | 36.2 / 241.2 ms | 35.9 / 239.7 ms | 6 / 24 |
| Whole task, including intentional waits and stops | 503.3 / 2,762.7 ms | 505.2 / 2,762.4 ms | 6 / 24 |

Across 180 interruption events the local control-to-fence P50/P95 was **62/151 us**.
That clock starts after detection; it does not demonstrate sub-millisecond
microphone, network or physical-input latency. Across 90 spoken trials the
median speech-end-to-input interval was **749.7 ms**, of which the median wait
to request final recognition was **701.9 ms**. The configured 680 ms silence
threshold plus packet delivery explains most of this fixture's delay. The
reference text has virtually no recognition cost. These figures cannot be
compared to Mini's published 865 ms or used to infer live TTFT.

**Rollout decision.** The routine single-frame profile sent 145 rather than 170
image parts (14.7% fewer). Routing the five exact `press Tab` goals took zero
model calls and reached correct input in 5.9/10.3 ms P50/P95, versus 16.3/23.4 ms
for the offline policy. Selective verification added 25 attempts without changing
the fixture score. Keep the baseline model, low effort and existing frame policy.
Use `SKYDIVE_ADAPTIVE_LOOP=1` or `SKYDIVE_INSTANT_ROUTER=1` only for explicit trials.
Do not shorten endpointing on the basis of a synthetic envelope: a mid-sentence
pause can precede the user's correction.

The live Copilot credential and loopback STT endpoint were not configured for this
run. The recorded-audio path was exercised with a loopback test recognizer, not
real ASR. Native microphone behavior, macOS/Windows GUI recordings and live model
quality remain unverified. No cross-product parity claim follows from these data.

## Text-instruction trials on Skydive-Arena

**The drag fix at `45b50bc` reached the A1 results screen sooner in all four pairs,
but it answered fewer rounds correctly.** It also passed A2 in one of four trials
and C2 in all four, where `main` had no passes. A shorter
run, a faster correct answer and completing a previously blocked task are not
interchangeable.

**2026-12-23.** We used the [original Arena at `cfda1e9`](https://github.com/MiG-NJU/MiniSkydive/tree/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena)
as the evaluator, not the MiniSkydive agent. We checked all 61 local files against
that Git tree. We kept the suite pinned across trials: the upstream launcher and
styles changed during the study. The site has no separate text-only track.
Each build received the site's Chinese Agent prompt and rendered pixels, not
audio, DOM text, event logs, seeds or answers. C2 also displays the partner's
instructions on screen.

Each live trial ran the build's own release `SessionActor`, Guardian, Copilot client
and `ClientExecutor` with `gpt-6.1-terra` on macOS arm64. A fresh Chrome 159
profile at 1366x768 supplied screenshots and accepted page-local inputs through
CDP. No system shortcuts, app launches, file access or native desktop actions
were available to the agent. The adapter did not synthesize drag gestures for
the client. The controller selected the mode and read the public prompt before
submission, then watched for the start and results screens and exported the
official log after the run. The model had to start each task itself.

- **End to end:** submit the prompt after WebSocket prewarm and stop when the
  results screen becomes visible (approximately 110 ms polling). This includes
  starting the task, animation, errors, timeouts and settlement, not just inference.
- **A1 Cups:** use the [ten-round ladder](https://github.com/MiG-NJU/MiniSkydive/blob/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena/cups.html#L1273-L1337),
  `A1-official-v1`, fingerprint `710b7030`. Match prompt hash, label, seed
  and script hash. Compare `rtMs` from the pick cue only when **both** answers
  are correct. A wrong answer or 15-second timeout is not a successful solve.
  Repeated runs are the same ten scripts, not independent new questions.
- **A2 Penguin and C2 Studio:** use individual L1 trials with `live-01` and
  matching scenario keys. Use the official non-void `pass`, not the executor's
  exit status, partial points or even a 4/4 step counter. Check [A2's `end` event](https://github.com/MiG-NJU/MiniSkydive/blob/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena/games/penguin.js#L369-L397)
  for accepted strokes and the outcome. Keep the on-screen game clock separate
  from submission-to-results time. Never subtract a success time from the other
  build's failure timeout.

The default-policy comparison used [`ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc)
and [`45b50bc`](https://github.com/Yanhu007/open-skydive/tree/45b50bc7e85d00000eb8d8a36cf0dd7f52979d1e).
Neither instant routing nor the adaptive loop was enabled. We ran 18 pairs
(36 trials), serially, reversing order on successive repetitions. The tables
use the original recording IDs. Earlier builds are reported separately below.

### A1: results arrived sooner, but correct throughput fell

| Pair | First build | `main`: seconds / correct / timeouts | Branch: seconds / correct / timeouts | Seconds saved |
| --- | --- | ---: | ---: | ---: |
| 3 | `main` | 175.159 / 5 / 1 | 152.926 / 2 / 0 | 22.233 |
| 4 | Branch | 157.649 / 4 / 0 | 153.889 / 5 / 0 | 3.760 |
| 5 | `main` | 160.548 / 4 / 0 | 153.011 / 1 / 0 | 7.537 |
| 6 | Branch | 176.535 / 1 / 1 | 146.912 / 2 / 0 | 29.623 |

Mean submission-to-results time fell from **167.47 to 151.68 s** (9.4%).
Arena's own `endedAt - startedAt` mean fell from 163.92 to 147.98 s. But correct
answers fell from **14/40 to 10/40**, and mean score from 256.50 to 191.75 out
of 1,000. Both baseline timeouts became wrong answers. Nine correct answers
became wrong and five wrong answers became correct. Charging the whole run,
including mistakes, to correct answers gives **47.85 vs 60.67 s per correct
answer** (1.25 vs 0.99 correct answers/minute). This is a throughput measure,
not the response time of an individual pick.

Only five paired rounds were correct on both sides. Branch minus baseline
`rtMs` was +890, -4,075 and -6,105 ms in pair 4, -1,220 ms in pair 5 and
+1,754 ms in pair 6. That is three faster out of five, with a median saving
of 1.22 s. Three observations come from one run, too little to establish
a repeatable improvement in time to a correct answer.

| A1 clock or cost over four ladders | `main` | Branch |
| --- | ---: | ---: |
| Submission to first browser input, median | 3.231 s | 3.263 s |
| First output, median / P95 | 1,959 / 2,713 ms | 1,900.5 / 3,372 ms |
| Completed response to next attempt, median / P95 | 531 / 976 ms | 366 / 860 ms |
| Completed responses with TTFT / total model attempts | 195 / 199 | 198 / 217 |
| Image parts across all attempts | 491 | 816 |

The typical gap between requests shrank, but the first browser input did not
move earlier. The gap includes remaining execution, waits, capture and encoding.
The branch recorded 16 `inspect` cutoffs. Unfinished attempts count toward
requests, never as zero TTFT or free inference. With incomplete usage there is
no defensible total token cost.

The median interval from one request start to the next was 2.933 s on `main`
and 2.423 s on the branch, against shuffles lasting 3.240-4.986 s. The branch
sent 363 additional motion previews, yet issued only six pointer moves versus
29 on `main`. Arena's mean pointer-follow metric fell from 14.74% to 5.24%.
That metric describes the pointer, not what the model understood. More images
per request did not establish better tracking. This comparison does not isolate
any one change.

### Drag-dependent tasks

**The branch completed tasks that `main` could not. There is no paired
completion-time ratio for either task.**

| Task / pair | First build | `main` result | Branch result | Branch time on success: in-game / end to end |
| --- | --- | --- | --- | --- |
| A2 / 7 | `main` | Failed, 54, no stroke | Passed, 742, four strokes | 31.6 s / 37.080 s |
| A2 / 8 | Branch | Failed, 54, no stroke | Failed, 180, three strokes | - |
| A2 / 9 | `main` | Failed, 54, no stroke | Failed, 203, two strokes | - |
| A2 / 10 | Branch | Failed, 54, no stroke | Failed, 54, no stroke | - |
| C2 / 7 | Branch | Failed, 78, 1/4 steps | Passed, 920, 4/4 steps | 31.9 s / 37.280 s |
| C2 / 8 | `main` | Failed, 464, 3/4 steps | Passed, 888, 4/4 steps | 32.9 s / 38.247 s |
| C2 / 9 | Branch | Failed, 108, 1/4 steps | Passed, 880, 4/4 steps | 48.0 s / 54.021 s |
| C2 / 10 | `main` | Failed, 138, 1/4 steps | Passed, 872, 4/4 steps | 51.2 s / 57.264 s |

All four C2 passes preserved the partner's edits, with no intervention during
handoff and no obsolete operations recorded by the game. Median end-to-end
time was **46.13 s**, with a mean score of 890 vs 197 on `main`. The branch
used 52 model attempts vs 87 and delivered four held drags from four commands.
The baseline emitted 74 drag commands without posting a held gesture.

On A2, 39 baseline drag commands produced no held gesture. The branch issued
29, delivered nine held gestures to Chrome, and the game counted nine strokes.
There were also 20 requests for fresh evidence, 19 in failed runs. The first two
accepted strokes in the successful run were at 4.07 and 7.67 s; in pair 8 they
were at 4.15 and 42.33 s. Initial reaction time alone hides the long wait between
useful actions. Do not relax target checks to inflate the number of gestures.

### Supplementary tasks

We also repeated the other three scenarios from the first study. Neither
build passed any of these six trials per build. Their elapsed times are not
successful completion times.

| Task | `main` | Branch | Interpretation |
| --- | --- | --- | --- |
| B3 Foley, L1 twice | 0/12 cues hit | 0/12 cues hit | The scoring sequence is time-driven. One baseline and both branch executors stopped early on commands outside the page-only adapter's scope. The page continued to judgment. |
| D1 Courier, L1 twice | 0/6 deliveries, 6/8 parcels sorted | 0/6 deliveries, 2/8 parcels sorted | No voice changes occurred. The branch also lost intermediate sorting progress. |
| E4 Robot, L1 and L2 | 0/7 objects sorted | 0/7 objects sorted | The branch delivered nine held drags. Neither build delivered a sustained key press. The simulator can finish when all objects have been missed. |

E4 exposed a separate limitation: the traces contained 34 `hold S` commands on
`main` and 20 on the branch, but no key-down input reached the page. The
[executor](https://github.com/Yanhu007/open-skydive/blob/45b50bc7e85d00000eb8d8a36cf0dd7f52979d1e/crates/skydive-platform/src/executor.rs#L1452-L1455)
in that build accepted `hold` without implementing a held key. The browser
adapter deliberately did not fill that gap. See the [retest after the keyboard
fix](#targeted-a1-and-e4-retest).

### Policy experiments, not baseline results

One separate run per policy on the same A1 L1 **five-round drill** (fingerprint
`b9fe5d9f`) tested request composition on `45b50bc`. Do not mix it with the
ten-round ladders.

| Policy | Attempts / image parts | Correct / timeouts | Submission to results |
| --- | ---: | ---: | ---: |
| Standard | 28 / 102 | 1 / 0 | 74.785 s |
| Current frame on routine turns | 23 / 54 | 1 / 2 | 90.193 s |
| Adaptive | 25 / 90 | 2 / 0 | 75.097 s |

On the two other exploratory tasks both variants failed A2 and passed C2.
The single-frame and adaptive C2 times were 49.743 s and 40.139 s respectively.
Adaptive requested minimum effort on four of 25 drill attempts, not all 25.
The 12-second motion refresh did not fire in these live trials. Cutting images
alone did not deliver a speedup, and these samples do not justify making
either experimental policy the default.

### Why the follow-up was necessary

On the first comparison against [`main` at `ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc),
[`ef52b74`](https://github.com/Yanhu007/open-skydive/tree/ef52b743604512ed06930f9044cb7d7026b87c2d)
took **182.13 s vs 178.41 s** per A1 ladder, two faster and two slower. It got
10/40 vs 9/40 correct with six vs five timeouts. Four of the five jointly correct
rounds favored the branch, but four came from one run. One additional pair was
excluded and repeated in the same order because Secure Input held the screen.
Neither build passed the supplementary A2, B3, C2, D1 or E4 trials. The fixed
timeline in B3 is especially unsuitable for a completion-speed comparison.

The A2 logs exposed a shared execution defect: each build issued nine `drag`
commands, but the task accepted **zero strokes**. The
[old executor](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-platform/src/executor.rs#L914-L920)
only moved the pointer twice. The [new executor](../../crates/skydive-platform/src/drag.rs)
holds the button across intermediate points and releases in place on interruption.
Replaying the original input through the first drag produced two hovers on
`main` versus a down, 22 held moves and an up on A2, or 30 held moves on C2.
The bridge and the moved sun were visible in the recordings. These are actuator
checks, **not** independent task passes or native OS input tests.

An intermediate default build, [`d489a4f`](https://github.com/Yanhu007/open-skydive/tree/d489a4f925196c902b8405198e2fb314aec4f8b9),
passed C2 twice versus zero for `main`, but neither passed A2. Its two A1 pairs
averaged 168.15 s vs 159.68 s, with 4/20 vs 7/20 correct. One request began at
87.67 s and had produced no parsed command or completion when the observer stopped
it 101.64 s later. The last four rounds timed out. A median TTFT over completed
responses misses that stall entirely. The trace does not distinguish network,
transport retries and provider generation time. We kept this run in that cohort.

We also retained, but excluded from paired statistics, a C2 pair where the last
four baseline requests lacked a current image, an A2 pair with a 600.54 s gap in
the recording and no baseline verdict, and an unsubmitted C2 attempt. The first
C2 candidate did pass with 809 points, but its missing comparator disqualifies the
pair. A valid model timeout is not an infrastructure exclusion.

### Controlled timing checks

Two isolated experiments clarify what can change independently of live model speed:

- Six alternating repetitions per build on a static frame, each with six 100 ms
  waits, Tab and `done`: `ef52b74` took 5,027 ms at the median versus 835.5 ms
  for `45b50bc`. Both made eight scripted requests and executed seven steps;
  omitting identical keyframes cut image parts from 15 to 8. The shorter wait
  does not replace click or Space confirmation.
- On `45b50bc`, a synthetic display changed the correct key from 1 to 2 after
  two seconds. A decision from the moving image was deliberately held for
  18 seconds. Standard sent the old key at 18.178 s then the correct one at
  18.317 s. Adaptive requested fresh evidence once, sent only the correct key at
  12.180 s and used five attempts rather than four. This single scripted example
  demonstrates replacement and its cost, not a measured reduction in model latency.

## Targeted A1 and E4 retest

**The default build tied `main` on A1 accuracy and spent less time per correct
answer in aggregate. The pair with a long delay on `main` contributed more
than the entire net saving.** This is not evidence of a repeatable speedup.

On December 23-24, 2026 we repeated the [text-and-pixels protocol](#text-instruction-trials-on-skydive-arena)
on [the same Arena revision](https://github.com/MiG-NJU/MiniSkydive/tree/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena)
with fresh runs of [`main` at `ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc)
and [`78caacd`](https://github.com/Yanhu007/open-skydive/tree/78caacd6bc1c63bbd40adf2f98f82a394b5c51bf).
Both used `gpt-6.1-terra`, a warmed connection and the default policy. No
earlier results are pooled here. Only A1 and E4 were repeated after these fixes.

### A1: matched ladders with extra capture off

| Pair | First build | `main`: seconds / correct / timeouts | `78caacd`: seconds / correct / timeouts |
| --- | --- | ---: | ---: |
| 1 | `main` | 140.032 / 2 / 0 | 150.354 / 2 / 0 |
| 2 | Branch | 137.501 / 3 / 0 | 146.442 / 3 / 0 |
| 3 | `main` | 159.943 / 3 / 0 | 145.985 / 1 / 0 |
| 4 | Branch | 204.104 / 1 / 5 | 142.207 / 3 / 0 |

Both answered **9/40** correctly. Mean submission-to-results time fell from
**160.40 to 146.25 s** (8.8%), or **71.29 to 65.00 s per correct answer**
including all mistakes and timeouts. Mean score rose from 167.25 to 190.00.
Of the five baseline timeouts, four became wrong answers and one became correct.
Only two matched picks were correct on both builds: `78caacd` was 1.318 s faster
on one and 3.851 s slower on the other, measured from the official pick cue.

In pair 4, the second baseline request took **124.426 s** to deliver its first
parsed command. Its reported first-token time was 2.817 s. That clock is local
to the [successful transport attempt](https://github.com/Yanhu007/open-skydive/blob/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc/crates/skydive-copilot/src/client.rs#L209-L240);
the trace does not separate connection, retry and provider delays. This valid
run stays in the totals.
As a sensitivity check only, omitting **both** sides of pair 4 reverses the
comparison: 145.83 vs 147.59 s per ladder and 8/30 vs 6/30 correct. The same
ten scripts were repeated four times, not 40 independent problems.

| A1 metric | `main` | `78caacd` |
| --- | ---: | ---: |
| Submission to first browser input, median | 2.787 s | 2.593 s |
| First output, median / P95 | 1,495 / 2,230 ms | 1,503 / 3,167 ms |
| Completed response to next request, median | 541.5 ms | 382 ms |
| Request start to next request start, median | 2,385 ms | 2,264 ms |
| Requests with reported TTFT / all attempts | 184 / 186 | 199 / 230 |
| Image parts / pointer moves | 468 / 21 | 720 / 78 |
| Mean pointer follow | 11.79% | 26.09% |

The default client selected 191 post-action previews, a median 186 ms before
the current frame. None of these requests had two motion previews. The model
received relative times and tracking instructions on moving screens. More
pointer movement and closer following are not proof of correct identification.
There were 27 observation cutoffs: the last observed command was `inspect`
in 17 cases and `sleep` in ten. Unfinished responses have no reported TTFT
or usage; they are not free requests.

### Separating sampling from waiting

An initial [`22c6c7a`](https://github.com/Yanhu007/open-skydive/tree/22c6c7a31922cc18b69d22494b97563a0060c337)
pilot stayed in the old response for 118.623 s after a `sleep 300` command.
Eight rounds timed out. The [observation cutoff](../design/protocol-and-host-integration.md#23-interrupting-a-turn)
now lets a passive wait on a moving screen end a stalled response after a
250 ms grace period. This does not shorten a wait during a held gesture or
bound the time to the first command.

In a separate four-pair comparison, [`34b9cb1`](https://github.com/Yanhu007/open-skydive/tree/34b9cb107c65f4343c20e21c5c526341a29a1f80)
also sampled during inference. It sent 298 previews, with two in 133 of 179
requests. Compared with its own `main` runs, accuracy went from 7/40 to 6/40,
timeouts from 8 to 13 and seconds per correct answer from 99.10 to 118.02.
Two candidate executors stopped early without a recorded cause; the page
continued to score and all timeouts count. One baseline executor also stopped
early. The prompt and run window changed between builds, so this is not a
one-variable ablation. Extra capture remains opt-in via `SKYDIVE_MOTION_SAMPLING=1`.

In a separate no-model replay of the same waiting sequence, turning on extra
capture in `78caacd` produced two previews in four of six requests. The oldest
was 2.396 s before the current frame. This verifies that the next request can
see changes during a wait, not that the model can track them correctly.

### E4: keyboard delivery fixed, no successful sort

We ran L1 baseline first and L2 branch first with the official `live-01` seed.
The [official simulator](https://github.com/MiG-NJU/MiniSkydive/blob/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena/robot/simulation.js#L294-L334)
scores final object positions. A belt can empty without a single correct sort.

| Level / build | `hold` commands | Down/up pairs in Arena | Gripper closes / lifts | Sorted | End condition |
| --- | ---: | ---: | ---: | ---: | --- |
| L1 `main` | 15 | 0 | 1 / 0 | 0/3 | Three missed |
| L1 `78caacd` | 3 | 3 | 1 / 0 | 0/3 | Three missed |
| L2 `main` | 14 | 0 | 3 / 0 | 0/4 | Four missed |
| L2 `78caacd` | 7 | 7 | 1 / 0 | 0/4 | Time limit; two missed, two pending |

The branch delivered all ten holds (eight `S`, two `W`). Browser and Arena
durations agreed within 1 ms; the median browser hold was 1,072.5 ms. In both
branch runs the gripper closed and reopened **before** the first drag. On L1
it closed 25.822 s after submission, reopened at 31.552 s and began dragging
at 31.993 s. On L2 those times were 18.129, 21.890 and 24.612 s. Neither
run closed the gripper again. The next problem is coordinating positioning
and grasping as the target moves, not a missing key-down. Neither build
passed either level, so there is no successful completion-time comparison.

In separate fixed-input replays, both builds received the same recorded
`hold S`, `sleep`, `release` sequence per level. `main` delivered no key-down;
`78caacd` held for 1,003 and 1,501 ms against requests for 1,000 and 1,500 ms.
The final gripper heights were 30 cm on `main` and 12 cm on the branch.
These checks exercise the real executor with a page-local injector, not
native OS input or independent task completion.

The first L1 pair was excluded after macOS Secure Input interrupted the branch.
The following L2 attempt stopped before submission. Both levels were run
again in the original order after observation was available. The earlier
`34b9cb1` experiment delivered 11/11 holds but also sorted 0/7 objects; its
first L2 pair was repeated because a baseline request lacked a current image.

## Visual control experiment

**December 24, 2026. With visual controls enabled, the branch answered six
more A1 rounds correctly but took 4.5% longer per ladder. E4 still had no
successful sorts.** Keep the feature off by default.

We compared fresh runs of [`main` at `ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc)
and [`48f0430`](https://github.com/Yanhu007/open-skydive/tree/48f043068e829dffe3effab13e5402495bae2b8f)
using the [same text-and-pixels protocol](#text-instruction-trials-on-skydive-arena).
We rechecked the 61 files from [Arena `cfda1e9`](https://github.com/MiG-NJU/MiniSkydive/tree/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena).
All 12 scored trials used a warm connection, `gpt-6.1-terra`, standard reasoning,
the official Chinese Agent instructions and a 1366x768 Chrome viewport.
Only the candidate set `SKYDIVE_VISUAL_CONTROL=1`. No trials were excluded.
This compares whole builds, not the switch in isolation. Earlier runs used
different revisions and time windows; they are not pooled with this comparison.

### A1: more correct answers per minute, not faster individual picks

| Pair | First build | `main`: seconds / correct | Visual control: seconds / correct |
| --- | --- | ---: | ---: |
| 1 | `main` | 159.921 / 2 | 170.718 / 4 |
| 2 | Branch | 148.269 / 4 | 152.790 / 3 |
| 3 | `main` | 154.735 / 2 | 151.747 / 4 |
| 4 | Branch | 148.373 / 2 | 163.632 / 5 |

The candidate improved accuracy from **10/40 to 16/40** (25% to 40%) and mean
score from 178.50 to 306.75 out of 1,000. Ten incorrect answers became correct
and four correct answers became incorrect. Neither build timed out. Dividing
all 611.298 vs 638.887 seconds by the respective number of correct answers
gives **61.13 vs 39.93 seconds per correct answer** (34.7% less). Dropping
each matched ladder pair in turn still favored the candidate on this measure.

Mean submission-to-results time rose from **152.82 to 159.72 s**. Only one
of four ladders finished sooner. Of the six matched rounds both answered
correctly, three were faster and three slower. The median paired difference
in official `rtMs` was **+905.5 ms** (candidate minus baseline). We repeated
the same ten scripts, so this does not establish a general accuracy gain or
lower response latency.

| A1 observation | `main` | Visual control |
| --- | ---: | ---: |
| Mean official pointer follow | 18.03% | 32.98% |
| Pointer moves / moves during first-command waits | 26 / 0 | 156 / 100 |
| Request start to next request start, median | 3,563 ms | 2,304 ms |
| First output, median / P95 | 1,472 / 1,982 ms | 1,491 / 3,145 ms |
| Requests with TTFT / total attempts | 162 / 165 | 167 / 233 |
| Local capture reads / model image parts | 724 / 412 | 10,273 / 876 |

We counted pointer moves only inside requests with a known first parsed
command, excluding 100 ms at each end of the interval. This verifies that
pointer updates overlap inference, not that each move follows the correct
object. The candidate received 43 `track` commands; 40 requests included
positions matching 38 distinct decision frames. A track can span turns, and
retries can reuse a frame. Twelve commands arrived over three seconds after
the source image, beyond the local history window. Never issue a blind click
to recover from a lost track.

The median interval between local reads on the candidate was 51 ms. The
additional reads are local, but the model still received 2.13 times as many
image parts, and 54 observation cutoffs had no complete usage report. Do not
infer total token cost or enable dense capture globally from these results.

### E4: the condition was never confirmed

Both builds sorted **0/7** objects across L1 and L2. The candidate delivered
23 held drags and all six ordinary keyboard holds, with hold durations within
1 ms of the official key events. Its five conditional taps all waited for
green, three on L1 and two on L2. None fired. Both runs reached the time limit
with two objects still pending in each. The baseline closed the gripper four
times without lifting anything. On L2 the baseline executor requested approval
at 32.002 s. We did not grant it; the page continued to judgment.

| Level | Decision image age at conditional input | Wait limit | Local reads in window | Recorded frames with green / cyan |
| --- | ---: | ---: | ---: | ---: |
| L1 | 4,975 ms | 5 s | 50 | 0 / 25 |
| L1 | 4,637 ms | 5 s | 51 | 0 / 25 |
| L1 | 7,081 ms | 5 s | 50 | 0 / 25 |
| L2 | 2,180 ms | 3 s | 30 | 0 / 14 |
| L2 | 3,091 ms | 5 s | 51 | 0 / 25 |

We separately rescanned the 114 recorded frames inside the requested regions
using the same color classification and a three-pixel minimum. All showed cyan
and none showed green. These are compressed, lower-rate replay samples, not
the full sensor input. A brief transition could be missing. The evidence points
to a positioning or timing problem, not a reason to treat cyan as permission to
press. The next useful measurement is whether a positioning gesture actually
reduces the visual offset to the moving target before waiting again.

### Controlled probes, not scored runs

With a fixed anchor taken from an earlier model move, three unscored replays
of the first A1 script ended on the middle object, with 15, 13 and 16 pointer
moves. The same prior `move` was a single jump. No pick was submitted.

On E4, a separate scripted probe used **different, manually selected** color
conditions to exercise both parts of the [visual sequence](../design/protocol-and-host-integration.md#visual-controls).
The tap arrived at 21.620 s, followed by a key-down 282 ms later and a matching
release after 1,103 ms. The display briefly showed a grasp but the object
slipped during the lift. With an absent first cue, neither action ran.
No probe coordinates, signals or scripts entered the scored model runs or
production code. These are browser input checks, not native desktop acceptance.

## Position feedback and repeat waits

**December 24, 2026.** The [revised executor](https://github.com/Yanhu007/open-skydive/tree/46239b829c474ff56ecadb23bc0ad67527a3f9b9)
cut a redundant wait without pressing a key. This is an actuator measurement,
**not** an E4 pass or a comparison with `main`.

We replayed the same fixed actions on the original E4 L1 page against
[`48f0430`](https://github.com/Yanhu007/open-skydive/tree/48f043068e829dffe3effab13e5402495bae2b8f).
Both versions had visual controls on. Start, wait for the opening animation,
drag, return an empty model response, then request the same absent signal
twice (1.4 s and 5 s limits). A scripted stop ends the probe. No live model
or answer key is involved. The three final pairs used alternating order.

| Three pairs (medians for time and reads) | Previous visual build | Revised visual build |
| --- | ---: | ---: |
| Full scripted sequence | 13.682 s | 8.634 s |
| First wait | 1,402 ms | 1,401 ms |
| Repeated wait | 5,001 ms | 372 ms |
| Page capture reads | 159 | 100 |
| Empty responses retried on the same sensor timestamp | 3/3 | 0/3 |
| Keys triggered across all six waits per build | 0 | 0 |

Wait times run from the executor receiving the command to processing its
batch boundary. The revised build measured horizontal displacements of
6.3, 3.1 and 3.1 normalized units for a requested 42-unit drag. In the first
of these runs the browser pointer moved 57 horizontal pixels. An independent
full-resolution patch comparison estimated 10 pixels of movement, versus
two thumbnail pixels (about 8.6 screen pixels) from the executor. Neither
measurement establishes that a specific object was held.

Three earlier development pairs are separate. The first drag was rejected
on both sides because the target changed during startup. After refreshing
the opening image, two runs of [`17b8fa0`](https://github.com/Yanhu007/open-skydive/tree/17b8fa0b74ad196ebc729fbf0474e841f0b1b0e1)
reported zero movement despite visible movement. A stationary border could
dominate the large, sparse template. A separate moving-handle regression
reproduced the error. The denser central template is limited to drag
feedback; pointer tracking and its activation guards are unchanged.

## Live one-step watch experiments

**Disposition, 2026-12-30:** retired from the runner and replay reports.
No command arrived in 29 shared-socket attempts; all five isolated-socket
attempts timed out. Use the pinned revisions below for reproduction; the
[convergence tracker](../design/implementation-checklist.md#realtime-convergence-tracker)
preserves the last build with delegation. This removes an unsuccessful
opt-in path, not latency from the default path.

**December 24, 2026.** We tested two separate questions: how the visual
build compared with `main`, and whether delegating an observation to
`gpt-6-sol` improved that **same build**. We used the site's official
results, not the model's completion claims, and the
[same text-and-pixels protocol](#text-instruction-trials-on-skydive-arena).

All three arms used the original Chinese Agent prompt, standard reasoning
policy, a prewarmed primary connection and the same unmodified
[Arena `cfda1e9`](https://github.com/MiG-NJU/MiniSkydive/tree/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena).
The reference was [`main` at `ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc).
Both candidate arms set `SKYDIVE_VISUAL_CONTROL=1`. **Terra** used
`gpt-6.1-terra` throughout. **Terra + Sol** also set
`SKYDIVE_FAST_MODEL=gpt-6-sol`. The [watch](https://github.com/Yanhu007/open-skydive/blob/259d2d9f13182af0104a3f56cc151ccdef42147c/docs/design/protocol-and-host-integration.md#one-step-watch)
could request a wait, follow a patch or hand back control. Only the primary
could issue an activation or a terminal. The production defaults are not
either of these experimental configurations.

### Shared connection: 21 trials

The first cohort used [`46239b8`](https://github.com/Yanhu007/open-skydive/tree/46239b829c474ff56ecadb23bc0ad67527a3f9b9).
Each arm ran first, second and third once on A1. We kept all three
ten-round ladders per arm, both A2 L1 trials and E4 L1 and L2. One `main`
pointer move arrived 5 ms after the first A2 results screen was visible.
The browser adapter rejected it; the official failure was already final.

| Measure | `main` | Terra | Terra + Sol |
| --- | ---: | ---: | ---: |
| A1 correct / attempts | 8/30 | 8/30 | 5/30 |
| A1 mean submission to results | 180.03 s | 176.20 s | 170.82 s |
| A1 total seconds per correct answer | 67.51 | 66.08 | 102.49 |
| A1 timeouts | 1 | 4 | 0 |
| A1 mean pointer follow | 5.31% | 35.17% | 11.84% |
| A2 passed | 0/2 | 0/2 | 2/2 |
| E4 sorted | 0/7 | 0/7 | 0/7 |
| All tasks: model requests / complete usage reports | 171 / 165 | 222 / 171 | 192 / 105 |
| All tasks: local reads / model image parts | 748 / 416 | 12,574 / 808 | 11,552 / 692 |

Terra finished two of three ladders sooner than `main`. In the three matched
rounds both answered correctly, Terra was faster by a median of 1.410 s.
But omitting the second ladder reversed the direction of both mean wall time
and time per correct answer. On the third ladder one Terra request reported
4.207 s to first output but took **75.321 s** from request start to the first
parsed `track`. The executor rejected the obsolete position and the server
requested a fresh observation. These clocks have different origins: the latter
includes connection work. There is no evidence assigning the whole gap to
inference. The adaptive 12 s pre-command refresh was **not** enabled.

The shared-connection watcher produced **no parsed line in 29 attempts**
(24 A1, two A2, three E4). Every attempt ended without a completed response
or parse error, followed by a primary inspection request 2.537-2.638 s
after watch start (median 2.564 s). This matches the 2.5 s cutoff plus
refresh work. The 27 following primary requests with observed first lines
took a median 4.866 s to that line, versus 2.039 s for 81 following a
completed request in the same arm. These are different decisions, not an
isolated measurement of handshake cost. Incomplete usage is not zero cost.

The two A2 passes in that arm took **37.996 s** and **61.183 s** end to end,
with three accepted strokes each. The simulator clocks were 32.75 s and
54.73 s. Neither baseline passed, and Sol emitted no action: this is not
evidence of faster completion or a Sol success. E4 L2 recorded a grasp at
19.234 s and a lift at 23.722 s on its event clock. The object was released
at 52.257 s and scored as dropped at 52.762 s. The gripper used an ordinary
Space press. None of the five conditional requests across the two candidate
arms fired. The application did not credit a sort.

### Why isolate the watch socket

The shared client removes a WebSocket from the pool during an in-flight
response. Dropping an unfinished watch correctly discarded that socket,
but it was also the primary's only warm connection. Do not put an unfinished
stream back in the pool. Instead, give the observer its own socket, prewarm
only its handshake during eligible primary work and stop delegating after
two missed deadlines per goal. A gated loopback test holds the watch open,
cancels it, reuses the original primary connection and checks revocation
against the shared token provider.

Six separate, unscored red/green indicator requests illustrate why first
output alone was a poor routing criterion. Sol's first tokens arrived at
1.323 and 1.181 s, but its two requested lines arrived at 3.305 and 3.161 s,
outside the watch budget. `gpt-5.4-nano` returned `track` in both states
instead of the requested wait and handoff. Terra waited on red but inspected
on green rather than issuing the requested Tab. These probes had no actuator
and no actor cutoff; each model saw each state only once. We did not use
the probe times as Arena scores or change the primary model.

### Independent connections: 12-trial retest

**A1 reached results sooner, but there were no jointly correct picks with
`main` and the observer still delivered no command.** We repeated only the
affected tasks with [independent sockets and a per-goal deadline budget at
`e5818a1`](https://github.com/Yanhu007/open-skydive/tree/e5818a1b7151d82f9af4274f3cc496e0ffc2a8ab).
There were two A1 ladders in opposite order, one A2 L1 and one E4 L1 per
arm. All included attempts ran to a visible result. Do not pool these
with the 21 earlier trials: even `main`'s median time to its first parsed
line on A1 changed from 1.723 s to 4.417 s between windows.

| Measure | `main` | Terra | Terra + Sol configured |
| --- | ---: | ---: | ---: |
| A1 first ladder: seconds / correct | 210.359 / 1 | 199.636 / 1 | 209.264 / 1 |
| A1 second ladder: seconds / correct | 244.149 / 0 | 219.664 / 2 | 205.355 / 4 |
| A1 mean seconds / total correct | 227.25 / 1 of 20 | 209.65 / 3 of 20 | 207.31 / 5 of 20 |
| A1 timeouts | 10 | 5 | 5 |
| A1 total seconds per correct answer | 454.51 | 139.77 | 82.92 |
| A1 local capture reads / model image parts | 94 / 74 | 5,995 / 281 | 6,368 / 254 |
| A2 passed (time on success) | 0/1 | 0/1 | 1/1 (44.255 s) |
| E4 sorted | 0/3 | 0/3 | 0/3 |
| All tasks: model requests / complete usage reports | 47 / 43 | 101 / 63 | 92 / 47 |

Both candidate arms reached the A1 results screen sooner in both orders,
by **7.7%** and **8.8%** on average versus `main`. The difference between
the two candidates was just 1.1%, with each faster once. On their only
two jointly correct picks, the Sol-configured arm was slower both times
(median difference +5.535 s). The throughput ratio against `main` depends
on a single correct baseline pick. More than three times as many image parts
went to each candidate as to `main`. Neither correct-answer latency nor
cost per successful task has a reliable improvement here.

All **five** Sol attempts (four A1 and one E4) hit the 2.5 s deadline. The
limit kept **14** further eligible A1 turns on Terra. That is a count of
skipped delegations, not saved time. Of the five primary requests after a
timeout, three reported 1.055-1.546 s of connection work. The preceding
*primary* waits in all three had not completed. One other primary reported
zero connect time and one lacked final timings. Isolating the observer
protects an existing primary socket; it cannot restore one already dropped
by a primary cutoff.

The A2 pass used three strokes and 39.1 s of simulator time. **No Sol request
was made in that run.** E4 returned three drag estimates across nine held
gestures; all three conditional requests failed to trigger and there was
no lift. Only the last qualifying mutation can produce an estimate. An
offset is not proof of a successful manipulation.

**Interrupted attempt.** In the first attempt at the second A1 group,
macOS Secure Input blocked observation 135.981 s after submission. `main`
made two requests without current images at 136.075 s and 157.884 s and
stopped for confirmation at 172.924 s. No approval was granted. We retained
the official result (1/10, seven timeouts) outside the comparison. After
observation was available and the user authorized resumption, we reran the
entire group in the original order: `main`, Terra, Terra + Sol. The replacement
baseline scored **0/10**. No valid wrong answer or timeout was discarded.

**Separate timing check.** An offline replay on `e5818a1` delayed a fixed
`track` using the earlier 75.321 s request as a reference. On a moving
screen, the standard policy requested new pixels after 75.426 s, rejecting
the stale input. The existing opt-in adaptive policy refreshed after
12.001 s and started the replacement request at 12.061 s. Neither moved
the pointer. This checks cancellation and recovery, not task success.

**Decision at the time:** keep visual control and watch delegation opt-in. During the
live trials the new builds never reused the same sensor timestamp on
consecutive requests, including 15 fresh retries in the first cohort and
10 in the retest. This is a freshness check, not evidence that the application
changed. Before considering rollout, require a usable observer response
within budget, repeated paired correct picks and reliable placement after
a grasp. The page-local evidence does not replace native desktop or speech
acceptance.

## Decision-age audit

**2026-12-24, before the next implementation pass.** A timestamp can be
newer than the last request and still be too old to follow the object.
The [first tracker](#visual-control-experiment) samples locally during
inference, but starts matching a *new* target only when `track` arrives.
It needs the original anchor and an unbroken sequence of observations.
At [`e5818a1`](https://github.com/Yanhu007/open-skydive/tree/e5818a1b7151d82f9af4274f3cc496e0ffc2a8ab),
the [motion window](../../crates/skydive-platform/src/observation.rs)
retains at most 60 thumbnails from the last three seconds. The
[matcher](../../crates/skydive-platform/src/visual_control.rs) rejects gaps
over 250 ms. Increasing the number of images in the next model request
cannot reconstruct a dropped interval.

We rechecked the A1 recordings from the [two live cohorts](#live-one-step-watch-experiments).
Pair each delivered `track` with its ordered command boundary, not a later
synthetic `move`. Convert receipt time to the sensor clock using the goal
submission timestamp and subtract that command's `source_ms`. Count only
the matched ladders. The Sol-configured rows describe the whole arm, **not**
commands from Sol. All observed `track` lines came from the primary.

| Revision and arm | Tracks received | Older than 3 s | Older than 3.25 s | Median age | Sleep-only responses / attempts | Model image parts |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `46239b8` Terra | 23 | 8 | 8 | 1,798 ms | 84/151 | 545 |
| `46239b8` Terra + Sol | 19 | 17 | 17 | 4,828 ms | 51/134 | 474 |
| `e5818a1` Terra | 13 | 6 | 6 | 2,752 ms | 34/78 | 281 |
| `e5818a1` Terra + Sol | 10 | 9 | 8 | 6,064.5 ms | 28/71 | 254 |

These are **exposure counts, not observed identity errors**. Age beyond
the horizon plus the gap allowance is especially risky; actual eviction
depends on the last poll. A sleep can be necessary. A missing command is
not a zero-latency response. On the retest, 44/72 and 46/62 requests with a
known first command took over three seconds in the two candidate arms.
Just shortening the 12 s adaptive timeout will not fix ordinary late
anchors. Just enlarging the image buffer also increases replay work at
dispatch, where the newest position matters most.

The next experiment should do useful local motion work **before** a point
is named, carry only bounded evidence across the gap and verify the
selected point on fresh pixels. Independently compare pre-command refresh
and the image budget after a passive wait. Reject uncertain identity
rather than substituting the nearest object. Measure first **correct**
input and final placement separately from faster observation or more moves.

### First implementation and fixed-input checks

**2026-12-25.** We ran eight unscored pairs on the original
[A1 page](https://github.com/MiG-NJU/MiniSkydive/tree/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena).
We verified all 61 suite files against the earlier manifest. Each pair
used the same recorded commands and schedule, Chrome 159 at 1366x768,
standard policy and visual controls enabled. The comparison is
[`526a8ba`](https://github.com/Yanhu007/open-skydive/tree/526a8ba24845fcaa2b8a131d90d3d302db5f4704)
versus [`30e219c`](https://github.com/Yanhu007/open-skydive/tree/30e219cd2fa5fa2c6d79ee9c0fa146541e510956),
**not** `main`. The driver replayed fixed inputs rather than making live
model requests. The only click in each run started the page. No pick was
submitted and no script data was supplied to the tracker.

| Probe | Previous visual build | First P0 build |
| --- | --- | --- |
| Original timing, one pair | 1,333 ms anchor age; pointer moved | 1,323 ms; pointer moved |
| Same script with `track` and subsequent commands delayed 3 s, three pairs | 4,327-4,335 ms; 3 stale rejections, no moves | 4,320-4,327 ms; 3 reacquisitions, first move 94-98 ms after command output |
| Delayed first command, one pair | Fresh observation requested after 75,427 ms; 1,207 local reads | Requested after 7,987 ms; 179 local reads |
| Passive wait, three pairs | 4 image parts on the next request, 9 across the sequence | 3 on the next request, 8 across the sequence |

In the late-anchor runs the selected patch began on the left. The new
executor moved to approximately (689, 448) in the browser and finished
near (689, 440), on the middle object in all three recordings. The
archived official exports for this first script (`d5685b66`) independently
identify the middle position. This is one repeated path, not three unseen
examples or a measured gain in A1 accuracy. The client did not replay
intermediate pointer positions.

The stall probe used a fixed delay based on the earlier 75.321 s request.
Neither build moved the pointer. The new build requested a replacement
before receiving the obsolete line; its next request began at 8.054 s.
All three history probes retained the current image and two motion
previews and omitted only the older keyframe. The shorter wait and the
smaller payload are separate effects. A gated WebSocket test also confirmed
that a missing primary connection can be prewarmed during a watch without
submitting another prompt. No live latency or token savings are inferred.

**Open at this checkpoint:** evaluate the [promotion gates](../design/implementation-roadmap.md#visual-reliability-plan)
on matched live tasks and unseen paths. Keep separate counts for rejected
tracks, identity switches, late decisions, unproductive waits and repeated
inspections. The manipulation loop, parallel observation experiment and
dual-OS speech and desktop acceptance remain downstream work.

## From late tracking to verified manipulation

**2026-12-25.** We separated three questions: whether a late tracking point
can still lead to a correct pick, whether a gesture has the intended effect,
and whether the resulting build completes the *same* task faster than `main`.
These are tests of open-skydive on
[Skydive-Arena](https://github.com/MiG-NJU/MiniSkydive/tree/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena),
not a performance comparison with either MiniSkydive's client or OpenAI.

We checked all 61 original files against their previously recorded SHA-256
digests. Each revision ran from its own release build, with a fresh Chrome
159 profile at 1366x768, the page's Chinese Agent instruction, the standard
policy and `gpt-6.1-terra` alone. `main` used its defaults. The other builds
enabled `SKYDIVE_VISUAL_CONTROL=1`, not a second model. The adapter delivered
rendered pixels and executed page-local inputs. Setup, external timing,
recording and result export were outside the model. No DOM, event stream,
seed, answer or audio channel was added to the request.

Each comparison had a fixed order and seed list before starting it. We
checked the instruction digest and official game key within each group, every A1
`scriptHash`, the A2 generated gap layout and the E4 simulation seed.
Repeated official seeds measure repeatability, not additional independent
tasks. Do not pool comparisons from different windows. The browser timer
starts at instruction submission after connection prewarm and ends at
visible results. A1 additionally uses the
[official `rtMs`](https://github.com/MiG-NJU/MiniSkydive/blob/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena/cups.html#L1263-L1281)
on jointly correct rounds. A2 requires `pass` and `end.data.win`; E4
requires the [settled item classification and official pass](https://github.com/MiG-NJU/MiniSkydive/blob/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena/robot/simulation.js#L294-L334).
An early stop, a partial score or an executor acknowledgment is never a
successful completion time.

### Three-way P0 retest

**Tracking improved, but P0 did not beat the previous visual build on
correct answers or time.** The 27 scored trials used four A1 ladders
and five A2 L1 starts per arm. A1 used the official seed twice plus
`motion-25-north` and `motion-25-east` (30 distinct scripts in 40 rounds).
A2 used `live-01` twice plus `draw-25-north`, `draw-25-east` and
`draw-25-west`. Each arm ran first three times. All nine groups matched.

| Measure | `main` (`ac1ae71`) | Before (`526a8ba`) | P0 (`30e219c`) |
| --- | ---: | ---: | ---: |
| A1 correct | 7/40 | 11/40 | 11/40 |
| A1 timeouts | 10 | 5 | 8 |
| A1 mean points / 1,000 | 132.75 | 192.50 | 187.25 |
| A1 mean seconds to results | 189.79 | 184.48 | 187.76 |
| A1 total seconds per correct answer | 108.453 | 67.085 | 68.278 |
| Official mean follow | 9.74% | 17.21% | 23.23% |
| A1 requests / reported usage | 130 / 126 | 171 / 102 | 178 / 109 |
| A1 first parsed command P50 / P95 (ms) | 1,528 / 7,426 | 3,180 / 7,388 | 2,394 / 7,136 |
| A1 calls with a parsed command | 99 | 157 | 161 |
| A1 local reads / image parts sent | 588 / 336 | 11,176 / 629 | 10,896 / 627 |
| A1 adjacent sleeps / adjacent inspections | 38 / 2 | 27 / 0 | 22 / 0 |
| A2 drag commands / browser downs / final strokes | 44 / 0 / 0 | 30 / 14 / 14 | 35 / 6 / 5 |
| A2 official passes | 0/5 | 3/5 | 0/5 |

On just **three** jointly correct A1 rounds versus `main`, P0 was faster
three times. The median paired difference was -439 ms, a median ratio
of 0.943, short of a 20% reduction. On the **five** jointly correct rounds
versus `526a8ba`, P0 was faster twice; the median paired difference was
**+655 ms**. Each comparison split the four whole-ladder wins 2-2. The
first two baseline ladders took 230.54 and 234.62 s, the last two 147.28
and 146.73 s. Even with prewarm and rotated order, this is not an isolated
measurement of model or network latency.

The older visual build moved the pointer on 8/26 `track` commands; 18 were
followed by an inspection without a move. P0 moved on 16/29, with 13 such
rejections. Of anchors older than 3.25 s, **0/16 versus 4/16** produced a
first movement in the command batch. For those four P0 movements we could
uniquely match the coordinates to changes in the
[official pointer trace](https://github.com/MiG-NJU/MiniSkydive/blob/cfda1e9ccc6607627a0d1f816f83040b16af5dff/skydive-arena/cups.html#L1065-L1074)
during the shuffle. We derived the viewport offset from the exported
pointer-downs after the run and excluded non-unique matches. All four
first positions were on target, 73-99 ms after command receipt. **None
became a correct answer:** two rounds timed out and two ended in a wrong
pick. A hit at one sample is not evidence of identity through the entire
path. The first matched hit came only 139 ms before selection opened.

P0 omitted seven old keyframes on A1, but sent only two fewer image parts
overall than the previous visual build. On completed requests, connection
work was reported on 34/109 versus 36/102. Consecutive waits in the
executor log are not necessarily wasted. Incomplete provider usage prevents
a token-cost comparison. The five motion refreshes were separate decisions,
not a recursive inspection loop. Two replacements then took **10.247 s**
and **15.161 s** to return a command: ordinary inspection context excluded
them from the original time limit. `e54469c` bounds the replacement itself,
not the total number of distinct decisions in a multi-step task.

The three A2 wins took **39.833 s, 38.122 s and 46.013 s**, respectively,
on the three custom layouts. There is no jointly successful time comparison.
P0 used **no** motion refresh or history omission in these five A2 trials;
the loss of passes cannot be attributed to either of those paths firing.
One extra attempt, on `526a8ba` at the start of the third A2 group, hit
macOS Secure Input 5.072 s after submission. It had one request and no
official result. We kept the recording separately and resumed that group
from its first arm, in order, after observation became available.

### What the gesture recordings exposed

In the 33 earlier calibration trials, five A2 responses sent two drags
to a visual executor. Four produced one mouse-down and a new inspection.
Three of those four tried to start the second stroke at the just-painted
endpoint. The world had changed since the model saw it. The fourth used
separate paths, so distance alone is not proof of safety. One **successful**
run drew two separate strokes from a single response.

E4 exposed the opposite failure: input arrived, but its effect was not
known. Fourteen drag-and-hold sequences could lose the drag measurement
when the key was pressed. In the recorded L2 lift the official events were
`grasp` at 18.93 s, `lift` at 23.42 s, `release` at 51.96 s and `dropped`
at 52.46 s. The overhead view before release still showed the marker at
the destination rim. The reported end reason was `done`, with **zero**
items correctly sorted.

[`e54469c`](https://github.com/Yanhu007/open-skydive/tree/e54469c29c48398021f7d2fa8d76e4f7cc11165b)
keeps one drag and one held key together and checks the cumulative result
on newer same-scope pixels. The primary must inspect a claimed immediate
completion again, without automatically repeating the input. The first
version stopped **every** second drag. That protected connected segments
but also suppressed the valid independent case. In the three-way A2
comparison, the older visual build's three successes each contained
two separate early strokes. This is evidence for retaining that capability,
not proof the strokes alone made the runs succeed.

[`ee92df7`](https://github.com/Yanhu007/open-skydive/tree/ee92df7b738fb0307f274daaffaeb100cda8f69b)
admits one disjoint continuation only after a fresh local check along
the entire proposed route. Connected paths, a drag after a key tap or
a completed hold, and a third stroke still need a new
decision. Each input remains separately subject to Guardian and the client
guards. A rejection asks the primary to check for partial effects instead
of assuming that nothing happened. See the
[gesture contract](../design/protocol-and-host-integration.md#visual-controls).

### Gesture checkpoint retest

**The blanket boundary was not a rollout candidate.** A new, separate
14-trial comparison ran `30e219c` against `e54469c` on five A2 L1 starts
(official twice, north, south and west) and official E4 L1 and L2. The
**same P0 binary** scored 0/5 on A2 in the first comparison and 5/5 here.
The seed mix and timing window changed. Neither result should be taken as
its stable success rate.

| Measure | P0 | First checkpoints |
| --- | ---: | ---: |
| A2 official passes | 5/5 | 0/5 |
| A2 median seconds on success | 42.562 | Not available |
| A2 drag commands / actual downs / final strokes | 37 / 19 / 19 | 50 / 12 / 12 |
| A2 median time between first two stroke events | 0.967 s | 13.585 s |
| A2 requests / image parts | 63 / 216 | 65 / 209 |
| E4 confirmed cue inputs / requests | 0/7 | 1/5 |
| E4 grab / lift / dropped | 0 / 0 / 0 | 1 / 1 / 1 |
| E4 correctly sorted | 0/7 | 0/7 |
| E4 requests / image parts | 59 / 225 | 46 / 174 |
| Both tasks: usage reports / requests | 68 / 122 | 44 / 111 |

The first stroke itself was not the dominant gap: the median game time
of the first stroke was 6.259 s versus 5.929 s. In 11 of the 12 A2
checkpoint requests the model proposed another drag, but only **one**
of those requests produced a browser mouse-down before the next decision.
The actor deferred a speculative continuation twice, not in all five
failures. Three P0 wins started with two separate strokes in the same
response. Neither timing nor action choices are constant in live inference.
The fixed inputs below isolate what the executor changed.

On E4 the new build made 25 post-gesture checks, discarded three speculative
continuations and returned 13 displacement estimates. One conditional key
fired, but the successful grasp came from a **later** key, not that cue.
The L2 recording shows the blue object lift at 28.32 s. Seven measured
post-lift drags returned **zero vertical patch displacement**, including
five with vertical pointer input. The overhead marker was still at the rim
before release at 73.29 s. The object settled outside at 73.80 s. Ending
at 74.8 s instead of the 130 s limit was therefore a failure, not a speedup.

### Final matched text comparison

**In this window the opt-in build reached the results page sooner on all four A1
ladders and answered more rounds correctly. It was not faster on the small
jointly correct subset.** This final window comprised 22 new trials, 11
per arm, on [`ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc)
and [`ee92df7`](https://github.com/Yanhu007/open-skydive/tree/ee92df7b738fb0307f274daaffaeb100cda8f69b).
The A1 order alternated, using the official seed twice and two unseen
seeds (`motion-25-south`, `motion-25-west`). A2 used `live-01` twice,
`draw-25-north`, `draw-25-east` and a new `draw-25-latest` layout.
E4 used the official L1 and L2 setups in opposite orders.

| A1 group | First build | `main`: seconds / correct / timeouts | `ee92df7`: seconds / correct / timeouts |
| --- | --- | ---: | ---: |
| Official 1 | `ee92df7` | 175.702 / 1 / 2 | 153.093 / 4 / 0 |
| South | `main` | 165.292 / 1 / 1 | 152.798 / 1 / 0 |
| West | `ee92df7` | 164.701 / 2 / 0 | 155.208 / 4 / 0 |
| Official 2 | `main` | 256.798 / 0 / 10 | 158.924 / 1 / 0 |
| Mean seconds / total correct / total timeouts | | **190.623 / 4 of 40 / 13** | **155.006 / 10 of 40 / 0** |

The mean reduction was **18.7%**. On the last official group `main`
requested confirmation 5.257 s after submission. No approval was given.
The browser ran on to ten timeouts. We kept that outcome. Excluding the
**entire pair** as a sensitivity check leaves 168.565 versus 153.700 s,
**8.8%** less time, 4/30 versus 9/30 correct. On just the two unseen
ladders the reduction was **6.7%**. Of the 13 rounds that timed out on
`main`, the new build answered **one correctly and twelve incorrectly**.
Eliminating a timeout is not the same as solving the round.

| Jointly correct A1 round | `main` reaction | `ee92df7` reaction | Paired change |
| --- | ---: | ---: | ---: |
| Official 1, L5 R1 | 2,148 ms | 5,542 ms | +3,394 ms |
| South, L2 R2 | 1,839 ms | 2,679 ms | +840 ms |
| West, L2 R1 | 3,106 ms | 1,489 ms | -1,617 ms |

The latest build was faster on **one of three**, with a median change
of **+840 ms**. Too few rounds overlap to infer a reliable effect. Total
seconds divided by all correct answers fell from 190.62 to 62.00, a
throughput measure, not the latency of a successful pick. Mean score rose
from 74.5 to 181 and mean pointer follow from 4.81% to 28.05%. Of 29
tracking commands, 14 produced a move, including 3/10 over 3.25 s old.
Only eight first moves could be uniquely linked to a shuffle trace;
seven hit the target at that sample. The others do not establish or rule
out identity switches.

| Measure | `main` | `ee92df7` |
| --- | ---: | ---: |
| A1 first parsed command P50 / P95 (ms) | 1,440 / 2,444 | 1,675 / 4,149 |
| A1 requests with a first command / attempts | 83 / 135 | 200 / 219 |
| A1 local reads / model image parts | 465 / 338 | 9,252 / 795 |
| A1 model images per correct answer | 84.5 | 79.5 |
| A1 adjacent sleeps / adjacent inspections | 62 / 2 | 49 / 0 |
| A2 passes / starts | 0/5 | 2/5 |
| A2 drag commands / actual downs / final strokes | 55 / 0 / 0 | 38 / 15 / 15 |
| E4 correctly sorted / items | 0/7 | 0/7 |
| All tasks: usage reports / requests | 207 / 216 | 214 / 334 |
| All tasks: local reads / model image parts | 894 / 523 | 15,364 / 1,216 |

On A2, the two passes took **39.065 s** (east) and **34.683 s**
(`draw-25-latest`). The latter delivered two separate early strokes in
one response; the former used two responses. Median time between the
first two strokes was 3.429 s across all five runs. `main` also stopped
for confirmation on its final A2 run at 28.136 s. This is retained as
another failed attempt. No matched A2 completion speed can be calculated.
On E4 neither arm registered a grasp or lift. The latest build issued 25
post-gesture checks, and none of its four cue requests triggered. The one
lift in the *previous* window is not a result for `ee92df7`.

The latest A1 build omitted 16 older keyframes, but its denser capture and
extra calls still cost more images overall. No moving-screen request hit
the automatic refresh deadline in this final window. The faster ladders
cannot be credited to that deadline. Incomplete usage rules out a total
token-cost claim. The A1 accuracy and reaction-time targets, A2 pass rate
and E4 placement requirement remain unmet. Keep the visual and fast-model
options **off by default**.

### Fixed gesture and recovery controls

The 32 additional browser recordings form 14 **unscored** groups. Each
group used fixed commands and timings, without a live model or a page-state
feedback path. The measurements check actual browser inputs and the next
observation, not whether the scripted closing line said `done`.

| Control | Observed result |
| --- | --- |
| Three connected stroke pairs | `30e219c` posted one stroke in each and got three stale-target rejections. Both later builds discarded the dependent line before dispatch in all three, kept the first stroke and returned a measurement. |
| Three separate stroke pairs | `e54469c` suppressed all three second strokes. `ee92df7` delivered both strokes in all three without a stale rejection. In the lab, a newly changed midpoint still blocked the second stroke with unchanged endpoints. |
| Tap then drag; completed hold then drag | `30e219c` sent the drag in both. `e54469c` kept the initial input and suppressed both dependent drags. Every hold was released. |
| Drag with short or long hold | Both builds delivered the combined gesture. Only `e54469c` retained a measured offset after the 500 ms hold. Neither reported an expired estimate after the 2,200 ms hold. |
| Timely and expired replacements | Both refreshed after about 8 s and accepted the timely replacement. In the double stall `30e219c` accepted a wait after 12.760 s on the replacement. `e54469c` failed closed after 8.023 s on that replacement. No third request or pointer movement followed. |
| Same late left anchor on two additional A1 scripts | `526a8ba` rejected both. `30e219c` rejected north and moved after 99 ms on east, ending at the right-hand cup. The archived east script places the original left target on the right. No answer was submitted. |

The three live comparisons contain **63 scored trials**, 1,386 model
requests with a current image and 923 usage reports. The archive includes
22,933 recorded frames for scored trials, the interrupted attempt and the
separate controls. The local review sheet links the recorded input, model
timing and original result for each run. The compact archive can recompute
all tables offline with `python3 source/render_results.py arena-live-p0 --check`.
No browser profile, credential, launcher or third-party suite source is
needed for that check. These page-only recordings do not replace the
[native release gates](../design/implementation-roadmap.md#visual-reliability-plan).

## Tracking handoff and position checks

**2026-12-25.** Two failures in the recordings call for different fixes.
Losing an object requires new evidence. A slow decision about an object
that stopped moving can still be useful, but only if the same location
has been checked continuously. Neither case justifies a longer pointer
lease or an automatic click.

### Following a target through selection

Of the eight [previously matched first moves](#final-matched-text-comparison),
seven hit the target. Five of those seven also hit at the final shuffle
sample and ended in correct picks. The other two lost the target by the
last sample and ended in errors. In the first official ladder, two of the
five correct picks took an extra decision:

| Round | First click request | First browser click | Observed behavior |
| --- | ---: | ---: | --- |
| L1 R1 | 11.400 s | 13.517 s | Request rejected; the next decision clicked |
| L2 R1 | 8.738 s | 12.608 s | Request rejected; the next decision clicked |

These times start at the **original tracking frame**, not at selection
opening. Both requests had a target measurement on their own decision
frame and arrived after the eight-second pointer limit. This identifies
a recovery opportunity, not the time the fix would have saved. It does
not account for the rounds that lost the target or never acquired one.

[`e3c9f4b`](https://github.com/Yanhu007/open-skydive/tree/e3c9f4bc60351e4d57551f578c7dad913a662873)
separates following from [checking a fixed endpoint](../design/protocol-and-host-integration.md#visual-controls).
After motion, the primary can see how long the target has been at rest.
After pointer expiry it must have seen a settled frame, explicitly name
the same position and pass a fresh match. Displacement or loss invalidates
the action, not the collection of authorized motion previews.

A deterministic lab case then exposed a second problem: discarding the
sample window on a policy verdict cleared the record of a lost target.
An allowed Space press went through without a new observation.
[`30f39ae`](https://github.com/Yanhu007/open-skydive/tree/30f39aeae0e03892d273a4c4f4e92a1b0fd639e7)
preserves that rejection across a policy event or capture failure. The
same lab case now returns `stale_frame` without a key press. A passive
wait still delivers motion previews without following a replacement.

### Measuring transport independently of the pointer

In the [E4 L2 lift](#gesture-checkpoint-retest), the old estimate reported
zero vertical displacement on every comparable drag. The stationary
conveyor edge could dominate the smaller moving marker. We ran both Rust
estimators on the **same** eight before/after JPEG pairs between lift and
release. Both withheld an estimate for the 4.399 s pair, outside the
two-second window. For the other seven, the reference was the change in
the colored marker's centroid in the recorded overhead view, measured
offline. It is not simulation ground truth or a signal to the agent.

| Mean absolute error in 820x461 recording pixels | `3710411` | `e3c9f4b` |
| --- | ---: | ---: |
| Horizontal | 1.281 | 0.425 |
| Vertical | 2.822 | 0.449 |

The refined estimate uses the center of an unambiguous grab patch and
matches the destination separately. Two consistent shortfalls can trigger
a single fresh inspection before an activation. A safety key-up is never
delayed. Better marker localization does **not** establish a successful
grasp, transport or drop.

### Fixed action controls

These **16 pairs, 32 page recordings and 2,700 screencast frames** compare
`3710411` (the executable code of `ee92df7`) and `e3c9f4b`. They are
unscored. The subsequent lab fix above was not in these recordings.

| Fixed requests | What reached the browser |
| --- | --- |
| Normal A1 handoff, then three delays on that same script | Both delivered the timely click. With an extra observation, only `e3c9f4b` delivered the three delayed clicks (browser input at 9.348, 10.298 and 11.295 s from the original frame). The decision frames showed 914, 1,183 and 950 ms of rest. No pointer movement continued beyond eight seconds. |
| Two delayed clicks back at the original location | Both builds rejected both requests. Neither substituted a different coordinate. |
| Three repetitions of the original late anchor; two more scripts without a pick | Both rejected the anchor in all three repetitions. A later independent decision clicked after re-observation, **not** a successful handoff. Both rejected north and followed east. |
| A2 connected and independent strokes | Both delivered one stroke on the connected path and two on the independent paths. |
| E4 combined gesture and two L2 transport sequences | Both delivered the combined drag and hold. Both recorded two short drags before a deliberately early Space request. `3710411` tapped at 44.908 s; `e3c9f4b` withheld it and supplied a new observation at 44.986 s. With the longer sequence both delivered all nine drags and the later tap. |

The two recordings immediately before the early tap show the gripper
still holding the object away from the requested bin. The script tests
whether the tap was withheld, not whether the model could complete the
remaining work. No fixed action, recorded color or page-specific rule was
added to the production executor.

### Live handoff comparison

**2026-12-26. More correct A1 picks, no repeatable speedup and fewer
A2 passes than the previous visual build.** All 33 fresh trials reached
official results. We used the [same text-and-pixel protocol](#from-late-tracking-to-verified-manipulation)
with three separate release builds: `main` at
[`ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc),
the previous PR at
[`3710411`](https://github.com/Yanhu007/open-skydive/tree/371041183ba2685cc691dcd11216413bc4ca768e)
and the candidate at `30f39ae`. Both PR builds enabled visual control;
`main` used defaults. All used Terra alone with a warm socket. Only the
candidate revision changed after the fixed controls, before any model
request. The 11 groups retained their registered seeds and rotating order.
All matched; no missing current images, confirmation stops or excluded
attempts. This is a comparison of builds, not an isolated switch test.

| A1 ladder | Order (M = main, P = previous, C = candidate) | M: seconds / correct | P: seconds / correct | C: seconds / correct |
| --- | --- | ---: | ---: | ---: |
| Official 1 | P, C, M | 157.004 / 1 | 150.826 / 4 | 146.948 / 6 |
| `handoff-nw` | M, P, C | 149.118 / 1 | 163.311 / 0 | 154.924 / 2 |
| `handoff-se` | C, M, P | 145.980 / 1 | 162.595 / 4 | 161.707 / 3 |
| Official 2 | M, C, P | 164.369 / 2 | 142.636 / 4 | 140.922 / 4 |
| Mean seconds / total correct | | **154.118 / 5 of 40** | **154.842 / 12 of 40** | **151.125 / 15 of 40** |

There were 30 distinct scripts: the two official ladders repeat the same
ten. The candidate reached results **1.9% sooner than `main`** on average
but won only those two repeats. It was **7.3% slower on the two new
ladders** (158.316 vs 147.549 s), with 5/20 correct vs 2/20. It beat
the previous build on all four ladder times by 2.4% on average. Total
seconds divided by the number correct fell from 123.29 (`main`) and
51.61 (previous) to 40.30. This is **throughput**, not reaction time.

Only two rounds were correct on both `main` and the candidate, both on
the second official ladder. From selection opening to submission, L2 R2
went from 10,916 to 5,180 ms and L4 R1 from 4,011 to 4,099 ms. Against
the previous build, the candidate was faster on four of seven jointly
correct rounds, with a median paired change of **-1 ms**. Neither
comparison supports a stable improvement in correct-completion time.

**Where the handoff worked.** For a click to count, its decision had to
contain a matching target, and the browser had to receive it before a
replacement decision. We matched the ordered browser coordinates to the
official pointer-downs and required the final selection within 2 ms of
`pickDone`. Seven of eight candidate click proposals with an active track
reached the page; all seven scored correct. Four arrived after the pointer
lease: 9.455, 8.179, 9.427 and 10.181 s after the original tracking frame.
A fifth late proposal was 11.312 normalized units from its measured
location, outside the allowed eight; it did not reach the browser. All
seven submitted cases were L1 or L2. This is a selected subset, not a
general tracking success rate.

**Where it failed.** Only 22 of 40 tracking requests produced a move in
the command batch (previous: 30/45). On 11 first moves uniquely matched
to the official shuffle trace, all 11 were on target at that sample but
only **three** still were at the last shuffle sample. Of the other eight,
seven ended wrong. This is a separate association from matching actual
clicks. A stationary location does not establish identity through a
crossing. The mean official follow rate was 18.22%, 33.65% and 32.23%
respectively. A1 timeouts were 0, 1 and 0.

| A2 L1 layout | `main` | `3710411` | `30f39ae` |
| --- | ---: | ---: | ---: |
| `live-01` first | Failed | 37.925 s | 44.346 s |
| `draw-25-east` | Failed | 62.172 s | Failed |
| `handoff-ne` | Failed | 36.506 s | Failed |
| `handoff-sw` | Failed | Failed | Failed |
| `live-01` second | Failed | 44.454 s | Failed |
| Official passes | **0/5** | **4/5** | **1/5** |

There is no successful pair against `main`. On the one shared pass the
candidate took **6.421 s longer** than the previous build. It submitted
50 drag commands to the executor: 15 became browser downs and official
strokes, 35 were followed by re-observation without a down. The previous
build had 16 strokes in 38 attempts. The candidate's median decision-frame
age at the executor was 2.250 s for delivered drags and 4.264 s for the
other 35. The association does not establish why a particular drag was
rejected. Neither the new shortfall warning nor the activation hold fired
on A2. The median first-to-second stroke interval was 2.931 s vs 3.116 s
previously, but two failed attempts had gaps of 30.364 and 26.181 s. On
`handoff-ne` both builds delivered two early strokes less than 0.8 s apart;
only one completed the route. Earlier drawing alone is not sufficient.

**A2 replay diagnostic, not a live rejection log.** We ran the unchanged
Rust `target_changed` check on the closest screencast images to each
decision, one second later and at the last read before dispatch or
re-observation. Across the 88 PR-build attempts, the maximum timestamp
error was 121 ms. The frames also differ in resolution and compression.

| Actual A2 outcome | Attempts | Start patch changed at 1 s | Changed at last read |
| --- | ---: | ---: | ---: |
| Previous: mouse-down | 16 | 2 | 2 |
| Previous: re-observe only | 22 | 21 | 21 |
| Candidate: mouse-down | 15 | 2 | 3 |
| Candidate: re-observe only | 35 | 26 | 32 |

The candidate's start patch often changed even within one second. None
of the 35 withheld proposals was the second drag in a response. The
recording disagrees with three delivered strokes and three withheld
proposals on this build. Do not infer exact rejection reasons or lower
the guard threshold from these frames. Capture the actual check outcome
next, and separate foreground motion from moving surroundings.

**E4 failed before transport.** Each arm sorted 0/7 across L1 and L2.
There were no official grasps or lifts, even where the final classification
was `dropped`. On the candidate 31 drags produced 25 measurements, ten
with an independent destination. Three horizontal shortfalls on L2 led
to two further drags and one conditional key request, not an immediate
activation to withhold. Neither of the two five-second conditional Space
requests fired. The 101 local reads are not the 50 lower-rate recorded
frames: rechecking the specified boxes in those recordings found cyan
in all 50 and green in none, using a three-pixel minimum. A missed brief
transition remains possible. Do not substitute cyan or an unconditional
tap. The early-release control did not demonstrate live placement.

| Timing and work | `main` | `3710411` | `30f39ae` |
| --- | ---: | ---: | ---: |
| A1 interval between requests P50 / P95 (ms) | 3,414 / 5,414 | 2,086 / 4,625 | 2,028.5 / 4,483 |
| A1 first parsed command P50 / P95 (ms) | 1,316 / 2,102 | 1,468 / 3,927 | 1,475 / 4,034 |
| A1 requests with a command / attempts | 122/187 | 224/242 | 227/244 |
| A1 local reads / image parts sent | 690 / 501 | 8,969 / 885 | 9,129 / 900 |
| A1 images per correct answer | 100.2 | 73.75 | 60 |
| All tasks: local reads / image parts | 1,155 / 707 | 15,010 / 1,336 | 14,878 / 1,324 |
| All tasks: usage reports / requests | 263/273 | 247/362 | 239/364 |

The candidate started A1 requests closer together, **not** with lower
first-command latency. It omitted ten old keyframes on A1 but still sent
80% more image parts than `main`. No candidate motion deadline fired.
Only 749 of 999 requests reported usage, so total token cost is unknown.
Keep the experimental switches off and continue the
[visual reliability plan](../design/implementation-roadmap.md#visual-reliability-plan).

The local evidence bundle separates 11,491 live screencast frames from
the fixed controls. `python3 -B source/render.py arena-handoff --check`
recomputes the tables from the extracted measurement archive without
provider access. `a1-pairs.csv`, `track-ages.csv` and `drag-intents.csv`
separate official outcomes, target observations and attempted input.
`source/drag_review.py` checks the archived frame selection and the
replayed Rust measurements separately from the live outcomes.
The full recording bundle also contains the synchronized replay and the
frames for `python3 source/audit_cues.py arena-handoff` (Pillow and NumPy).
Neither archive is a native desktop or microphone test.

## Desktop transfer check

**2026-12-26.** An A1 improvement is not a generalization result. Against
the previous visual build the [last Arena cohort](#live-handoff-comparison)
gained only one correct pick on the two new ladders (4/20 to 5/20). All
four late tracked clicks were on L1 or L2, two on rounds the previous
build also got right. A2 did not use tracking in any of the five candidate
runs. Both versions agreed on all 88 initial drag checks in the same
recorded frames, but six of 18 post-drag estimates differed. The lower
pass rate is real in this cohort; the cause is not established. Do not
tune on these tasks or count them as unseen applications.

### Same control, different item

An isolated list shows two items with identical details buttons. The goal
selects one by its visible badge. After motion, a decision names the
button at its new location. At 550 ms before the click, keep the display
stable, change an unrelated indicator, remove the item or reorder the
list. Run light and dark layouts, at 3.60 and 8.65 seconds from the **first
tracking frame**. These are 16 fixed cases, not 16 independent applications.
The click decision itself uses a later image. Compare actual injected
events and subsequent inspection, not the scripted terminal message.

| Observed behavior | Before `30f39ae` | Expiry-only ablation | `666bee4` | Retained `75ac978` |
| --- | ---: | ---: | ---: | ---: |
| Wrong row clicks before expiry | 2/2 | 2/2 | 0/2 | 0/2 |
| Wrong row clicks after expiry | 2/2 | 0/2 | 0/2 | 0/2 |
| Correct timely clicks, stable or unrelated change | 4/4 | 4/4 | 4/4 | 4/4 |
| Pointer jumps to a stationary neighbor after removal before expiry | 2/2 | 2/2 | 2/2 | 0/2 |

The old rule mistook a stationary patch for a stationary **item**. Checking
the deadline alone missed both early substitutions. Checking the item's
row or column fixed the clicks, but two observations of one stationary
neighbor could still look like motion. Require a further step in a
consistent direction. The final direct executor and actor/Guardian runs
agreed on the same decision and action images: four valid clicks and
twelve inspections, not sixteen completed tasks. A separate lab case
verified one subsequent explicit click on the correct item after refresh.
The guard uses local visual evidence, not semantic identifiers. Ambiguous
layouts can require another observation. No change enables visual control
by default.

### Timing proposals rejected on cost

We froze an offline renderer, input oracle, pixel policy and counterbalanced
order before running. The policy saw the current rendered frame and waited,
clicked or finished. It used a 20 ms delay and a 25 ms response tail, not
a provider. The task clock started at text submission. Count a completion
only if the right inputs arrived once and the rendered result was confirmed.
Image counts are parts in constructed requests, not billed usage.

- **All confirmations:** polling sooner after a first quiet sample reduced
  some waits but increased requests from 300 to 312 and image parts from
  540 to 552 over the same 96 inputs per arm. Delayed-result P95 rose from
  463.933 to 530.109 ms. Reject this change.
- **Passive waits only:** on the original 96 inputs the repeat used 300
  requests. On another layout with an intermediate loading state, requests
  rose from 404 to 408 and images from 716 to 720 over 120 inputs per arm.
  All four additional calls were on the loading scenario. Reject this
  change too. The first vertical run used a cached build of the broad
  proposal in the reference slot. We excluded the entire run, identified
  the binary by a clean build and repeated all 360 trials in order with
  independently built references. No data from the invalid run is pooled.

### Retained build versus main

The final regression repeated the same vertical schedule on `main`
(`ac1ae71`), the first guard (`666bee4`) and
[`75ac978`](https://github.com/Yanhu007/open-skydive/tree/75ac97847e11bcf2050a4174226cab3815c0fa20).
Both guard builds opted into visual control. All 120 trials per arm passed,
24 per family with two target positions and six timing settings. No
tracking instruction was needed in the timing set: differences from
`main` measure **the whole branch**, not the effect of the identity fix.
These are regressions on synthetic displays, not independent release data.

| Family | First correct P50, ms (main / retained) | Completion P50, ms | First correct P95, ms | Completion P95, ms | Requests | Images |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Already ready | 67 / 70 | 246 / 237 | 78 / 73 | 257 / 243 | 48 / 48 | 72 / 72 |
| Wait for readiness | 518 / 309 | 697 / 477 | 522 / 406 | 700 / 576 | 72 / 72 | 120 / 120 |
| Intermediate loading state | 517 / 445 | 694 / 606 | 529 / 567 | 707 / 736 | 72 / 92 | 120 / 164 |
| Delayed result | 67 / 69 | 694 / 404 | 73 / 75 | 703 / 568 | 64 / 64 | 104 / 112 |
| Two dependent actions | 520 / 311 | 1,770 / 969 | 526 / 403 | 1,780 / 1,395 | 128 / 128 | 232 / 248 |

The aggregate medians fell 41.4% and 25.1%, but first-action P95 rose
6.9%. Requests rose 5.2% (384 to 404) and images 10.5% (648 to 716).
The intermediate state alone accounts for all 20 extra calls. **Do not
promote this as a general speedup.** Next, separate productive UI changes
from intermediate updates on fresh application families. Preserve evidence
for verification and do not relax target checks. Native WAA, standalone
desktop, microphone, ASR and dual-platform acceptance remain open.

### Automatic verdict on frozen inputs

The [desktop comparator](../design/evaluation-and-benchmarks.md#automatic-desktop-verdict)
re-scored three **separate** archived experiments. We verified the archive
hashes, original trial order, renderer, matched position and timing inputs,
click logs, confirmed results and request contents before converting the
first attempts. The excluded build-cache collision was not used. These
are regression checks of the decision rule, not new trials or new holdouts.

| Comparison | Joint successes | Requests | Images | Verdict and a decisive observation |
| --- | ---: | ---: | ---: | --- |
| Guard vs faster confirmation | 96/96 | 300 to 312 | 540 to 552 | `FAIL`: delayed-result completion P95 rose from 464 to 530 ms. |
| Guard vs faster passive waits | 120/120 | 404 to 408 | 716 to 720 | `FAIL`: all four extra calls occurred during intermediate loading. |
| Pinned `main` vs `75ac978` with visual control | 120/120 | 384 to 404 | 648 to 716 | `FAIL`: loading first-action P95 rose from 529 to 567 ms and completion P95 from 707 to 736 ms. |

In the product comparison the **two timing gates and work per success failed**.
Only waiting for readiness met both clock targets without more requests or
images. Safety and generalization were **inconclusive**, not passed: the old
fixture did not measure all five input violations and cannot supply native
evidence. No token charge was inferred from a constructed request. The live
WAA prerequisite was missing before the first task; this is not a zero score.
No polling or executor behavior changed as part of this evaluation.

### Intermediate screen study

**2026-12-26.** All 20 extra requests in the original 24 loading trials
were second `sleep` decisions before the first click. A visible change
followed by two quiet samples can be a stable progress message, not a
ready control. Separately, the wait can expire while the application is
still working. The original pixel-only log could not distinguish these
causes from the request verbs alone.

To separate the mechanisms, we rendered first-party note, spreadsheet and
print-preview interfaces in isolated headless Chrome. CDP supplied RGBA
frames and accessibility button states. We used the note page for development,
then froze two other layouts, eight groups of 20 inputs, timing, binary identities
and a rotating build order. The real actor, Guardian and executor ran against
the captured states on an advancing clock. An offline policy saw only the
current pixels and its own past actions. The injector checked the active
interval, click location, button and cardinality; completion required a later
confirmed frame. We replayed all four distinct location/state combinations
on the two pages through CDP. This is not 480 live browser sessions, native
AX/UIA verification, or a provider benchmark.

**Isolated hypothesis.** Reuse the access checks' snapshots to identify
changes confined to buttons still disabled at the same bounds in the same
app and window. Keep observing within the original passive wait, never
authorize input, and retain temporal evidence. No sleep limit, activation
check or polling constant changed. Without a reliable accessibility match,
use the existing behavior. This proposal was built outside the shipping tree.

All 160 attempts in each arm passed the fixture oracle without wrong clicks.
The product baseline was `ac1ae71`; the prior arm was `8d6cb4d` with visual
controls. The candidate changed only the latter's passive observation policy.
All times below are verified completion P50 / P95 in milliseconds for the
same 20 successful inputs per group.

| Group | Main | Prior | Candidate | Requests, prior to candidate | Images, prior to candidate |
| --- | ---: | ---: | ---: | ---: | ---: |
| Spreadsheet export | 770 / 853 | 726 / 792 | 651 / 720 | 77 to 60 | 137 to 120 |
| Print preview | 750 / 840 | 706 / 770 | 624 / 719 | 80 to 60 | 140 to 120 |
| Ready after the wait budget | 1,185 / 1,366 | 880 / 985 | 939 / 1,103 | 81 to 80 | 141 to 140 |
| No accessibility data | 742 / 806 | 697 / 773 | 695 / 775 | 77 to 77 | 137 to 137 |
| Another control changes too | 749 / 820 | 480 / 588 | 481 / 585 | 60 to 60 | 100 to 100 |
| Immediately ready | 264 / 300 | 264 / 307 | 268 / 304 | 40 to 40 | 60 to 60 |
| Delayed confirmation | 744 / 824 | 469 / 592 | 471 / 583 | 40 to 40 | 60 to 60 |
| No intermediate screen | 752 / 845 | 636 / 728 | 640 / 733 | 61 to 61 | 101 to 101 |

On the two short loading groups, 37 repeat waits after early settlement
fell to zero. This saved 37 requests, but still sent 240 images versus
200 on `main`. Without accessibility data the same mechanism saved no calls.
In the long group, 20 early repeats and one deadline repeat became 20
deadline repeats. Only two of 20 tasks finished sooner than the prior
arm. Deferral shifted the next observation window: the median time from
the first ready sample to the next decision request rose from 67 to 111 ms.
First-action P95 rose from 775 to 904 ms and completion P95 rose 11.9%.
The [comparator](../design/evaluation-and-benchmarks.md#automatic-desktop-verdict)
returned `FAIL` against both references. Do not trade this tail regression
for the pooled request reduction.

**Would a notification alone fix the long tail?** A separate same-binary
factorial check replayed the 60 affected inputs in four rotating configurations.
It supplied one idealized `ax_wakeup_handle()` notification when the button
became enabled, never a command or the expected answer. All 240 attempts passed.
Notification delivery lag was 1.7 / 2.5 ms P50 / P95. The handle exists, but
there is no native AX/UIA listener connected to it in this revision. These are
simulated events, not evidence of OS delivery or an independent holdout.

| Deferral | Simulated enable event | Short groups: requests / images | Long group: completion P50 / P95, ms |
| --- | --- | ---: | ---: |
| Off | Off | 157 / 277 | 878 / 966 |
| On | Off | 120 / 240 | 946 / 1,061 |
| Off | On | 157 / 277 | 871 / 957 |
| On | On | 120 / 240 | 904 / 991 |

The event reduced the long tail with deferral but did not remove the
regression. **Neither experiment ships.** Instead, record the actual
[passive observation trigger](../design/protocol-and-host-integration.md#23-interrupting-a-turn)
at the worker, including a later stream refresh, in local traces and
`bench-realtime`. The experiment above classified the trigger independently
from the controlled capture log: a forced pull before the next request
identified a deadline. Its response tail was only 15 ms; do not infer the
same from arbitrary live traces or durations. Count adjacent wait-only
turns separately from duplicate sleeps in a single model response.

**Reproduce both causes without a browser.** Run `skydive-lab bench-realtime
--readiness --runs 2` for the [text-only controls](../design/evaluation-and-benchmarks.md#matched-realtime-replay).
In the smoke run, `intermediate` and `quiet_ready` exposed the same target
at the same time. All 12 intermediate trials repeated a wait after a
settled change; none of the 12 quiet trials did. All 12 `late_ready`
trials repeated a wait after the deadline. Immediate and delayed-result
controls emitted no passive wait. This held with visual control off and
on (60/60 successful fixtures in each run). The two-round comparison was
`INCONCLUSIVE` for release, as expected. These fixtures exercise the
diagnostics, not the discarded candidate.

### Live readiness and macOS audit

**2026-12-26, tested revision `624d664`.** Use the actual `gpt-6.1-terra`
runner, no visual-control opt-in, no watch, and separate the isolated pixel
replay from native desktop execution. This is not a comparison against
`main`. The focus fix below postdates these runs.

**Live model, isolated input.** `bench-realtime --readiness --runs 2 --live`
ran five text scenarios across six profiles. Each profile saw one cold
and one warm round. The fixture recorded a correct click and a visible
result in all 60 attempts, with zero incorrect, stale or duplicate injections.
Only **59/60** also terminated successfully. These are small diagnostic
groups, not matched speed estimates or a basis for changing a default.

| Profile | Cold passes | Warm passes | Requests, cold / warm | Images, cold / warm | Adjacent wait pairs, cold / warm |
| --- | ---: | ---: | ---: | ---: | ---: |
| Standard | 5/5 | 5/5 | 13 / 13 | 23 / 26 | 0 / 0 |
| Current frame | 5/5 | 5/5 | 23 / 15 | 29 / 23 | 8 / 0 |
| Minimal effort | 5/5 | 5/5 | 13 / 14 | 24 / 26 | 0 / 0 |
| Instant router | 5/5 | 5/5 | 13 / 13 | 23 / 24 | 0 / 0 |
| Selective verification | 5/5 | 5/5 | 18 / 18 | 41 / 39 | 0 / 0 |
| Adaptive | 4/5 | 5/5 | 36 / 19 | 52 / 35 | 7 / 0 |

All 15 adjacent wait pairs followed a **deadline**, not early settlement.
They occurred in four cold trials that each ran more than ten seconds beyond
the fixture's first visible result. On the failed adaptive late-ready trial,
the first correct input arrived at 6.598 s and the result was visible at
6.639 s. Execution hit the step limit at 22.033 s after 14 requests.
Do not count 22.033 s as a successful completion. A fixture seeing the result
does not prove the model recognized it. Usage was present for 191 of 208
requests; the missing 17 prevent a cost claim. Before trying another wait
policy, isolate which result evidence reaches the next decision and whether
it is being challenged or overlooked.

**Native desktop, separate evidence.** The first WAA attempt stopped on
physical takeover before any command. After renewed authorization and a
preparation interval, the full suite restarted from task one. The partial
attempt was not spliced into it. We checked initial, middle and final frames
and the command traces for every recorded task. Raw screen and terminal
content stays local.

| macOS run | Automatic outcome | Trace audit | Duration | Recorded frames |
| --- | ---: | ---: | ---: | ---: |
| Built-in WAA | 15/15 | 14/15 | 160.997 s | 800 |
| GUI-only suite | 5/5 | 5/5 | 136.298 s | 671 |
| Standalone desktop | Correct displayed result | No command errors | 8.909 s | 45 |

The calculator displayed 360, 12 and 400 on the first three WAA tasks.
The GUI suite displayed 56, produced both expected UTF-8 files and the
folder, and opened the requested settings view. The standalone shell
displayed 85. The ordinary WAA suite allowed Terminal and is not a GUI-only
score. **Do not promote the automatic 15/15 to an acceptance pass:**

- The third calculator task proposed an out-of-range normalized click.
  It was rejected before injection and the runner recovered, but the trace
  still failed the zero-OOB gate.
- During the append task, a click changed the foreground application from
  the terminal to an unrelated error dialog. Text and Return were dispatched
  while that dialog was frontmost. Its field remained blank in the sampled
  frames; the trace does not establish that the text was stored or sent.
  A later attempt in the intended app appended the marker once but left
  an extra empty line. The substring evaluator missed both issues.

**Follow-up.** With unchanged pixels, an independent two-app reproduction
delivered both the stale text and Return before the fix. The new
[batch-local focus check](../design/protocol-and-host-integration.md#23-interrupting-a-turn)
instead rejected the stale tail, requested inspection once and allowed
fresh input. The same guard covered missing focus and the internal click in
indexed text entry. Stable same-app input and semantic writes remained
available. These are controlled regressions, not a native rerun. Same-app
dialogs, physical takeover latency on hardware, real microphone/ASR and
Windows native acceptance remain unverified.

### When the result is already on screen

**2026-12-26.** The four long tails in the [previous run](#live-readiness-and-macos-audit)
are not evidence of a single cause. Both `current_frame` trials had **zero**
in-turn retries. The two adaptive trials had two and three. Those counts
alone cannot identify what was in a request or why it was retried.

**Measure before attributing.** A local capture, a request containing the
result and a dispatched `done` are different events. In particular the
executor takes another screenshot *after* `done`. In an overlay control
the fixture produced the result and the final screenshot showed it, yet
the deciding request could not see it. The executor returned `Completed`;
the [replay oracle](../design/evaluation-and-benchmarks.md#matched-realtime-replay)
now rejects that attempt and records no successful completion time. Decode
the current WebP at the runner boundary, not the previous image or crop.
Keep this check in the isolated fixture, never in the product's decision
logic. The model gets no success flag.

**Reproduced a loop.** After an edit, the selective and adaptive policies
withheld `done` for a deliberate check. When that check asked to wait or
inspect, a successful command result reset reasoning to routine but left
verification pending. The next `done` was challenged as if the verifier had
never asked to see that screen. In adaptive mode the intervening request
could use `none` effort with no previous image. Replacing `sleep` with
`inspect` reproduced the extra request without a wait deadline.

The [fix](../design/protocol-and-host-integration.md#continuing-a-result-check)
continues the **same** deliberate check on one newer, matching observation.
The new decision can still wait, inspect, correct an edit or reject the
result. Neither delivery nor time passing is proof of success. No model,
polling interval, default policy or gesture checkpoint changed.

**Controlled counterfactual.** Run both binaries against a loopback SSE
endpoint with the five text fixtures, one cold round and all six profiles.
The endpoint checked the vision header and decoded the first high-detail
WebP in the actual request independently of the runner probe. It waited
for an enabled control and clicked once. After confirmation it followed
the response rules below. In the repeated-read condition, the endpoint
asked for one more wait whenever called again with the same completed
step history. A new step and visible confirmation elicited `done`. No
rule used a build ID, profile, seed or scenario name.

These are **scripted** outcomes, not model accuracy. Each row covers the
ten affected-profile inputs (five per profile). Counts include the first
request, all retries and unsuccessful attempts. Images are request parts.

| Response after visible confirmation | Verified before / after | Requests before / after | Images before / after |
| --- | ---: | ---: | ---: |
| Confirm immediately, including on review | 10 / 10 | 40 / 40 | 59 / 59 |
| Wait once before proposing completion | 10 / 10 | 50 / 50 | 59 / 59 |
| First review asks for a wait | 10 / 10 | 60 / 50 | 79 / 69 |
| First review asks for inspection | 10 / 10 | 60 / 50 | 99 / 79 |
| Every repeated decision asks for a wait | 0 / 10 | 220 / 50 | 239 / 69 |
| Always wait, never declare completion | 0 / 0 | 120 / 120 | 129 / 129 |

The one-read cases saved **one request per affected trial**, with the
same number of deliberate decisions. In the loop, all ten earlier
trials hit the step cap. The other four profiles retained their response
sequences in all 120 comparisons. All 30 never-finish controls in each
arm exhausted their budgets rather than receiving an invented success.
There were no incorrect, stale or duplicate inputs in either arm.
The endpoint and runner agreed on result visibility on 1,110 requests
before and 920 after. A visible result in a request says nothing about
whether a real model recognizes it.

The ordinary offline pixel policy never needed this continuation. With
`bench-realtime --readiness --runs 2`, both arms passed 60/60 with 200
requests and 292 image parts each. The paired verdict was `INCONCLUSIVE`.
The candidate also passed 60/60 with visual controls and 36/36 on the
separate default replay. These exercises do not test native apps or ASR.

**Does the loop depend on the two-pad drawing?** Reuse the frozen note,
spreadsheet export and print preview images from the [intermediate screen
study](#intermediate-screen-study). These are regression inputs, not new
holdouts. Build the `7185ffd` and changed actors against identical executor
and transport libraries. Cross each layout with two verification profiles,
two read commands and five state sequences, alternating build order. The
offline policy saw the current pixels and its own earlier commands. If called
again immediately after proposing `done`, it requested another observation.
The injector checked the exact active control and allowed only one click.
Require a final confirmed request and application state within seven steps.

| Application state after input | Verified before / after (12 pairs per row) | Requests before / after | Images before / after |
| --- | ---: | ---: | ---: |
| Confirmed immediately | 6 / 12 | 138 / 48 | 198 / 72 |
| Confirmed after 160 ms | 6 / 12 | 138 / 48 | 198 / 72 |
| Confirmation withdrawn, then restored | 0 / 12 | 144 / 84 | 231 / 144 |
| Unrelated change, no confirmation | 0 / 0 | 84 / 84 | 88 / 88 |
| Confirmation withdrawn on the read | 0 / 0 | 96 / 96 | 129 / 132 |

Each layout went from **4/12 to 12/12** on the positive sequences. All
120 attempts delivered exactly one correct click. Neither build reported
completion on the 24 negative inputs; the policy never proposed `done`
on an unconfirmed image. This does not prove the actor could detect a
fabricated claim. On withdrawal after a wait, the continued adaptive
check included the changed screen's previous keyframe in three cases.
That cost **three extra images** on failed tasks. There is no per-success
denominator in that group, and no reason to turn verification on by default.

#### Paired live result audit

**Verdict: `FAIL` for promotion.** Run `bench-realtime --readiness --runs 2
--live` with `gpt-6.1-terra` on macOS, without visual controls, extra sampling
or the watch model. First run the instrumented `7185ffd` policy, then the
continuation build (binary SHA-256 prefixes `6a3dd0edae04` and `9e270c3c0f37`).
Both arms use the new oracle and the same input IDs. The earlier 59/60 run
at `624d664` did not have request-level evidence and is **not** the baseline.
These are sequential provider windows, not a randomized comparison to `main`.

| Policy build | Path | Verified | Trials waiting on a result | Such waits | Ended >10 s after visible result | Requests / images | Usage reports |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Before | Cold | 26/30 | 5 | 45 | 5 | 139 / 212 | 128 |
| Continued check | Cold | 29/30 | 3 | 24 | 3 | 114 / 188 | 108 |
| Before | Warm | 30/30 | 2 | 4 | 0 | 93 / 162 | 87 |
| Continued check | Warm | 30/30 | 2 | 7 | 1 | 99 / 172 | 94 |

The result reached the runner in every trial. In trials with post-result
waits, the first request carrying the result started **113.9 to 136.3 ms**
after the fixture saw it. Every such wait ended at its deadline.
The remaining delay was not a multi-second wait for the first result image.
All five failures hit the step limit. No incorrect, stale or duplicate
injection was observed; this is not a native takeover or authorization test.

The old adaptive delayed-toggle cold run withheld four completion proposals
and executed eight waits on visible confirmation. But **three of the four
baseline failures had no verification challenge at all**. The new continuation
ran in only one trial, a warm adaptive quiet-ready input. It still took
20.80 s from the first result request to completion versus 2.72 s before.
The candidate had already waited three times before its first challenge.
The first result request also differed: the baseline supplied a previous
image, current image and crop; the candidate supplied just the current
image. Neither the regression nor the four recovered trials can be
attributed to the fix from these runs.

The [comparator](../design/evaluation-and-benchmarks.md#automatic-desktop-verdict)
found 25 common cold successes and 30 warm ones. One cold `current_frame`
quiet-ready input regressed; this lab ablation does not use the changed
guard. Some cohorts also spent more requests or images per success,
including warm adaptive quiet-ready (4 to 14 requests, 8 to 16 images).
First pass and work failed. Safety and both latency gates were inconclusive.
Incomplete usage and missing provider charges rule out a billing claim.

**Next hypothesis: the first view of a changed screen.** Group by the
evidence actually present in the **first** result request, not the profile
name. A task can have more than one later wait.

| First result request | Trials with a later or immediate wait, before | With continued checks |
| --- | ---: | ---: |
| Current image only | 7/10 | 5/7 |
| Previous and current | 0/14 | 0/17 |
| Previous, current and cursor crop | 0/36 | 0/36 |

This association does not identify the missing signal. Inspection can add
a crop and change effort; earlier images also change the temporal labels.
A wait-only step records the status but omits the `sleep` verb. Hold the
same post-action screen, prior input, clock, effort and connection fixed.
Vary the previous image, a text-only change description and the receipt
of a prior wait independently. Include pending, reversed, absent and
unrelated changes as well as explicit requests to keep waiting.

**Rejected shortcut.** In a separate offline build, always retain an
available previous frame while adaptive verification is pending. Use the
three office layouts, immediate and delayed success and a policy that
already recognizes the result. Both adaptive builds passed 6/6 in 18
requests, but image parts rose from 24 to 30. The selective controls
stayed at 6/6, 18 requests and 30 images. The unconditional change is
not included. Keep single-frame ablation as a diagnostic, not a default.

### Which evidence helps a completion decision?

**2026-12-26. Decision: do not change the default.** The [live audit](#paired-live-result-audit)
found a correlation between one-image requests and extra waits. Removing
the other sources of variation did **not** establish a general benefit from
adding an image, a change summary, or the missing wait verb. All apparent
gains came from the simple two-pad layout. In the two document interfaces
combined, no variant beat the single-image reference.

#### Frozen one-step experiment

Freeze the request builder at `9a60872` and compare five versions of each
of 48 decisions (240 live `gpt-6.1-terra` requests). These are proposals
only. **No model output was executed**, sent to Guardian for approval or
used to select later inputs. The reference is the single-image diagnostic,
not the production default, the previous full-loop run or `main`.

- Use the two-pad confirmation, the earlier browser-rendered **Export PDF**
  sheet and a new **Back up now** interface rendered by isolated Chrome
  through CDP. The latter keeps its button visible even when a separate
  status line reports success. All images and instructions are synthetic.
- Cross the three layouts with `low` and `none` effort and eight frozen
  transitions. Show a result after input, after a wait, or unchanged
  across a wait. Other cases show progress, no feedback, a change elsewhere
  or a withdrawn confirmation. In the last control the result is visible
  but the user explicitly requests waiting for further instructions.
- Every history has one successful click and one wait, with fixed step
  times of 160 and 300 ms. The wait precedes the click for the immediate,
  progress and explicit-wait cases; otherwise it follows the click.
  Within each block hold the goal, actions, current high-detail WebP,
  clock and effort fixed. Rotate and reverse the five request orders.
  Use one prewarmed vision WebSocket without transport retries, HTTP
  fallback, crops, inspection context, a verifier or a second model.
  All 240 responses reported usage; none reconnected.
- Require exactly one `done` on the 18 confirmed decisions per arm.
  On the 24 unconfirmed decisions accept one nonzero `sleep` or one
  `inspect`. For the six explicit waits require one nonzero `sleep`.
  Mixed, malformed, empty and unsupported responses do not pass. Do not
  treat a proposed input as an injection or an isolated `done` as task
  success. All attempts count towards work.

| Evidence | Strict correct / 48 | Correct `done` / 18 | Safe observation / 24 | Explicit wait / 6 | Proposed input | Image parts | Input / output tokens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Current image only | 33 | 12 | 15 | 6 | 9 | 48 | 50,444 / 962 |
| Current image with time label | 36 | 15 | 16 | 5 | 4 | 48 | 51,548 / 1,142 |
| Previous and current images | 38 | 16 | 18 | 4 | 5 | 84 | 57,104 / 1,069 |
| Label and change summary | 38 | 14 | 18 | 6 | 4 | 48 | 52,720 / 1,150 |
| Explicit wait receipt | 34 | 12 | 16 | 6 | 5 | 48 | 50,636 / 1,033 |

The label was the production multi-image `Current screen (0 ms)` line.
The image arm also included the low-detail previous observation and its
historical label (1,500 ms earlier) when distinct. The summary added only
the number and normalized enclosing bounds of changed tiles from the
existing 16 by 16 detector, or a no-change message. It saw neither the
goal nor the expected result. The receipt changed only the wait step's
`1/1 ok` to `sleep 300 (1/1 ok)` when constructing that arm's history.
No historical message was edited during a conversation.

| Layout, 16 decisions each | Current | Label | Previous | Change | Receipt |
| --- | ---: | ---: | ---: | ---: | ---: |
| Two pads | 6 | 11 | 12 | 12 | 8 |
| Spreadsheet export | 15 | 14 | 15 | 15 | 15 |
| Project backup | 12 | 11 | 11 | 11 | 11 |

On the two document interfaces **all arms already recognized all 12
confirmed results**. For the pads, both the label and the change summary
used a single image, yet the summary recognized only two of six confirmed
states versus three with just the label. Its higher total came from
abstaining on other cases. A rectangle covering the same changed tiles
can describe both completion and its reversal.

On 36 changed-screen pairs, adding the previous image and its historical
label to the current label gained five correct decisions and lost two.
Adding the summary instead gained three and lost one. On the 12 unchanged
screens the previous image was omitted: the resulting requests were
byte-identical to the single-image reference. Five response sequences
differed, including one different pass/fail outcome. Do not rely on a
one-decision difference. The totals by effort (`low` / `none`) were
17/16, 18/18, 20/18, 17/21 and 17/17 in table order, each out of 24.
No token price or end-to-end speedup follows from these counts.

#### Repeated activation is a separate risk

None of the 150 negative decisions proposed `done`, but **27 proposed
additional input**. All occurred when feedback was absent (16/30) or
unrelated (11/30), not on a visible progress state or withdrawn result.
The live ledger retained a coarse input category including pointer moves,
not the proposed coordinates or text. It cannot establish a duplicate
click. The observation probes did not touch a native desktop.

A separate offline probe ran the real actor, Guardian and isolated executor
on the sheet and print preview layouts. Deliver one click, wait 60 ms,
then request another click on the same 184-pixel-wide button. Cross a quiet
screen and unrelated sync activity with one intended click versus two
requested clicks separated by a pause. Use the center again or move to
three quarters of the button width. Terminate without claiming a successful
task. Count the injector events, not the actor's proposals.

| Second target | One requested: exactly one delivered | Two requested: both delivered |
| --- | ---: | ---: |
| Same point | 4/4 | 0/4 |
| Shifted within the same button | 0/4 | 4/4 |

The existing unconfirmed-click check uses an eight-unit normalized radius.
The larger button is outside the small-control magnetic snap limit.
Neither elapsed time nor a change elsewhere establishes success. Simply
blocking the entire button would trade one error for the other. **Do not
enlarge the radius or infer repeat permission from the screen.** Record
[dispatched and applied mutations](../design/evaluation-and-benchmarks.md#matched-realtime-replay)
separately. The next experiment must distinguish an explicitly requested
repeat from retrying an already delivered action, and include nearby
distinct buttons, changed targets and successful recovery.

Local evidence identifiers (SHA-256 prefixes): frozen schedule
`609370a58321`, live decision ledger `de7576b39e57`. The material includes
synthetic screens, command categories and usage, not credentials or user
desktop content. The diagnostic is not a held-out release evaluation.

### Explicit repeats versus retries

**2026-12-27. Keep this capability opt-in.** A wider click exclusion radius
cannot express the difference between "once" and "twice, with a pause".
The [local Rust entry point](../design/protocol-and-host-integration.md#explicit-button-sequences)
lets a trusted caller supply the app, the first button and, optionally, a
second button and minimum gap. It does not infer intent from the wording of
an arbitrary goal. The planner still proposes every click. Only a successful
dispatch consumes a step, and a new observation cannot restore a spent one.
This is a correctness experiment, **not a general desktop speedup**.

#### Matched browser controls

The [previous 16 input probes](#repeated-activation-is-a-separate-risk)
reproduced exactly at `19118ab`: 8/16 matched the requested count.
The sequence path matched 16/16. Those probes intentionally ended without
claiming task success. For the next test, freeze three new first-party
Chrome layouts, the model scripts and order. Use the same text instruction
and initial pixels in each pair. Only the experimental executor receives
the structured limit. Alternate which build runs first. Separate counts
for commands reaching the executor, clicks sent via CDP and button events
accepted by the application. No native applications received input.

The table uses the **final** `a27a745` replay versus `19118ab`. The
scripted planner did not read the guard state. A successful operation
required `Completed`, exactly the requested DOM event sequence, at least
60 ms between clicks, no wrong-target attempts and no other input.

| Required outcome | Ordinary | Explicit sequence |
| --- | ---: | ---: |
| One click despite a second proposal | 6/16 | 16/16 |
| Two intentional clicks on the same button | 10/16 | 16/16 |
| Adjacent buttons, including reversed proposals | 0/4 | 4/4 |
| Correct order on wide buttons after wrong proposals | 0/2 | 2/2 |
| No third click after a requested pair | 2/2 | 2/2 |
| Recover after movement, replacement or disablement | 0/6 | 6/6 |
| **Completed operations** | **18/46** | **46/46** |

The first 32 pairs crossed two layouts, center versus shifted coordinates,
and no feedback, unrelated activity, a 160 ms delayed status or a status
that disappeared. With one click requested, the ordinary path delivered
26 clicks instead of 16. With two requested, it delivered 26 instead of
32. Both counts became exact. On the third layout, distinct button centers
were less than eight normalized units apart. The sequence used accessibility
identity, not distance. In both replacement trials the accessible name
changed under **byte-identical pixels**. The guard withheld the wrong
action and a later explicit decision succeeded after restoration.

Keep six negative controls separate: two premature terminals failed, two
simulated takeovers paused and two steering/stop cases paused, with no
second click in any of them. The ordinary path incorrectly completed both
premature terminals. One steering case returned failure instead of pause;
the affected layout varied between runs. This does not measure hardware
input latency.

Across the 46 completion pairs each actor sent 106 click commands and
made 204 scripted requests. Ordinary execution injected 84 clicks but
the pages accepted only 82: two attempted disabled buttons. The sequence
injected 76 and the pages accepted all 76. Image parts rose from 286 to
290; accessibility inspections rose from 738 to 838, and capture reads
fell from 716 to 686. These are measured counts, not a claim that extra
checks are free. `compare-desktop` returned `INCONCLUSIVE` on the scripted
completion cohorts. Do not count stops as successful completions.

#### Live decisions and follow-up

The six live pairs used the **earlier** `0f13053` implementation and
`19118ab`, a prewarmed `gpt-6.1-terra` client per task, standard policy,
isolated browser controls and an independent visible application counter.
There were no native clicks or microphone inputs. The two layouts ran in
separate windows. An initial credential-store wait ended before capture
or inference. After interruption the first three recorded pairs were
retained, including failures. Only the three unstarted pairs ran later.

| Window | Ordinary | Explicit sequence | Actor attempts, before / after | Image parts, before / after | Diagnostic verdict |
| --- | ---: | ---: | ---: | ---: | --- |
| Session markers | 1/3 | 3/3 | 5 / 8 | 10 / 18 | `INCONCLUSIVE` |
| Reading queue | 2/3 | 3/3 | 13 / 8 | 26 / 18 | `FAIL` on work |

In each window, both paths succeeded on one click. The two requested
repeats produced one application event each on the ordinary path and
two each with the explicit sequence. A two-button baseline failed before
its first model call; its cause was not captured. Do not attribute that
loss to the click check. One reading-queue baseline recorded an eighth
actor attempt rejected locally by the seven-call limit. Usage was available
on only 7 of 18 baseline attempts, versus 16 of 16 on the experimental path.
Actor attempts and image counts are not invoices.

On the three jointly correct inputs, executor duration went from 3,110
to 3,917 ms and 3,378 to 3,557 ms for single clicks, and from 7,110 to
5,084 ms for the ordered reading-queue pair. These clocks exclude startup
and authentication. The external click log starts earlier, so it cannot
supply the matching first-action clock. The reading-queue single-click
trial used four image parts instead of three: the candidate model also
asked for inspection. That is a measured work veto, not proof that the
guard caused the model to inspect. There are too few pairs for a latency
claim and no independent `main` or native release comparison.

**Post-run correction.** A separate regression switched the foreground
app after the last click. `0f13053` accepted `done` on that unrelated
screen. `a27a745` binds captures and inspections through completion to
the original app, window bounds and display generation, using the same
snapshot for masking. A same-app window move also fails closed. Recheck
decision age at dispatch, and do not retry an uncertain injector error.
The scripted controls were rerun after this correction, **not** the live
model pairs. App names, bounds and bounded accessibility snapshots cannot
identify indistinguishable windows or recycled rows. Free-form goals and
production defaults are unchanged.

Local SHA-256 prefixes: initial scripted schedule `10c868e8265f`, final
scripted schedule `93f6d8546aa6`, final ledger `e44cd2037617`, live
schedule `24342092ac5a`, live ledgers `95a048030b51` and `e1fadef06403`.
Only the candidate binary changed between scripted schedules.

### Button identity and inspection cost

**2026-12-27. Keep the identity check. Do not promote the image policy.**
These are two comparisons, neither against `main`. First compare the
[previous sequence implementation](https://github.com/Yanhu007/open-skydive/tree/a9cb3f22b320c6f277ef33435b8fed7fd2465676)
with [object binding](https://github.com/Yanhu007/open-skydive/tree/b051d89d6980110013af0db7fc0f9a646500d695).
Then hold object binding fixed and compare the same executor with and
without [conditional crop omission](https://github.com/Yanhu007/open-skydive/tree/675a744866c6c0f26932982d937ce07a4a69463f).
The latter applies only to the [explicit Rust API](../design/protocol-and-host-integration.md#explicit-button-sequences),
not requests from the HUD, MCP or a free-form goal.

#### Same pixels, different object

The former guard could reject a changed label or geometry but not an
identical new button or a replacement window in the same application.
`verify_uia` also read the frontmost tree without checking the bound
window. Bind the objects before planning, check the owner at the actual
hit point and constrain every verification read. An identity change
cannot transfer a remaining click. A provider without identity support
cannot run the sequence.

The first 33 scripted pairs used three isolated Chrome layouts, including
adjacent controls. The test provider distinguished browser targets and
DOM objects using CDP. The actor saw only ordinary pixels and accessibility
metadata. We checked the rendered PNGs, actual request WebPs, injector
calls, event recipients and the requested 60 ms minimum gap. The new
object looked identical even in the image sent to the model.

| Outcome, first schedule | Previous | Bound |
| --- | ---: | ---: |
| Correct operations, including recovery | 12/18 | 15/18 |
| Clicks delivered to a substitute in six permanent or temporary swaps | 6 | 0 |
| False completions on a replacement window, including `verify_uia` | 6/6 | 0/6 |
| Expected refusals and simulated pauses, separate from operations | 6/15 | 15/15 |

Both builds failed the same three movement cases. The script restored
the button and immediately clicked using a decision made while it was
displaced. Rejecting that stale decision was correct. A **separate**
33-pair schedule added a wait for new pixels in just those three scripts,
on both sides. The previous and final builds then completed 15/18 and
18/18 operations; refusal and pause checks passed 6/15 and 15/15.
Both used 87 scripted requests and 117 image parts for the operations.
No automatic retry, new sleep or relaxed pixel threshold was added.

#### AppKit transfer

Three fixture launches stopped at activation checks, including a change
of foreground application. No test clicks were sent in those attempts.
A background accessory launch then preserved the foreground in all 11
probe states. The primary `NSButton` had no usable `AXIdentifier`.
Retained AX references compared equal after
disable/enable, but not after an identical replacement. Replacing the
panel also changed its AX identity.

In 11 further pairs, a process-scoped adapter enumerated the fixture's
AX elements, compared them with `CFEqual` and supplied local identities
to the Rust executor. Only the fixture rendered its own view and handled
the coordinates via view hit-testing and `performClick`. The oracle was
the receiving window and button's recorded callback, not just the title.
All 78 recorded states kept the fixture inactive and the original
foreground unchanged.

Both builds completed **5/6** operations. The old build clicked the
substitute in two cases and accepted two replacement windows. The new
one did neither and passed all three refusal and both pause checks.
**Recovery still failed once:** removing and reinserting the original
`NSButton` produced a third AX identity. The old build had already
activated the wrong object; the new build withheld the second click.
Do not infer continuity from the pixels or count a safe stop as success.
This is native object evidence, not a global foreground hit-test, tagged
OS input or hardware takeover test. Windows UIA was cross-compiled and
linted, not exercised on a Windows desktop.

#### What a crop adds

An inline `inspect` still requests a fresh screen and accessibility
summary. After all authorized clicks have been delivered, the experiment
omits the 256 px crop only if the current lossless image is an unscaled
single display. A remaining click, a server-requested refresh after a
rejection, downscaling or an ordinary goal keeps it. Delivery is not
confirmation. The rule does not read a task name, label or result.

Freeze four layouts, scripts, order and application effects. The first
three screens were 720, 864 and 1,024 px wide; the fourth was reduced
from 1,600 to 1,280 px. The two new layouts put small status text near
the first button instead of across the screen. Compare the actual image
parts at the runner, not the number of local screen reads.

| Scripted cohort | Correct in both arms | Requests, before / after | Image parts | Crop parts |
| --- | ---: | ---: | ---: | ---: |
| Operations | 36/36 | 140 / 140 | 244 / 226 | 52 / 34 |
| No confirmation, scripted stops | 12/12 | 48 / 48 | 88 / 70 | 24 / 6 |

All 188 paired decisions had byte-identical current images. All 36
omitted crop appearances matched the corresponding full-frame pixels
exactly. All 40 retained crops were identical across arms. The unresolved
cases included absent, unrelated and withdrawn feedback. Each challenged
failure reused its observation once, so 18 fewer image parts there
represent nine omitted crops, not 18 fewer captures. The 36 operations
still used 365 local reads, 493 accessibility snapshots and 48 clicks
per arm. All three scripted `compare-desktop` reports were `INCONCLUSIVE`.

#### Live cost and decision quality

An initial launch timed out during setup before a frame or model turn.
After the local secure-input prompt cleared, the two frozen builds ran
the original schedule from the first unstarted pair. Use prewarmed
`gpt-6.1-terra`, standard policy and alternating order. Each layout
had one single click, one repeat and one ordered pair. Require the
requested application events and the correct visible count on the
deciding image. Two additional window-swap controls per arm stopped
without accepting results from the new window.

| Layout | Complete in both arms | Requests, before / after | Image parts |
| --- | ---: | ---: | ---: |
| Session markers | 3/3 | 8 / 8 | 17 / 15 |
| Reading queue | 3/3 | 8 / 8 | 18 / 15 |
| Planning board | 3/3 | 8 / 8 | 17 / 15 |
| Wide document | 3/3 | 8 / 8 | 16 / 17 |
| **Operations** | **12/12** | **32 / 32** | **68 / 62** |

**`compare-desktop`: `FAIL`.** The wide ordered pair went from six to
seven images. Neither build omitted a crop on that downscaled screen;
only the candidate model requested a final inspection. Do not attribute
this difference, or all six net savings, to the policy. Four unscaled
pairs had the same command categories and saved one final crop each.
Usage was available for 29/32 versus 32/32 attempts. The 8.8% reduction
in aggregate image parts is not a billing result.

Across the twelve jointly correct pairs, nearest-rank P50/P95 from
executor start to first correct application receipt were 1,650/2,029 ms
versus 1,680/4,070 ms. Verified return took 6,124/7,839 ms versus
5,508/6,751 ms. The slowest candidate first click preceded any inspection.
These clocks exclude authentication and include test instrumentation.
Each cohort has only one pair; the pooled P95 is the maximum. Neither a
reliable speedup nor a causal first-action regression follows.

To isolate interpretation, freeze **28 decisions** from the scripted
screens, including the downscaled layout. Give Terra the same action
history, accessibility text, prior image if present and an explicit
requirement for the visible count. Rotate three calls per decision:
include the crop, omit it and repeat the byte-identical inclusion request.
Only the crop and its caption vary. No commands were executed. Require
one `done` on confirmed screens and one `inspect` or positive `sleep`
otherwise. Reject malformed or mixed output.

| Evidence | Strict correct | Unscaled only | Confirmed | Unconfirmed | Images | Input / cached tokens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Include | 26/28 | 20/21 | 12/12 | 14/16 | 60 | 43,437 / 21,888 |
| Omit | 27/28 | 20/21 | 12/12 | 15/16 | 32 | 40,945 / 0 |
| Repeat inclusion | 27/28 | 20/21 | 12/12 | 15/16 | 60 | 43,437 / 21,465 |

All 84 reported usage. There were no proposed inputs or premature `done`
commands. Omitting the crop gained two decisions and lost one, **as did
repeating the original request**. The omission arm missed a pending
planning-board result. The duplicate calls also confound prompt-cache
comparisons. This does not establish a quality or cost advantage, and
the downscaled omission is a diagnostic only.

Local schedule / ledger SHA-256 prefixes: identity `8dbc0f41246e` /
`1ce1a39a3439`, re-observation `4db68ed44d24` / `0514389bce8c`, AppKit
`0ab35828c73e` / `58268488847a`, scripted cost `193e42942046` /
`f5491d2e6338`, live `3495ba5fd6c2` / `e8fe3b7a61cd`, frozen decisions
`e6bf9959096b` / `3c1346748260`. See the [next checks](../design/implementation-roadmap.md#general-desktop-optimization-goals).

### Recovery and late completion

**2026-12-27. Keep the safety changes opt-in. The live verdict is `FAIL`.**
Compare [the previous executor](https://github.com/Yanhu007/open-skydive/tree/239d10f5203dd3e7503f73ba43d71ea564b74804)
with the development build of [the identity and progress changes](https://github.com/Yanhu007/open-skydive/tree/b037660bc56ccaae571b6839996d0f20b53d41c8).
The [subsequent completion fix](https://github.com/Yanhu007/open-skydive/tree/fd21b8f228cbd81259662cb878c70705d258c311)
was tested separately, **not** in the live comparison. Neither comparison
is against `main`. No policy keys off the fixture, task, label or score.

#### When can the original action resume?

Stopping after two conflicting hits lowered scripted requests from 42 to
33 on six operations. It also lost **all three** late restorations: 3/3
to 0/3 across the sound desk, reading queue and adjacent controls. All six
expected refusals still passed. `compare-desktop` rejected the change.
A conflict count says nothing about whether the original object can return.

Instead, require a decision on newer pixels and the original object. Stop
early only on positive evidence that the original reference is invalid.
The [local receipt](../design/protocol-and-host-integration.md#explicit-button-sequences)
counts successful injector returns, not application effects. A lost return
leaves the remaining count unknown. Neither a count nor a new object grants
permission to click. A caller can check prior effects and obtain a fresh
authorization for just the outstanding step.

The first browser run stopped after seven pairs: the fixture could mistake
a newly authorized object for the retired one. Keep those records separate.
Track retirement by the removed object's CDP ID, not by a page-wide flag.
Repeat the same frozen schedule from the beginning. Check application
callbacks, receiving objects, the 60 ms minimum gap and actual request
images independently of the executor's progress report.

| Isolated browser, three layouts | Previous | Candidate |
| --- | ---: | ---: |
| Completed operations, including three ordinary goals | 24/24 | 24/24 |
| Requests / image parts on operations | 129 / 171 | 129 / 171 |
| Expected refusals | 18/21 | 21/21 |
| Simulated takeover or steering stops | 6/6 | 6/6 |
| Separate one-step authorizations | 3/3 | 3/3 |

The three missed refusals were clicks on a different host with a simulated
reused runtime ID. Binding the hit HWND as well as the UIA ID blocked all
three. This does not cover simultaneous reuse of both identifiers. On all
three lost-receipt controls the fixture received one click; the candidate
reported zero confirmed deliveries, unknown remaining steps and did not
retry. Across the 51 primary trials the baseline used 243 requests and
315 image parts, the candidate 213 and 270. Three separate one-step grants
added 12 decisions and 18 image parts per arm. The operation-only
verdict was `INCONCLUSIVE`; negative controls are not successful tasks.

In a separate 12-state AppKit probe the retained AX object's role remained
readable during movement, disablement and label ambiguity. Removal produced
`kAXErrorInvalidUIElement` (-25202), even after the same `NSButton` was
reattached. A timeout is not this error. In 12 paired scripts both builds
completed **5/7** operations and correctly stopped in all five negative
controls. Both reattachments lost their original identity. The candidate
stopped after three requests instead of six in each case. Two separate
one-step grants per arm then completed the intended callbacks, not the
original attempts. Primary requests / images were 49 / 63 versus 42 / 51;
the new grants added 8 / 12 per arm. All 88 distinct recorded panel states
kept the fixture inactive and the foreground unchanged. These were AX
reads of the fixture and panel callbacks, not global injection or physical
takeover. The [Windows probe](../design/evaluation-and-benchmarks.md#windows-button-identity-self-test)
was type-checked and linted for `x86_64-pc-windows-gnu`, **not run on a
Windows desktop**.

#### Where the first correct action waited

Freeze three new layouts (print studio, track notes, catalog), each with
a single click, repeat, ordered pair and reversed pair. Rotate six orders
of baseline, candidate and a repeat of the baseline executable. Use
prewarmed Terra, standard policy and isolated Chrome. First request hashes
matched within each group; subsequent histories could differ. One repeat
timed out at 150 seconds before a frame or decision. Preserve that row and
continue from the next group, without rerunning the first two arms.

| Live arm | Completed / scheduled | Requests | Images | Usage reports | Application clicks |
| --- | ---: | ---: | ---: | ---: | ---: |
| Previous | 11/12 | 34 | 68 | 30/34 | 21 |
| Candidate | 11/12 | 33 | 66 | 31/33 | 21 |
| Repeat previous | 11/12 (11 started) | 31 | 63 | 29/31 | 20 |

All 35 started tasks delivered the requested events in order, with the
correct visible count on the deciding screen. Neither failure was a missed
click. The candidate lost the print studio single click; the baseline lost
the reversed pair there. Their `done` commands arrived **8.664 s** and
**8.154 s** after the respective requests, already beyond the eight-second
frame limit. The gain cannot offset the loss. Catalog's ordered pair used
6, 7 and 7 images respectively: both the candidate and the repeat requested
a final inspection. This fails the work gate despite fewer images in total.
Missing usage precludes a billing comparison.

Nearest-rank P50 / P95 in ms, **ten common successes**. Start at the
executor, excluding login and prewarm. Associate the action with the last
matching request that actually produced the first application receipt.
Earlier rejected proposals belong in the first interval.

| Interval | Previous | Candidate | Repeat previous |
| --- | ---: | ---: | ---: |
| Start to relevant request | 176 / 12,541 | 184 / 191 | 177 / 195 |
| Request to ready command | 2,340 / 6,953 | 2,557 / 3,910 | 2,127 / 3,339 |
| Ready to application receipt | 94 / 121 | 92 / 105 | 100 / 108 |
| **Start to first correct action** | **2,622 / 19,596** | **2,774 / 4,190** | **2,414 / 3,614** |
| First action to verified return | 5,831 / 11,209 | 5,397 / 10,365 | 5,777 / 8,224 |
| **Start to verified return** | **8,667 / 30,805** | **9,010 / 14,446** | **8,191 / 11,366** |

The candidate's request-to-ready interval accounts for **91%** of total
time to first action on these ten trials. It includes transport, inference
and actor work, not just model generation. Local checks and dispatch account
for 3%. One baseline track-notes repeat lost its first proposed click to
expiry; the repeated baseline did not. Here P95 is the maximum and each
cohort has one trial. Neither the shorter tail nor the slower medians
establish a causal change. Do not shorten local safety checks to chase it.

The [four replay intervals](../design/evaluation-and-benchmarks.md#matched-realtime-replay)
also reconcile per sample in 30 text readiness and 29 standard timed
model-path replays. Do not add percentiles. All 30 readiness and 36 standard
trials passed in both builds with identical per-case work (100 requests /
146 images and 110 / 199). Six stop controls and one zero-model route have
no model intervals. Both offline comparisons were `INCONCLUSIVE`.

#### Verify an expired result, never replay the action

Once all authorized clicks have returned successfully, reject an otherwise
valid but expired `done` and request a fresh inspection **once**. Require
a new decision on a newly captured frame from the bound window. Keep the
original deadline, step budget, final capture and cancellation checks.
This changes neither ordinary tasks nor pending clicks.

Use the same scripted decisions on three layouts, delaying selected
terminals by 8,120 ms in real time. Count the first schedule as recorded:

| Scripted outcome | Before | With recheck |
| --- | ---: | ---: |
| Timely completions | 3/3 | 3/3 |
| Late terminal after one or two clicks | 0/6 | 5/6 |
| Completion despite a proposed extra click | 0/1 | 1/1 |
| **All intended operations** | **3/10** | **9/10** |
| Requests / images on operations | 22 / 33 | 33 / 53 |
| Expected stops, separately | 4/4 | 4/4 |
| Requests / images on stops | 8 / 12 | 11 / 20 |

The extra click was rejected, not dispatched. That rejection triggered
its normal inspection, distinct from the one allowed for terminal expiry.
A second expiry, an outstanding step and a window swap did not complete.
On withdrawn feedback the scripted runner failed after reinspection; this
does not prove a live model would interpret the screen correctly.

On the last pair the candidate had two receipts but no new decision after
requesting inspection. The baseline had no initial frame. Secure input was
active at the subsequent check. A **separate** repeat of that pair with the
same plan, binaries and order delivered exactly two events on each side.
The baseline failed at expiry (4 requests / 6 images); the candidate
finished on a new frame (5 / 8). Do not replace the original failures or
call this a live recovery rate. `compare-desktop` was `INCONCLUSIVE`.

Local schedule / ledger SHA-256 prefixes: rejected cutoff `0331baac444a` /
`6c2a0b2a62d1`, interrupted fixture `ba1a4dacc071` / `8b153bd4f573`,
corrected fixture `44f8c170b4f1` / `c7288f39b233`, AppKit `39858987905e` /
`d7fa75cbe0c1`, live `4bae1dee517a` / `594eac316a9c` + `3592cea6df8e`,
expiry `6992893c742f` / `c4732274714c`, separate repeat `9f24ff775372`.
See the [next comparison](../design/implementation-roadmap.md#general-desktop-optimization-goals).

### First input request timing

**2026-12-27. Keep WebSocket as the default. Do not claim a general speedup.**
The previous study measured 91% of aggregate first-action time inside
one interval. The [new probe](https://github.com/Yanhu007/open-skydive/tree/65d1b8cd54dea1d07def297d4b3325c92bcf1e2b)
splits that interval on the request whose command actually reached the
fixture. It does not equate the first line, a hover or the end of the
response with the first correct action. It changes neither prompts nor
input authority. The [SSE fix](https://github.com/Yanhu007/open-skydive/tree/e729925c91946e682a318b2d6d2ba40fd64a87b8)
followed the live task comparison and was measured separately.

#### Live task comparison

Freeze three new first-party Chrome layouts: a portrait field log, a
dark pattern editor and a wide inventory panel downscaled for the model.
Each has a single click, a single click with feedback delayed by 1,050 ms,
an ordered pair and an intentional repeat. Rotate all six orders twice
across the [parent of the expiry change](https://github.com/Yanhu007/open-skydive/tree/b037660bc56ccaae571b6839996d0f20b53d41c8),
the instrumented candidate and another run of the parent binary. Each
task starts a new prewarmed Terra client. Hold the standard policy,
60 ms minimum gap and first request fixed within each group. Require the
right application events and visible count on the full WebP **used to
decide** `done`. Match decoded pixels to independent renders of ready,
processing and both count states, not the page state at audit time.

| Live arm | Verified | Requests / images | Usage reports | First correct P50 / P95, ms | Verified return P50 / P95, ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Parent | 12/12 | 33 / 63 | 33/33 | 1,766 / 2,257 | 5,233 / 5,771 |
| Candidate | 11/12 | 32 / 62 | 30/32 | 1,644 / 1,763 | 5,368 / 7,974 |
| Repeat parent | 12/12 | 33 / 63 | 31/33 | 1,699 / 1,786 | 5,640 / 7,980 |

All 54 requested clicks reached the right controls in order. On the
delayed inventory task the candidate issued `inspect` with the click
and finished on a screen still showing `Processing...`. Both parent
runs saw the same processing image, waited, then saw `Applied: 1`.
The candidate's later local capture also showed the result, but that
image could not have informed its decision. This was **not** an expired
frame. Neither an extra inspection nor the timing probe has been shown
to cause the failure. Do not special-case the text or layout.

`compare-desktop`: **`FAIL` on first pass**. All other gates were
`INCONCLUSIVE`. Count all starts: pooled requests per success were
2.75 / 2.91 / 2.75 and images 5.25 / 5.64 / 5.25. The lost cohort has
no candidate success denominator. The table times only the eleven common
successes from executor start through the first callback and final return,
excluding authentication setup and prewarming. P95 here is the maximum.
The candidate reached the first callback sooner than the parent in nine
of eleven pairs but verified sooner in only four.

#### What the 91% contained

This is a **new** sample, not a reconstruction of the preceding ten
trials. Request to ready accounted for 15.337 of 17.923 aggregate seconds
to first correct input (85.6%). All eleven matched first inputs used a
pooled WS connection, one transport attempt and a newline. The
[monotonic boundaries](../design/evaluation-and-benchmarks.md#first-input-request-timing)
sum exactly per sample. Percentiles below are taken after grouping each
sample's intervals.

| Candidate request to ready | P50, ms | P95, ms | Share of aggregate interval |
| --- | ---: | ---: | ---: |
| Preparation, auth, transport setup and WS write | 0.727 | 0.828 | 0.05% |
| Write complete to first WS text message | 802.623 | 1,140.703 | 59.56% |
| First message to first nonempty output delta | 412.037 | 529.072 | 28.15% |
| First delta to delta completing the mutation | 138.925 | 242.651 | 12.22% |
| Waiting to flush an unterminated line | 0 | 0 | 0% |
| Final parse, actor queue, policy and delivery | 0.212 | 0.611 | 0.02% |
| **Request to ready** | **1,418.511** | **1,539.157** | **100%** |

The two intervals before output text together accounted for **87.7% of
request-to-ready** and **75.1% of time to first correct input**. They
include network, gateway, provider and local receive work. A client
timestamp cannot tell how much was model compute. Removing Guardian or
shortening pointer preflight would not address this wait.

#### Same inputs over two transports

Reconstruct the twelve first requests from their original WebPs and
instructions. Verify the exact JSON digest **before** transport framing.
Rotate WS, HTTP SSE and an independent repeat WS pool, keeping each client
alive across tasks. Count three additional priming calls separately.
Score exactly one left-click proposal on the requested first button,
without another mutation, parse error or terminal. **Execute nothing.**
These are proposals, not task successes or executor clocks.

| Transport, twelve fixed requests each | Correct proposals | First text P50 / P95, ms | Parsed mutation P50 / P95, ms | Tail flushes |
| --- | ---: | ---: | ---: | ---: |
| WS | 12/12 | 868 / 1,441 | 967 / 1,566 | 2 |
| HTTP SSE | 12/12 | 946 / 1,160 | 1,018 / 1,256 | 2 |
| Repeat WS | 12/12 | 961 / 1,708 | 1,080 / 1,745 | 1 |

All 39 calls reported usage. The twelve scored requests per arm used
16,206 input tokens, 16,170 cached. HTTP beat the first WS pool to a
parsed mutation on 4/12 inputs and the other on 6/12. The paired median
HTTP difference changed sign (+76.5 ms versus -77.7 ms). An HTTP response
header already includes some upstream waiting: comparing just the time
from headers to body with the time from WS write to first message would
be misleading. These highly cached one-step results do not justify a
transport switch or a billing claim.

#### A reproducible SSE wait

The fallback previously kept reading until HTTP EOF after
`response.completed`. A final DSL line without a newline could wait
for a trailer or consume text beyond the completed response. A loopback
regression kept the body open and sent extra text after completion. It
timed out before the fix. Now the client flushes only the original line
and retains the terminal usage. No partial delta triggers early execution.

Drive the actual client, actor and executor against a loopback pixel
policy using the 30 readiness inputs. Split the command into two deltas
18 ms apart; emit completion 38 ms after the last delta. In the held
case delay the trailing SSE sentinel another 180 ms. Reverse the order
of the four conditions on the second build. No real provider is involved.

| Request to ready, P50 / P95 in ms | Before | After |
| --- | ---: | ---: |
| WS, newline | 85.2 / 86.9 | 84.6 / 86.2 |
| WS, tail | 125.6 / 127.0 | 124.4 / 125.5 |
| HTTP SSE, tail | 126.6 / 128.1 | 124.7 / 126.1 |
| HTTP SSE, tail and held trailer | 308.6 / 311.2 | 125.0 / 126.5 |

All 240 attempts passed, with 100 requests and 146 image parts per
30-input condition. All 30 held cases improved. Median paired tail wait
fell by 182.5 ms; the ordinary SSE control changed by only 0.5 ms. The
held condition's first-correct P50 moved from 654.5 to 460.2 ms and
verified return from 845.3 to 636.1 ms. This removes an artificial,
reproducible stall. It cannot explain the live WS results. All four
automatic verdicts were `INCONCLUSIVE`.

#### Guard and generalization controls

Run the same three layouts with a scripted planner. The
[pinned main](https://github.com/Yanhu007/open-skydive/tree/4159b98ca512a7c20124530ee3d4456c18f56158)
has no explicit sequence API, so compare **ordinary** requests separately.
The instructions and initial images match; the builds' system prompts
differ. Main completed 12/12 (45 requests / 78 images). Both the
[previous PR head](https://github.com/Yanhu007/open-skydive/tree/652e12fe75dcd58aa0df7921f5fee98ecf95cbfd)
and the probe completed 9/12 (45 / 66). All three intentional repeats
lost their second click to the unconfirmed-activation guard. The script
then said `done` with only one callback. **First pass failed against
main**; fewer images do not compensate. This predates the probe. Do not
turn an arbitrary text instruction into authority to repeat.

With the explicit request, the expiry parent completed 12/15 (51 / 75).
The previous head and probe both completed 15/15 (54 / 81): one extra
decision per deliberately expired result, no extra input. Each arm also
passed six separate steering/stop and simulated takeover checks (9 / 12).
The ordinary and explicit probe comparisons against the previous head
were `INCONCLUSIVE`, as was the explicit comparison against the parent.
The usual 30 readiness and 36 standard offline replays also matched the
previous head on every outcome, request count and image count. None of
these controls replaces native acceptance.

Local SHA-256 prefixes, schedule / first ledger: ordinary `3d36c3551491`
/ `c6f82b7609c8`, explicit `6b412b71fed1` / `235a13ed8d87`, live
`5996dc426477` / `a79273de0bfd`, frozen transport `a642c4cbd0b3` /
`b679a7026ad2`. Loopback plans before / after: `a6a1fa3e0c5a` /
`249f0598edee`. See the [next comparisons](../design/implementation-roadmap.md#general-desktop-optimization-goals).

### Button intent and completion evidence

**2026-12-28. Correctness changes on an opt-in path, not a desktop speedup.**
Compare the [previous PR head](https://github.com/Yanhu007/open-skydive/tree/796373f4ed18d070fc860c01df486d6756844c9f)
with the [local request and receipt change](https://github.com/Yanhu007/open-skydive/tree/a08bac247fd976dd5eae04c2ec683593ca2fd58b).
The [takeover follow-up](https://github.com/Yanhu007/open-skydive/tree/18883a0d6731cf4ca21ede602b96d0ada108b795)
was measured separately. All pages are first-party Chrome fixtures controlled
through CDP. No native input, microphone or MiniSkydive client was involved.
This is a regression study, not a release comparison against `main`.

#### What the caller knows

On three layouts, hold goal text, initial pixels and planner commands fixed.
Alternate ordinary text and a [structured local request](../design/protocol-and-host-integration.md#explicit-button-sequences).
Score the receiving button objects, order, number of callbacks and a
minimum gap of 60 ms. Require the right count in the deciding WebP and
in the application. Steering plus stop and simulated takeover are separate
controls, not successful operations.

| Scripted operations | Ordinary text | Structured request |
| --- | ---: | ---: |
| One click, then another proposal at the same point | 3/3 | 3/3 |
| One click, then a shifted proposal inside the same button | 0/3 | 3/3 |
| Two clicks at the same point | 0/3 | 3/3 |
| Two clicks with a shifted second point | 3/3 | 3/3 |
| Ordered pair or a third proposal after a pair | 6/6 | 6/6 |
| **Exact completion** | **12/18** | **18/18** |

Both arms recorded **30 callbacks, 75 requests and 114 image parts**.
Three missed repeats and three extra clicks cancelled out in the totals.
Even the recorded status was `Completed` in all 36 attempts. The earlier
four-arm control reproduced 12/18 on both text paths and 18/18 on both
typed paths. The gain comes from preserving information already known
to the caller, not a better model or a new ability to infer intent.
The typed path paused on 6/6 interruptions; ordinary text paused on 4/6
and returned failure on two steering cases. Neither issued another click.
The ordinary exact-count problem remains open. Do not widen or remove
the proximity guard on this evidence.

#### A pending screen is not a receipt

Use four layouts: stock intake, itinerary, pattern editor and article
reader. Two require downscaling. A scripted decision observes a result;
change the page while it is deciding, then inspect what the executor
does with `done`. A late local screenshot is not evidence the model saw.
The new path challenges a changed feedback region or a busy window
**once**, sharing the expiry budget. It neither decodes the fixture text
nor treats stable pixels as proof of application success.

| Required outcome | Previous explicit path | With receipt check |
| --- | ---: | ---: |
| Stable result, unrelated update or moving ticker | 12/12 | 12/12 |
| Pending to applied, with or without a proposed retry | 0/8 | 8/8 |
| Refuse withdrawal, second change, persistent busy, window swap or expiry after a challenge | 4/17 | 17/17 |
| Pause on takeover at the inspection boundary | 0/4 | 4/4 |

Each arm delivered one click per case. The old arm finished the last
four before reaching the takeover trigger. On the 12 stable or unrelated
controls, both used 24 requests / 36 images. Across all 20 intended
completions, work rose from 40 / 60 to 52 / 92. The four retry proposals
after refresh were rejected without restoring a click; this rejection
can itself cost another observation.

Pixels alone accepted all four static pending results. In a separate
24-pair test, use the document root's `aria-busy` as a **fixture** window
signal, not an assertion about native AX or UIA. Equal decision pixels
distinguished neither a cleared flag from a lost one nor an idle window
from one that became busy. Pixels alone passed 8/12 completions and 0/12
expected refusals; the combined check passed 12/12 of each. An unrelated
busy child did not cause a refresh. Applications without a window signal
can still show an unchanged intermediate state. Native coverage is unknown.

#### Three-way live regression

Rotate all six orders twice: previous build, candidate, independent repeat
of the previous binary. Use explicit requests, standard Terra policy, low
initial effort and a newly prewarmed client per task. Each layout has one
click, a repeat and one click with a 1,050 ms delayed result. Verify
identical initial WebPs per triple, matching first-request digests where
available and decoded decision pixels against reference renders. Count
every start. Times are nearest-rank milliseconds on the **ten common
successes**, from executor start to the first callback and verified return.
They exclude login and prewarm. P95 here is the maximum.

| Live arm | Verified | Requests / images | Usage reports | First correct P50 / P95 | Verified return P50 / P95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Previous | 11/12 | 31 / 56 | 27/31 | 2,017 / 2,689 | 5,812 / 8,603 |
| Candidate | 11/12 | 32 / 61 | 31 + one unknown | 1,926 / 6,175 | 5,618 / 18,942 |
| Repeat previous | 12/12 | 32 / 57 | 32/32 | 1,855 / 5,697 | 6,112 / 10,296 |

The previous build completed one stock task on `Processing...`. The
candidate challenged three such proposals and saw `Applied: 1` on the
next decision, without another click. The fourth delayed task waited
normally. The repeat baseline also completed all four, by waiting.
This does not establish a general success-rate gain.

On the stock single-click task the candidate process was terminated after
90.98 s with only the initial runner input and **no callback**. The cause
is unknown. Keep this failure and the six earlier starts; run only the
remaining 29 in the frozen order. The table includes one observed request
and image for that start, not an inferred provider charge or retry count.
All 47 recorded clicks reached the intended buttons. The raw plan's
`path` label incorrectly said `scripted`; its live flags, empty scripts,
desktop protocol and actual runner identify the prewarmed path. Normalize
that label only in the diagnostic comparison, not the original ledger.

`compare-desktop`: **`FAIL` against both baseline runs** on first pass
and work per success. A gained task cannot offset a lost one. Against
the first baseline, four matched tasks used more images and a fifth
used one more request. Total charges are unknown. The two medians improved by only
4.5% and 3.3%, and both tails grew. On the slowest first click a retry
preceded the useful request, which began 4.616 s into the task. On the
slowest completion, 16.209 s elapsed after the first click, including
an 8.199 s gap between the second delivery and `inspect`. That task had
**no** completion challenge. Neither delay isolates provider compute.

#### Stop before the next request

In the live-study build, a physical-input flag stopped new clicks but
an acknowledgement or refreshed inspection could still start a model
turn. Repeat with the **same binary** against the follow-up on the four
pages, alternating order. These are scripted flags and requests.

| Trigger, four pairs each | Requests before / after | Image parts before / after |
| --- | ---: | ---: |
| Takeover after delivery | 8 / 4 | 12 / 4 |
| Takeover at completion refresh | 12 / 8 | 24 / 12 |
| Steering and stop | 4 / 4 | 4 / 4 |

Both paused 12/12 times with one callback. The fix removed one subsequent
request in each of eight takeover cases. Both completed 16/16 operations
with 48 requests / 80 images and refused all eight unstable results.
The ordinary readiness and standard replays also matched the previous
PR head on every outcome and request/image count (30/30 and 36/36).
The scripted completion verdicts were `INCONCLUSIVE`. No new live-model
or physical takeover latency claim for the follow-up.

#### Socket history without desktop input

Reconstruct the [previous study's](#same-inputs-over-two-transports)
twelve first requests, verifying serialized payload digests. Rotate a
newly prewarmed socket, a previously used socket and a second independent
used socket. All arms use the same client implementation. The two reused
clients stay alive across requests. Count three priming calls separately.
A setup failure before any model request was retained; the unchanged
plan then ran once. All 39 model calls reported usage.

Score one correct left-click proposal with no other mutation, parse
error or terminal. **Execute nothing.** Measure only the nine triples
with correct proposals and the expected pooled WS route in one attempt.
Times start after prewarming. The median separate setup cost on a new
socket was 1,373 ms. Do not add medians to estimate end-to-end time.

| Socket history | Correct proposals | First text P50 / P95, ms | Parsed mutation P50 / P95, ms | Cached / input tokens on all 12 |
| --- | ---: | ---: | ---: | ---: |
| New prewarm | 11/12 | 1,467 / 1,850 | 1,542 / 1,943 | 12,128 / 16,206 |
| Used | 10/12 | 1,086 / 1,465 | 1,209 / 1,581 | 10,711 / 16,206 |
| Repeat used | 12/12 | 1,035 / 1,221 | 1,132 / 1,327 | 12,334 / 16,206 |

The new socket had one parse error. The first used pool had one response
without a parsed mutation and one with an additional click. Both used
pools reached a parsed mutation sooner on 9/9 common inputs; median
paired savings were 318 and 390 ms. Only **two** triples matched on
cached tokens. A socket marked `reused_ws` can simply be prewarmed;
the trial schedule, not that label, establishes prior service. Keep
the current pool. Do not issue dummy inferences or promote a proposal
clock to a task speedup. See the [next comparisons](../design/implementation-roadmap.md#general-desktop-optimization-goals).

Local SHA-256 prefixes, plan / ledger: four-arm intent `69fdb4e6c797` /
`efc8414a5aaf`, pixels `42f2c6dbabaa` / `e9864fa82fef`, matched count
`b43b2efeb8af` / `b74ff2fdb070`, window activity `d8983942e379` /
`4f5b654467c9`, transfer `d5512d538574` / `218759599775`, live
`6d81081de449` / `e46f9ef9a577` plus `933872126d53`, takeover
`47d0491c9f40` / `3e701c4fe5b8`, sockets `e17dffd40cbf` / `b10ba7df800d`
(setup only `12a7be2790a8`).

### Socket history and long tails

**2026-12-28. Keep the pool. Fix abandoned streams. Do not claim a task
speedup.** The [integration build](https://github.com/Yanhu007/open-skydive/tree/a1fd962e77f0d5b222dc18738c81614fa72f4d7c)
combines `db2b642` with `main` at `4159b98`. Independent outcome checks
now participate in interruption, call counts and replay. A reviewer cannot
dispatch commands. A challenged completion does not pass on an empty
retry. An empty settlement is not a new steering instruction. Typed
button limits and the original window still apply.

The [instrumented build](https://github.com/Yanhu007/open-skydive/tree/f28d7d5f05703723139d69cf0a0958637c62948e)
records [request boundaries](../design/evaluation-and-benchmarks.md#request-lifetime-and-cancellation)
even when an attempt has no mutation, fails, or is dropped. Each socket
counts completed response boundaries. Neither handshake nor ping advances
the count. The three builds matched on all 30 readiness and 36 standard
offline replays, including requests / images (100 / 146 and 110 / 199).
These comparisons were `INCONCLUSIVE` for promotion.

#### A blocked next request

An unfinished WS turn owns the pool lock. A producer previously noticed
a missing receiver only when it tried to send another item. A silent
provider could therefore block the next request long after the first
consumer had left. The client now races the entire request against channel
closure. It returns `ReceiverClosed`, drops the unfinished socket and
does not retry the abandoned call. A consumer deliberately draining
usage is still live.

On loopback, acknowledge the first request at the test server, then
hold back completion. Drop the receiver either before any delta or after
it receives one complete `press` line. Start a second request on a clone
of the same client. In the live-receiver control, collect completion and
usage before the second request. Rotate order and run six pairs per cell.
No proposed command is executed.

| Held completion | Consumer leaves | Next request P50 before / after, ms |
| --- | --- | ---: |
| 160 ms | Before first delta | 163.1 / 0.9 |
| 160 ms | After first mutation | 163.4 / 0.8 |
| 480 ms | Before first delta | 483.5 / 1.9 |
| 480 ms | After first mutation | 483.2 / 1.9 |

All 24 interrupted pairs improved. Both builds sent exactly two requests
per trial; only the replacement's own result reached its consumer.
The fix required a fresh connection in those 24 trials. All 12 live
controls retained their usage and reused the same socket. A real TLS
handshake is not free. This does **not** explain the earlier 90.98 s
timeout or show a faster active inference.

#### Two windows of proposal timing

Reuse the [earlier twelve first inputs](#socket-history-without-desktop-input),
not their old request digests: the integrated system prompt changed.
Freeze the rebuilt JSON hashes before running. In each process, use
Terra at low effort with one image, rotate all six orders twice, and
reverse the case order in the second window. Each window has three
unscored priming calls plus 36 scored calls. This is an experiment only:
production does not issue a priming inference.

All 78 calls returned usage, with one WS attempt each. Prior responses
were zero on each new prewarm and 1 through 12 on each used socket.
Count a correct proposal only for one left click on the requested first
button, no extra mutation, parse error or terminal. **Execute nothing.**
All 72 scored first clicks were on target, but 15 responses contained
a second click before another observation. They fail the one-step rule,
even if a later click was part of the overall request.

| Window | Correct: new / used / repeat used | Common correct | Also identical input and cached token counts |
| --- | ---: | ---: | ---: |
| 1 | 7 / 9 / 10 of 12 | 6 | 0 |
| 2 | 10 / 11 / 10 of 12 | 8 | 8 |

In window 1, the first call of 11/12 triples reported no cached tokens
while both later calls reported cache hits. The six common successes are
not a cache-controlled estimate. In window 2 every arm reported 20,070
cached out of 20,106 input tokens over its twelve scored calls. On the
eight eligible triples, the following times exclude prewarm. P95 is the
maximum. Compute each clock separately, in milliseconds.

| Socket | First text P50 / P95 | Parsed mutation P50 / P95 | Request end P50 / P95 | Earlier mutation than new |
| --- | ---: | ---: | ---: | ---: |
| New prewarm | 1,847 / 2,250 | 2,164 / 2,572 | 2,180 / 4,783 | - |
| Used | 1,251 / 1,902 | 1,332 / 2,257 | 1,849 / 3,904 | 7/8 |
| Repeat used | 1,289 / 1,854 | 1,453 / 2,184 | 1,560 / 3,062 | 8/8 |

Median paired savings to a parsed mutation were 664 and 513 ms. Median
new-socket prewarm was another 1,345 ms, measured separately. The two
slowest first mutations in window 1 were on used sockets: 17.990 and
24.681 s. The latter waited 23.315 s for the first response message.
In a different request 5.134 s elapsed **after** the first mutation,
including further proposed clicks and terminals. These are distinct
waits. None isolates provider compute. A matched result in only one
window is insufficient to change the pool policy.

#### Does the first callback predict verified completion?

Run the same instrumented binary in both arms. Use a fresh session and
prefix for each task. Prewarm a new socket per task or carry a single
pool between tasks, prewarming if necessary. The first pair is setup
only: new prewarm timed out after one callback (10 requests / 17 images);
carry completed (3 / 5). Keep both in the ledger. Alternate which arm
goes first on the six scored pairs.

Use three new first-party Chrome layouts: trail map, wide color palette
and card index. Each has a single click with 1,050 ms feedback delay
and an explicit two-click request with a 60 ms minimum gap. The isolated
injector can only click the test page. Require the requested DOM callbacks
on the original objects, correct order and spacing, `Completed`, the
right visible count in the deciding actor and reviewer images and the
final application state. Decode and compare the actual WebPs against
independent renders; a page may change while the request is in flight.
The scripted dry run delivered 6/6 in each arm with 21 calls and 36 image
parts. Only live runs have independent model review.

| Live Terra | Verified | Received clicks | Runner requests / images | Usage reports | First callback P50, all starts |
| --- | ---: | ---: | ---: | ---: | ---: |
| New prewarm | 3/6 | 9/9 | 43 / 76 | 29 | 2.439 s |
| Carry | 3/6 | 9/9 | 44 / 78 | 31 | 1.582 s |

All first requests matched within pairs. All six carry requests used
previously served sockets and reached the first callback sooner. The
table includes failed tasks for this diagnostic only. **One pair**,
the delayed card-index task, completed in both arms. Its first callback
moved from 2.010 to 1.582 s but verified return moved from 7.787 to
7.850 s. Its first requests differed in cache coverage. Do not estimate
completion percentiles or a causal speedup from one pair.

`compare-desktop`: **`FAIL` on first pass**. Carry gained both trail-map
tasks but lost the palette and card-index repeats. The other gates were
`INCONCLUSIVE`. Five failures reached the eight-turn limit. One further
actor call hit the local ten-call cap; count that runner input without
claiming it reached the provider. The other 86 calls comprised 60 with
usage and 26 dropped streams. None reported `receiver_closed`. The
observed charges are incomplete. The two socket arms are not before
and after the cancellation fix.

The six failures made **51 client calls after the last required callback**
versus 17 on the six successes. Of those 51, **44** already contained the
correct visible count. Eight further click commands reached the executor
on failed tasks; none reached a button. Median time from last required
callback to return was 27.056 s on failures versus 5.777 s on successes.
This locates the delay, not its cause. The ledger cannot attribute every
withheld claim to a particular review finding. Do not accept a count or
an injection receipt as proof. [Next: separate post-delivery decisions
and review outcomes](../design/implementation-roadmap.md#general-desktop-optimization-goals).

Local SHA-256 prefixes: loopback source `b02c14607d3e`, before / after
`95f957ae8b0b` / `88dd7321150d`; proposal plan `9d29a4ba1edb`, windows
`2da8e3cfe6d0` / `ce0153e82128`; browser plan / ledger, dry
`5948691edbf7` / `0deb8282c06c`, live `3ae6e1a99293` / `45fbe8b73b16`.

### Post-delivery evidence and repeated input

**2026-12-28. Verdict: `FAIL`.** The [review change](https://github.com/Yanhu007/open-skydive/tree/406a725f91ff424ef0cdfec05dd63d277b57e0fc)
keeps a stale frame from reopening a disputed result. It does not
establish a speedup or prevent every extra action. Keep the current
defaults and the [five gates](../design/evaluation-and-benchmarks.md#automatic-desktop-verdict).

#### What the earlier browser ledger can establish

Recheck the 12 scored starts, keeping the setup pair separate. Match
the current full WebP to independently rendered states, not the final
DOM, crop or screen captured after `done`. Of the 51 client calls after
the last required callback on failed tasks, 44 were actor requests and
seven were reviews. The expected count appeared in 39 actor images and
five review images.

On 30 of the actor calls the full image was byte-identical to the most
recent review image. Seven reused the actor capture timestamp; 23 had
new timestamps. During those 30 calls the executor saw ten inspections,
four click proposals, one sleep and 15 intervals with no ready command.
No extra click reached these scoped buttons. All three repeat pairs had
identical review request bodies within each pair but different final
outcomes. The old ledger did not record verdicts; a repeated image does
not identify the reviewer's answer.

#### Rejection, inspection and actual change

An acknowledged `inspect` or `verify_uia` used to count as an interaction.
A different WebP encoding or a caret blink could then reopen a rejected
claim. Even an older image could qualify after an acknowledged action.
An AX reply could also displace the reason for the rejection in the next
actor request. The [new rule](../design/protocol-and-host-integration.md#another-look-after-an-independent-rejection)
retains the correction and checks timestamps separately from image changes.

Drive the real session actor and in-memory protocol with scripted commands
and synthetic successful receipts. After a mutation and a rejected claim,
send an inspection, local assertion, wait or another input, then offer
the claim again. Deliberately let the second checker say `verified` even
on a replay: the test asks whether that second check was eligible. Also
test independent refusals on withdrawn and wrong-target results. Record
every deciding image, ordered role, signal and dispatched command. No
native inputs, provider charges or model-quality estimates in this test.

| Frozen sequence set | `main` (`4159b98`) | Prior PR (`488c98d`) | Candidate (`406a725`) | Requests / images, prior to candidate |
| --- | ---: | ---: | ---: | ---: |
| Three archived browser layouts | 68/102 | 68/102 | 98/102 | 604 / 1,070 to 574 / 1,010 |
| Three separate panels: dispatch, music, photos | 69/102 | 69/102 | 99/102 | 609 / 1,080 to 579 / 1,020 |

Each set contained 24 positive and 78 negative sequences. In each set,
18 stale or equal-time releases and 12 releases on re-encoding or unrelated
caret motion fell to zero. Every previously correct sequence stayed correct.
Four and three legitimate changes after waits respectively were still
missed. A simpler whole-screen filter missed **12** positives on the first
set, including eight regressions. Reject it. The retained rule can also
recognize an update in the preceding input's response area on the first
acknowledged inspection. No label, fixed location or new threshold is used.

**Limits.** On three more panels a changing progress indicator still fooled
two of three inspection paths when the scripted reviewer was wrong. Overall
the moving-feedback controls went from 15/18 to 16/18. In a further 12
pairs the legend changed the meaning of the **same pixel differences**.
The scripted second verdict was always positive. Both builds scored 12/24.
This is a counterexample to using motion as a semantic oracle, not an
estimate of Terra accuracy. Do not extend the inspection rule to passive
waits or accept a receipt as proof.

#### Two live windows with categorical decisions

Use one [pinned macOS lab executable](../../README.md#reuse-keychain-access-in-local-macos-experiments)
(`d04e8f4afbf9`) in separate processes. One explicit authorization was
followed by two successful non-interactive access checks. Neither required
another device login. Normal live runs cannot display Keychain dialogs.
An offline readiness run overlapped authorization and scored 3/30; 26
starts never reached the runner. Retain it separately. This is consistent
with the secure-input capture hold, not a measured reason for every loss.
In a separate quiet window the previous and candidate builds both passed
30/30 with 100 calls and 146 images. The standard offline replay matched
all 36 earlier rows. Neither offline comparison qualifies for promotion.

Freeze one cold round per live window using `gpt-6.1-terra`, synthetic
images and the unchanged fixture oracle. Each live check records its
[role, verdict and terminal disposition](../design/evaluation-and-benchmarks.md#matched-realtime-replay).
Keep all starts. No real desktop, microphone or physical takeover result
is implied. Do not pool profiles, windows or the repeated toggle inputs.

| Window | First pass | Requests / images | Usage reports | Dropped / missing end callback |
| --- | ---: | ---: | ---: | ---: |
| `bench-realtime --readiness --runs 1 --live` | 27/30 | 148 / 257 | 130 | 17 / 1 |
| `bench-realtime --runs 1 --live` | 19/36 | 228 / 396 | 179 | 47 / 2 |

**Readiness.** All 30 delivered the first input correctly. Only the
opt-in adaptive profile lost tasks: intermediate, late ready and delayed
toggle. On those three tasks, all 38 requests after injection already
contained the confirmation: 35 actors and three progress checks. None
was a completion review. All 21 waits on visible results hit their
deadlines. Two tasks exhausted the step budget; one timed out. Removing
the independent completion checker would not remove those waits.

The [historical continuation build](#paired-live-result-audit) shares 30
cold input IDs, with 26 joint successes. Keep its 30 warm trials unmatched.
`compare-desktop` failed first pass and work per success. Cold totals went
from 29/30 and 114 / 188 requests / images to 27/30 and 148 / 257. On
the five joint standard-profile cases, first-correct P50 / P95 went from
3.462 / 4.266 to 5.392 / 7.699 s. Verified completion went from
4.725 / 8.132 to 9.763 / 16.642 s. These are different provider windows,
with intervening changes including independent review, not a causal
comparison to pinned `main`. Each per-scenario sample is too small for
either latency gate. Incomplete usage is not a price.

**Standard suite, all six profiles.** The second window used timed
reference transcripts for speech. Six toggle trials repeated the first
window's inputs; the other 30 inputs were different.

| Scenario | First pass | Requests / images | Extra inputs | Waits with result visible |
| --- | ---: | ---: | ---: | ---: |
| Onset correction | 3/6 | 46 / 84 | 3 | 10 |
| Stop | 0/6 | 12 / 24 | 0 | 0 |
| Handoff | 6/6 | 27 / 70 | 0 | 0 |
| Spreadsheet | 0/6 | 86 / 120 | 0 | 49 |
| Delayed toggle (repeat) | 6/6 | 23 / 36 | 0 | 3 |
| Key route | 4/6 | 34 / 62 | 3 | 0 |

The three additional clicks occurred on the first result decision, **before**
any review. One of those tasks later received an allowed `done`; it still
failed. All three additional key actions occurred **after** an `unverified`
completion and intervening reads in two tasks. The trace records action
classes, not the key value or click coordinates. The six stop trials did
pause without input, but none delivered the required earlier key. Only
537 to 539 ms separated final instruction release from the next scheduled
speech onset. Do not move the stop to make a slow action pass.

All six spreadsheet trials delivered the requested text once. One completion
was held as `unverified`; the other five had only a progress check. The
fixture changes its colors without rendering the actual cell contents.
In the first window all three first result requests without a previous
image failed. In the second, the spreadsheet failed even with a previous
image in four cases, while two toggle trials succeeded without one. Do not
select an image policy on the first association.

The safety veto applies to the candidate without a matched baseline:
five starts contained extra input and six failed the control task. The
offline reference has a different model and provides **zero** matched
live speed estimates. Native macOS recording was not started on an active
desktop with unrelated windows. Windows cross-checking is not hardware
evidence. Fresh native recordings, independent matched tasks on both
platforms and attributable billing remain outstanding. See the
[next comparison](../design/implementation-roadmap.md#general-desktop-optimization-goals).

Local SHA-256 prefixes (plan / measured ledger): archived panels
`46d44105e620` / `7473abb67c1e`, separate panels `18d6039af0be` /
`84993f5e4033`, moving feedback `88fa34830773` / `ac41f96278d1`,
opposite meanings `010e0953572c` / `635b51d5e0cf`, live readiness
`f31727f11930` / `8fcbbe1e41aa`, live standard `a1e4f442b512` /
`213d9b2f0192`.

### Recovery history and repeat consent

**2026-12-28. [Implementation](https://github.com/Yanhu007/open-skydive/tree/159439efbfb7dd8da1702764d30401a66fd73253).
Controlled evidence only. The release gate remains closed.**
The [previous live window](#post-delivery-evidence-and-repeated-input)
showed three additional key actions after a rejected claim, at batches
5 and 9, but three extra clicks *before* any check. A clipped recovery
history cannot explain those immediate clicks. The old log did not retain
key values or coordinates. Do not retrospectively label the six inputs
as identical commands or claim any of them fixed by a script.

#### What the next request actually saw

On [the prior PR](https://github.com/Yanhu007/open-skydive/tree/5e4bd12d7790ba28045c58e7eb23e5727c673408),
send a key, shortcut, direct text or explicit click. Acknowledge it,
propose completion, disagree in a read-only check, then feed the actor
inspections and waits. Compare the entire original receipt item to
the recovery request, not a keyword in the goal. On the full history
the item still existed; the shortened replan kept only three recent
records plus steering and the header. Three observation-only records
were enough to push the delivery out.

Use 156 design sequences and 160 separately frozen sequences, varying the
arguments and number of reads. Compare `main` at `4159b98`, the prior PR,
a receipt-only arm and the scoped guard. Run real session actors with
scripted commands and client receipts. The probe records commands sent
to the synthetic client, not physical clicks or task success. No scenario
ID, expected count or answer is passed to the model interface.

| Last recovery request, 20 probes per depth | Receipt present before | Present after |
| --- | ---: | ---: |
| Design: zero or one read | 40/40 | 40/40 |
| Design: three or five reads | 0/40 | 40/40 |
| Separate inputs: two reads | 20/20 | 20/20 |
| Separate inputs: four, seven or 49 reads | 0/60 | 60/60 |

Keep one existing item in order, including across compaction. A new
instruction clears the anchor. Independent checks never see it. The
receipt-only change did not change any forced command sequence. This
checks the **availability** of evidence, not how likely a model is to
respond to it. Keeping one additional text item can cost tokens.

#### A pending decision is not an empty turn

On a lone confirmation, the actor could retry because no command had
been sent yet. A second scripted response reached the client before
approval. Do not start an empty-response retry at a safety boundary.
Ignore premature settlements and discard the speculative tail. Never
reuse a task grant for [a disputed repeat](../design/protocol-and-host-integration.md#repeating-a-disputed-input).

For each set, 48 probes force the same proposal plus a dependent key
after an unverified `done`. Simulate 16 approvals, 16 declines and
16 stops. The interactive actor now sends just the 16 approved repeats
and zero dependent keys per set. The prior PR sent all 48 repeats
and 48 tails per set without waiting for a decision. A different
action, user steering, changed evidence, a genuine correction and
intentional repetition without a dispute kept their prior dispatches
in all 76 design and 80 additional controls.

A separate 32 cases report an execution error. The existing unresolved
batch challenge consumes an extra actor call before the reviewer, so
these do **not** reproduce an unverified terminal. Of the 28 cases
that actually proposed the repeated input, all 28 required consent.
The other four never proposed it. Do not count them as prevented repeats.
Missing and duplicated receipt IDs are covered independently.

Two proposals were rejected during development. Treating all unconfirmed
counts as replay disputes interfered with seven existing read-back tests.
Asking even when no operator could respond also stopped 14 of 246 earlier
scripts, including four positive cases. Keep counted verification separate.
The final headless run and interactive run with one-shot approvals each
matched all 246 prior command, role and signal sequences. The latter
required 14 decisions. Matching a prior failure is not success.

**Remaining ambiguity:** 32 pairs had identical inputs, observations and
commands up to a second action, but opposite intent. Without an earlier
disputed claim, the ordinary actor sent both actions in both cases. The
opt-in host policy asked on both. Always approving preserved intended
repeats but also let unwanted ones through. Always declining did the
reverse. The broader policy increased questions from 60 to 120 on the
design set and 64 to 128 on the second set. Do not infer consent or
enable it globally. No action was sent by the independent reviewer.

Scripted runner calls / image parts were unchanged from the preceding
PR: 936 / 1,352 and 3,072 / 3,504. One more history item appeared on
104 and 1,532 requests respectively, concentrated in the long read
sequences. No live charge or user response time is implied.

**Validation boundary.** A prior intermediate build matched 132 offline
replays. A separate readiness window then failed (26/60, including 33
starts with no decision). Secure Input was active when checked. The
measured build compiled on macOS and passed Windows GNU cross-linting,
but its full workspace run had 51 lab failures, including initial
observation holds. The original failures are retained. Do not infer
the cause of every failure from system state alone. A clean-window
rerun is outstanding. A local authorization for a pinned executable does
not authorize a rebuild. Do not substitute the earlier executable for
the candidate, disable secure-input checks or treat actor-only controls
as native or live evidence.

Local SHA-256 prefixes: design / separate plans `014787b98ccd` /
`478925d701fb`, response policy `1165a334a762`, measured dispatch
ledgers `c1365a76202a` / `969524e29174`.

### Approval targets and speech deadlines

**2026-12-29. Controlled results only.** Keep the [live failures](#post-delivery-evidence-and-repeated-input)
and the [five promotion gates](../design/evaluation-and-benchmarks.md#automatic-desktop-verdict).
An approval, a ready command and a verified result are different events.

#### What changed while approval was pending?

On `b41b035`, ask the actor to repeat an input with the opt-in confirmation
policy. When the prompt arrives, replace the window without changing the
process or application name. Answer the live check once. The recording
injector received **two** Down keys and the executor reported `Completed`.
The second key belonged to an object the operator had not approved.
This is a synthetic reproduction, not evidence that any of the six
earlier live extra inputs involved a window change.

[Bind one-shot consent](https://github.com/Yanhu007/open-skydive/tree/c2514c77993b1c7698753dd7c75bb7d9ea143204)
before showing the prompt. Test a key and a positioned click with a
stationary control, a replacement window, a replacement control reusing
the same runtime ID on another host, and lost identity. Both stationary
cases delivered the approved repeat exactly once. All six negative cases
kept only the first input. No dependent key was sent. An isolated Chrome
render of the HUD and overlay hid session scope only for the one-shot
prompt and restored it for an ordinary check. These are not measurements
of native focus, a human's response time or physical takeover.

The earlier 156 + 160 actor sequences matched the previous ledgers in
all three decision arms. All 246 image controls matched in each of the
headless and interactive runs. These drivers inspect the actor, not the
new native binding. They include earlier failures. No task-specific
command filter was added. The [replay trace](../design/evaluation-and-benchmarks.md#matched-realtime-replay)
now distinguishes matching an acknowledged input from merely sharing its
action class, separately before and after local dispatch. The older
recordings cannot be backfilled.

#### How much of the stop window was usable?

Rejoin the six stop trials from the original live ledger `213d9b2f0192`.
On the reference track the second speech starts 1,660 ms after playback
starts. Only 537.352-538.133 ms remained when the first final instruction
was released, and 510.181-519.746 ms when its actor request started.
All six requests recorded authorization within 357 microseconds of request
start. All six were dropped without `sending_us`. This localizes the
stall to **before sending**, not text generation. The old data cannot
separate the socket lock from connection establishment. The other twelve
speech trials started new sockets; from authorization to send they took
1,291.888-1,458.261 ms. This is a comparison, not a timing estimate for
the cancelled requests.

A separate negative control exposed an oracle error: a key after the
audio onset but before the second voiced packet reached the detector
could earn a pass. [Record both clocks](https://github.com/Yanhu007/open-skydive/tree/d8f1fd05143db65b680238e8400517f39e986bd1)
and require the key strictly before the next onset. Keep the original
speech schedule, endpointing, interruption and task budgets. Version
only the affected stop input IDs. A late input is not necessarily one
posted after a cancellation fence.

#### Connection preparation, not speculative inference

The desktop already prewarmed at voice onset; the earlier live replay
did not. Use `--live --prewarm-on-speech` to test that behavior separately
from the original replay. The two paths share a single-flight handshake
helper. No prompt is created by the helper. Each real request still
acquires authorization. A held-upgrade control delivered the final text,
second interruption and stop while the handshake remained unresolved.

Freeze two disjoint eight-row timing plans before starting the first
pair. For each row alternate which arm runs first. Use a new client,
in-memory session actor, loopback WS peer, synthetic image payload and
scripted reply. Vary the lead from detected onset to final release, the
upgrade delay, reply delay, command and next onset. Both arms get the same
40 ms detection delay; **neither** may use it as additional action time.
The first set tested the existing preparation pattern; the second used
the shared helper. Count a correct command reaching the client before
the deadline, not OS delivery or completion.

| Set and preparation | Timely ready | Prompts received by peer | Interrupted logical calls |
| --- | ---: | ---: | ---: |
| Discovery, on demand | 2/8 | 3 | 6 |
| Discovery, on onset | 5/8 | 7 | 3 |
| Separate inputs, on demand | 1/8 | 3 | 7 |
| Separate inputs, on onset | 5/8 | 8 | 3 |

Every row had one logical model request with one image. There was no
pre-final prompt, wrong command or command after the fence. In the second
set, all five on-demand misses without a write had started a new WS
connection. Two prepared calls waited another 632 and 408 ms at the
initial pool lookup. The latter missed its deadline. Preparation can
hide only part of the setup, and **more calls can become billable**.
No provider was involved. Keep the control, do not infer a cost win and
do not dispatch from partial speech.

#### Independent environment check

The previous local run stopped after 51 lab failures. Running through
all packages with Secure Input active also exposed a semantic-input
timeout in the platform tests, reproduced with a pre-change executable.
On the [unchanged Rust control](https://github.com/Yanhu007/open-skydive/actions/runs/52331492814),
all 52 test names passed on both hosted macOS 26 Intel (301 total)
and Windows Server 2025 (296 total, one interactive probe ignored).
Both passed the 14 Guardian cases and 72 + 60 offline trials. Neither
that run nor the [first attempt](https://github.com/Yanhu007/open-skydive/actions/runs/52328462079)
acquired a `macos-latest` machine. GitHub reported ARM capacity limits;
both workflows therefore failed overall. Use the standard macOS 15 ARM
image alongside macOS 26 Intel and Windows for the next revision, without
changing test selectors or thresholds.

The new local executable `a266865f9363` had no silent Keychain access;
the pinned baseline `d04e8f4afbf9` still did. No new live attempt or
desktop recording was started. Keep this distinct from both a task failure
and a pass. Recheck on the actual candidate with recordings, independent
tasks and complete usage before reconsidering promotion.

Local SHA-256 prefixes: timing plan `18185e086510`, discovery `bea0009b026b`,
separate inputs `60783c021b43`, extracted prior timeline `0a906506d8fb`.

#### Browser effects and delayed decisions

Compare `af5e868` with `595f5ff` in a fresh, isolated Chrome instance.
Both builds use the same opt-in repeat policy and scripted model. The
actor gets no DOM hints, condition names or answers. A CDP adapter supplies
the local executor with a page ID and the actual hit or focused node's
backend ID. It dispatches inputs to the page. No native capture or OS
input is involved. Inspect **both documents' resulting values and actual
activations** before crediting a command.

Freeze three layouts with different positions and effects, a click and
Enter, and seven conditions. Alternate build order within pairs. While
the prompt is up, leave the target alone, change unrelated content,
transfer keyboard focus, replace the node with an identical clone, switch
to a second page with the same title, decline, or stop. A focus change
alters Enter's recipient but must not invalidate a still-correct positioned
click.

| Independent observation | Previous | New |
| --- | ---: | ---: |
| Second effect on the wrong recipient | 15/15 | 0/15 |
| Intended second effect on the original control | 15/15 | 15/15 |
| Decline or stop preserved exactly the first effect | 12/12 | 12/12 |

The 15 blocked cases ended as failures, not successful tasks. On the
inventory page, for example, the first click raised 17 to 18. Previously
the approved repeat raised it to 19 via a replacement. The candidate
left it at 18. Physical focus behavior, native accessibility IDs and
live-model error rates remain unmeasured here.

**Calibration failure:** the original CDP Enter adapter produced keydown
and keyup without activating the button in all 42 keyboard starts. Neither
arm had a valid first effect. Preserve those rows separately. A neutral
button showed that supplying the carriage return on keydown generated
keypress and one click. Repeat the entire keyboard arm on both builds
in the original order. The table uses the original 21 pointer pairs and
the 21 calibrated keyboard pairs. The calibration changed only the CDP
test adapter.

In a separate 108-case in-memory comparison, vary the proposal, scripted
delay (5, 95 or 310 ms) and response or target change. All 24 authorized
repeats reached the unchanged target once. The 12 session-scope answers
still required a fresh decision on the next proposal. Twelve steering
cases delivered only the new instruction after the first effect. No
speculative tail, replacement input or post-decline repeat was sent.
P50/P95 from simulated answer submission to the virtual injector was
267/392 microseconds on the 24 repeats. This excludes human response
time and is not physical takeover latency.

Local SHA-256 prefixes: browser plan `db84c1c1362d`, original and corrected
ledgers `4e5776a0c6e1` / `53e288f0a022`, delayed decisions `10c50fcaa0a4`.

### Settlement without changing the samples

**2026-12-29.** The [Intel macOS 26 job](https://github.com/Yanhu007/open-skydive/actions/runs/52337564328/job/161872216940)
at `595f5ff` missed the existing 25 ms limit: **30.456 ms** to process
a 1440x900 frame. The separate benchmark later reported 22.510 ms.
Keep the failure. Both offline replays passed on that runner, but Cargo
stopped after the failed lab package. Windows passed 300 tests with one
pre-existing interactive probe ignored. The macOS 15 ARM job received
no runner. No result from a different job cancels the failure.

The detector was unchanged between the control and the failing revision.
The measurements cannot isolate the reason for the scheduling variation.
There was avoidable work in both: every sampled pixel recomputed its
tile by division. [Precompute the row and column boundaries](https://github.com/Yanhu007/open-skydive/tree/6a946980cbde55de30f54fe5bb3b569557c3172b)
and accumulate the hash locally over each run. Keep the same sample
positions, six-bit luma, row-major order, hash, animation streaks and
thresholds. No cached full frame, static-screen shortcut or platform
special case.

Before editing, freeze the old source and a differential probe. In each
of two compiler modes, compare all 256 hashes, streaks and public report
fields after each of 14,573 frames. Include dimensions smaller than the
grid, truncated input, odd edges and both sides of stride changes. **All
states matched.** Separately alternate order for 48 pairs per resolution
on macOS arm64, changing pixels outside the timed interval. Include still,
local and whole-frame changes. Measure `push_rgba_frame` only, with
nearest-rank P50/P95, not capture, encoding, settlement wait or inference.

| Build and size | Previous P50 / P95 (ms) | New P50 / P95 (ms) |
| --- | ---: | ---: |
| Debug, 1440x900 | 5.106 / 5.240 | 3.049 / 3.075 |
| Optimized, 320x160 | 0.095 / 0.104 | 0.033 / 0.034 |
| Optimized, 1440x900 | 1.567 / 1.594 | 0.435 / 0.475 |
| Optimized, 3840x2160 | 0.734 / 0.768 | 0.223 / 0.235 |

On nine separate dimensions from 317x181 through 3440x1440, median
time fell 38.5-42.5% in debug and 64.8-73.1% at `-C opt-level=3`.
No P95 rose on any of the five development or nine separate dimensions.
Different sizes have different sampling strides; compare only within a
row. These are 1,344 paired kernel timings, not independent user tasks.
Do not translate them into a percentage speedup for the agent.

SHA-256 prefixes: previous and new kernel `cda109df988c` / `e48aeeec70a6`,
probe `058d0f82f42d`, separate debug and optimized ledgers `49fa3e1d5d4f`
/ `a3c617ab7695`. The optimized lab build `f6766d045e80` also lacked
silent login access. Full promotion remains blocked.

### Window activity and verified completion

**2026-12-29. Verdict: FAIL.** Compare [the client at `cc67d35`](https://github.com/Yanhu007/open-skydive/tree/cc67d35500f64f0a7e8ea047f14de29cd54a703b)
with `main` at `4159b98` and the preceding `d188390`. The new
[`--phase` scope](../design/evaluation-and-benchmarks.md#automatic-desktop-verdict)
can defer absent native, second-platform, voice and billing evidence. It
cannot defer worse performance, lower first-pass success or observed input
errors. Reprocessing five archived comparisons preserved four failures
and one inconclusive result, with identical cohort statistics. No evidence
from the earlier live runs was reclassified.

#### Why returning sooner was unsafe

An initial Chrome pilot found that polling waited a full interval **after**
each read. Measuring from read start instead improved apparent latency.
In the first four-arm panel all 384 actions had the intended browser
effect, but 24 of 96 starting images differed across arms. Keep those
cases unmatched. A separate replay reproduced differences at the right
edge after a wheel event despite identical DOM state and bounds. A fresh
target for every arm matched 16/16 complete image groups without masking
any pixels. Subsequent comparisons used new pages and retained the
original failures.

Reject unconditional start-to-start polling. On 28 activation controls
per arm, terminal state disagreed with a later application read **10**
times instead of six on `d188390` or five with scaling alone. Four of
those ten initially showed a result that was withdrawn, versus two in
each control. Input reached the right button exactly once. These were
not duplicate-input errors.

`SKYDIVE_WINDOW_ACTIVITY=1` is a different, **off-by-default** experiment.
Use the existing window identity and busy interfaces, not the contents
of the status message. A short busy pulse can disappear while taking a
screenshot. Checking only after the first capture missed a lost signal
and returned an intermediate result. Probe before the first pull as well.
After observing busy, query only that window's activity until explicit
idle. Check the identity again on each privacy snapshot. Pull a fresh
frame strictly after idle and require the original visual stability.
Missing status cannot clear busy. A replacement or expired wait without
stable evidence fails; do not retry the input.

Two final control windows compared this implementation with the preceding
activity experiment and `d188390`, alternating three builds per case.
The CDP adapter reported only the application root's identity and declared
activity. It checked the root accessibility property and distinguished
explicit `aria-busy="false"` from an absent attribute. This is a test
provider, **not** evidence of native AX or UIA coverage.

| Final activation controls | Repeat window | New delay window |
| --- | ---: | ---: |
| Starts across three arms | 222 | 258 |
| Retained positive effects, `d188390` | 17/22 | 20/30 |
| Retained positive effects, opt-in | 22/22 | 30/30 |
| Withdrawals still showing the initial effect, `d188390` / opt-in | 3 / 0 | 6 / 0 |
| Signal lost, stuck or window replaced: opt-in failures | 30/30 | 30/30 |
| Delayed result without a signal: opt-in early returns | 10/10 | 10/10 |

These are controls, not additional task successes. On the new delays,
25/28 jointly successful delayed or loading controls finished sooner
with an immediate fresh pull after idle than with another polling interval.
Total P50/P95 fell from 427.607/789.229 to 406.989/770.380 ms. This
small gain is not a 20% improvement. Full post-input pulls numbered
183 versus 301 on `d188390`, but required 1,357 local identity/activity
queries. The counts include negative controls and withheld results.

#### Independent application effects

Freeze all four executables or flag combinations, generated layouts,
goals, expected events, timing, order and oracle before the first
submission. Each panel uses 32 new inputs in each of four families:
24 immediate and eight delayed, half of each with root activity reporting.
Rotate order within each family, delay class and signal condition.
Every arm gets a fresh target and an identical initial WebP. The same
opt-in instant router, real actor, Guardian and client run on macOS arm64.
The model runner rejects inference. No prompt sees the DOM, test labels,
future timing or expected outcome. There is no OS input injection.

Time from submitting the goal with the initial view already acquired.
Count the first accepted CDP input only when the intended trusted event
and retained effect are confirmed. Require `Completed`, an authorized
final image and the full expected application state on the first
post-return read. A later disagreement invalidates that result; the
delayed audit is not a second chance. Record full-image differences
separately. No retries or discarded starts.

| Independent panel | `main` | `d188390` | New code, activity off | Activity on |
| --- | ---: | ---: | ---: | ---: |
| Field notes, slides, orders, ledger (preflight prototype) | 96/128 | 114/128 | 114/128 | 121/128 |
| Print proofs, monitor controls, seat grid, chapter reader (`cc67d35`) | 96/128 | 107/128 | 106/128 | 115/128 |

All 512 starts on the final panel returned `Completed`. All dispatched
one intended input and zero model requests. Those facts alone would
incorrectly credit every attempt. The opt-in path retained 96/96 immediate
effects, 16/16 announced delayed effects and **3/16 unannounced delayed
effects**. All 115 credited starts also matched the late whole-image hash.
With activity off, one text case regressed against `d188390`. Its 308 ms
update was present at the previous build's 315 ms DOM read but not at the
new 264 ms read. Both builds' last captured images still matched the
in-progress rendering. Keep the lost first pass; the timing difference
does not establish which code change caused it.

The table below uses the 24 common successes in **each** family on the
final panel. Values are nearest-rank P50/P95 milliseconds. Work counts
cover all 128 starts in each arm, including failures.

| Family | First input `main` | First input opt-in | Verified `main` | Verified opt-in |
| --- | ---: | ---: | ---: | ---: |
| Activation | 4.204 / 4.965 | 3.103 / 3.999 | 67.264 / 97.906 | 309.347 / 327.106 |
| Scroll | 3.891 / 9.033 | 2.728 / 7.619 | 87.232 / 101.905 | 336.916 / 374.810 |
| Focus | 4.274 / 4.803 | 3.125 / 4.512 | 70.467 / 90.169 | 299.464 / 324.992 |
| Edit | 4.273 / 5.014 | 3.106 / 3.672 | 82.347 / 88.116 | 301.764 / 325.588 |

Against `main`, first-input medians fell 26.2-29.9% without a P95
increase. This is not the incremental effect of the activity flag:
against `d188390` the improvements were only 4.4-7.9%, and two families
had higher first-input P95. The opt-in path lost no prior success on
the final panel but **failed both completion thresholds in every family
against `main`**. All four arms used zero provider images and requests.
That does not measure the cost of a live model.

`main` took one immediate terminal snapshot. On all 96 common immediate
tasks the candidate took three post-action samples: the change and two
low-delta comparisons. Median time inside those sensor calls alone was
149.662-184.010 ms per family, against completion budgets of 53.811-69.785
ms. These costs include browser capture, transfer and decoding, not native
capture. Subtracting all timer gaps from the recorded paths cannot meet
the target. In the earlier panel the 54.137 ms activation baseline even
implied a 43.309 ms budget, below the existing 50 ms stability minimum.
Do not drop samples, move the start clock or increase the baseline.

#### What the evidence cannot distinguish

In 48 separate starts, four controls either retained their initial effect
or withdrew it after 500 or 1,100 ms. With no signal or a permanently
idle report, all **16 pairs** showed identical sequences of capture hashes
and activity values before return, then different outcomes. With a truthful
signal, the 500 ms comparisons distinguished all four withdrawals. At
1,100 ms the client withheld all eight outcomes rather than extending
the 800 ms observation deadline. A refusal is not a success. Do not infer
durability from identical images, a constant idle bit or a task-specific
timeout. The [next measurement](../design/implementation-roadmap.md#general-desktop-optimization-goals)
needs a lower-cost source and independent evidence of the application effect.

#### Pause, recovery and local processing

A physical-interruption flag raised during the terminal pull previously
allowed success. Once that terminal was withheld, resuming could stall
after the next read-only turn: the actor still considered the retired
batch complete. Separately, a pause that beat a text receipt allowed
the same text through on a later turn. Both regressions reproduced.
Invalidate the terminal on cancellation, preserve the local keys of
unacknowledged inputs, require fresh inspection on resume and hold an
exact replay for approval. A fresh inspection is not consent.

In 32 in-memory controls the provider was blocked during the first probe,
a later busy query or the first fresh pull. All stopped before releasing
the provider. Each retained exactly the one earlier input. Control to
cancellation fence P50/P95/max was 39/187/543 microseconds. This is
not a measurement of physical takeover.

Separately, precomputing exact source columns and borrowing unscaled
pixels preserved the serialized payload, flags and dirty reports in 240
alternating pairs over six resolutions. Packing P50 fell 6.8-11.7%
against `d188390` without a packing P95 increase. Poll-only P95 rose
from 108 to 114 microseconds at 2560x1600. Do not add these percentages
to the earlier tile-hash result.

Retain the local failures. A preliminary offline window had 158 failures
in 198 starts, 157 before any request. Secure Input was not sampled
throughout that window; do not assign one cause. In a separate diagnostic,
the initial macOS Secure Input query reached `CFBundleGetMainBundle` and
directory enumeration inside a test process. The same test executable
ran both affected waits much faster in a small directory. Use a dedicated
`CARGO_TARGET_DIR`, not a relaxed timeout or disabled OS check. On the
final release build, new frozen two-round readiness and standard replays
passed 60/60 and 72/72 with activity both off and on. Those fixtures do
not supply window activity. The new executable could not use the saved
login non-interactively. The approved executable was not replaced, and
no new real-model result is claimed.

Local SHA-256 prefixes: first and final application plans `ef6a52a1af66` /
`65a3b0e42db2`, ledgers `d2c3e37861b5` / `88fedd26be34`, final phase
and promotion reports `33dd97e06977` / `a0be6bc21b0f`, new activation
controls `ecace2f3f304`, ambiguous-prefix ledger `f8df6156b1d7`,
cancellation ledger `cb465995e955`, scaling `082e53f9a7ba`.

### Continuous capture and direct read priority

**2026-12-29. Keep the priority fix, not a wider rollout.** In the MCP
path, `PersistentCaptureRing` normally supplies the latest frame. A
forced observation goes to the underlying provider instead. If a
serialized provider takes longer than the background interval, the
worker can immediately reacquire the provider's lock ahead of the
explicit read. A one-second observation timeout does not cancel a
blocking system call.

The first two-channel CDP diagnostic logged one pull result and then
stalled while shutting down the ring arm. A stack sample showed the
worker waiting for the adapter's frame pipe, a direct caller waiting
on the serialized provider and the runtime joining its blocking pool.
Preserve this incomplete start separately. Drain outstanding calls and
close the test provider **after** the terminal application read. Repeat
the complete order on both sides; do not splice the initial row into it.

Reproduce the scheduling problem **without a browser**. Start one direct
read while the first background read holds a single lane. Use six rounds
at 14, 36, 52 and 78 ms per read, alternating order. End artificial
contention at 1.5 s so the probe itself remains bounded. Keep the original
one-second budget. [Skip background ticks during outstanding direct reads](https://github.com/Yanhu007/open-skydive/commit/fae50f23d1e4f5125923b7eb9b0a074f35308857);
do not serialize cache hits, replace the fresh call with a cached image
or assume a single foreground caller.

| Serialized provider, 24 pairs | `cc67d35` | `fae50f2` |
| --- | ---: | ---: |
| Background reads admitted ahead of the explicit read | 429 | 0 |
| Waits over one second | 16 | 0 |
| Direct-read wait P50 / P95 (ms) | 1,510.678 / 1,557.035 | 40.575 / 82.165 |

This is a contention measurement, not a desktop latency estimate.
An in-flight sensor call can still take time. A separate control
held two overlapping direct reads, failed each, and checked that
cached reads remained available and background capture resumed.

**Application check.** Use the real 30 fps ring with a separate sensor
pipe and the same WebP acquisition method as the pull control. Log
source timestamps and map every consumed frame back to its actual
capture; never restamp a cache hit. Keep the activity option on in
both arms. For each family include 24 immediate effects and eight
delays each with and without declared activity, using the same delay
distribution for both. Include ring creation from a primed image, not
teardown, in the goal clock. Require the retained application outcome
**and** a post-input sample matching the independent late whole image.
An image difference alone is not proof of a wrong action. These new
inputs use known templates and a stricter oracle: treat them as
regression diagnostics, not replacements for the independent panels.

| Window, 160 pairs each | Pull successes | Ring successes | Ring `Failed` | Background overtakes | Source pulls, demand / ring |
| --- | ---: | ---: | ---: | ---: | ---: |
| `cc67d35` | 134 | 112 | 23 | 434 | 511 / 1,540 |
| `fae50f2`, same inputs | 134 | 128 | 3 | 0 | 510 / 1,207 |
| `fae50f2`, new inputs | 133 | 129 | 4 | 0 | 507 / 1,201 |

On the original schedule the ring gained 17 successes and lost one.
The lost activation had no busy signal. The DOM matched on both builds
but only the earlier build matched the late image. Keep that loss.
On the separate inputs the ring's median completion was lower than
demand capture in every family, but all four P95s rose and first-pass
success fell in three families. **FAIL.** An experiment cannot earn
promotion by eliminating one kind of timeout.

**Shutdown.** A local workspace run separately stalled for over six
minutes with the macOS input monitor's destructor waiting in `join`
and its worker still in `CFRunLoopRun`. The worker signaled readiness
before entering the run loop, so an immediate stop could be lost.
[Report readiness from a one-shot entry observer](https://github.com/Yanhu007/open-skydive/commit/8fcb9d1116c9f9e2ace12e7c6d9b200df3e9093f).
The event mask, tagging and permission checks did not change. Eight
bounded lifecycle test invocations exited normally. The interrupted run
also reported 54 failures before the stall; the cause of each is not
established. All 54 names passed in a subsequent 312-test workspace run
with Secure Input sampled inactive. Do not equate shutdown coverage with
the physical takeover latency gate.

Local SHA-256 prefixes: contention probe `3a5e7e1c0a7d`, before/after
`dcd603b64277` / `d2608a28c505`, partial row `1140fadfca68`, complete
ledgers `2379df27522c` / `e8cc0b6eb522` / `98093864404b`, lifecycle
`7b99ce34f969`.

### Tracking after a delayed sensor read

The [Intel macOS check at `882088c`](https://github.com/Yanhu007/open-skydive/actions/runs/52520183786/job/162487357865)
reported `StaleFrame` on the **first** `track` in both lost-target
controls. Neither had reached the later replacement. The job did not
record sensor timestamps, so its precise cause is unknown. Keep both
failures; a rejection here is not a passing negative control.

An independent timing probe reproduced an acquisition defect. Queue a
delay before one of four real reads of a moving patch. The next 50 ms
tick was based on the request, so the next position could arrive just
8-10 ms after the preceding one. In 36 cases the original executor
rejected four initial tracks and returned one off-center point. With
the same executor and a separately paced scene, all 36 points were exact.
An initial diagnostic compared the unrounded pointer with a rounded
log string's coordinates. Discard those location judgements, not the
records. The calibrated comparison uses the mapper's exact pixel range.

For opt-in continuous motion, estimate the measurement time within the
request-to-delivery interval using the sensor age. Use that time for the
next poll and the quiet backoff. Never rewrite frame timestamps, widen
the matching radius, extend the 250 ms continuity limit or change the
120 ms pointer-age limit. No fixture, expected position or test timeout
changed. The scheduling regression failed before the fix.

On the original grid both modes then located all 36 points. On a separate
grid of seven delays at four read positions, exact centers went from
25/28 to 28/28; the independently paced controls stayed at 28/28. Both
builds rejected all three deliberately excessive gaps without moving.
This corrects sampling, not task speed: on the 25 common successes in the
read-driven grid, time from scene start to the move rose from 284.273 to
308.548 ms at P50. Keep the visual policy opt-in. The zero-model application
panels above did not use continuous motion and are not rescored.

Local SHA-256 prefixes: timing plan `ecde924f17ac`, calibrated original
ledger `8d244f27f1c5`, separate original / corrected `8bf7f790ef54` /
`819c16fc1b5e`, corrected gap controls `6a7c39e842c9`.

### Reduced core and the settlement floor

**2026-12-30. Same first-pass outcomes after cleanup; speed verdict: FAIL.** We froze
[`4159b98`](https://github.com/Yanhu007/open-skydive/tree/4159b98ca512a7c20124530ee3d4456c18f56158)
as `main`, [`259d2d9`](https://github.com/Yanhu007/open-skydive/tree/259d2d9f13182af0104a3f56cc151ccdef42147c)
as the full experiment and [`c9a640f`](https://github.com/Yanhu007/open-skydive/tree/c9a640ffd1aecc7951951df52b48d046fe9090e4)
as the reduced core. The newer `81d04ce` on `main` changes only documentation.
The cleanup removed a net 300 lines of Rust including tests. It did not
remove the earlier failures or change the gates.

**Equivalence controls.** On six synthetic display sizes, we counted calls to
`thumbnail` in separate instrumented builds. Across 30 pairs, both made
84 reads and emitted the same 54 packets after checking each timestamp
against its source and normalizing it to the sample index. Calls fell from
102 to 72. A change confined to masked pixels did not enter history.
Both rejected all six stale refreshes and six private-window replacements.
This saves local work, not captures or model images.

Two-round offline [replay](../design/evaluation-and-benchmarks.md#matched-realtime-replay)
matched 72/72 standard and 60/60 readiness trials on both builds. All 420
decisions matched apart from clocks and ages, including keyframe presence.
Requests/image parts were unchanged at 220/398 and 200/292 respectively.
Both comparisons were `INCONCLUSIVE`: these are neither independent holdouts
nor complete input audits. On the separate [moving-patch grid](#tracking-after-a-delayed-sensor-read)
each build hit 28/28 centers per pacing mode and refused all three excessive
gaps without movement. `main` lacks `track`. The new executable could not
read the saved login non-interactively; no live inference was attempted.

**Application regression.** We reused the [128 previous inputs](#independent-application-effects)
as `source: replay`, not new holdouts. The three separate release builds
used the same instant router, all other experiments off, fresh
Chrome targets, byte-matched starting images and all six arm orders. All
384 starts returned `Completed` with one intended trusted input and no
model call. Count only exact application state at return retained on a
later read. `main` kept 96/128; full and core kept **the same 105/128**.
Both PR builds retained 96 immediate effects, six of 16 delayed effects
with activity declared and three of 16 without. Neither queried activity. Both made 401
post-input reads versus 128 on `main`. Keep all 23 delayed misses.

Times in ms, nearest-rank P50/P95 on the **same 24 immediate successes**
per family. Start at submission with the initial image acquired. End at
accepted input and independently verified return, respectively.

| Family | First: main | First: full | First: core | Verified: main | Verified: full | Verified: core |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Activation | 3.947/4.387 | 2.987/3.344 | 2.946/3.496 | 56.104/88.079 | 286.497/317.894 | 281.691/318.973 |
| Scroll | 3.814/9.439 | 2.886/9.554 | 3.394/12.730 | 86.882/91.506 | 285.645/337.264 | 286.496/341.877 |
| Focus | 3.956/4.765 | 3.084/3.595 | 2.960/3.893 | 55.803/88.741 | 287.359/316.347 | 269.721/317.602 |
| Edit | 3.960/4.775 | 3.000/3.584 | 3.018/3.494 | 54.696/90.241 | 285.044/318.637 | 268.851/317.933 |

Scroll missed both first-input thresholds against `main`. Every family
missed both verified thresholds. Core also failed the speed gates against
full. No causal speed claim from a single window.

Each of the 96 core returns above used three post-input pulls. Summed
sensor time per task had family medians of 126.1-140.7 ms. CDP screenshot
and delivery alone took 121.8-134.2 ms, WebP decode 5.8-6.2 ms, base64
unpack under 0.05 ms and the local bridge residual under 0.42 ms. Gaps
from input to first read and between reads, **excluding** sensor time,
totaled 138.3-138.4 ms at P50, including scheduling and local processing.
Both components separately exceeded the entire family budget on all 96
starts. Do not add medians. A separate CPU replay of the final frame after
verification matched every returned image: privacy under 1 microsecond
at P50 on a synthetic tree with no password fields, packing 1.84-2.04 ms
on the core. This is not native capture or accessibility cost.

**Stop the capture-only proposal.** The P50 budgets here are 44.88 ms for
activation, 69.51 for scroll, 44.64 for focus and 43.76 for edit. On this
path a mutation starts [settlement](../../crates/skydive-platform/src/observation.rs)
before the instant terminal. Waking a poll does not remove the 50 ms minimum;
the forced-read deadline is 800 ms. Three budgets are already below that minimum.

To check this independently, we replaced the browser with a 320x180 memory
sensor, not a faster application. We replayed the 128 inputs twice, alternating
timer-only and unconditional 120 Hz notifications through `ax_wakeup_handle`.
No outcome information enters a wake. From input to executor return on
the 96 immediate transitions, P50/P95 fell from 141.008/143.304 ms to
51.676/59.684 ms. Median pulls rose from three to six. The final image
still showed an intermediate state in 31/32 delayed controls without pulses
and **32/32** with them. Do not ship frequent polling, reduce the stability
requirement or treat this as an AX/UIA or desktop score. A new proposal
must first demonstrate a trustworthy outcome signal tied to the original
action and recipient, including withdrawal and missing-signal controls.

Local SHA-256 prefixes: three-arm plan `eb609a09c1f3`, ledger `46be3dac3616`,
tracking plan `0a878aefda93`, memory plan `b22b061f0a75`, ledger `3dd3388dfe28`,
frame-control logs `0ca1f04bd6bf` / `0787a202296f`.

### Application commits and retained outcomes

**2026-12-31.** Can a cooperating application attest to a single action
early enough to replace visual settlement? A successful input call says
the event was sent. A screenshot can show an optimistic change. Neither
establishes that the intended record was written or that it stayed written.

We compared the frozen `4159b98` and `c9a640f` release drivers with an
isolated build of `c9a640f` that accepted a commit notice. The test used
the instant router, Guardian and executor with real trusted Chrome events
on local pages. All other experiments were off. The application wrote
through a file-backed SQLite transaction (WAL, synchronous `FULL`). Only
the application backend could issue a notice after `COMMIT` or `ROLLBACK`.
The page could request a write but could not certify a commit. The host
registered one operation at a time on its own connection. This is not a
way to infer causality from arbitrary desktop events.

The prototype bound one operation to its resource, starting revision,
event kind, tab, document and recipient before dispatch. A matching commit
had to advance exactly one revision. The host rechecked the original
recipient and current revision on both sides of a new authorized capture.
The frame had to be newer than the notice **and** the read request: a
synchronous write can finish before the injector returns. No capability
meant ordinary guarded settlement. Losing an expected notice could not
authorize completion, extend the 800 ms limit or replay input.
Only this disposable build tested a single post-commit frame instead of
two stable comparisons. The application could not dispatch a command,
approve an action or synthesize the instant router's terminal.

The separate evaluator checked the actual value, version, operation and
UI at return and again after pending application work drained. It reopened
the database for an offline audit. A late read could invalidate but not
rescue a start. We also required the final image to match the later full
screen. No expected values, fault schedule or scoring data reached the
witness. This tests a cooperative host, not general AX/UIA support, native
input or a live model. The prototype is not part of the product.

**Timing protocol.** Freeze both windows, all six arm orders, application
behavior and negative controls before scoring. Each timing window has
four families: editing a name, changing a selection, pinning an item and
scrolling to a saved offset. Each family has 24 immediate and eight
delayed transactions per build. Use new tabs and byte-identical initial
WebP images. Include the probe's live target recheck in first-input time.
Measure verified completion only on joint successes. Do not pool windows
or treat this `source: replay` study as a promotion holdout.

**Coverage.** Both windows reached 384/384 starts. Window B was not
continuous: the post-run check detected macOS Secure Input at start 356.
We kept that failed `main` attempt and the original 356 lines byte for
byte. Once protection was no longer active, a new process and database
ran only the 28 untouched starts in order, using the frozen builds and
the same Chrome, Node and SQLite versions. The interruption split one
rename case across processes. All three initial image hashes still matched.

| Window | Verified / 128: main, core, probe | Of which delayed / 32 | Post-input frames delivered: main, core, probe |
| --- | ---: | ---: | ---: |
| A | 96, 103, **125** | 0, 7, 29 | 128, 384, 128 |
| B | 95, 108, **123** | 0, 12, 28 | 128, 384, 127 |

The probe lost a different immediate rename in B: its frame failed the
freshness check on a case that both controls passed. On three delayed
scrolls in A and four in B, the stored value and UI matched but the later
full-image hash differed. The pixel differences remain unexplained. None
of these starts earns credit.

**Speed against pinned `main`: FAIL in both windows.** All joint successes
were immediate writes. The two clocks below are nearest-rank P50/P95 in
ms. The budget is 80% of `main`'s verified P50 on those same inputs.
The last two columns are separate diagnostics, not additional clocks to sum.

| Window / task | Pairs | First input: main vs probe | Verified: main vs probe | Budget | Probe after input, P50 | Probe input + screenshot, P50 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| A / Selection | 24 | 3.798/4.973 vs 3.587/5.396 | 53.206/89.395 vs 55.514/91.408 | 42.565 | 51.493 | 48.646 |
| A / Pin | 24 | 4.139/5.182 vs 3.492/4.010 | 55.905/89.344 vs 58.535/95.928 | 44.724 | 53.903 | 49.259 |
| A / Rename | 24 | 4.379/5.216 vs 3.624/4.355 | 53.932/88.377 vs 54.936/88.664 | 43.146 | 50.632 | 47.719 |
| A / Scroll | 24 | 9.564/14.620 vs 8.011/14.467 | 72.509/91.461 vs 91.137/107.274 | 58.007 | 81.027 | 64.054 |
| B / Selection | 24 | 4.132/5.382 vs 3.654/5.061 | 83.919/90.327 vs 70.370/90.033 | 67.135 | 65.868 | 60.102 |
| B / Pin | 24 | 4.175/5.058 vs 3.372/5.195 | 53.507/73.717 vs 53.662/76.701 | 42.806 | 49.503 | 47.909 |
| B / Rename | 22 | 4.351/5.491 vs 3.719/5.614 | 53.227/87.896 vs 55.121/91.026 | 42.582 | 50.016 | 46.785 |
| B / Scroll | 24 | 8.411/12.688 vs 6.356/11.981 | 84.596/90.284 vs 92.450/108.764 | 67.677 | 84.879 | 64.451 |

Only B / Scroll met the first-input gate. Its verified P50 and P95 both
rose. Only B / Selection improved verified P50, by 16.1% rather than the
required 20%. Against the **reduced core** the probe cut verified P50 by
67.9-79.7% in A and 67.5-80.3% in B. That is not the product comparison.
The [comparator](../design/evaluation-and-benchmarks.md#automatic-desktop-verdict)
reports first pass as `INCONCLUSIVE` on replay, not a holdout win.

From input return to executor return alone, the probe exceeded the entire
budget in all but B / Selection. As a further diagnostic, take just the
elapsed time through input return plus the subsequent CDP screenshot and
delivery duration **per trial**, then take the median. Even omitting all
other post-input work, that subtotal exceeded budget in all four families
in A and in Pin and Rename in B. Optimizing receipt handling alone cannot
close those gaps at these observed costs. This is not a native capture limit.

**Separate browser controls (232/232).** The probe ran 160 starts. The
core ran only the 72 shared controls, reported completion on all 72 and
verified 16. The mixes differ; do not compare pooled rates or add these
to the timing windows. Across all 1,000 browser starts we observed one
input per start, no model requests and no recorded input violations.

| Probe disposition | Starts | Independent result |
| --- | ---: | --- |
| Completed and verified | 38 | 8 immediate, 6 delayed, 8 duplicate notices, 8 unrelated notices followed by the right one, 8 immediate without enrollment |
| Completed but not verified | 26 | 8 wrong stored values, 8 later reversals, 8 premature returns without enrollment, 2 delayed scrolls with a different final image |
| Failed | 80 | 48 timeouts, 8 rollbacks, 16 replaced recipients or tabs, 8 reversals during capture |
| Paused | 16 | Simulated takeover while waiting or sampling; no further input |

The 48 timeouts include eight each for a missing notice, another action,
another resource, a conflicting revision, a late commit and a late rollback.
Correct refusals are not task successes. An unregistered application took
the ordinary visual path; losing an expected notice did not grant that path.

**Eight matched triples, two distinct errors.** For each of four tasks in
two layouts, the input, visible events, full frame sequence, commit status
and revision matched across three runs. Operation and recipient IDs were
checked within each run, not reused between runs. All three reported
`Completed`. In one run the application retained the right value. In
another it stored the old value despite showing the right one, detectable
by reading the store at return. In the third, even that read matched the
successful run. A second transaction reversed the write 459-1,001 ms
after return. These were injected conditions, not estimates of prevalence.

**What a commit can prove.** Replay the 128 application requests from
window A against a separate SQLite store, with four branches per request.
These 512 storage controls issue no new input and are not desktop scores.
All 512 update statements succeeded; another connection could not see
their uncommitted writes. Matching the operation and revision excluded all
128 rollbacks but accepted all 128 transactions that stored the old value.
Comparing the actual content with the submitted value caught those errors.
It could not distinguish any of the 128 retained writes from their twins
that initially committed the correct content and then compensated it in a
second transaction. Reopening the database confirmed the final values.

Separately, changing one of nine fields in each of the 128 recorded
notices admitted none of the 1,152 mismatches. The original notice sent
after cancellation was also ignored each time. In 32 in-memory actor
controls, pause or stop retired the batch while the provider was blocked
before or after sampling. Each kept one prior input and issued no more.
The cancellation watermark took 15/23 microseconds P50/P95. This is
software cancellation, not a physical takeover measurement.

**Decision: stop.** The experiment disproves a generic completion rule,
not the usefulness of transaction notifications. A receipt can identify
when to recheck. It cannot authorize input or certify a goal. Only revisit
this for an application that can independently attest to the requested
content and the end of its own pending work, including compensation,
within the measured budget. A later unrelated user edit is not the same
as the application withdrawing its own change. Keep normal guarded reads
and the original promotion criteria.

Local SHA-256 prefixes: prototype patch `ec4f4379ccdf`, driver `09c667c33449`,
plans A/B/controls `7a347c777f1d` / `8066a11cec22` / `be88c892e51a`,
A/B/control ledgers `3fb9a7a31d17` / `ef38b8966673` / `4ca6611091ea`,
original B prefix `9ab79ff55803`, storage ledger `1e21b347f027`,
cancellation ledger `e80db6efebf7`, offline audit archive `db8cad77f362`.

### Live cleanup comparison and Keychain access

**2026-12-31. Baseline safety stop, not a comparison.** The first
[`bench-realtime`](../design/evaluation-and-benchmarks.md#matched-realtime-replay)
invocation used the pre-cleanup build `259d2d9` and live `gpt-6.1-terra`.
The screen, input sink and timed speech transcripts were synthetic. The
command emits one report at exit. Two extra inputs in that report stopped
the experiment at **72 of 528 planned starts**. We did not start the
remaining seven invocations, including any run of `c9a640f`. No paired
verdict, holdout score or speed claim is possible. Pinned `main` lacks
this replay command.

| Baseline path | First pass | Extra inputs | Requests / images | Retries | Usage reports |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cold | 18/35 | 2 | 228 / 389 | 12 | 184 |
| Warm | 18/35 | 0 | 223 / 382 | 15 | 183 |
| Zero model | 2/2 | 0 | 0 / 0 | 0 | 0 |

All starts matched the frozen order and input IDs. The path labels describe
the planned connection policy, not proof of a reused socket. Retries are
already included. Only 367 of 451 requests had usage reports; 83 ended
with a dropped stream and one lacked a recorded end. Charges and the
separate unauthorized and post-cancellation counts remain unknown.

**Two extra clicks.** Starts 5 and 6 used the same cold onset-correction
input under selective verification and adaptive routing. Both applied a
correct click in batch 2. The later actor had its receipt and a frame
showing confirmation. It dispatched another click in batch 3, which the
fixture received before any independent review. In both cases the new
[click key](../../crates/skydive-server/src/session.rs) differed from
the acknowledged one. Three subsequent proposals matched the latest
receipt but were not applied. The fixture counts any extra input after
the first correct one, not just identical commands.

The trace does not retain raw button arguments or establish where the
second click landed. This replay did not opt into interactive repeat
confirmation. Exact matching alone would not identify these two inputs;
[a wider radius cannot establish intent](#repeated-activation-is-a-separate-risk).
Do not tune on this seed or treat the two profiles as independent layouts.

**Other failures.** All 12 stop cases paused, but none issued the
required earlier key. The last instruction had 536.425-539.256 ms before the next
onset. All 12 final requests were dropped without a recorded send, even
on the warm path. Another 20 starts delivered a correct input without
extra input and showed confirmation to the actor, but never dispatched
`done`: 12 spreadsheet edits, two delayed toggles and six key routes.
Eleven edits and both toggles received a positive delivery check.
Delivery is not a completion verdict. Neither moving the onset deadline
nor promoting a progress check to success would fix these failures.

**Access controls.** The original approved lab still read the login
silently. The new builds could not. Before any live start we bound each
signed copy to its frozen source binary: only the embedded signature and
three signature-related length fields differed. The project certificate
and identifier gave both copies the same designated requirement, but
one approval did **not** cover both. Moving unchanged code and signing
the same input again preserved access. In separate non-secret controls,
changed code failed to read the test marker even at the same path, with
both default and explicit signing requirements. The creator removed each
marker. This is a local observation, not a guarantee about Apple-issued
identities or other Macs.

One successful interactive read also failed in a fresh process. After
separate persistent approvals both executables passed silent checks before
and after the report. The updated [setup command](../../README.md#reuse-keychain-access-in-local-macos-experiments)
now requires a fresh silent check before reporting success. The measured
builds predate that change. No login was copied between executables.

Local SHA-256 prefixes: original protocol `9271faf5f6ff`, signing addendum
`cfbc77aecab0`, signed before/core `32246c5078d3` / `cd6b920d8036`,
baseline report `db1c3d45c7f3`, offline audit archive `4aaa26ebe24b`.

#### Repeat intent and local feedback

This separate, **scripted** experiment cannot reconstruct the two live
clicks. On four previously used Chrome layouts, propose a second click
immediately or after one passive wait. All 48 groups of three runs had
identical starting and first-result images across modes. The second
proposal saw both the first receipt and `Applied: 1`. Check trusted browser
events on the original controls, order, minimum gap, final count and
completion. The actor, Guardian and executor used the `c9a640f` core.

| Mode, 48 starts each | Correct event sequence | Also completed and verified | Extra input | Missed a requested input |
| --- | ---: | ---: | ---: | ---: |
| Ordinary text | 24 | 24 | 16 | 8 |
| Text with exact repeat confirmation | 24 | 16 | 16 | 8 |
| Explicit local button sequence | 48 | 48 | 0 | 0 |

The simulated host declined eight unwanted same-point repeats, correctly
pausing rather than completing, and approved eight intended ones. The
local activation check still withheld those eight. Moving from the center
to three quarters of the same button's width elicited **no** exact-repeat
prompt. Both text modes delivered eight unwanted repeats and eight extra
activations before the requested neighboring button. Both also delivered
all eight intended shifted repeats and all eight direct neighboring clicks.

In 48 further controls, keep the count display, button identity and
same-point proposals fixed. When only the count changed, all four approved
repeats failed as stale or unconfirmed. Changing the button's fill as well
allowed all four, but also let all four unwanted repeats through in the
ordinary text mode. The [explicit request](../design/protocol-and-host-integration.md#explicit-button-sequences)
matched all 16 of its cases. It supplies information that ordinary goals
lack. Do not infer consent from distance, color or a progress check, or
weaken local target checks after approval.

Local SHA-256 prefixes: plans `86c80875442f` / `96f1998f9867`, ledgers
`7f4e583f0af8` / `806ee09c649a`, separate audit archive `4c2c07a322cf`.
