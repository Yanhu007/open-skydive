# OSWorld / OSWorld 2.0 / WindowsAgentArena Adapter for `open-skydive`

This lightweight Python adapter lets you benchmark `open-skydive` (`skydive-server` + `skydive-copilot` + `skydive-guardian`) directly on:

- **[OSWorld-Verified](https://github.com/xlang-ai/OSWorld)** (368 Ubuntu tasks in the pinned revision, 360 without Google Drive)
- **[OSWorld 2.0](https://github.com/xlang-ai/OSWorld-V2)** (108 long-horizon workflows)
- **[WindowsAgentArena (WAA)](https://github.com/microsoft/WindowsAgentArena)** (154 Windows 11 VM tasks)

**OSWorld-Verified / WAA convergence closed on 2026-12-27.** The retained
[policy A](baseline.json) is a reference for both suites, not a launch plan.
See the [full-run history](../../docs/design/evaluation-and-benchmarks.md#7-full-run-history)
for single-run comparisons and the [stop decision](../../docs/design/evaluation-and-benchmarks.md#6-osworld-and-waa-closeout)
for the earlier targeted experiments.

## Quick Start

1. Start `skydive-server` **once**, independently of the benchmark workers, with your GitHub Copilot token:
   ```powershell
   $env:SKYDIVE_COPILOT_TOKEN = "<your-copilot-token>"
   cargo run --release -p skydive-server --bin skydive-server -- --bind 127.0.0.1:19420
   ```
   Alternatively use `cargo run --release -p skydive-server --bin skydive-server -- --device-login --bind 127.0.0.1:19420`.
   The optional standalone device flow binds only to loopback and refreshes
   short-lived model credentials in memory. It does not print bearer tokens.
   Reuse the running endpoint across tasks and rounds. `agent.reset()` closes
   only the current SkyLink session. It does not sign out the provider or stop
   the server. Do not save a bearer token in an experiment directory.
2. Install the WebSocket dependency in your OSWorld / WAA Python environment:
   ```bash
   pip install "websockets>=12"
   ```
3. For the frozen baseline, keep `baseline.json` next to the adapter. Bind
   the runner's observation budget and model check to the same policy:
   ```python
   import json
   from pathlib import Path
   import skydive_osworld_agent as adapter

   policy_path = Path(adapter.__file__).with_name("baseline.json")
   policy = json.loads(policy_path.read_text(encoding="utf-8"))
   agent = adapter.OpenSkydiveOSWorldAgent(
       server_ws_url="ws://127.0.0.1:19420/v1/skylink",
       screen_width=1920,
       screen_height=1080,
       max_steps=policy["max_steps"],
       expected_model=policy["model"],
   )
   ```
   The adapter does not set server policy. For the standalone server, use
   the [startup settings](#controlled-budget-and-model-comparisons) below
   with both efforts `low` and a 50-observation window. For an existing
   metered pool, pass the same `policy` to `reserve` to check the lane.

Launch the OSWorld runner **from the OSWorld checkout root**. Some official
setup and evaluator resources are relative to the working directory, not the
runner script. A missing local reference can otherwise yield a numeric zero
even for a correct output. Use absolute paths for the run directory and any
shared input cache. Verify that required resources resolve before starting;
do not replace missing references or change recorded scores.

For WAA browser tasks on Chrome 136+, remote debugging requires a non-default
profile. On a **fresh disposable guest** without a profile-specific requirement,
pass `waa_chrome.isolated_chrome_setup(task, guest_profile_dir)` to
`env.reset(task_config=...)`. Choose an unused local directory inside the guest,
never a personal profile. This copies the setup, adding `--user-data-dir` and
`--no-first-run` only to the Chrome CDP launch. It leaves the official evaluator,
target tabs, forwarding and agent inputs unchanged. Pin the same override in both
arms and record its digest separately. Before scheduling inference, verify the
actual reset, CDP connection, rendered target tab and first observation on a
disposable snapshot. Guest startup alone is not a browser readiness check.

After each successful `predict`, run `obs, done = agent.execute_batch(env, obs, actions, trace)`
with a new trace dictionary. Persist it even on exceptions. Both synchronous
DesktopEnv implementations discard the controller response. `executed` requires
a successful guest response and exit code zero; it does not prove the UI goal.
On `failed` or `unknown`, the batch stops and the next prediction receives the
new observation. Never replay uncertain input automatically. Custom runners must
call `record_action_outcome` and `record_batch_settled` before the next prediction.
An interrupted prediction raises instead of returning partial actions or a
synthetic `WAIT`. The adapter refuses further predictions and execution until
`reset()` for a **new** trial. Do not reset and replay the failed observation.

Key names are checked against the guest's PyAutoGUI backend before a press or
chord. An invalid chord must not press even its modifiers. The resulting error
stops dependent actions. `outcome_signals` in the per-turn trace records
which checks fired, separately from action receipts and the official score.
`input_held` records a withheld repeated submission, destination change or
replacement after a potential selection change. A drag or menu choice may
already have executed. The signal does not establish that a later action
made progress.

On Linux X11 guests, non-ASCII input uses the focused window's class to select
the paste shortcut (`Ctrl+Shift+V` in supported terminals, `Ctrl+V` in ordinary
editors). The class is used locally, not sent to the model. A focus change
before paste stops the batch. Without `xclip`, `xsel`, or `xdotool`, the GTK 3
fallback serves clipboard discovery **before** pressing the shortcut, then
waits for a text request. A prefetch alone is not a handoff. A missing request
leaves the outcome unknown and skips dependent actions such as Enter. A text
request does not establish that a command ran or that a file was saved.

Long printable ASCII segments (160 characters or more) use a shorter inter-key
interval on Linux and bounded bursts on Windows, without touching the clipboard.
Tabs and line breaks remain separate key events. The 2-second guest step pause,
explicit sleeps, action budget and per-command receipts are unchanged.

## Reusing a metered evaluation service

On Linux hosts with a private multi-lane SkyLink deployment, keep the provider
in its own user service, not in a benchmark worker's process tree. The operator
registers its `unit`, `pid`, `invocation` (systemd invocation ID), `server_sha256`
and `lanes_sha256` in an owner-only `service.json`. These are non-secret identity
pins, not authentication material. The service working directory contains
`server`, `lanes.json`, `links/<lane>.sock` and `usage/<lane>.jsonl`. Each lane
declares `lane`, `model`, `actor_effort`, `review_effort` and `check_window`.
For an already running deployment, `initial_consumers` can map each lane to
worker units that must exit before it can be borrowed. The standard single-port
server above does not need this metering helper.

```python
from resident_model import reserve

with reserve(registry_path, lane_name, expected_server_sha256, policy) as job:
    # The runner opens a fresh SkyLink session per task, not a new device flow.
    end, calls = run_suite(job.lane.endpoint, job.lane.meter, job.start)
    receipt = job.seal(end, calls)
```

`run_suite` denotes the host runner. Start reading at `job.start` (a byte
offset), return the final consumed offset and the ordered usage records, and
save the receipt with that run's results after the context exits. Never truncate
the service meter or charge previous rounds to a new run. The helper checks
the live process, socket peer, policy and build, rejects overlapping consumers,
and leaves the provider running. A health check is not proof of an upstream
grant. Stop on revoked access or an interrupted model call; do not replay a
task or silently log in again. A stopped in-memory provider may require fresh
consent. A policy mismatch needs a compatible service, not another login.

### Adding policies without another device grant

On a Linux evaluation host, install the release binary as `server` in a new
owner-only directory (0700). Start it there as an independent user service
with `--device-login --eval-pool`, no TCP binding, a private interactive
authorization channel, no core dumps and no automatic restart. Do not send the
device prompt to a persistent journal. The service creates `control.sock` after
the initial lease succeeds. Only the directory owner can add profiles. A legacy
fixed-policy process cannot be upgraded in place: leave it running and obtain
explicit consent for the new service once. Never export its credentials.

For a new pool only, use the policy above for both suites. `max_steps` belongs
to the runner and adapter, not the server lane.

```python
from resident_model import register_profile

lane_policy = {k: policy[k] for k in ("model", "actor_effort", "review_effort", "check_window")}
lanes = [
    dict(lane=f"{suite}-A", **lane_policy)
    for suite in ("osworld", "waa")
]
register_profile(registry_path, unit=unit, invocation=expected_invocation,
                 server_sha256=expected_binary_hash, profile="baseline50", lanes=lanes)
```

`register_profile` requires the expected systemd invocation ID and release
digest. It checks the control peer, immutable manifest and all lane endpoints
before publishing the private registry. Use a new registry path per profile.
For a lost reply inspect `profiles/<profile>/lanes.json` first; an existing
profile can be attested, not overwritten. A profile has 1–16 lanes (64 per
process); names are 1–32 ASCII letters, digits, `_` or `-`. New profiles share
the in-memory provider, not conversations, sockets or usage counters.
Reuse a matching registry with `reserve` above, not another profile per task.
Run the identity check and reservation as the service user, outside guest
containers and any group switch that restricts `/proc` access.

Each completed logical request records the actual transport (`websocket` or
`sse`), requested effort, counts and timings. Compare in order with the
adapter's `model_calls` to distinguish acting, recovery and review. A stream
failure records only a category, elapsed time, effort and whether a command
was emitted. It does not imply command execution, zero cost or a score.
Explicit provider error events (`ws_upstream`, `sse_upstream`) are distinct
from timeouts, socket closure and EOF without completion. An older pool's
`stream` marker alone cannot identify the transport.

If a disposable guest stopped **before** executing a failed model batch, check
the runner's failure stage and guest cleanup first. Inside the reservation,
`trial_guard.seal_interruption(job, end, settled_calls, actor_effort)` checks
the ordered prefix and one terminal stream error. After the reservation exits
successfully, archive the unscored receipt separately from evaluated results,
including its full task key, arm and ordinal. The meter includes the error
record; only `completed_calls` have settled usage. A fresh guest may start
the next untouched task without stopping the other suite. Stop on ambiguous
accounting, changed identity or policy, authorization errors or unsafe cleanup.

HTTP 200 or a `success` flag does not prove that guest setup succeeded.
Check command exit codes and read back required state before submitting
the first frame. After a confirmed initial guard failure and guest cleanup,
the host can call `trial_guard.seal_setup_blocker(job, folder,
required=("ready",), forbidden=("occupied",))` inside the reservation.
The absolute trial folder must contain `entry.json` with `lane` (or `suite`
and `arm` for a `<suite>-<arm>` lane), `invocation` and `usage_offset`, and
`evidence/initial/independent.json` with `available` and named boolean facts.
Use the predeclared checks. Only a confirmed missing prerequisite with all
safety exclusions false, no observations and an empty usage interval can
produce a `blocked` receipt with no score. Verify the full trial identity
beforehand. Unknown scope, stale evidence or an arbitrary permission error
must not authorize skipping checks, elevating privileges or retrying a task.

## Controlled budget and model comparisons

Use one step limit for both the runner and the adapter. Set `max_steps` on
the agent, iterate `range(agent.max_steps)`, break on `done`, and record
`agent.max_steps` in the result. At the limit, evaluate the current state
even if the agent never emitted `DONE`. Another `predict` raises before
sending a frame. One observation can include several guest actions and
internal model calls; neither counts as another observation. Call `reset()`
before the next task.

The standalone server accepts these operator settings **at startup**:

| Variable | Default | Meaning |
| --- | --- | --- |
| `SKYDIVE_MODEL` | `gpt-6.1-terra` | Bare Copilot model ID for the actor and reviewer. |
| `SKYDIVE_ACTOR_EFFORT` | `low` | Actor baseline (`low`, `medium`, `high`); a retry can raise `low` to `medium`. |
| `SKYDIVE_REVIEW_EFFORT` | `low` | Independent delivery, destination and completion checks (`low`, `medium`, `high`). |
| `SKYDIVE_CHECK_WINDOW` | Client budget | Optional positive planning horizon, capped at the actual client budget. It never extends the run. |

Use `expected_model` on the adapter to reject a mismatched handshake before
sending a screenshot or goal. `execute_batch` records `server_model`,
`max_steps` and the observation's ordered `model_calls` (role and requested
effort only). An empty list is not proof of a particular effort: older
servers do not send this field. Check the trace against the deployment
settings before comparing runs. A recorded request is not evidence that
the provider supports the selected tier.

The following describes experimental overrides, not the retained baseline.
For a 50 vs 100 observation comparison, set `SKYDIVE_CHECK_WINDOW=50` in
both arms. This keeps the ordinary inventory opportunities at turns 25
and 40; the real remaining budget is always truthful. A save, substantial
submission or count gap can advance the first check. Without an override
the 100-step arm uses turns 50 and 80. Compare this variant separately.
Change the actor effort, review effort or model **one at a time** on the
same reset tasks, keeping input permissions, timing and official scoring
fixed. Keep separate output directories and record these settings in each
run manifest; do not merge different arms into one result stream.

## P2: offline evaluator diagnostics

Run **after** the runner closes its files, once per suite and deployed build.
Keep the inputs and report on a trusted evaluator host outside agent access.
Do not send references, checks, or diagnostics to `predict` or the guest.

```bash
python3 benchmarks/osworld_adapter/diagnostics.py run/results.jsonl \
  --suite osworld --version build42 --prior previous/results.jsonl \
  --manifest remaining.json --evidence private/evidence.jsonl \
  --output private/diagnostics.jsonl
```

Use `--suite waa` for WAA. `--prior` (repeatable), `--manifest` and
`--evidence` are optional. The output must be new. Only use public task
identifiers and a non-secret build label (letters, digits, `_`, `-`, `.`).
The report omits commands, instructions, paths, exception text and file data.
It never modifies official scores, traces or exceptions. No server is needed.

* Results and priors: UTF-8 JSONL objects with `domain`, full `task_id`,
  numeric `score` or null. Supply only same-suite priors. `prior_best` is
  the maximum valid prior evaluation for that exact pair; `delta` is current
  minus prior best, null without both. Current attempts never become priors.
  `blocked`, `eval_error`/`evaluator_error`, `eval_exception`/`evaluator_exception`,
  generic `error`/`exception`, out-of-range scores and missing scores prevent
  decision and delta attribution. A swallowed evaluator exception recorded
  as zero needs an explicit sidecar flag. Prior exclusions must be in prior rows.
* Optional frozen manifest: `{"clock":["12345678-a","12345678-b"]}` or
  `[["clock","12345678-a"],["clock","12345678-b"]]`. The runner's
  `error_phase=evaluation` is an evaluator exception, not a model failure.
  Missing results are `untested` unless explicitly `blocked`. Results outside
  the manifest are still reported. This tool does not schedule or retry tasks.
* Trace defaults to `run/<domain>_<full_task_id>/trace.jsonl`, one adapter
  `execute_batch` dictionary per turn. No prefix lookup. Terminal precedence:
  result `terminal`, `terminal_state`, `status`, sidecar `terminal`, final trace
  control action (legacy actions without outcomes are intent only). Supported
  values: DONE, FAIL, TIMEOUT, MAX_STEPS, ERROR. For repeated task rows, supply
  separate `trace` paths relative to the results directory and 1-based `attempt`
  per task in the sidecar; otherwise trace attribution is ambiguous.
* `first_divergence` is the first observable turn/receipt anomaly (1-based
  turn, 0-based action), otherwise final mismatches or evaluation failure.
  It is not a causal diagnosis or comparison of screenshots across turns.
  Missing receipts are not successful execution. `false_done` means DONE
  below full credit. Mark `infeasible` explicitly: false makes FAIL a
  `false_fail`; true distinguishes `correct_infeasible` and
  `false_done_infeasible`. Without this flag, FAIL is only a possible
  refusal or possible infeasibility, not ground truth.

Optional evaluator-only sidecar (one JSON object per task/attempt; omit
unknown fields, use booleans for `blocked`, `infeasible`, `evaluator_exception`):

```jsonl
{"domain":"clock","task_id":"12345678-a","blocked":true}
{"domain":"clock","task_id":"12345678-b","infeasible":false,"checks":{"location":"mismatch","structure":"match"}}
```

For local comparisons add any of these fields to a sidecar row:

```json
{
  "actual_location": "Desktop/report.docx",
  "expected_location": "Documents/report.docx",
  "files": {"actual":"out/report.docx","expected":"ref/report.docx"},
  "checkpoints": {"initial":"start/report.docx","final":"end/report.docx","scored":"out/report.docx"},
  "renders": {"actual":"out/page.png","expected":"ref/page.png"}
}
```

File paths must resolve under the sidecar directory. Location compares exact
guest strings, not staging paths. Ordinary content uses exact bytes (32 MiB
limit). Same-format DOCX/XLSX/PPTX/ODT/ODS/ODP pairs compare main XML text
and selected values separately from tree shape and selected coordinates
(16 MiB XML limit). XLSX structure includes native chart and pivot definitions,
series references and field bindings. This is approximate: formatting, object
visibility, cell semantics, recalculation and equivalent XML encodings are not resolved.
No Office process runs. Supply aligned PNG/JPEG/WebP renders for exact RGBA
comparison (optional Pillow, up to 16 MP each). `checks` overrides individual
`location`, `content`, `structure`, `rendering` findings with evaluator verdicts:
`match`, `mismatch`, `unknown` (no evidence), `unavailable` (comparison failed,
including missing files or decoder). None of these checks rescore the task.

Optional `checkpoints` compare the same target at reset, immediately before
evaluation and in the evaluator's actual copy. `initial_to_final` and
`final_to_scored` report byte, content and structure comparisons separately.
Use `null` for a missing copy; it makes affected comparisons unavailable.
An evaluator may activate a window and save it before reading. A change only
between `final` and `scored` is not proof of an agent save; a byte difference
alone is not proof of changed content. These comparisons do not override the
reference checks, decision or official score.

### Measuring the unresolved set

Use `--convergence` instead of `--output` to print one JSON summary per
suite without writing to the run. Pass the expected **exact** deployed build
ID, the frozen queue, and all accepted prior runs, starting with a complete
suite baseline. Exclude interrupted runs, scratch results and other suites.

```bash
python3 benchmarks/osworld_adapter/diagnostics.py run/results.jsonl \
  --suite waa --version build42 --manifest remaining.json \
  --prior baseline/results.jsonl --prior previous/results.jsonl --convergence
```

The queue must match the full set without a valid prior full score. A duplicate,
unplanned result or missing/mixed build ID invalidates the comparison. `remaining`
is the queue size minus `new_full` entries only. `partial_gain`, `regression`
and `no_valid_prior` describe other scored changes; `states` also accounts for
exceptions, blockers and untested tasks. A partial run is not a final result.
This counts first full scores, not reproducibility or the effect of a specific
change. Never infer that untested tasks or past passes did not regress.

## Unit Tests

```bash
python -m unittest discover -s benchmarks/osworld_adapter -v
```
