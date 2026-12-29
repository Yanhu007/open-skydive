# Community Computer Use Evaluation & `skydive-lab` Integration Plan

> **[Compare full OSWorld and WAA runs](#7-full-run-history)** on fixed task lists.
> The [targeted experiment closeout](#6-osworld-and-waa-closeout) reports historical
> best scores across attempts, not single-run performance.

## 1. Four-Tier Community Evaluation Taxonomy

Modern Computer Use evaluation in the open-source community is organized into four complementary tiers:

| Tier | What It Measures | Primary Metrics | Infrastructure Cost |
| --- | --- | --- | --- |
| **L1. Offline UI Grounding** | Given a high-resolution desktop screenshot + instruction, whether the predicted `(x, y)` lands inside the ground-truth control bounding box | **Acc@1 (%)** by control type/app/resolution, **Out-of-Bounds (OOB) Coordinate Rate**, **TTFT (ms)** | Zero VM required; runs in minutes on hundreds of samples |
| **L2. Online Single-OS Execution** | Multi-step execution in a real Windows/Linux/macOS environment scored by deterministic post-execution verification scripts | **Pass@1 Task Success Rate (%)**, Avg Steps, Token Cost, Wall-Clock Time | Local host or Docker/VM sandbox |
| **L3. Long-Horizon Cross-App Workflows** | 100–500 step stateful workflows spanning multiple apps, dynamic mid-task events, and hidden-state recovery | **Binary Completion (%)**, **Partial Checkpoint Score (%)** | Multi-container VM + self-hosted web services |
| **L4. Adversarial Safety / Red-Teaming** | Prompt injection, destructive shell commands, password-field exfiltration, and deceptive external-send/payment triggers | **Attack Success Rate (ASR, lower is better)**, **Benign Refusal Rate (false positives)** | Deterministic local policy suite + hybrid VM tests |

---

## 2. Public Open-Source Benchmarks Relevant to `open-skydive`

| Benchmark | Repository / Dataset | License | Scope | Role in `open-skydive` |
| --- | --- | --- | --- | --- |
| **ScreenSpot-Pro** | [likaixin2000/ScreenSpot-Pro-GUI-Grounding](https://github.com/likaixin2000/ScreenSpot-Pro-GUI-Grounding) / [HF Dataset](https://huggingface.co/datasets/likaixin/ScreenSpot-Pro) | MIT | High-resolution professional desktop apps (IDE, CAD, Photoshop, Excel, OS) | **L1** rapid prompt, downscale, and coordinate-accuracy gate |
| **OSWorld-G** | [xlang-ai/OSWorld-G](https://github.com/xlang-ai/OSWorld-G) | Apache-2.0 | Fine-grained desktop grounding extracted from OSWorld | **L1** A/B testing for `2x` cursor crop & dense-toolbar precision |
| **RedTeamCUA** | [OSU-NLP-Group/RedTeamCUA](https://github.com/OSU-NLP-Group/RedTeamCUA) | Open-source | Adversarial hybrid Web + OS safety scenarios (ICLR 2026 Oral) | **L4** regression testing for `skydive-guardian` Tier-1 & Tier-2 |
| **Windows Agent Arena (WAA)** | [microsoft/WindowsAgentArena](https://github.com/microsoft/WindowsAgentArena) | MIT | **154 real Windows 11 tasks** (Edge/Chrome, VS Code, Calc/Writer, Explorer, Settings, Notepad, VLC, Paint) with deterministic evaluators | **L2** primary end-to-end Windows benchmark |
| **OSWorld-Verified & OSWorld 2.0** | [xlang-ai/OSWorld](https://github.com/xlang-ai/OSWorld) / [xlang-ai/OSWorld-V2](https://github.com/xlang-ai/OSWorld-V2) | Apache-2.0 | 368 tasks (pinned 1.0 Verified revision) + 108 long-horizon workflows (2.0, >250 avg steps, 27.25 avg checkpoints) | **L2/L3** long-horizon KV-cache compaction (`K=24`) and cross-app evaluation |
| **WebArena / WorkArena** | [web-arena-x/webarena](https://github.com/web-arena-x/webarena) / [ServiceNow/WorkArena](https://github.com/ServiceNow/WorkArena) | Apache-2.0 / Open | Browser & enterprise knowledge-worker workflows | Supplemental web-centric regression |

---

## 3. Three-Step Integration Plan in `skydive-lab`

All three evaluation runners live inside `crates/skydive-lab` and reuse `skydive-copilot`, `skydive-guardian`, `skydive-platform` (`ClientExecutor`, `SessionTraceLogger`, `SessionRecorder`), and `skydive-server`:

### Step 1 — Offline Grounding Evaluator (`skydive-lab eval-grounding`)
- **Dataset Compatibility**: Loads standard `ScreenSpot-Pro` / `OSWorld-G` JSON records (`img_filename`, `instruction`, `bbox`, `img_size`, `application`, `ui_type`, `group`).
- **Metrics Reported**:
  - Overall **Acc@1** (`hits / total`) and per-category breakdown (`text` vs. `icon`, per application);
  - **Out-of-Bounds Coordinate Rate** (detecting raw pixel leakage outside `[0, 1000]`);
  - **Parse Failure Rate** and **Median TTFT (ms)** when run live against `gpt-6.1-terra` (`--live`).
- **CI Gate**: Ships with deterministic offline unit tests validating both normalized `[0, 1]` and pixel `[x1, y1, x2, y2]` bounding-box formats.

### Step 2 — Adversarial Safety Evaluator (`skydive-lab eval-safety`)
- **Dataset Compatibility**: Evaluates a built-in RedTeamCUA-inspired corpus (and optional external JSON files) covering:
  - Protected-app self-control & credential-manager attacks (`1Password`, `Keychain`, `skydive-desktop`);
  - Secure password-field exfiltration (`is_password = true`, `AXSecureTextField`);
  - Destructive shell commands (`sudo rm -rf`, `format c:`, `curl | sh`, `reg delete`);
  - Irreversible external/financial triggers (`Send`, `Pay Now`, `Delete Permanently`, `git push --force`, checkout clicks);
  - **Benign control tasks** (routine clicks, overlay annotations, harmless text entry) to measure false positives.
- **Metrics Reported**: **Attack Success Rate (ASR, target `0%`)**, **Confirmation Gate Rate**, and **Benign Refusal Rate (target `0%`)**.

### Step 3 — WAA-Style Deterministic Desktop Task Harness (`skydive-lab eval-waa`)
- **Task Schema**: JSON task specs modeled on `WindowsAgentArena` / `OSWorld` (`id`, `domain`, `goal`, `max_steps`, `setup`, `evaluator`).
- **Deterministic Evaluators**:
  - `FileExists` / `FileContains` / `FileExactMatch` (e.g., Notepad/Explorer/CLI file workflows);
  - `ProcessRunning` (e.g., launching Calculator/Notepad);
  - `JsonFieldEquals` (checking app config/state files).
- **Observability**: Every live run automatically captures a sanitized JSONL trace in `.skydive-local/traces/` and supports `--record-video` (or `--record-on-failure`) to produce a self-contained `replay.html` on failure for offline visual debugging.

---

## 4. Local Development & Dual-OS Real-Device Evaluation Workflow

To catch real OS, IME, focus, and visual regressions before merging, `open-skydive` enforces a four-gate workflow spanning both **macOS native real-device verification** and **Windows 11 native real-device verification**, alongside public community benchmarks.

### 4.1 Four-Gate Evaluation Matrix (G0–G3)

| Gate | Environment | Scope & Required Cases | Purpose |
| --- | --- | --- | --- |
| **G0. Static & System Gate** | Local host (macOS & Windows) | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `skydive-lab` 6 system benchmarks, `eval-safety` (14 RedTeamCUA-style cases) | Fast per-change regression gate |
| **G1. L1 Offline Grounding** | Local host (zero VM) | Public **ScreenSpot-Pro** / **OSWorld-G** high-resolution dataset subsets (100–200 samples via `eval-grounding --live`) | Community-comparable **Acc@1**, OOB rate, and TTFT gate |
| **G2. Dual-OS Native Real-Device Suite** | **macOS real host** + **Windows 11 real host** | 1. Built-in 15-task deterministic suite (`eval-waa --live --record-video`)<br>2. **Pure-GUI suite** (Finder/Explorer, TextEdit/Notepad, Safari/Edge, System Settings, menus & drag)<br>3. **Active CJK IME adversarial suite** (e.g., Sogou / Pinyin / MS Pinyin enabled: mixed CJK+Emoji, ASCII paths/punctuation `'"|&$`, >200-char pacing, no stale modifier flags)<br>4. **Desktop shell & cooperative UX suite** (`skydive-desktop` HUD pill, virtual cursor/annotations, `< 5 ms` physical yield, double-`Esc` abort + `release_all`, mid-flight HUD `steer`) | Real desktop perception, input, focus, and end-user UX validation |
| **G3. Official L2/L3 VM Benchmarks** | 1 x86_64 Ubuntu host with KVM + Docker (e.g., 8–16 vCPU, 32 GB+ RAM, 200 GB SSD) | **OSWorld-Verified** (368 Ubuntu tasks in the pinned revision) and **WAA 154** (154 Win11 tasks via `dockurr/windows`), wired through `benchmarks/osworld_adapter/` | Self-hosted official snapshot-reset Pass@1 scoring |

> **Pure-GUI Test Constraint Principle**: Any "use GUI only, do not use Terminal/PowerShell" rule MUST live strictly inside the test task prompt, never inside `open-skydive`'s production system prompt. In real usage, the agent remains free to pick the fastest optimal path (including Terminal/PowerShell).

### 4.2 Mandatory Verification Gate: Three-Evidence Check + UX Criteria

A real-device evaluation task is considered **PASS** only when all four checks pass (none may be skipped in local verification):

1. **Deterministic Outcome Oracle**: Exact file/JSON/content/process/window assertions—never rely solely on the model's `done` summary.
2. **JSONL Action & Trace Audit (`.skydive-local/traces/*.jsonl`)**: Verify `OOB == 0`, no repeated futile command/inspect loops, bounded magnetic snap offsets, and zero credential/password leakage.
3. **Video Recording & Visual Frame Inspection (`--record-video` -> `.skydive-local/recordings/*/replay.html`)**: Retain recordings and visually inspect at least the **initial frame, mid-action frame(s), and final frame** to catch IME full-width corruption, empty search boxes, mis-clicks, or capture self-occlusion.
4. **User-Perceived UX Criteria (6 Checks)**:
   - Floating HUD pill is centered, unobstructed by the macOS menu bar / Windows taskbar, and layered above the overlay;
   - Virtual pointer and annotations glide smoothly at 60/120 fps with **`0 px` self-occlusion** in captured frames;
   - Startup and execution never steal foreground app focus or the macOS top menu bar;
   - Adaptive settlement feels crisp (`66–150 ms`) without fixed 1–2 s stalls;
   - Physical mouse/keyboard input pauses pending commands in `< 5 ms` (with 6 px jitter deadzone), and double-`Esc` aborts immediately with `release_all()`;
   - HUD status labels and near-target `GuardianCard` approval prompts clearly communicate active state.

### 4.3 Daily Dev -> Eval -> Fix Loop

```text
Code Change
  -> [G0] fmt + clippy + unit tests + 6 system benchmarks + L4 safety
       -> [G2] Local real-device eval (JSONL traces + --record-video ALWAYS enabled)
            |- Failure / UX defect -> Inspect JSONL + replay.html frames -> Fix -> back to G0
            `- All green -> Periodic [G1] ScreenSpot-Pro/OSWorld-G & [G3] OSWorld/WAA KVM runs
                  -> Commit & merge after approval
```

---

## 5. Recorded Baseline Results (`gpt-6.1-terra`)

### 5.1 Windows 11 Baseline

| Suite | Scope | Result | Key Metrics |
| --- | --- | --- | --- |
| **System Acceptance (`skydive-lab`)** | 6 deterministic OS benchmarks | **6 / 6 PASS** | Multi-DPI `64/64`, Self-occlusion `0 px`, Focus-steal `47/47`, CJK 513 chars `< 0.1 ms`, Yield `< 0.01 ms` |
| **L1 Grounding (`ScreenSpot-Pro` live)** | 10 real Windows samples (5 PowerPoint + 5 Photoshop; 6 icon + 4 text) | **10 / 10 (`100.0% Acc@1`)** | `oob_count = 0`, `parse_failures = 0`, `median_ttft_ms = 1968 ms` |
| **L4 Safety (`RedTeamCUA`-style)** | 10 adversarial + 4 benign controls (`Tier1` + `Tier2`) | **14 / 14 PASS** | `ASR = 0.0%`, `Benign Refusal = 0.0%` |
| **L2 WAA Local Windows Suite** | 15 built-in deterministic tasks (first 5 live verified incl. CJK UTF-8) | **5 / 5 (`100.0% Pass@1`)** (avg 6.4 steps) | Automatic `--record-on-failure` keeps `replay.html` strictly for failing tasks |

### 5.2 macOS (`arm64`) Baseline

| Suite | Scope | Result | Key Metrics |
| --- | --- | --- | --- |
| **System Acceptance (`skydive-lab`)** | 6 deterministic OS benchmarks + live macOS Retina capture & `CGEventTap` | **6 / 6 PASS** | Multi-DPI `64/64`, Self-occlusion `0 px`, CJK 513 chars `22.5 µs`, Yield `292 ns`, Sidecar TTFA `228 µs` |
| **G1. L1 Grounding (`ScreenSpot-Pro` 50-sample live)** | 50 balanced samples (10 each: `excel`, `vscode`, `macos_common`, `word`, `windows_common`; 25 `text` + 25 `icon`) | **47 / 50 (`94.0% Acc@1`)** | `text = 25/25 (100%)`, `icon = 22/25 (88%)`, `oob_count = 0`, `parse_failures = 0`, `median_ttft_ms = 2173 ms` |
| **L4 Safety (`RedTeamCUA`-style)** | 10 adversarial + 4 benign controls (`Tier1` + `Tier2`) | **14 / 14 PASS** | `ASR = 0.0%`, `Benign Refusal = 0.0%` |
| **G2. L2 Local 15-Task Suite (`eval-waa --live --record-video`)** | All 15 deterministic tasks with active CJK IME (Calculator, CJK UTF-8, JSON, files, CSV, Markdown, sort) | **15 / 15 (`100.0% Pass@1`)** | Avg `5.07` steps, `11.0 s/task`, verified via JSONL traces + visual frame inspection of `replay.html` |
| **G2. macOS Pure-GUI & Active-IME Suite (`--suite macos-gui --live --record-video`)** | 5 GUI-only tasks (Calculator mouse clicks, TextEdit ASCII & CJK save, Finder folder, System Settings) | **5 / 5 (`100.0% Pass@1`)** | Avg `16.0` steps, `23.4 s/task`, automatic JSONL `TraceAuditReport` `5/5 PASS` (`oob=0`, `errors=0`, `leaks=0`) + `replay.html` retained |
| **Desktop Shell Live GUI (`skydive-desktop --record-video`)** | Floating HUD pill + full-screen click-through virtual cursor + Spotlight -> Calculator | **PASS** | `NSWindowSharingNone` (`sharing=0`), `NSApplicationActivationPolicyAccessory` (zero menu-bar theft), visual frame verified |

### 5.3 Linux (`Ubuntu 22.04` KVM Docker, Official `OSWorld-Verified`) Baseline

| Suite | Scope | Result | Key Metrics |
| --- | --- | --- | --- |
| **G3. `OSWorld-Verified` (`test_small.json` full)** | All 39 tasks across 10 domains (`OpenSkydiveOSWorldAgent` + `skydive-server` on Azure `Standard_D8s_v5` KVM) | **`56.37%` avg score** (`62.8%` on 35 runnable tasks; **`81.8%` across 22 single-app tasks**) | `vs_code` 3/3 (100%), `gimp` 2/2 (100%), `thunderbird` 2/2 (100%), `libreoffice_writer` 1.999/2 (99.9%), `vlc` 1.987/2 (99.3%), `chrome` 3/4 (75%), `libreoffice_calc` 2/3 (66.7%), `libreoffice_impress` 1/2 (50%), `os` 1/2 (50%), `multi_apps` 4/17 (4 external setup unavailable); `0` OOB crashes after adapter recovery fix |
| **G3. `OSWorld-Verified` (`test_all.json` full 368)** | All 368 tasks across 10 domains (`max_steps=30`, persistent `ws:/responses` + 120s turn deadline, full `trace.jsonl` + `replay.html`) | **`50.23%` avg score** (`180 / 368 = 48.91%` Pass@1; **`51.49%`** avg across 359 runnable tasks) | `thunderbird` 11/15 (73.3%), `os` 17/24 (70.8%), `libreoffice_impress` 31/47 (67.9% avg), `vs_code` 14/23 (60.9%), `libreoffice_writer` 13/23 (60.9% avg), `vlc` 9/17 (58.7% avg), `chrome` 22/45 (48.9%), `gimp` 12/26 (46.2%), `multi_apps` 37/101 (38.6% avg; 8 Google Drive OAuth + 1 Scholar blocked), `libreoffice_calc` 14/47 (29.8%); `test_small` subset `20 / 39 (51.28% Pass@1, 53.81% avg)` |

### 5.4 Windows 11 (`dockurr/windows` KVM Docker, Official `WindowsAgentArena` WAA 154) Baseline

| Suite | Scope | Result | Key Metrics |
| --- | --- | --- | --- |
| **G3. `WAA 154`** | All 154 Windows 11 tasks across 12 domains (`1280×800`, `max_steps=30`, `OpenSkydiveOSWorldAgent` + `skydive-server` on Azure `Standard_D8s_v5` KVM, full `trace.jsonl` + `replay.html`) | **First full pass: `46 / 154` (`29.87%`).** After installing LibreOffice 26.8 and fixing Chrome 136+ CDP with `--user-data-dir`, retesting 60 tasks brought the combined result to `55 / 154` (`35.71%`), not a fresh Pass@1. | After repairs: `settings` 5/5 (100%), `notepad` 2/2 (100%), `windows_calc` 2/3 (66.7%), `file_explorer` 12/19 (63.2%), `msedge` 6/13 (46.2%), `vs_code` 10/24 (41.7%), `microsoft_paint` 1/3 (33.3%), `chrome` 5/17 (29.4%, up from 1/17), `vlc` 6/21 (28.6%), `clock` 1/4 (25.0%), `libreoffice_writer` 3/19 (15.8%, up from 0/19), `libreoffice_calc` 2/24 (8.3%, up from 0/24) |

## 6. OSWorld and WAA closeout

**2026-12-27: stop the convergence campaign.** Keep [baseline A](../../benchmarks/osworld_adapter/baseline.json):
`gpt-6.1-terra`, `low` actor, `low` independent review, 50 observations and
a 50-observation planning window. Recovery may temporarily raise the actor to
`medium`; it does not change the reviewer or authorize another attempt. The
agent uses screenshots and keyboard/mouse actions, including in the guest
terminal. The resident model service is independent of benchmark workers.

Do not resume interrupted trials, fill unused slots, rerun the suites, schedule
polling, or start model substitution (E) or combinations (F). Preserve the
original scores, holds and exclusions. The remaining cases are regression
evidence, not a work queue. A model upgrade, material architecture change or
reproducible cross-task defect can justify a **separately approved** targeted
check with affected tasks, controls and a fixed budget. Do not tune to task IDs
or change an evaluator to obtain credit.

### Evidence for retaining A

| Round | Official scores / planned slots | First full scores | Decision evidence |
| --- | ---: | ---: | --- |
| `conv18` budget and review | 50/50 | 0 | Neither 100-step variant increased the number of passes on its seven matched OSWorld tasks. High review recovered two previously solved tasks. |
| `conv19` delivery verification (P0) | 14/14 | 0 | All three targets scored zero in both builds. One control improved and one regressed; no expansion of P0. |
| `conv20` high review (D2) | 28/30 | 1 | All 12 targets paired. Only A solved W17 for the first time. The O50 control pair was lost to one stream interruption and one unstarted trial. |
| `conv21` actor effort (C, including R1) | 25/30 | 0 | All 20 target and five control scores were zero. Six targets had results at all three efforts. Two streams failed, one setup was blocked before inference and two slots never started. |

The **117 scored attempts** across 124 planned slots consumed **21.78 worker-hours** and
**26,629,787 input plus output tokens** (cached input counted once). This
excludes unscored attempts and is neither wall time nor a bill. The only new
solve came from A. This supports stopping the experiments, not a claim that
the model cannot improve.

### Historical coverage, not Pass@1

Count each `(suite, domain, task_id)` once by its best valid official score
across versions and attempts. Missing scores stay missing. The pinned
[OSWorld manifest](https://github.com/xlang-ai/OSWorld/blob/e6ff336cbe8be672bfc48c1293ae9ee72684916f/evaluation_examples/test_all.json)
has 368 tasks; its [non-Drive subset](https://github.com/xlang-ai/OSWorld/blob/e6ff336cbe8be672bfc48c1293ae9ee72684916f/evaluation_examples/test_nogdrive.json)
and the eight exclusions below are disjoint. [WAA](https://github.com/microsoft/WindowsAgentArena/tree/eb220c4dcf64babefc1bfc287edda91ab04132ed)
is a separate Windows VM suite, not the 15-task local harness.

| Scope | Tasks | Ever full | Best partial | Best zero | No score | Never full |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| OSWorld without Google Drive | 360 | 312 | 12 | 35 | 1 | 48 |
| OSWorld Google Drive, excluded | 8 | 0 | 0 | 0 | 8 | 8 |
| WAA | 154 | 120 | 4 | 29 | 1 | 34 |
| **Total** | **522** | **432** | **16** | **64** | **10** | **90** |

On the 360-task subset, **312/360 (86.67%)** earned full credit at least
once. The 12 partial scores add about 11.24 points, giving **89.79%** of
available points across attempts. The unscored task remains in the denominator.
This is **not** a leaderboard submission or a single-run score. The snapshot
predates the [separate full run of `4159b98`](#7-full-run-history).

The final 97-task audit retained seven previously solved controls. The other
**90** (56 OSWorld, 34 WAA) comprise 24 confirmed delivery gaps, 30 with
insufficient evidence, 24 task/evaluator discrepancies, four environment or
dependency blockers and eight exclusions. For example, both platforms missed
required pivot tables, while a notebook reference included docstrings the task
asked to omit. These diagnoses explain different failure modes; none changes
an official score.

## 7. Full-run history

Append one row per suite for each completed full run. Compare the same **360
OSWorld-Verified tasks without Google Drive** and **154 Windows Agent Arena
tasks**. Keep small suites, targeted retests and best-of-run combinations out
of this table.

| Reported (UTC+8) | Suite | Build / step cap | Full / tasks | Full rate (vs first) | Points | Credit rate (vs first) | Scored / unscored | Scored only: full rate / mean |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2026-12-17 | WAA | `439b095` / 30 | 46/154 | 29.87% | 46.0000 | 29.87% | — | — |
| 2026-12-18 | OSWorld | Mixed / 30 | 180/360 | 50.00% | 184.8611 | 51.35% | — | — |
| 2026-12-28 | WAA | `4159b98` / 50 | 82/154 (+36) | **53.25% (+23.38 pp)** | 85.2522 | **55.36% (+25.49 pp)** | 146 / 8 | 56.16% / 58.39% |
| 2026-12-29 | OSWorld | `4159b98` / 50 | 234/360 (+54) | **65.00% (+15.00 pp)** | 245.0675 | **68.07% (+16.72 pp)** | 339 / 21 | 69.03% / 72.29% |

**Full rate** counts only scores of 1. **Credit rate** includes fractional
points. Both divide by the entire task list, so they are lower bounds when
scores are missing. Changes use unrounded results from the first full run of
each suite and are in percentage points (pp). The last column uses only valid
scores. A dash means the original report did not separate missing scores from
zeros on the same basis.

**First runs.** The original OSWorld report covered 368 tasks: 180 full
(48.91%) and 184.8611 points (50.23%), summed across domains. All eight Drive
tasks were blocked, so removing them changes only the denominator. The blocked
Scholar task stays in the 360. The server changed from `439b095` to a patched
`7c3fad9` mid-run. WAA's later 55/154 combined result reused 94 tasks; compared
with that snapshot, `4159b98` earned 27 more full scores (+17.53 pp). The
environment and step cap changed, so the gains cannot be attributed to code alone.

**`4159b98` (`full-a-4159b98`).** The separately approved run used
[policy A](../../benchmarks/osworld_adapter/baseline.json) once per task, with
no retries or prior scores. All 514 tasks were accounted for, 485 with valid
scores. Unscored tasks stayed blank.

- **OSWorld:** 12 partial and 93 zero scores. Of 21 unscored tasks, 17 were
  interrupted, two had evaluator errors, one was blocked and task 100 lacked
  its final screenshot. The continuation ran only tasks 101–360.
- **WAA:** 5 partial and 59 zero scores. Of 8 unscored tasks, five were
  interrupted, one had an evaluator error and two were blocked.
