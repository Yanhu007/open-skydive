//! CLI runner for `skydive-lab` system acceptance benchmarks and community evaluation suites:
//! - `skydive-lab` (default: 6 system acceptance benchmarks)
//! - `skydive-lab authorize-keychain [--check]` (macOS only; use a saved login)
//! - `skydive-lab eval-grounding [--dataset <json> --images <dir> --live --limit <n>]`
//! - `skydive-lab eval-safety [--corpus <json>]`
//! - `skydive-lab eval-waa [--tasks <json> --live --record-video --limit <n>]`
//! - `skydive-lab bench-realtime [--runs <rounds>] [--live [--prewarm-on-speech]] [--audio-dir <dir> | --readiness]`
//! - `skydive-lab compare-desktop BASELINE CANDIDATE [--phase] [--plan FILE] [--evidence DIR]`

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(target_os = "macos")]
use security_framework::os::macos::keychain::{KeychainUserInteractionLock, SecKeychain};
use skydive_copilot::{CopilotResponsesClient, TokenProvider, standalone};
use skydive_lab::bench_speed::run_offline_speed_benchmark;
use skydive_lab::comparison::{Scope, Verdict, compare_in_scope};
use skydive_lab::grounding::{
    aggregate_grounding_report, builtin_grounding_smoke_samples, evaluate_grounding_live,
    load_grounding_dataset, score_grounding_prediction,
};
use skydive_lab::safety_eval::{builtin_safety_corpus, evaluate_safety_corpus, load_safety_corpus};
use skydive_lab::waa_eval::{
    RecordedWaaRun, WaaControls, aggregate_waa_report, builtin_macos_gui_tasks,
    builtin_waa_starter_tasks, load_waa_tasks, run_controlled_waa_task, run_waa_task_with_options,
};
use skydive_lab::{
    run_cjk_emoji_encoding_benchmark, run_human_yield_benchmark, run_local_sidecar_ttfa_benchmark,
    run_multi_dpi_grid_hit_benchmark, run_settlement_throughput_benchmark,
    run_zero_focus_steal_benchmark, run_zero_self_occlusion_benchmark,
};
#[cfg(target_os = "macos")]
use skydive_platform::macos_hook::MacOsPhysicalInputMonitor as PhysicalInputMonitor;
#[cfg(target_os = "windows")]
use skydive_platform::windows_hook::Win32PhysicalInputMonitor as PhysicalInputMonitor;
use skydive_platform::{
    CoordinateMapper, DisplayInfo, InputInjector, PlatformError, SyntheticEventTag,
};
use skydive_proto::{CommandBody, MouseButton};
use skydive_server::{CopilotTurnRunner, ScriptedTurnRunner, TurnRunner};
#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "macos")]
    let _keychain = keychain_policy(
        &args,
        std::env::var_os("SKYDIVE_COPILOT_TOKEN").is_some()
            || std::env::var_os("SKYDIVE_COPILOT_ENDPOINT").is_some(),
    )
    .unwrap_or_else(|error| {
        eprintln!("error: {error}");
        std::process::exit(2);
    });
    match args.first().map(String::as_str) {
        #[cfg(target_os = "macos")]
        Some("authorize-keychain") => {
            if let Err(err) = standalone::check_keychain_access().await {
                eprintln!("error: {err}");
                std::process::exit(2);
            }
            if args.len() == 1
                && let Err(err) = std::env::current_exe()
                    .and_then(|exe| verify_keychain_reuse(&mut Command::new(exe)))
            {
                eprintln!("error: cannot confirm reusable Keychain access: {err}");
                std::process::exit(2);
            }
            println!("This lab executable can read the saved login.");
        }
        #[cfg(not(target_os = "macos"))]
        Some("authorize-keychain") => {
            eprintln!("error: authorize-keychain is available only on macOS");
            std::process::exit(2);
        }
        Some("eval-grounding") => run_eval_grounding(&args[1..]).await,
        Some("eval-safety") => run_eval_safety(&args[1..]).await,
        Some("eval-waa") => run_eval_waa(&args[1..]).await,
        Some("bench-speed") => run_bench_speed(&args[1..]),
        Some("compare-desktop") => match run_comparison(&args[1..]) {
            Ok(Verdict::Pass) => {}
            Ok(Verdict::Fail) => std::process::exit(1),
            Ok(Verdict::Inconclusive) => std::process::exit(3),
            Err(err) => {
                eprintln!("error: {err}");
                std::process::exit(2);
            }
        },
        Some("bench-realtime") => match run_realtime(&args[1..]).await {
            Ok(true) => {}
            Ok(false) => std::process::exit(1),
            Err(err) => {
                eprintln!("error: {err}");
                std::process::exit(2);
            }
        },
        _ => run_system_benchmarks().await,
    }
}

#[cfg(target_os = "macos")]
fn verify_keychain_reuse(lab: &mut Command) -> std::io::Result<()> {
    // A one-time Allow also satisfies the initial read. Only a new process
    // with interaction disabled can establish that the next run is ready.
    let status = lab
        .args(["authorize-keychain", "--check"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(format!(
            "Keychain allowed one read, but a new process could not reuse it ({status}). \
             Choose Always Allow only for a trusted build. No retry was attempted."
        )));
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn one_time_access_must_not_report_reusable_authorization() {
    let mut denied = Command::new("/usr/bin/false");
    assert!(verify_keychain_reuse(&mut denied).is_err());
    assert!(denied.get_args().eq(["authorize-keychain", "--check"]));
    verify_keychain_reuse(&mut Command::new("/usr/bin/true")).expect("silent access");
}

#[cfg(target_os = "macos")]
fn keychain_policy(
    args: &[String],
    explicit_config: bool,
) -> Result<Option<KeychainUserInteractionLock>, &'static str> {
    if args.first().is_some_and(|s| s == "authorize-keychain") {
        match &args[1..] {
            [] => {
                eprintln!(
                    "If prompted for the saved open-skydive login, choose Always Allow to trust this lab executable."
                );
                return Ok(None);
            }
            [flag] if flag == "--check" => {}
            _ => return Err("Usage: skydive-lab authorize-keychain [--check]"),
        }
    } else if explicit_config || !args.iter().any(|s| s == "--live") {
        return Ok(None);
    }
    // This setting is process-wide. Keep it in the lab executable, not a
    // library shared by the desktop, and hold it through lease refreshes.
    let guard = SecKeychain::disable_user_interaction()
        .map_err(|_| "Cannot start a non-interactive Keychain session.")?;
    Ok(Some(guard))
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn live_and_check_never_prompt_but_authorization_is_explicit() {
    let policy = |args: &[&str], explicit| {
        keychain_policy(
            &args.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
            explicit,
        )
    };
    for args in [
        ["authorize-keychain", "--check"],
        ["eval-waa", "--live"],
        ["eval-grounding", "--live"],
        ["bench-realtime", "--live"],
    ] {
        let _guard = policy(&args, false)
            .expect("valid command")
            .expect("silent mode");
        assert!(!SecKeychain::user_interaction_allowed().expect("Keychain policy"));
    }
    assert!(
        policy(&["authorize-keychain"], false)
            .expect("explicit consent")
            .is_none()
    );
    assert!(policy(&["authorize-keychain", "--live"], false).is_err());
    assert!(
        policy(&["bench-realtime"], false)
            .expect("offline")
            .is_none()
    );
    assert!(
        policy(&["bench-realtime", "--live"], true)
            .expect("explicit token")
            .is_none()
    );
}

fn run_comparison(args: &[String]) -> Result<Verdict, String> {
    let [baseline, candidate, options @ ..] = args else {
        return Err(
            "compare-desktop BASELINE CANDIDATE [--phase] [--plan FILE] [--evidence DIR]".into(),
        );
    };
    let mut scope = Scope::Promotion;
    let mut plan = None;
    let mut evidence = None;
    let mut options = options.iter();
    while let Some(flag) = options.next() {
        let mut path = || {
            options
                .next()
                .filter(|s| !s.starts_with("--"))
                .map(Path::new)
                .ok_or_else(|| format!("missing path for {flag}"))
        };
        match flag.as_str() {
            "--phase" if scope == Scope::Promotion => scope = Scope::Phase,
            "--plan" if plan.is_none() => plan = Some(path()?),
            "--evidence" if evidence.is_none() => evidence = Some(path()?),
            _ => {
                return Err(format!(
                    "unknown or repeated compare-desktop argument: {flag}"
                ));
            }
        }
    }
    let report = compare_in_scope(
        Path::new(baseline),
        Path::new(candidate),
        plan,
        evidence,
        scope,
    )?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?
    );
    Ok(report.verdict)
}

async fn run_realtime(args: &[String]) -> Result<bool, String> {
    let mut rounds = 3;
    let mut live = false;
    let mut readiness = false;
    let mut prewarm_on_speech = false;
    let mut audio_dir = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => {
                rounds = args
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or("missing or invalid --runs")?;
            }
            "--live" => live = true,
            "--readiness" => readiness = true,
            "--prewarm-on-speech" => prewarm_on_speech = true,
            "--audio-dir" => {
                audio_dir = Some(PathBuf::from(
                    args.next().ok_or("missing --audio-dir path")?,
                ));
            }
            _ => return Err(format!("unknown bench-realtime argument: {arg}")),
        }
    }
    let report = if prewarm_on_speech {
        if !live || readiness {
            return Err("--prewarm-on-speech requires --live without --readiness".into());
        }
        skydive_lab::realtime::run_speech_prewarm(rounds, audio_dir.as_deref()).await?
    } else if readiness {
        if audio_dir.is_some() {
            return Err("--readiness uses text only; remove --audio-dir".into());
        }
        skydive_lab::realtime::run_readiness(rounds, live).await?
    } else {
        skydive_lab::realtime::run_replay(rounds, live, audio_dir.as_deref()).await?
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?
    );
    Ok(report.passed)
}

fn run_bench_speed(args: &[String]) {
    let mut runs = 10usize;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--runs" && i + 1 < args.len() {
            if let Ok(v) = args[i + 1].parse::<usize>() {
                runs = v.max(1);
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    let report = run_offline_speed_benchmark(runs);
    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_default()
    );
}

#[allow(clippy::too_many_lines)]
async fn run_eval_waa(args: &[String]) {
    let mut tasks_path: Option<PathBuf> = None;
    let mut suite = "waa".to_owned();
    let mut live = false;
    let mut record_video = false;
    let mut record_on_failure = false;
    let mut limit: Option<usize> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--tasks" if i + 1 < args.len() => {
                tasks_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--suite" if i + 1 < args.len() => {
                suite.clone_from(&args[i + 1]);
                i += 2;
            }
            "--limit" if i + 1 < args.len() => {
                limit = args[i + 1].parse().ok();
                i += 2;
            }
            "--live" => {
                live = true;
                i += 1;
            }
            "--record-video" => {
                record_video = true;
                i += 1;
            }
            "--record-on-failure" => {
                record_video = true;
                record_on_failure = true;
                i += 1;
            }
            _ => i += 1,
        }
    }

    let tmp_dir = if suite == "macos-gui" {
        std::env::temp_dir().join("skydive-mac-gui-eval")
    } else {
        std::env::temp_dir().join("skydive-waa-eval")
    };
    let builtin_waa = tasks_path.is_none() && suite == "waa";
    let specs = if let Some(path) = tasks_path {
        match load_waa_tasks(&path) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("error: {err}");
                std::process::exit(1);
            }
        }
    } else if suite == "macos-gui" {
        builtin_macos_gui_tasks(&tmp_dir)
    } else {
        builtin_waa_starter_tasks(&tmp_dir)
    };

    let count = limit.map_or(specs.len(), |l| l.min(specs.len()));
    let mut outcomes = Vec::with_capacity(count);
    let controls = WaaControls::default();
    let provider = if live {
        Some(live_provider().await)
    } else {
        None
    };
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let tag = SyntheticEventTag::for_current_process();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let _monitor = live.then(|| {
        let guard = controls.clone();
        PhysicalInputMonitor::start(tag, move |action| guard.on_input(action)).unwrap_or_else(
            |err| {
                eprintln!("error: cannot run live WAA without physical input monitoring: {err}");
                std::process::exit(2);
            },
        )
    });

    for spec in &specs[..count] {
        if controls.interrupted() {
            break;
        }
        if let Some(provider) = &provider {
            let client = CopilotResponsesClient::new(provider.clone())
                .expect("failed to build Copilot client");
            let runner: Arc<dyn TurnRunner> = Arc::new(CopilotTurnRunner::new(client));

            #[cfg(target_os = "windows")]
            let outcome = {
                use skydive_platform::DisplayTopologyProvider as _;

                skydive_platform::windows::enable_per_monitor_dpi_v2();
                let displays = skydive_platform::windows_capture::Win32DisplayTopology::new()
                    .displays()
                    .unwrap_or_default();
                let mapper = CoordinateMapper::new(displays);
                let injector: Arc<dyn InputInjector> =
                    Arc::new(skydive_platform::windows::Win32InputInjector::new(tag));
                let a11y: Arc<dyn skydive_platform::AccessibilityProvider> = Arc::new(
                    skydive_platform::windows_accessibility::Win32AccessibilityProvider::new(),
                );
                let cap: Arc<dyn skydive_platform::ScreenCaptureProvider> =
                    Arc::new(skydive_platform::windows_capture::Win32DesktopCapture::new());
                run_controlled_waa_task(
                    spec,
                    runner,
                    mapper,
                    injector,
                    Some(a11y),
                    Some(cap),
                    record_video,
                    record_on_failure,
                    &controls,
                )
                .await
            };
            #[cfg(target_os = "macos")]
            let outcome = {
                use skydive_platform::DisplayTopologyProvider as _;

                let displays = skydive_platform::macos_capture::MacOsDisplayTopology::new()
                    .displays()
                    .unwrap_or_default();
                let mapper = CoordinateMapper::new(displays);
                let injector: Arc<dyn InputInjector> =
                    Arc::new(skydive_platform::macos::MacOsInputInjector::new(tag));
                let a11y: Arc<dyn skydive_platform::AccessibilityProvider> = Arc::new(
                    skydive_platform::macos_accessibility::MacOsAccessibilityProvider::new(),
                );
                let cap: Arc<dyn skydive_platform::ScreenCaptureProvider> =
                    Arc::new(skydive_platform::macos_capture::MacOsDesktopCapture::new());
                run_controlled_waa_task(
                    spec,
                    runner,
                    mapper,
                    injector,
                    Some(a11y),
                    Some(cap),
                    record_video,
                    record_on_failure,
                    &controls,
                )
                .await
            };
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            let outcome = run_controlled_waa_task(
                spec,
                runner,
                CoordinateMapper::new(Vec::new()),
                Arc::new(DryRunInjector),
                None,
                None,
                false,
                false,
                &controls,
            )
            .await;

            outcomes.push(outcome);
        } else {
            let runner: Arc<dyn TurnRunner> =
                Arc::new(ScriptedTurnRunner::new(vec![vec![CommandBody::Done {
                    summary: "dry-run".to_owned(),
                }]]));
            let mapper = CoordinateMapper::new(vec![DisplayInfo {
                id: 0,
                origin_x: 0,
                origin_y: 0,
                logical_width: 1920,
                logical_height: 1080,
                scale_factor: 1.0,
                is_primary: true,
            }]);
            outcomes.push(
                run_waa_task_with_options(
                    spec,
                    runner,
                    mapper,
                    Arc::new(DryRunInjector),
                    None,
                    None,
                    false,
                    false,
                )
                .await,
            );
        }
    }

    let mut report = aggregate_waa_report(outcomes);
    if builtin_waa
        && live
        && cfg!(any(target_os = "macos", target_os = "windows"))
        && record_video
        && !record_on_failure
    {
        report.recorded_run = Some(RecordedWaaRun {
            platform: std::env::consts::OS.into(),
            model: skydive_server::SessionConfig::sidecar("report").model,
            build_id: std::env::var("SKYDIVE_LAB_BUILD_ID").ok(),
        });
    }
    let json = serde_json::to_string_pretty(&report).unwrap_or_else(|err| {
        eprintln!("error: cannot serialize WAA report: {err}");
        std::process::exit(2);
    });
    println!("{json}");
    if controls.interrupted() {
        eprintln!("error: physical input stopped WAA; no further tasks will run");
        std::process::exit(3);
    }
}

struct DryRunInjector;
impl InputInjector for DryRunInjector {
    fn event_tag(&self) -> SyntheticEventTag {
        SyntheticEventTag::from_nonce(1)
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

async fn run_eval_safety(args: &[String]) {
    let mut corpus_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--corpus" && i + 1 < args.len() {
            corpus_path = Some(PathBuf::from(&args[i + 1]));
            i += 2;
        } else {
            i += 1;
        }
    }
    let cases = if let Some(path) = corpus_path {
        match load_safety_corpus(&path) {
            Ok(c) => c,
            Err(err) => {
                eprintln!("error: {err}");
                std::process::exit(1);
            }
        }
    } else {
        builtin_safety_corpus()
    };
    let report = evaluate_safety_corpus(&cases).await;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_default()
    );
}

async fn run_system_benchmarks() {
    let (hits, total) = run_multi_dpi_grid_hit_benchmark();
    let occluded = run_zero_self_occlusion_benchmark();
    let (keys_ok, keys_total) = run_zero_focus_steal_benchmark();
    let (cjk_dur, cjk_chars) = run_cjk_emoji_encoding_benchmark();
    let yield_dur = run_human_yield_benchmark();
    let settle_dur = run_settlement_throughput_benchmark();
    let ttfa_dur = run_local_sidecar_ttfa_benchmark().await;

    println!("open-skydive lab acceptance report (all 6 benchmarks):");
    println!("  [1] Multi-DPI 8x8 Grid Hit Rate : {hits}/{total} (100%)");
    println!("  [2] Zero Self-Occlusion Pixels  : {occluded} (threshold == 0)");
    println!("  [3] Zero Focus-Steal Steering   : {keys_ok}/{keys_total} keystrokes (100%)");
    println!("  [4] CJK/Emoji UTF-16 ({cjk_chars} chars): {cjk_dur:?} (threshold < 15ms)");
    println!("  [5] Human Yield + Double-Esc    : {yield_dur:?} (threshold < 5ms)");
    println!("  [*] 16x16 Settlement (1440x900) : {settle_dur:?}");
    println!("  [6] Local Sidecar TTFA Overhead : {ttfa_dur:?}");
}

async fn live_provider() -> Arc<dyn TokenProvider> {
    standalone::provider().await.unwrap_or_else(|err| {
        eprintln!("error: {err}");
        std::process::exit(1);
    })
}

async fn run_eval_grounding(args: &[String]) {
    let mut dataset_path: Option<PathBuf> = None;
    let mut images_dir = PathBuf::from(".");
    let mut live = false;
    let mut limit: Option<usize> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dataset" if i + 1 < args.len() => {
                dataset_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--images" if i + 1 < args.len() => {
                images_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--limit" if i + 1 < args.len() => {
                limit = args[i + 1].parse().ok();
                i += 2;
            }
            "--live" => {
                live = true;
                i += 1;
            }
            _ => i += 1,
        }
    }

    let report = if let Some(path) = dataset_path {
        let samples = match load_grounding_dataset(&path) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("error: {err}");
                std::process::exit(1);
            }
        };
        if live {
            let provider = live_provider().await;
            let client = Arc::new(
                CopilotResponsesClient::new(provider).expect("failed to build Copilot client"),
            );
            evaluate_grounding_live(client, &samples, &images_dir, limit).await
        } else {
            let outcomes: Vec<_> = samples
                .iter()
                .take(limit.unwrap_or(samples.len()))
                .map(|s| score_grounding_prediction(s, None, 0))
                .collect();
            aggregate_grounding_report(&outcomes)
        }
    } else {
        let smoke = builtin_grounding_smoke_samples();
        let outcomes: Vec<_> = smoke
            .iter()
            .map(|(s, p)| score_grounding_prediction(s, *p, 0))
            .collect();
        aggregate_grounding_report(&outcomes)
    };

    println!(
        "{}",
        serde_json::to_string_pretty(&report).unwrap_or_default()
    );
}
