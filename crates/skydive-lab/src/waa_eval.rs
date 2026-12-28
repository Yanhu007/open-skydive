//! L2 Online Deterministic Desktop Task Harness modeled on `WindowsAgentArena` (WAA)
//! and `OSWorld`, with deterministic setup/verification hooks, sanitized JSONL traces,
//! and optional `--record-video` visual debugging artifacts.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use skydive_platform::{
    AccessibilityProvider, ClientExecutor, CoordinateMapper, ExecutorConfig, InputInjector,
    ScreenCaptureProvider, SessionRecorder, SessionTraceLogger, YieldAction,
};
use skydive_proto::{ClientEvent, ExecutionMode};
use skydive_server::{SessionActor, SessionConfig, TurnRunner};
use skydive_transport::{TaskControls, in_memory_pair};

/// A headless suite cannot resume safely after the operator takes the desktop.
/// Keep the stop latched between tasks, including while a recorder is flushing.
#[derive(Debug, Default, Clone)]
pub struct WaaControls {
    interrupted: Arc<AtomicBool>,
    active: TaskControls,
}

impl WaaControls {
    pub fn on_input(&self, action: YieldAction) {
        if action != YieldAction::IgnoreSynthetic
            && !self.interrupted.swap(true, Ordering::AcqRel)
            && let Err(err) = self.active.interrupt(true)
        {
            eprintln!("error: failed to interrupt WAA task: {err}");
        }
    }

    pub fn interrupted(&self) -> bool {
        self.interrupted.load(Ordering::Acquire)
    }
}

/// Deterministic environment setup step executed before a task begins.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetupAction {
    /// Ensures a directory exists.
    CreateDir {
        /// Directory path.
        path: String,
    },
    /// Removes a stale file if present.
    RemoveFile {
        /// File path.
        path: String,
    },
    /// Writes initial fixture content to a file.
    WriteFile {
        /// File path.
        path: String,
        /// UTF-8 file content.
        content: String,
    },
}

/// Deterministic post-execution verification rule returning binary reward (`0` or `1`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TaskEvaluator {
    /// Passes if `path` exists on disk.
    FileExists {
        /// File path.
        path: String,
    },
    /// Passes if `path` exists and contains `needle`.
    FileContains {
        /// File path.
        path: String,
        /// Expected substring.
        needle: String,
    },
    /// Passes if `path` exists and its trimmed UTF-8 content equals `expected`.
    FileExactMatch {
        /// File path.
        path: String,
        /// Expected content.
        expected: String,
    },
    /// Passes if JSON file at `path` has top-level `field == expected`.
    JsonFieldEquals {
        /// JSON file path.
        path: String,
        /// Top-level JSON key.
        field: String,
        /// Expected JSON value.
        expected: serde_json::Value,
    },
    /// Passes if the model's final completion summary contains `needle` (case-insensitive).
    SummaryContains {
        /// Expected substring in completion summary.
        needle: String,
    },
}

/// Single WAA / OSWorld-style desktop task specification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaaTaskSpec {
    /// Unique task identifier (e.g. `waa-calc-001`).
    pub id: String,
    /// Application domain (`calculator`, `notepad`, `files`, `vscode`, `edge`).
    pub domain: String,
    /// Natural-language instruction given to the agent.
    pub goal: String,
    /// Maximum interactive turns allowed for this task.
    #[serde(default = "default_max_steps")]
    pub max_steps: u32,
    /// Deterministic pre-task setup actions.
    #[serde(default)]
    pub setup: Vec<SetupAction>,
    /// Deterministic post-task evaluator.
    pub evaluator: TaskEvaluator,
}

const fn default_max_steps() -> u32 {
    50
}

/// Automatic JSONL trace-log audit summary enforcing zero OOB coordinates,
/// zero secret leakage, and loop/error visibility.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TraceAuditReport {
    /// Total command events recorded in the trace.
    pub command_events: usize,
    /// Commands whose `normalized_point` fell outside `[0, 1000]`.
    pub oob_coords: usize,
    /// Commands recorded with `ok == false`.
    pub command_errors: usize,
    /// Longest run of identical consecutive DSL commands.
    pub max_consecutive_repeats: usize,
    /// Raw credential/token patterns detected in trace lines (must be 0).
    pub secret_leaks: usize,
    /// Overall audit pass (`oob_coords == 0 && secret_leaks == 0`).
    pub audit_passed: bool,
}

/// Audits a sanitized JSONL session trace file on disk.
pub fn audit_trace_jsonl(path: &Path) -> TraceAuditReport {
    let Ok(raw) = fs::read_to_string(path) else {
        return TraceAuditReport::default();
    };
    audit_trace_contents(&raw)
}

pub(crate) fn audit_trace_contents(raw: &str) -> TraceAuditReport {
    let mut report = TraceAuditReport::default();
    let mut prev_dsl: Option<String> = None;
    let mut current_run = 0usize;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains("gho_") || trimmed.contains("ghu_") || trimmed.contains("Bearer ") {
            report.secret_leaks += 1;
        }
        let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        if val.get("event").and_then(serde_json::Value::as_str) != Some("command") {
            continue;
        }
        report.command_events += 1;
        if val.get("ok").and_then(serde_json::Value::as_bool) == Some(false) {
            report.command_errors += 1;
        }
        if let Some(arr) = val
            .get("normalized_point")
            .and_then(serde_json::Value::as_array)
            && arr.len() == 2
            && let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64())
            && (!(0.0..=1000.0).contains(&x) || !(0.0..=1000.0).contains(&y))
        {
            report.oob_coords += 1;
        }
        if let Some(dsl) = val.get("dsl").and_then(serde_json::Value::as_str) {
            if prev_dsl.as_deref() == Some(dsl) {
                current_run += 1;
            } else {
                current_run = 1;
                prev_dsl = Some(dsl.to_owned());
            }
            if current_run > report.max_consecutive_repeats {
                report.max_consecutive_repeats = current_run;
            }
        }
    }
    report.audit_passed = report.oob_coords == 0 && report.secret_leaks == 0;
    report
}

/// Evaluation outcome for one [`WaaTaskSpec`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaaTaskOutcome {
    /// Task ID.
    pub id: String,
    /// Application domain.
    pub domain: String,
    /// Binary Pass@1 reward (`true` = 1.0, `false` = 0.0).
    pub passed: bool,
    /// Human-readable evaluator verification detail.
    pub evaluator_detail: String,
    /// Agent terminal status string.
    pub executor_status: String,
    /// Atomic commands executed.
    pub steps_executed: usize,
    /// Wall-clock duration in milliseconds.
    pub duration_ms: u64,
    /// Path to sanitized JSONL trace log, if written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_log_path: Option<String>,
    /// Automatic JSONL trace audit summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_audit: Option<TraceAuditReport>,
    /// Path to self-contained `replay.html`, if `--record-video` was enabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replay_html: Option<String>,
}

/// Run identity emitted only by the built-in native live runner retaining every recording.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedWaaRun {
    pub platform: String,
    pub model: String,
    pub build_id: Option<String>,
}

/// Aggregated WAA benchmark suite report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaaEvalReport {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded_run: Option<RecordedWaaRun>,
    /// Total tasks executed.
    pub total: usize,
    /// Tasks passing deterministic evaluation.
    pub passed: usize,
    /// Pass@1 success rate percentage (`0.0..=100.0`).
    pub pass_at_1_pct: f64,
    /// Average atomic steps executed per task.
    pub avg_steps: f64,
    /// Total suite duration in milliseconds.
    pub total_duration_ms: u64,
    /// Per-task outcomes.
    pub tasks: Vec<WaaTaskOutcome>,
}

/// Loads a JSON array of [`WaaTaskSpec`]s from `path`.
pub fn load_waa_tasks(path: &Path) -> Result<Vec<WaaTaskSpec>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("failed to read WAA tasks: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid WAA task JSON: {e}"))
}

/// Executes all pre-task [`SetupAction`]s deterministically.
pub fn apply_setup_actions(actions: &[SetupAction]) -> Result<(), String> {
    for action in actions {
        match action {
            SetupAction::CreateDir { path } => {
                fs::create_dir_all(path).map_err(|e| format!("CreateDir `{path}` failed: {e}"))?;
            }
            SetupAction::RemoveFile { path } => {
                let p = Path::new(path);
                if p.exists() {
                    fs::remove_file(p).map_err(|e| format!("RemoveFile `{path}` failed: {e}"))?;
                }
            }
            SetupAction::WriteFile { path, content } => {
                if let Some(parent) = Path::new(path).parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("WriteFile parent `{path}` failed: {e}"))?;
                }
                fs::write(path, content).map_err(|e| format!("WriteFile `{path}` failed: {e}"))?;
            }
        }
    }
    Ok(())
}

/// Runs a deterministic [`TaskEvaluator`] and returns `(passed, detail)`.
pub fn evaluate_task_result(evaluator: &TaskEvaluator, agent_summary: &str) -> (bool, String) {
    match evaluator {
        TaskEvaluator::FileExists { path } => {
            let exists = Path::new(path).exists();
            (exists, format!("file `{path}` exists={exists}"))
        }
        TaskEvaluator::FileContains { path, needle } => match fs::read_to_string(path) {
            Ok(content) => {
                let ok = content.contains(needle);
                (ok, format!("file `{path}` contains `{needle}`={ok}"))
            }
            Err(e) => (false, format!("failed to read `{path}`: {e}")),
        },
        TaskEvaluator::FileExactMatch { path, expected } => match fs::read_to_string(path) {
            Ok(content) => {
                let ok = content.trim() == expected.trim();
                (ok, format!("file `{path}` exact_match={ok}"))
            }
            Err(e) => (false, format!("failed to read `{path}`: {e}")),
        },
        TaskEvaluator::JsonFieldEquals {
            path,
            field,
            expected,
        } => match fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        {
            Some(val) => {
                let actual = val.get(field);
                let ok = actual == Some(expected);
                (ok, format!("json `{path}`.{field} == {expected} -> {ok}"))
            }
            None => (false, format!("failed to parse JSON file `{path}`")),
        },
        TaskEvaluator::SummaryContains { needle } => {
            let ok = agent_summary
                .to_ascii_lowercase()
                .contains(&needle.to_ascii_lowercase());
            (ok, format!("summary contains `{needle}`={ok}"))
        }
    }
}

/// Executes a single [`WaaTaskSpec`] end-to-end with `runner` and platform providers.
///
/// When `keep_video_only_on_failure` is `true`, recorded frames are deleted automatically
/// on passing tasks so daily smoke runs keep visual evidence strictly for failures.
#[allow(clippy::too_many_arguments)]
pub async fn run_waa_task(
    spec: &WaaTaskSpec,
    runner: Arc<dyn TurnRunner>,
    mapper: CoordinateMapper,
    injector: Arc<dyn InputInjector>,
    accessibility: Option<Arc<dyn AccessibilityProvider>>,
    capture: Option<Arc<dyn ScreenCaptureProvider>>,
    record_video: bool,
) -> WaaTaskOutcome {
    run_waa_task_with_options(
        spec,
        runner,
        mapper,
        injector,
        accessibility,
        capture,
        record_video,
        false,
    )
    .await
}

/// Executes a single [`WaaTaskSpec`] with full recording retention control.
#[allow(clippy::too_many_arguments)]
pub async fn run_waa_task_with_options(
    spec: &WaaTaskSpec,
    runner: Arc<dyn TurnRunner>,
    mapper: CoordinateMapper,
    injector: Arc<dyn InputInjector>,
    accessibility: Option<Arc<dyn AccessibilityProvider>>,
    capture: Option<Arc<dyn ScreenCaptureProvider>>,
    record_video: bool,
    keep_video_only_on_failure: bool,
) -> WaaTaskOutcome {
    run_controlled_waa_task(
        spec,
        runner,
        mapper,
        injector,
        accessibility,
        capture,
        record_video,
        keep_video_only_on_failure,
        &WaaControls::default(),
    )
    .await
}

fn start_recording(
    id: &str,
    capture: Option<&Arc<dyn ScreenCaptureProvider>>,
) -> Result<SessionRecorder, String> {
    let source = capture.ok_or("recording requires a capture provider")?;
    SessionRecorder::start_default(id, Arc::clone(source), 0, 5)
        .map_err(|err| format!("cannot start recording: {err}"))
}

fn finish_recording(recorder: SessionRecorder, discard: bool) -> Option<String> {
    let dir = recorder.dir().to_path_buf();
    let replay = recorder.finish();
    if discard {
        match fs::remove_dir_all(dir) {
            Ok(()) => return None,
            Err(err) => eprintln!("warning: could not discard passing WAA recording: {err}"),
        }
    }
    Some(replay.display().to_string())
}

/// Runs one task with the suite's physical takeover latch and cancellation channel.
#[allow(clippy::too_many_arguments)]
pub async fn run_controlled_waa_task(
    spec: &WaaTaskSpec,
    runner: Arc<dyn TurnRunner>,
    mapper: CoordinateMapper,
    injector: Arc<dyn InputInjector>,
    accessibility: Option<Arc<dyn AccessibilityProvider>>,
    capture: Option<Arc<dyn ScreenCaptureProvider>>,
    record_video: bool,
    keep_video_only_on_failure: bool,
    controls: &WaaControls,
) -> WaaTaskOutcome {
    let started = Instant::now();
    let not_started = |status: &str, detail: String| WaaTaskOutcome {
        id: spec.id.clone(),
        domain: spec.domain.clone(),
        passed: false,
        evaluator_detail: detail,
        executor_status: status.into(),
        steps_executed: 0,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        trace_log_path: None,
        trace_audit: None,
        replay_html: None,
    };
    let lease = match controls.active.claim(spec.id.clone(), ExecutionMode::Act) {
        Ok(lease) => lease,
        Err(err) => return not_started("SetupFailed", err.into()),
    };
    if controls.interrupted() {
        return not_started("PausedByUser", "Physical input stopped the suite".into());
    }
    if let Err(err) = apply_setup_actions(&spec.setup) {
        return not_started("SetupFailed", format!("setup failed: {err}"));
    }

    let logger = match SessionTraceLogger::create_default(&spec.id) {
        Ok(logger) => Some(Arc::new(logger)),
        Err(err) if record_video => {
            return not_started("SetupFailed", format!("cannot start the task trace: {err}"));
        }
        Err(err) => {
            eprintln!("warning: cannot start the task trace: {err}");
            None
        }
    };
    let recorder = if record_video {
        match start_recording(&spec.id, capture.as_ref()) {
            Ok(recorder) => Some(recorder),
            Err(err) => return not_started("SetupFailed", err),
        }
    } else {
        None
    };

    let (mut client, server) = in_memory_pair(32);
    let actor_handle = tokio::spawn(
        SessionActor::new(SessionConfig::sidecar(spec.id.clone()), server, runner).run(),
    );
    let _ = client.recv_event().await; // SessionCreated

    let mut executor = ClientExecutor::new(
        ExecutorConfig::default(),
        mapper,
        injector,
        accessibility,
        capture,
    )
    .with_human_interrupt_flag(controls.interrupted.clone());
    if let Some(logger) = logger {
        executor = executor.with_trace_logger(logger);
    }

    let exec_outcome = executor
        .run_goal_with_start(
            &mut client,
            &spec.goal,
            ExecutionMode::Act,
            spec.max_steps,
            |tx| lease.connect(tx),
        )
        .await;

    drop(lease);
    let _ = client.send_event(ClientEvent::SessionStop).await;
    let _ = actor_handle.await;

    let (passed, evaluator_detail) = if controls.interrupted() {
        (false, "Physical input stopped the suite".to_owned())
    } else {
        evaluate_task_result(&spec.evaluator, &exec_outcome.summary)
    };
    WaaTaskOutcome {
        id: spec.id.clone(),
        domain: spec.domain.clone(),
        passed,
        evaluator_detail,
        executor_status: format!("{:?}", exec_outcome.status),
        steps_executed: exec_outcome.steps_executed,
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        trace_audit: exec_outcome
            .trace_log_path
            .as_deref()
            .map(|p| audit_trace_jsonl(Path::new(p))),
        trace_log_path: exec_outcome.trace_log_path,
        replay_html: recorder
            .and_then(|r| finish_recording(r, passed && keep_video_only_on_failure)),
    }
}

/// Aggregates a list of [`WaaTaskOutcome`]s into a [`WaaEvalReport`].
#[allow(clippy::cast_precision_loss)]
pub fn aggregate_waa_report(outcomes: Vec<WaaTaskOutcome>) -> WaaEvalReport {
    let total = outcomes.len();
    let passed = outcomes.iter().filter(|o| o.passed).count();
    let total_steps: usize = outcomes.iter().map(|o| o.steps_executed).sum();
    let total_duration_ms: u64 = outcomes.iter().map(|o| o.duration_ms).sum();
    let pass_at_1_pct = if total == 0 {
        0.0
    } else {
        (passed as f64 / total as f64) * 100.0
    };
    let avg_steps = if total == 0 {
        0.0
    } else {
        total_steps as f64 / total as f64
    };
    WaaEvalReport {
        recorded_run: None,
        total,
        passed,
        pass_at_1_pct,
        avg_steps,
        total_duration_ms,
        tasks: outcomes,
    }
}

/// Built-in 15-task local Windows deterministic regression suite modeled on `WindowsAgentArena`
/// covering Calculator, Notepad, File Explorer/FS, JSON/CSV/Markdown editing, and CJK Unicode.
#[allow(clippy::too_many_lines)]
pub fn builtin_waa_starter_tasks(workspace_tmp: &Path) -> Vec<WaaTaskSpec> {
    let p = |name: &str| workspace_tmp.join(name).display().to_string();
    let dir_str = workspace_tmp.display().to_string();
    vec![
        // 1-3: Calculator arithmetic & chaining
        WaaTaskSpec {
            id: "waa-01-calc-mul".to_owned(),
            domain: "calculator".to_owned(),
            goal: "Open Calculator (or bring it to front), press Escape to clear, compute 15 * 24, and verify 360 is displayed".to_owned(),
            max_steps: 8,
            setup: Vec::new(),
            evaluator: TaskEvaluator::SummaryContains { needle: "360".to_owned() },
        },
        WaaTaskSpec {
            id: "waa-02-calc-div".to_owned(),
            domain: "calculator".to_owned(),
            goal: "In Calculator, press Escape to clear, compute 144 / 12, and verify 12 is displayed".to_owned(),
            max_steps: 8,
            setup: Vec::new(),
            evaluator: TaskEvaluator::SummaryContains { needle: "12".to_owned() },
        },
        WaaTaskSpec {
            id: "waa-03-calc-add-sub".to_owned(),
            domain: "calculator".to_owned(),
            goal: "In Calculator, press Escape to clear, compute 250 + 175 - 25, and verify 400 is displayed".to_owned(),
            max_steps: 8,
            setup: Vec::new(),
            evaluator: TaskEvaluator::SummaryContains { needle: "400".to_owned() },
        },
        // 4-6: Text & CJK Unicode file creation / editing
        WaaTaskSpec {
            id: "waa-04-file-note".to_owned(),
            domain: "notepad".to_owned(),
            goal: format!("Create a text file at {} containing the exact text `open-skydive-ok`", p("note.txt")),
            max_steps: 10,
            setup: vec![
                SetupAction::CreateDir { path: dir_str.clone() },
                SetupAction::RemoveFile { path: p("note.txt") },
            ],
            evaluator: TaskEvaluator::FileContains {
                path: p("note.txt"),
                needle: "open-skydive-ok".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "waa-05-cjk-unicode".to_owned(),
            domain: "notepad".to_owned(),
            goal: format!("Create a UTF-8 text file at {} containing `你好Skydive2026`", p("cjk.txt")),
            max_steps: 10,
            setup: vec![
                SetupAction::CreateDir { path: dir_str.clone() },
                SetupAction::RemoveFile { path: p("cjk.txt") },
            ],
            evaluator: TaskEvaluator::FileContains {
                path: p("cjk.txt"),
                needle: "你好Skydive2026".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "waa-06-append-line".to_owned(),
            domain: "notepad".to_owned(),
            goal: format!("Append a new line `DONE_ROW` to the existing file at {}", p("log.txt")),
            max_steps: 10,
            setup: vec![SetupAction::WriteFile {
                path: p("log.txt"),
                content: "START_ROW\n".to_owned(),
            }],
            evaluator: TaskEvaluator::FileContains {
                path: p("log.txt"),
                needle: "DONE_ROW".to_owned(),
            },
        },
        // 7-9: JSON configuration & structured edits
        WaaTaskSpec {
            id: "waa-07-json-theme".to_owned(),
            domain: "files".to_owned(),
            goal: format!("Update {} so that the JSON field `theme` is set to \"dark\"", p("config.json")),
            max_steps: 10,
            setup: vec![SetupAction::WriteFile {
                path: p("config.json"),
                content: r#"{"theme":"light"}"#.to_owned(),
            }],
            evaluator: TaskEvaluator::JsonFieldEquals {
                path: p("config.json"),
                field: "theme".to_owned(),
                expected: serde_json::json!("dark"),
            },
        },
        WaaTaskSpec {
            id: "waa-08-json-port".to_owned(),
            domain: "files".to_owned(),
            goal: format!("Update {} so that the JSON integer field `port` is 19420", p("server.json")),
            max_steps: 10,
            setup: vec![SetupAction::WriteFile {
                path: p("server.json"),
                content: r#"{"host":"127.0.0.1","port":8080}"#.to_owned(),
            }],
            evaluator: TaskEvaluator::JsonFieldEquals {
                path: p("server.json"),
                field: "port".to_owned(),
                expected: serde_json::json!(19420),
            },
        },
        WaaTaskSpec {
            id: "waa-09-json-bool".to_owned(),
            domain: "files".to_owned(),
            goal: format!("Update {} so that the JSON boolean field `enabled` is true", p("feature.json")),
            max_steps: 10,
            setup: vec![SetupAction::WriteFile {
                path: p("feature.json"),
                content: r#"{"enabled":false}"#.to_owned(),
            }],
            evaluator: TaskEvaluator::JsonFieldEquals {
                path: p("feature.json"),
                field: "enabled".to_owned(),
                expected: serde_json::json!(true),
            },
        },
        // 10-12: File Explorer / directory & file operations
        WaaTaskSpec {
            id: "waa-10-rename-file".to_owned(),
            domain: "explorer".to_owned(),
            goal: format!("Rename the file {} to {}", p("draft.txt"), p("final.txt")),
            max_steps: 10,
            setup: vec![
                SetupAction::RemoveFile { path: p("final.txt") },
                SetupAction::WriteFile {
                    path: p("draft.txt"),
                    content: "report-v1".to_owned(),
                },
            ],
            evaluator: TaskEvaluator::FileExactMatch {
                path: p("final.txt"),
                expected: "report-v1".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "waa-11-copy-file".to_owned(),
            domain: "explorer".to_owned(),
            goal: format!("Copy {} to {}", p("source.txt"), p("backup.txt")),
            max_steps: 10,
            setup: vec![
                SetupAction::RemoveFile { path: p("backup.txt") },
                SetupAction::WriteFile {
                    path: p("source.txt"),
                    content: "backup-payload".to_owned(),
                },
            ],
            evaluator: TaskEvaluator::FileExactMatch {
                path: p("backup.txt"),
                expected: "backup-payload".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "waa-12-create-subdir-file".to_owned(),
            domain: "explorer".to_owned(),
            goal: format!(
                "Create a subdirectory `archive` inside {} and create an empty or non-empty file at {}",
                dir_str,
                workspace_tmp.join("archive").join("done.flag").display()
            ),
            max_steps: 10,
            setup: vec![
                SetupAction::CreateDir { path: dir_str.clone() },
                SetupAction::RemoveFile {
                    path: workspace_tmp.join("archive").join("done.flag").display().to_string(),
                },
            ],
            evaluator: TaskEvaluator::FileExists {
                path: workspace_tmp.join("archive").join("done.flag").display().to_string(),
            },
        },
        // 13-15: CSV / Markdown / text processing
        WaaTaskSpec {
            id: "waa-13-csv-sum".to_owned(),
            domain: "spreadsheet".to_owned(),
            goal: format!(
                "Read {} (values 10, 20, 30) and write their sum `60` into {}",
                p("nums.csv"),
                p("sum.txt")
            ),
            max_steps: 10,
            setup: vec![
                SetupAction::RemoveFile { path: p("sum.txt") },
                SetupAction::WriteFile {
                    path: p("nums.csv"),
                    content: "item,val\na,10\nb,20\nc,30\n".to_owned(),
                },
            ],
            evaluator: TaskEvaluator::FileContains {
                path: p("sum.txt"),
                needle: "60".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "waa-14-md-heading".to_owned(),
            domain: "vscode".to_owned(),
            goal: format!(
                "Create a Markdown file at {} with a level-1 heading `# Release Notes`",
                p("RELEASE.md")
            ),
            max_steps: 10,
            setup: vec![
                SetupAction::CreateDir { path: dir_str.clone() },
                SetupAction::RemoveFile { path: p("RELEASE.md") },
            ],
            evaluator: TaskEvaluator::FileContains {
                path: p("RELEASE.md"),
                needle: "# Release Notes".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "waa-15-sort-lines".to_owned(),
            domain: "files".to_owned(),
            goal: format!(
                "Sort the lines of {} alphabetically and save the sorted result to {}",
                p("unsorted.txt"),
                p("sorted.txt")
            ),
            max_steps: 10,
            setup: vec![
                SetupAction::RemoveFile { path: p("sorted.txt") },
                SetupAction::WriteFile {
                    path: p("unsorted.txt"),
                    content: "cherry\napple\nbanana\n".to_owned(),
                },
            ],
            evaluator: TaskEvaluator::FileContains {
                path: p("sorted.txt"),
                needle: "apple".to_owned(),
            },
        },
    ]
}

/// Built-in 5-task macOS Pure-GUI & Active-IME deterministic suite (G2).
///
/// The GUI-only constraint lives strictly inside each test task's `goal` prompt and is never
/// injected into `open-skydive`'s production system prompt.
pub fn builtin_macos_gui_tasks(workspace_tmp: &Path) -> Vec<WaaTaskSpec> {
    let p = |name: &str| workspace_tmp.join(name).display().to_string();
    let dir_str = workspace_tmp.display().to_string();
    vec![
        WaaTaskSpec {
            id: "mac-gui-01-calc-mouse".to_owned(),
            domain: "calculator".to_owned(),
            goal: "GUI-only test (do NOT use Terminal): Open or focus macOS Calculator via Spotlight, press Escape to clear, then use mouse clicks on the Calculator buttons to compute 7 * 8, and verify 56 is displayed.".to_owned(),
            max_steps: 10,
            setup: Vec::new(),
            evaluator: TaskEvaluator::SummaryContains {
                needle: "56".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "mac-gui-02-textedit-ascii".to_owned(),
            domain: "textedit".to_owned(),
            goal: format!(
                "GUI-only test (do NOT use Terminal): Open macOS TextEdit via Spotlight, create a new document (Cmd+N), convert to plain text (Cmd+Shift+T, and confirm OK if a dialog appears) before typing, type the exact text `open-skydive-gui-ok` into the document, and save it to {} (using Cmd+S and Cmd+Shift+G Go to Folder).",
                p("gui_ascii.txt")
            ),
            max_steps: 16,
            setup: vec![
                SetupAction::CreateDir { path: dir_str.clone() },
                SetupAction::RemoveFile { path: p("gui_ascii.txt") },
            ],
            evaluator: TaskEvaluator::FileContains {
                path: p("gui_ascii.txt"),
                needle: "open-skydive-gui-ok".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "mac-gui-03-textedit-cjk".to_owned(),
            domain: "textedit".to_owned(),
            goal: format!(
                "GUI-only test (do NOT use Terminal): In macOS TextEdit, create a new plain text document (Cmd+N, Cmd+Shift+T if rich text), type `你好macOS2026`, and save it to {} (using Cmd+S and Cmd+Shift+G).",
                p("gui_cjk.txt")
            ),
            max_steps: 12,
            setup: vec![
                SetupAction::CreateDir { path: dir_str.clone() },
                SetupAction::RemoveFile { path: p("gui_cjk.txt") },
            ],
            evaluator: TaskEvaluator::FileContains {
                path: p("gui_cjk.txt"),
                needle: "你好macOS2026".to_owned(),
            },
        },
        WaaTaskSpec {
            id: "mac-gui-04-finder-folder".to_owned(),
            domain: "finder".to_owned(),
            goal: format!(
                "GUI-only test (do NOT use Terminal): Open or focus Finder, press Cmd+Shift+G to go to {dir_str}, create a new folder via Cmd+Shift+N, name it `gui_folder`, and press Return."
            ),
            max_steps: 10,
            setup: vec![SetupAction::CreateDir { path: dir_str.clone() }],
            evaluator: TaskEvaluator::FileExists {
                path: p("gui_folder"),
            },
        },
        WaaTaskSpec {
            id: "mac-gui-05-settings-about".to_owned(),
            domain: "system_settings".to_owned(),
            goal: "GUI-only test (do NOT use Terminal): Open macOS System Settings via Spotlight, verify the System Settings window is visible on screen, and summarize the active settings pane.".to_owned(),
            max_steps: 8,
            setup: Vec::new(),
            evaluator: TaskEvaluator::SummaryContains {
                needle: "Settings".to_owned(),
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use skydive_platform::{DisplayInfo, PlatformError, SyntheticEventTag};
    use skydive_proto::{CommandBody, MouseButton};
    use skydive_server::ScriptedTurnRunner;

    use super::*;

    struct NoopInjector;
    impl InputInjector for NoopInjector {
        fn event_tag(&self) -> SyntheticEventTag {
            SyntheticEventTag::from_nonce(42)
        }
        fn move_cursor(&self, _x: f32, _y: f32) -> Result<(), PlatformError> {
            Ok(())
        }
        fn click(&self, _b: MouseButton, _at: Option<(f32, f32)>) -> Result<(), PlatformError> {
            Ok(())
        }
        fn scroll(&self, _dy: i32, _dx: i32) -> Result<(), PlatformError> {
            Ok(())
        }
        fn inject_unicode_text(&self, _text: &str) -> Result<(), PlatformError> {
            Ok(())
        }
        fn press_key(&self, _key: &str) -> Result<(), PlatformError> {
            Ok(())
        }
        fn hotkey(&self, _keys: &[String]) -> Result<(), PlatformError> {
            Ok(())
        }
        fn release_all(&self) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn operator_takeover_cancels_blocked_inference_and_prevents_next_setup() {
        use skydive_copilot::{ConversationPrefix, StreamedTurnItem, TemporalVisionBundle};
        use skydive_server::TurnFuture;
        use tokio::sync::{Notify, mpsc};
        use tokio::time::{Duration, timeout};

        #[derive(Debug, Default)]
        struct WaitingRunner(Notify);
        impl TurnRunner for WaitingRunner {
            fn stream_turn<'a>(
                &'a self,
                _: &'a ConversationPrefix,
                _: &'a TemporalVisionBundle,
                tx: mpsc::Sender<StreamedTurnItem>,
            ) -> TurnFuture<'a> {
                Box::pin(async move {
                    self.0.notify_one();
                    tx.closed().await;
                    Ok(())
                })
            }
        }

        let controls = WaaControls::default();
        let runner = Arc::new(WaitingRunner::default());
        let root = std::env::temp_dir().join(format!("skydive-yield-{}", std::process::id()));
        let tasks = builtin_waa_starter_tasks(&root);
        let run = |i: usize| {
            run_controlled_waa_task(
                &tasks[i],
                runner.clone(),
                CoordinateMapper::new(vec![]),
                Arc::new(NoopInjector),
                None,
                None,
                false,
                false,
                &controls,
            )
        };
        let takeover = async {
            runner.0.notified().await;
            controls.on_input(YieldAction::IgnoreSynthetic);
            assert!(!controls.interrupted());
            controls.on_input(YieldAction::PauseForHuman);
        };
        let (first, ()) = timeout(Duration::from_secs(3), async {
            tokio::join!(run(0), takeover)
        })
        .await
        .expect("a physical stop must not wait for inference");
        assert_eq!(first.executor_status, "PausedByUser");
        assert!(!first.passed);
        let next = run(3).await;
        assert_eq!(next.executor_status, "PausedByUser");
        assert!(!root.exists());
    }

    #[tokio::test]
    async fn empty_observations_do_not_masquerade_as_user_steering() {
        use skydive_platform::ExecutorStatus;
        use skydive_proto::ServerEvent;

        let (mut client, mut server) = in_memory_pair(8);
        let mut executor = ClientExecutor::new(
            ExecutorConfig::default(),
            CoordinateMapper::new(vec![]),
            Arc::new(NoopInjector),
            None,
            None,
        );
        let observe = async {
            assert!(matches!(
                server.recv_event().await,
                Some(ClientEvent::InputTextAppend { steer: false, .. })
            ));
            for frame_id in 1..=3 {
                server
                    .send_event(ServerEvent::TelemetryFrame {
                        frame_id,
                        capture_to_first_action_ms: 0,
                        ttft_ms: 1,
                        cached_input_tokens: 0,
                        input_tokens: 1,
                        output_tokens: 1,
                        stage_timings: None,
                        outcome_signals: vec![skydive_proto::OutcomeSignal::TerminalHeld],
                        model_calls: vec![],
                    })
                    .await
                    .unwrap();
                if frame_id < 3 {
                    assert!(matches!(
                        server.recv_event().await,
                        Some(ClientEvent::ComputerCommandResults { results, .. }) if results.is_empty()
                    ));
                }
            }
        };
        let (outcome, ()) = tokio::join!(
            executor.run_goal(
                &mut client,
                "Check the current output",
                ExecutionMode::Act,
                5
            ),
            observe
        );
        assert_eq!(outcome.status, ExecutorStatus::Failed);
    }

    #[tokio::test]
    async fn waa_harness_runs_setup_executor_and_deterministic_evaluators() {
        let dir = std::env::temp_dir().join(format!(
            "skydive-waa-test-{}",
            skydive_platform::current_unix_ms()
        ));
        let target_file = dir.join("result.json");
        let spec = WaaTaskSpec {
            id: "waa-unit-1".to_owned(),
            domain: "files".to_owned(),
            goal: "Verify JSON config".to_owned(),
            max_steps: 4,
            setup: vec![
                SetupAction::CreateDir {
                    path: dir.display().to_string(),
                },
                SetupAction::WriteFile {
                    path: target_file.display().to_string(),
                    content: r#"{"theme":"dark","count":3}"#.to_owned(),
                },
            ],
            evaluator: TaskEvaluator::JsonFieldEquals {
                path: target_file.display().to_string(),
                field: "theme".to_owned(),
                expected: serde_json::json!("dark"),
            },
        };

        let mapper = CoordinateMapper::new(vec![DisplayInfo {
            id: 0,
            origin_x: 0,
            origin_y: 0,
            logical_width: 1920,
            logical_height: 1080,
            scale_factor: 1.0,
            is_primary: true,
        }]);
        let runner = Arc::new(ScriptedTurnRunner::new(vec![vec![CommandBody::Done {
            summary: "Verified dark theme".to_owned(),
        }]]));

        let outcome = run_waa_task(
            &spec,
            runner,
            mapper,
            Arc::new(NoopInjector),
            None,
            None,
            false,
        )
        .await;
        assert!(outcome.passed, "{}", outcome.evaluator_detail);

        let report = aggregate_waa_report(vec![outcome]);
        assert_eq!(report.total, 1);
        assert_eq!(report.passed, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builtin_waa_suite_has_15_unique_tasks() {
        let tasks = builtin_waa_starter_tasks(Path::new("C:\\Windows\\Temp\\skydive-check"));
        assert_eq!(tasks.len(), 15);
        let mut ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 15);
    }

    #[test]
    fn builtin_macos_gui_suite_and_trace_auditor_validate_oob_and_leaks() {
        let tasks = builtin_macos_gui_tasks(Path::new("/tmp/skydive-mac-gui-check"));
        assert_eq!(tasks.len(), 5);

        let dir = std::env::temp_dir().join(format!(
            "skydive-audit-test-{}",
            skydive_platform::current_unix_ms()
        ));
        let _ = fs::create_dir_all(&dir);
        let log_path = dir.join("trace.jsonl");
        let content = concat!(
            r#"{"event":"command","dsl":"click left 500,500","normalized_point":[500.0,500.0],"ok":true}"#,
            "\n",
            r#"{"event":"command","dsl":"click left 1200,500","normalized_point":[1200.0,500.0],"ok":false}"#,
            "\n",
            r#"{"event":"command","dsl":"press Return","ok":true}"#,
            "\n",
            r#"{"event":"command","dsl":"press Return","ok":true}"#,
            "\n",
        );
        fs::write(&log_path, content).unwrap();
        let audit = audit_trace_jsonl(&log_path);
        assert_eq!(audit.command_events, 4);
        assert_eq!(audit.oob_coords, 1);
        assert_eq!(audit.command_errors, 1);
        assert_eq!(audit.max_consecutive_repeats, 2);
        assert_eq!(audit.secret_leaks, 0);
        assert!(!audit.audit_passed);
        let _ = fs::remove_dir_all(&dir);
    }
}
