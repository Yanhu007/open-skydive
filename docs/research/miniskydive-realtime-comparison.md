# MiniSkydive: where real-time interaction comes from

**2026-12-22.** Sources: [MiG-NJU/MiniSkydive at `6fe9d58`](https://github.com/MiG-NJU/MiniSkydive/tree/6fe9d589c15d1fcccb68190e03226eb80afec708),
[open-skydive at `ac1ae71`](https://github.com/Yanhu007/open-skydive/tree/ac1ae71dec446ff6b9a97d99b20284a3a28dbfbc),
and the original [Skydive announcement](https://openai.com/index/meet-skydive/).
This is a source comparison, primarily of the macOS desktop paths, plus a controlled local
scheduling experiment. It is **not** a matched live benchmark of the three products.

**Recommendation:** keep the Rust executor, SkyLink and Copilot `/responses`. Make it
possible to stop old work before starting new work earlier. Then overlap speech, visual
observation and reversible preparation. See the [implementation plan](../design/implementation-roadmap.md#realtime-control-plan).

## Three different meanings of duplex

| Path | What overlaps | What a running inference can see |
| --- | --- | --- |
| OpenAI Skydive | Actions, continuous desktop video and direct speech tokens | OpenAI describes live media during execution. The precise server scheduler is not public. |
| MiniSkydive desktop, default HTTP VLM | Mic, screen changes, local transcription, model output and a command worker | A `/chat/completions` request has a fixed input. New information can pause dispatch, wake a wait, replace the task or enter the next request. |
| MiniSkydive, optional OpenAI Realtime / Gemini Live | Native bidirectional model sessions with streamed audio and sampled images | Provider-specific. Neither bridge requests synthesized speech output. |
| open-skydive, Copilot | Newest-frame transport and per-line DSL dispatch during a streaming response | Each `response.create` takes a snapshot. A persistent socket saves setup time; it does not turn that snapshot into a live video stream. |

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

**Local probe:** use a real `SessionActor`, `in_memory_pair` and Guardian, with a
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
build). These are not percentiles or an end-to-end latency guarantee. The durable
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
