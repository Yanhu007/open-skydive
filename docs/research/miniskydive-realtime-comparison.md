# MiniSkydive: where real-time interaction comes from

**2026-12-22.** Sources: [MiG-NJU/MiniSkydive at `6fe9d58`](https://github.com/MiG-NJU/MiniSkydive/tree/6fe9d589c15d1fcccb68190e03226eb80afec708),
[open-skydive at `ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc),
and the original [Skydive announcement](https://openai.com/index/meet-skydive/).
The source comparison focuses on the macOS desktop paths. The
[live text-instruction trials](#text-instruction-trials-on-skydive-arena),
[A1 and E4 retest](#targeted-a1-and-e4-retest), [visual-control experiment](#visual-control-experiment)
and [one-step watch experiments](#live-one-step-watch-experiments)
compare builds of **this** client, not the three products head to head.
The [decision-age audit](#decision-age-audit) informs the next
[visual reliability plan](../design/implementation-roadmap.md#visual-reliability-plan).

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
`SKYDIVE_FAST_MODEL=gpt-6-sol`. The [watch](../design/protocol-and-host-integration.md#one-step-watch)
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

**Decision:** keep visual control and watch delegation opt-in. During the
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

**Still open:** evaluate the [promotion gates](../design/implementation-roadmap.md#visual-reliability-plan)
on matched live tasks and unseen paths. Keep separate counts for rejected
tracks, identity switches, late decisions, unproductive waits and repeated
inspections. The manipulation loop, parallel observation experiment and
dual-OS speech and desktop acceptance remain downstream work.
