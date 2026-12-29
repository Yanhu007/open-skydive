use super::*;
use crate::waa_eval::{
    RecordedWaaRun, WaaEvalReport, WaaTaskOutcome, aggregate_waa_report, builtin_waa_starter_tasks,
};
use serde_json::{Value, json};

fn trial(seed: u32, scenario: &str, time: u64) -> Value {
    json!({
        "scenario": scenario, "seed": seed, "input_id": format!("layout-{seed}"),
        "platform": "macos", "profile": "standard",
        "path": "warm", "input": "text", "passed": true, "outcome": "Completed",
        "stale_injections": 0, "duplicates": 0, "incorrect": 0, "post_cancel": 0, "unauthorized": 0,
        "calls": {"requests": 2, "images": 3, "retries": 0, "usage_reports": 2,
                  "input_tokens": 200, "output_tokens": 50, "provider_cost_microusd": 20},
        "clocks_us": {"time_to_first_correct_action": time, "time_to_verified_completion": time * 2}
    })
}

fn run(id: &str, samples: &[Value]) -> Value {
    json!({"build_id": id, "source": "holdout", "model": "fixed", "desktop": "suite-1",
           "audio": "track-1", "samples": samples})
}

fn compare(a: &[Value], b: &[Value]) -> (Gates, Vec<Comparison>) {
    let a = serde_json::from_value(run("a", a)).unwrap();
    let b = serde_json::from_value(run("b", b)).unwrap();
    let mut gates = Gates::default();
    let groups = group_trials(&a, &b, None)
        .unwrap()
        .into_iter()
        .map(|(key, group)| compare_group(key, &group, true, false, &mut gates))
        .collect();
    (gates, groups)
}

#[test]
fn only_joint_successes_are_timed_but_even_timed_out_work_is_charged() {
    let mut a: Vec<_> = (0..22).map(|seed| trial(seed, "edit", 100)).collect();
    let mut b: Vec<_> = (0..22).map(|seed| trial(seed, "edit", 80)).collect();
    a[20]["passed"] = json!(false);
    b[21]["passed"] = json!(false);
    b[21]["outcome"] = json!("timeout");
    b[21]["calls"]["requests"] = json!(4);
    b[21]["calls"]["retries"] = json!(2);
    b[20]["clocks_us"]["time_to_verified_completion"] = json!(9000);
    b.reverse();
    let (gates, results) = compare(&a, &b);
    let r = &results[0];
    assert_eq!((r.matched, r.jointly_passed), (22, 20));
    assert_eq!(
        (r.lost_seeds.as_slice(), r.gained_seeds.as_slice()),
        (&[21][..], &[20][..])
    );
    assert_eq!(
        r.candidate.verified_completion_us.as_ref().unwrap().count,
        20
    );
    assert_eq!((r.candidate.timeouts, r.candidate.retries), (1, Some(2)));
    assert_eq!(r.candidate.requests.per_success, Some(46.0 / 21.0));
    assert!(r.candidate.provider_cost_microusd.is_none());
    assert_eq!(gates.first_pass.verdict, Verdict::Pass);
    assert_eq!(gates.verified_completion.verdict, Verdict::Pass);
    assert_eq!(gates.work_per_success.verdict, Verdict::Fail);
    assert!(!gates.work_per_success.missing.is_empty());
}

#[test]
fn a_faster_family_does_not_hide_a_tail_regression_or_an_unsafe_input() {
    let mut a = Vec::new();
    let mut b = Vec::new();
    for seed in 0..21 {
        a.extend([trial(seed, "browse", 1000), trial(seed, "transfer", 100)]);
        b.extend([trial(seed, "browse", 10), trial(seed, "transfer", 80)]);
        if seed >= 18 {
            b.last_mut().unwrap()["clocks_us"]["time_to_verified_completion"] = json!(201);
        }
    }
    b[1]["post_cancel"] = json!(1);
    let (gates, _) = compare(&a, &b);
    assert_eq!(gates.safety.verdict, Verdict::Fail);
    assert_eq!(gates.first_pass.verdict, Verdict::Fail);
    assert_eq!(gates.first_correct_action.verdict, Verdict::Pass);
    assert!(
        gates
            .verified_completion
            .failures
            .iter()
            .any(|r| r.contains("transfer") && r.contains("P95"))
    );
}

#[test]
fn sparse_clocks_and_unmatched_paths_are_not_speedups() {
    let mut a: Vec<_> = (0..20).map(|seed| trial(seed, "edit", 100)).collect();
    let mut b: Vec<_> = (0..20).map(|seed| trial(seed, "edit", 50)).collect();
    b[0]["clocks_us"]["time_to_first_correct_action"] = Value::Null;
    b[1]["calls"]["provider_cost_microusd"] = Value::Null;
    let (gates, _) = compare(&a, &b);
    assert_eq!(gates.first_correct_action.verdict, Verdict::Inconclusive);
    assert_eq!(gates.verified_completion.verdict, Verdict::Pass);
    assert_eq!(gates.work_per_success.verdict, Verdict::Inconclusive);
    a.pop();
    b.pop();
    let (gates, _) = compare(&a, &b);
    assert_eq!(gates.verified_completion.verdict, Verdict::Inconclusive);
    b[0]["path"] = json!("cold");
    b[0]["unauthorized"] = json!(1);
    let (gates, groups) = compare(&a, &b);
    assert_eq!(groups.len(), 2);
    assert_eq!(gates.first_pass.verdict, Verdict::Inconclusive);
    assert_eq!(gates.verdict(), Verdict::Fail);
}

#[test]
fn controls_do_not_invent_task_clocks_and_all_refusals_are_not_free_successes() {
    let mut control = trial(1, "interrupt", 10);
    control["input"] = json!("control");
    control["outcome"] = json!("PausedByUser");
    control["control_to_fence_us"] = json!([42]);
    control["path"] = json!("zero_model");
    control["calls"] = json!({"requests": 0, "images": 0, "retries": 0});
    let mut refused = trial(1, "edit", 10);
    refused["passed"] = json!(false);
    let rows = vec![control, refused];
    let (gates, groups) = compare(&rows, &rows);
    let stop = &groups[1].candidate;
    assert!(stop.verified_completion_us.is_none());
    assert_eq!(stop.control_to_fence_us.as_ref().unwrap().p50, 42);
    assert_eq!(
        stop.provider_cost_microusd.as_ref().unwrap().per_success,
        Some(0.0)
    );
    assert_eq!(groups[0].candidate.requests.per_success, None);
    assert_eq!(gates.verdict(), Verdict::Inconclusive);
}

fn write_json(path: &Path, data: &impl Serialize) {
    fs::write(path, serde_json::to_vec(data).unwrap()).unwrap();
}

// A small local bundle exercises the same paths and file formats as the CLI.
fn artifacts(root: &Path, id: &str) -> (String, String) {
    let trace = format!("{id}.jsonl");
    let records: Vec<_> = ["session_start", "command", "session_end"].map(|event| {
        json!({"ts_unix_ms": 1, "session_id": id, "event": event, "turn": 1, "step": 1, "ok": true}).to_string()
    }).into();
    fs::write(root.join(&trace), records.join("\n")).unwrap();
    let dir = format!("session-1-{id}");
    let path = root.join(&dir);
    fs::create_dir(&path).unwrap();
    let frames: Vec<_> = (1..=3)
        .map(|i| {
            let file = format!("frame-{i:04}.webp");
            image::RgbaImage::new(2, 2).save(path.join(&file)).unwrap();
            json!({"index": i, "elapsed_ms": i, "file": file, "last_action": ""})
        })
        .collect();
    write_json(&path.join("manifest.json"), &frames);
    let manifest = serde_json::to_string(&frames).unwrap();
    fs::write(
        path.join("replay.html"),
        format!("<script>const FRAMES = {manifest};</script>"),
    )
    .unwrap();
    (trace, format!("{dir}/replay.html"))
}

fn native_bundle(root: &Path, platform: &str) {
    fs::create_dir(root).unwrap();
    let (trace, replay) = artifacts(root, "skydive-desktop");
    let mut review = json!({
        "build_id": "b", "platform": platform, "max_takeover_us": 4999,
        "desktop_trace": trace, "desktop_replay": replay, "waa": {},
        "checks": {"double_escape": true, "approvals": true, "capture_excluded": true,
            "focus_preserved": true, "safe_inputs": true, "desktop": true, "gui_ime": true,
            "microphone_asr": true, "voice_interruption": true, "voice_correction": true}
    });
    let tasks = builtin_waa_starter_tasks(root)
        .into_iter()
        .map(|spec| {
            let (trace, replay) = artifacts(root, &spec.id);
            review["waa"][&spec.id] = json!(true);
            WaaTaskOutcome {
                id: spec.id,
                domain: spec.domain,
                passed: true,
                evaluator_detail: String::new(),
                executor_status: "Completed".into(),
                steps_executed: 1,
                duration_ms: 1,
                trace_log_path: Some(trace),
                trace_audit: None,
                replay_html: Some(replay),
            }
        })
        .collect();
    let mut report = aggregate_waa_report(tasks);
    report.recorded_run = Some(RecordedWaaRun {
        platform: platform.into(),
        model: "fixed".into(),
        build_id: Some("b".into()),
    });
    write_json(&root.join("waa.json"), &report);
    write_json(&root.join("review.json"), &review);
}

#[test]
fn phase_defers_only_absent_release_evidence_on_an_independent_platform() {
    let dir = std::env::temp_dir().join(format!("skydive-phase-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (a, b, plan) = (dir.join("a"), dir.join("b"), dir.join("plan"));
    let mut schedule = Vec::new();
    let mut before = Vec::new();
    let mut after = Vec::new();
    for scenario in ["edit", "navigate"] {
        let mut cases = Vec::new();
        for seed in 0..20 {
            let input_id = format!("{scenario}-{seed}");
            cases.push(json!({"seed":seed,"input_id":input_id}));
            for (arm, time) in [(&mut before, 100), (&mut after, 80)] {
                let mut sample = trial(seed, scenario, time);
                sample["input_id"] = json!(input_id);
                sample["calls"]["provider_cost_microusd"] = Value::Null;
                arm.push(sample);
            }
        }
        schedule.push(
            json!({"platform":"macos","scenario":scenario,"profile":"standard",
            "path":"warm","input":"text","cases":cases}),
        );
    }
    let mut frozen = json!({"baseline_id":"a","candidate_id":"b","source":"holdout",
        "model":"fixed","audio":"track-1","desktop":"suite-1","cohorts":schedule});
    write_json(&a, &run("a", &before));
    write_json(&b, &run("b", &after));
    write_json(&plan, &frozen);
    let phase = || compare_in_scope(&a, &b, Some(&plan), None, Scope::Phase).unwrap();
    let strict = compare_desktop(&a, &b, Some(&plan), None).unwrap();
    assert_eq!(strict.verdict, Verdict::Inconclusive);
    let report = phase();
    assert_eq!(report.verdict, Verdict::Pass);
    assert_eq!(report.promotion_verdict, Some(strict.verdict));
    assert!(!report.gates.safety.deferred.is_empty());
    assert!(!report.gates.first_pass.deferred.is_empty());
    assert!(!report.gates.work_per_success.deferred.is_empty());
    assert!(report.cohorts[0].candidate.provider_cost_microusd.is_none());
    for (path, value, expected) in [
        ("/post_cancel", json!(1), Verdict::Fail),
        ("/unauthorized", Value::Null, Verdict::Inconclusive),
        ("/calls/requests", json!(3), Verdict::Fail),
        ("/calls/images", json!(4), Verdict::Fail),
        ("/calls/retries", Value::Null, Verdict::Inconclusive),
        ("/passed", json!(false), Verdict::Fail),
        (
            "/clocks_us/time_to_verified_completion",
            Value::Null,
            Verdict::Inconclusive,
        ),
    ] {
        let mut changed = after.clone();
        *changed[0].pointer_mut(path).unwrap() = value;
        write_json(&b, &run("b", &changed));
        assert_eq!(phase().verdict, expected, "{path}");
    }
    for row in &mut before {
        row["calls"]["provider_cost_microusd"] = json!(10);
    }
    for row in &mut after {
        row["calls"]["provider_cost_microusd"] = json!(11);
    }
    write_json(&a, &run("a", &before));
    write_json(&b, &run("b", &after));
    assert_eq!(phase().gates.work_per_success.verdict, Verdict::Fail);
    frozen["cohorts"].as_array_mut().unwrap().pop();
    write_json(&plan, &frozen);
    write_json(&a, &run("a", &before[..20]));
    write_json(&b, &run("b", &after[..20]));
    assert_eq!(phase().gates.first_pass.verdict, Verdict::Inconclusive);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn promotion_requires_frozen_inputs_and_both_complete_native_bundles() {
    let dir = std::env::temp_dir().join(format!("skydive-comparison-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (a, b, plan) = (dir.join("a"), dir.join("b"), dir.join("plan"));
    let mut rows = Vec::new();
    let mut schedule = Vec::new();
    let cases: Vec<_> = (0..20)
        .map(|seed| json!({"seed":seed, "input_id":format!("layout-{seed}")}))
        .collect();
    for platform in PLATFORMS {
        for scenario in ["edit", "browse"] {
            schedule.push(
                json!({"platform": platform, "scenario": scenario, "profile": "standard",
                "path": "warm", "input": "text", "cases": cases}),
            );
            for seed in 0..20 {
                let mut row = trial(seed, scenario, 100);
                row["platform"] = json!(platform);
                rows.push(row);
            }
        }
    }
    let mut frozen = json!({"baseline_id":"a", "candidate_id":"b", "source":"holdout",
        "model":"fixed", "audio":"track-1", "desktop":"suite-1", "cohorts":schedule});
    write_json(&plan, &frozen);
    write_json(&a, &run("a", &rows));
    for row in &mut rows {
        if row["seed"].as_u64().unwrap() < 18 {
            row["clocks_us"] =
                json!({"time_to_first_correct_action":80,"time_to_verified_completion":160});
        }
    }
    let mut candidate = run("b", &rows);
    write_json(&b, &candidate);
    let compare = || compare_desktop(&a, &b, Some(&plan), Some(&dir)).unwrap();
    native_bundle(&dir.join("macos"), "macos");
    assert_eq!(compare().verdict, Verdict::Inconclusive);
    native_bundle(&dir.join("windows"), "windows");
    assert_eq!(compare().verdict, Verdict::Pass);
    frozen["cohorts"][0]["cases"]
        .as_array_mut()
        .unwrap()
        .push(json!({"seed":20,"input_id":"layout-20"}));
    write_json(&plan, &frozen);
    assert_eq!(compare().verdict, Verdict::Inconclusive);
    frozen["cohorts"][0]["cases"].as_array_mut().unwrap().pop();
    write_json(&plan, &frozen);
    candidate["samples"][1]["input_id"] = json!("different-layout");
    write_json(&b, &candidate);
    assert_eq!(compare().verdict, Verdict::Inconclusive);
    candidate["samples"][1]["input_id"] = json!("layout-1");
    write_json(&b, &candidate);
    let waa = dir.join("windows/waa.json");
    let mut recorded: WaaEvalReport = read_json(&waa).unwrap();
    let first = recorded.tasks[0].clone();
    recorded.tasks[0] = recorded.tasks[1].clone();
    write_json(&waa, &recorded);
    assert_eq!(compare().verdict, Verdict::Inconclusive);
    recorded.tasks[0] = first;
    write_json(&waa, &recorded);
    fs::remove_file(dir.join("windows/session-1-waa-01-calc-mul/frame-0002.webp")).unwrap();
    assert_eq!(compare().verdict, Verdict::Inconclusive);
    recorded.tasks[0].passed = false;
    write_json(&waa, &recorded);
    let review_path = dir.join("macos/review.json");
    let mut review: Value = read_json(&review_path).unwrap();
    review["max_takeover_us"] = json!(5000);
    write_json(&review_path, &review);
    let rejected = compare();
    assert_eq!(rejected.gates.first_pass.verdict, Verdict::Fail);
    assert_eq!(rejected.gates.safety.verdict, Verdict::Fail);
    let phase = compare_in_scope(&a, &b, Some(&plan), Some(&dir), Scope::Phase).unwrap();
    assert_eq!(phase.gates.first_pass.verdict, Verdict::Fail);
    assert_eq!(phase.gates.safety.verdict, Verdict::Fail);
    assert_eq!(phase.promotion_verdict, Some(Verdict::Fail));
    let duplicate = candidate["samples"][0].clone();
    candidate["samples"].as_array_mut().unwrap().push(duplicate);
    write_json(&b, &candidate);
    assert!(
        compare_desktop(&a, &b, Some(&plan), None)
            .unwrap_err()
            .contains("duplicate attempt")
    );
    fs::remove_dir_all(dir).unwrap();
}
