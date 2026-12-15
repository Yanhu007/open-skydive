//! CLI runner for `skydive-lab` system acceptance benchmarks and community evaluation suites:
//! - `skydive-lab` (default: 6 system acceptance benchmarks)
//! - `skydive-lab eval-grounding [--dataset <json> --images <dir> --live --limit <n>]`
//! - `skydive-lab eval-safety [--corpus <json>]`

use std::path::PathBuf;
use std::sync::Arc;

use skydive_copilot::{CopilotResponsesClient, StaticTokenProvider};
use skydive_lab::grounding::{
    aggregate_grounding_report, builtin_grounding_smoke_samples, evaluate_grounding_live,
    load_grounding_dataset, score_grounding_prediction,
};
use skydive_lab::safety_eval::{builtin_safety_corpus, evaluate_safety_corpus, load_safety_corpus};
use skydive_lab::{
    run_cjk_emoji_encoding_benchmark, run_human_yield_benchmark, run_local_sidecar_ttfa_benchmark,
    run_multi_dpi_grid_hit_benchmark, run_settlement_throughput_benchmark,
    run_zero_focus_steal_benchmark, run_zero_self_occlusion_benchmark,
};
use skydive_proto::HostAuthLease;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("eval-grounding") => run_eval_grounding(&args[1..]).await,
        Some("eval-safety") => run_eval_safety(&args[1..]).await,
        _ => run_system_benchmarks().await,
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
            let Ok(token) = std::env::var("SKYDIVE_COPILOT_TOKEN") else {
                eprintln!("error: SKYDIVE_COPILOT_TOKEN must be set for --live");
                std::process::exit(1);
            };
            let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
                bearer_token: token,
                profile_generation: 1,
                expires_at_unix_ms: u64::MAX,
                endpoint: std::env::var("SKYDIVE_COPILOT_ENDPOINT").ok(),
            }));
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
