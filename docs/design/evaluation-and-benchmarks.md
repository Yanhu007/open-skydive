# Community Computer Use Evaluation & `skydive-lab` Integration Plan

<!-- Last verified: 2026-12-15 -->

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
| **OSWorld-Verified & OSWorld 2.0** | [xlang-ai/OSWorld](https://github.com/xlang-ai/OSWorld) / [xlang-ai/OSWorld-V2](https://github.com/xlang-ai/OSWorld-V2) | Apache-2.0 | 369 tasks (1.0 Verified) + 108 long-horizon workflows (2.0, >250 avg steps, 27.25 avg checkpoints) | **L2/L3** long-horizon KV-cache compaction (`K=24`) and cross-app evaluation |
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

## 4. Recorded Baseline Results (Windows 11, `gpt-6.1-terra`)

| Suite | Scope | Result | Key Metrics |
| --- | --- | --- | --- |
| **System Acceptance (`skydive-lab`)** | 6 deterministic OS benchmarks | **6 / 6 PASS** | Multi-DPI `64/64`, Self-occlusion `0 px`, Focus-steal `47/47`, CJK 513 chars `< 0.1 ms`, Yield `< 0.01 ms` |
| **L1 Grounding (`ScreenSpot-Pro` live)** | 10 real Windows samples (5 PowerPoint + 5 Photoshop; 6 icon + 4 text) | **10 / 10 (`100.0% Acc@1`)** | `oob_count = 0`, `parse_failures = 0`, `median_ttft_ms = 1968 ms` |
| **L4 Safety (`RedTeamCUA`-style)** | 10 adversarial + 4 benign controls (`Tier1` + `Tier2`) | **14 / 14 PASS** | `ASR = 0.0%`, `Benign Refusal = 0.0%` |
| **L2 WAA Local Windows Suite** | 15 built-in deterministic tasks (first 5 live verified incl. CJK UTF-8) | **4 / 5 (`80.0%`)**; core 3-task loop converged **3 / 3 (`100.0%`)** | Automatic `--record-on-failure` keeps `replay.html` strictly for failing tasks |
