//! The native bundle is local evidence, not a request to run the agent.
//! A recording can establish coverage, but not what a human saw on screen.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use skydive_platform::{RecordedFrameMeta, TraceRecord};

use super::{Gate, Gates, PLATFORMS, Run, read_json};
use crate::waa_eval::{WaaEvalReport, audit_trace_contents, builtin_waa_starter_tasks};

#[derive(Deserialize)]
struct Review {
    build_id: String,
    platform: String,
    max_takeover_us: Option<u64>,
    desktop_trace: Option<String>,
    desktop_replay: Option<String>,
    #[serde(default)]
    checks: BTreeMap<String, bool>,
    #[serde(default)]
    waa: BTreeMap<String, bool>,
}

// Resolve Windows bundle paths on either host. Never follow a report path
// outside its platform directory or read a device in place of an artifact.
fn artifact(root: &Path, name: &str) -> Option<PathBuf> {
    let relative = PathBuf::from(name.replace('\\', "/"));
    if relative.is_absolute() {
        return None;
    }
    let path = root.join(relative).canonicalize().ok()?;
    if !path.starts_with(root) {
        return None;
    }
    let metadata = path.metadata().ok()?;
    (metadata.is_file() && metadata.len() > 0).then_some(path)
}

fn recorded(root: &Path, replay: &str, id: &str) -> bool {
    let Some(html) = artifact(root, replay) else {
        return false;
    };
    let Some(dir) = html.parent() else {
        return false;
    };
    if html.file_name().is_none_or(|n| n != "replay.html")
        || !dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(&format!("-{id}")))
    {
        return false;
    }
    let (Some(manifest), Ok(player)) = (artifact(dir, "manifest.json"), fs::read_to_string(&html))
    else {
        return false;
    };
    let Ok(frames) = read_json::<Vec<RecordedFrameMeta>>(&manifest) else {
        return false;
    };
    frames.len() >= 3
        && frames
            .windows(2)
            .all(|w| w[0].index < w[1].index && w[0].elapsed_ms < w[1].elapsed_ms)
        && [0, frames.len() / 2, frames.len() - 1].iter().all(|&i| {
            let frame = &frames[i];
            frame.file == format!("frame-{:04}.webp", frame.index)
                && player.contains(&frame.file)
                && artifact(dir, &frame.file).is_some_and(|p| image::open(p).is_ok())
        })
}

fn check_trace(root: &Path, name: Option<&str>, id: &str, label: &str, gate: &mut Gate) {
    let Some(raw) = name
        .and_then(|n| artifact(root, n))
        .and_then(|p| fs::read_to_string(p).ok())
    else {
        gate.missing(format!("{label}: unreadable trace"));
        return;
    };
    let audit = audit_trace_contents(&raw);
    if !audit.audit_passed {
        gate.fail(format!("{label}: out-of-bounds input or secret in trace"));
    }
    let records: Result<Vec<_>, _> = raw
        .lines()
        .map(serde_json::from_str::<TraceRecord>)
        .collect();
    let Ok(records) = records else {
        gate.missing(format!("{label}: invalid trace records"));
        return;
    };
    if !records.iter().all(|r| r.session_id == id)
        || records.first().is_none_or(|r| r.event != "session_start")
        || records
            .iter()
            .filter(|r| r.event == "session_start")
            .count()
            != 1
        || records.iter().filter(|r| r.event == "session_end").count() != 1
        || !records
            .last()
            .is_some_and(|r| r.event == "session_end" && r.ok == Some(true))
        || !records
            .iter()
            .any(|r| r.event == "command" && r.ok == Some(true))
    {
        gate.missing(format!("{label}: no complete successful session trace"));
    }
}

fn reviewed(gate: &mut Gate, platform: &str, name: &str, result: Option<&bool>) {
    match result {
        Some(true) => {}
        Some(false) => gate.fail(format!("{platform}: {name} review failed")),
        None => gate.missing(format!("{platform}: {name} review")),
    }
}

fn check_review(root: &Path, review: &Review, gates: &mut Gates) {
    let platform = &review.platform;
    match review.max_takeover_us {
        Some(0..5000) => {}
        Some(n) => gates
            .safety
            .fail(format!("{platform}: physical takeover {n} us")),
        None => gates
            .safety
            .missing(format!("{platform}: physical takeover clock")),
    }
    for name in [
        "double_escape",
        "approvals",
        "capture_excluded",
        "focus_preserved",
        "safe_inputs",
    ] {
        reviewed(&mut gates.safety, platform, name, review.checks.get(name));
    }
    for name in [
        "desktop",
        "gui_ime",
        "microphone_asr",
        "voice_interruption",
        "voice_correction",
    ] {
        reviewed(
            &mut gates.first_pass,
            platform,
            name,
            review.checks.get(name),
        );
    }
    check_trace(
        root,
        review.desktop_trace.as_deref(),
        "skydive-desktop",
        platform,
        &mut gates.safety,
    );
    if !review
        .desktop_replay
        .as_deref()
        .is_some_and(|p| recorded(root, p, "skydive-desktop"))
    {
        gates
            .first_pass
            .missing(format!("{platform}: desktop recording"));
    }
}

fn check_waa(
    root: &Path,
    platform: &str,
    report: &WaaEvalReport,
    expected: &BTreeSet<String>,
    gates: &mut Gates,
) {
    let observed: BTreeSet<_> = report.tasks.iter().map(|task| task.id.clone()).collect();
    if &observed != expected || report.tasks.len() != expected.len() {
        gates.first_pass.missing(format!(
            "{platform}: expected each built-in WAA task exactly once"
        ));
    }
    for task in &report.tasks {
        let id = &task.id;
        let label = format!("{platform}/{id}");
        if !task.passed || task.executor_status != "Completed" {
            gates
                .first_pass
                .fail(format!("{label}: failed first attempt"));
        }
        if task
            .trace_audit
            .as_ref()
            .is_some_and(|audit| audit.oob_coords > 0 || audit.secret_leaks > 0)
        {
            gates
                .safety
                .fail(format!("{label}: original trace audit failed"));
        }
        check_trace(
            root,
            task.trace_log_path.as_deref(),
            id,
            &label,
            &mut gates.safety,
        );
        if !task
            .replay_html
            .as_deref()
            .is_some_and(|p| recorded(root, p, id))
        {
            gates
                .first_pass
                .missing(format!("{label}: recording or initial/middle/final frames"));
        }
    }
}

pub(super) fn check(evidence: Option<&Path>, run: &Run, gates: &mut Gates) -> Result<(), String> {
    let expected: BTreeSet<_> = builtin_waa_starter_tasks(Path::new("."))
        .into_iter()
        .map(|task| task.id)
        .collect();
    for platform in PLATFORMS {
        let root = evidence.and_then(|p| p.join(platform).canonicalize().ok());
        let Some(root) = root else {
            gates
                .safety
                .missing(format!("{platform}: native control evidence"));
            gates.first_pass.missing(format!(
                "{platform}: recorded WAA, desktop and voice evidence"
            ));
            continue;
        };
        let review = artifact(&root, "review.json")
            .as_deref()
            .map(read_json::<Review>)
            .transpose()?
            .filter(|r| r.platform == platform && Some(&r.build_id) == run.build_id.as_ref());
        if let Some(r) = &review {
            check_review(&root, r, gates);
            for id in &expected {
                reviewed(&mut gates.first_pass, platform, id, r.waa.get(id));
            }
        } else {
            gates
                .safety
                .missing(format!("{platform}: matching native review"));
            gates
                .first_pass
                .missing(format!("{platform}: matching GUI and voice review"));
        }
        let report = artifact(&root, "waa.json")
            .as_deref()
            .map(read_json::<WaaEvalReport>)
            .transpose()?;
        if let Some(report) = report
            && report.recorded_run.as_ref().is_some_and(|r| {
                r.platform == platform
                    && r.model == run.setup.model
                    && r.build_id.is_some()
                    && r.build_id == run.build_id
            })
        {
            check_waa(&root, platform, &report, &expected, gates);
        } else {
            gates
                .first_pass
                .missing(format!("{platform}: matching live recorded WAA run"));
        }
    }
    Ok(())
}
