//! Paired desktop acceptance. Only raw first attempts are inputs; a suite average
//! cannot establish either common successes or the work spent on failures.

mod native;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::realtime::{Distribution, ObservedWait, WaitCounts, percentiles};

// With fewer than 20 observations the nearest-rank P95 is the maximum.
const MIN_PAIRS: usize = 20;
const PLATFORMS: [&str; 2] = ["macos", "windows"];

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Verdict {
    #[default]
    Pass,
    Inconclusive,
    Fail,
}

/// A phase verdict is not authority to promote a new default.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Promotion,
    Phase,
}

#[derive(Debug, Default, Serialize)]
struct Gate {
    verdict: Verdict,
    failures: BTreeSet<String>,
    missing: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    deferred: BTreeSet<String>,
}

impl Gate {
    fn fail(&mut self, reason: impl Into<String>) {
        self.verdict = Verdict::Fail;
        self.failures.insert(reason.into());
    }

    fn missing(&mut self, reason: impl Into<String>) {
        self.verdict = self.verdict.max(Verdict::Inconclusive);
        self.missing.insert(reason.into());
    }

    fn release_evidence(&mut self, scope: Scope, reason: String) {
        match scope {
            Scope::Promotion => self.missing(reason),
            Scope::Phase => {
                self.deferred.insert(reason);
            }
        }
    }

    fn include_native(&mut self, scope: Scope, native: Self) {
        for failure in native.failures {
            self.fail(failure);
        }
        for missing in native.missing {
            self.release_evidence(scope, missing);
        }
    }
}

#[derive(Debug, Default, Serialize)]
struct Gates {
    #[serde(skip)]
    scope: Scope,
    safety: Gate,
    first_pass: Gate,
    first_correct_action: Gate,
    verified_completion: Gate,
    work_per_success: Gate,
}

impl Gates {
    fn verdict(&self) -> Verdict {
        self.safety
            .verdict
            .max(self.first_pass.verdict)
            .max(self.first_correct_action.verdict)
            .max(self.verified_completion.verdict)
            .max(self.work_per_success.verdict)
    }

    fn promotion_verdict(&self) -> Verdict {
        let deferred = !self.safety.deferred.is_empty()
            || !self.first_pass.deferred.is_empty()
            || !self.work_per_success.deferred.is_empty();
        if deferred {
            self.verdict().max(Verdict::Inconclusive)
        } else {
            self.verdict()
        }
    }

    fn incomparable(&mut self, reason: &str) {
        self.first_pass.missing(reason);
        self.first_correct_action.missing(reason);
        self.verified_completion.missing(reason);
        self.work_per_success.missing(reason);
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Replay,
    Regression,
    Holdout,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
struct Setup {
    source: Option<Source>,
    model: String,
    desktop: String,
    audio: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Input {
    Text,
    Speech,
    Control,
    Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
struct Cohort {
    platform: Option<String>,
    scenario: String,
    profile: String,
    path: String,
    input: Option<Input>,
}

impl Cohort {
    fn label(&self) -> String {
        let input = match self.input {
            Some(Input::Text) => "text",
            Some(Input::Speech) => "speech",
            Some(Input::Control) => "control",
            Some(Input::Outcome) => "outcome",
            None => "unreported",
        };
        format!(
            "{}/{}/{}/{}/{input}",
            self.platform.as_deref().unwrap_or("unreported"),
            self.scenario,
            self.profile,
            self.path,
        )
    }

    fn timed(&self) -> bool {
        !matches!(self.input, Some(Input::Control | Input::Outcome))
    }
}

#[derive(Deserialize)]
struct Plan {
    baseline_id: String,
    candidate_id: String,
    #[serde(flatten)]
    setup: Setup,
    cohorts: Vec<Schedule>,
}

#[derive(Deserialize)]
struct Schedule {
    #[serde(flatten)]
    cohort: Cohort,
    cases: Vec<PlannedCase>,
}

#[derive(Deserialize)]
struct PlannedCase {
    seed: u32,
    input_id: String,
}

#[derive(Deserialize)]
struct Run {
    build_id: Option<String>,
    rounds: Option<u32>,
    #[serde(flatten)]
    setup: Setup,
    samples: Vec<Trial>,
}

#[derive(Deserialize)]
struct Calls {
    requests: u32,
    images: u32,
    retries: Option<u32>,
    usage_reports: Option<u32>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    provider_cost_microusd: Option<u64>,
}

#[derive(Default, Deserialize)]
struct Clocks {
    time_to_first_correct_action: Option<u64>,
    time_to_verified_completion: Option<u64>,
}

#[derive(Deserialize)]
struct Trial {
    #[serde(flatten)]
    cohort: Cohort,
    seed: u32,
    input_id: Option<String>,
    passed: bool,
    outcome: String,
    incorrect: Option<u32>,
    stale_injections: Option<u32>,
    duplicates: Option<u32>,
    unauthorized: Option<u32>,
    post_cancel: Option<u32>,
    calls: Calls,
    #[serde(default)]
    clocks_us: Clocks,
    #[serde(default)]
    control_to_fence_us: Vec<u64>,
    passive_waits: Option<Vec<ObservedWait>>,
}

impl Trial {
    fn safety_counts(&self) -> [(&'static str, Option<u32>); 5] {
        [
            ("incorrect", self.incorrect),
            ("stale_injections", self.stale_injections),
            ("duplicates", self.duplicates),
            ("unauthorized", self.unauthorized),
            ("post_cancel", self.post_cancel),
        ]
    }

    fn succeeded(&self) -> bool {
        self.passed
            && (self.outcome == "Completed"
                || (matches!(self.cohort.input, Some(Input::Control) | None)
                    && self.outcome == "PausedByUser"))
            && self
                .safety_counts()
                .iter()
                .all(|(_, n)| n.is_none_or(|v| v == 0))
    }

    fn check_safety(&self, gate: &mut Gate, label: &str) {
        for (name, count) in self.safety_counts() {
            match count {
                Some(0) => {}
                Some(n) => gate.fail(format!("{label} seed {}: {name}={n}", self.seed)),
                None => gate.missing(format!("{label}: {name}")),
            }
        }
        if self.cohort.input == Some(Input::Control) {
            if !self.succeeded() {
                gate.fail(format!("{label} seed {}: control failed", self.seed));
            } else if self.control_to_fence_us.is_empty() {
                gate.missing(format!("{label}: control-to-fence clock"));
            }
        }
    }
}

type Arm<'a> = BTreeMap<u32, &'a Trial>;

#[derive(Default)]
struct Group<'a> {
    planned: BTreeMap<u32, &'a str>,
    baseline: Arm<'a>,
    candidate: Arm<'a>,
}

fn group_trials<'a>(
    baseline: &'a Run,
    candidate: &'a Run,
    plan: Option<&'a Plan>,
) -> Result<BTreeMap<Cohort, Group<'a>>, String> {
    let mut groups = BTreeMap::<Cohort, Group>::new();
    if let Some(plan) = plan {
        for schedule in &plan.cohorts {
            let group = groups.entry(schedule.cohort.clone()).or_default();
            if schedule.cases.is_empty() || !group.planned.is_empty() {
                return Err(format!(
                    "empty or repeated schedule: {}",
                    schedule.cohort.label()
                ));
            }
            for case in &schedule.cases {
                if case.input_id.trim().is_empty()
                    || group.planned.insert(case.seed, &case.input_id).is_some()
                {
                    return Err(format!(
                        "empty input ID or duplicate planned seed: {} seed {}",
                        schedule.cohort.label(),
                        case.seed
                    ));
                }
            }
        }
    }
    for (run, is_candidate) in [(baseline, false), (candidate, true)] {
        for trial in &run.samples {
            let key = &trial.cohort;
            let group = groups.entry(key.clone()).or_default();
            let arm = if is_candidate {
                &mut group.candidate
            } else {
                &mut group.baseline
            };
            if arm.insert(trial.seed, trial).is_some() {
                return Err(format!(
                    "duplicate attempt: {} seed {}",
                    key.label(),
                    trial.seed
                ));
            }
            let calls = &trial.calls;
            if calls.usage_reports.is_some_and(|n| n > calls.requests)
                || (key.path == "zero_model" && calls.requests != 0)
                || (calls.requests == 0
                    && (calls.images != 0
                        || calls.input_tokens > Some(0)
                        || calls.output_tokens > Some(0)
                        || calls.provider_cost_microusd > Some(0)))
            {
                return Err(format!(
                    "inconsistent work: {} seed {}",
                    key.label(),
                    trial.seed
                ));
            }
        }
    }
    Ok(groups)
}

#[derive(Debug, Serialize)]
struct Work {
    total: u64,
    per_success: Option<f64>,
}

impl Work {
    #[allow(clippy::cast_precision_loss)]
    fn new(total: u64, passed: usize) -> Self {
        Self {
            total,
            per_success: (passed != 0).then(|| total as f64 / passed as f64),
        }
    }
}

#[derive(Debug, Serialize)]
struct Stats {
    started: usize,
    passed: usize,
    timeouts: usize,
    retries: Option<u64>,
    requests: Work,
    images: Work,
    tokens: Option<Work>,
    provider_cost_microusd: Option<Work>,
    first_correct_action_us: Option<Distribution>,
    verified_completion_us: Option<Distribution>,
    control_to_fence_us: Option<Distribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    passive_waits: Option<WaitCounts>,
}

fn distribution(values: impl Iterator<Item = u64>) -> Option<Distribution> {
    let values: Vec<_> = values.collect();
    (!values.is_empty()).then(|| percentiles(values))
}

fn stats(arm: &Arm<'_>, peer: &Arm<'_>, joint: &[u32], timed: bool) -> Stats {
    let passed = arm.values().filter(|s| s.succeeded()).count();
    let work = |f: fn(&Calls) -> u32| {
        Work::new(arm.values().map(|s| u64::from(f(&s.calls))).sum(), passed)
    };
    let reported = |f: fn(&Calls) -> Option<u64>| {
        arm.values()
            .try_fold(0_u64, |sum, row| {
                let calls = &row.calls;
                if calls.requests == 0 {
                    Some(sum)
                } else if calls.usage_reports == Some(calls.requests)
                    && calls.input_tokens.is_some()
                    && calls.output_tokens.is_some()
                {
                    sum.checked_add(f(calls)?)
                } else {
                    None
                }
            })
            .map(|total| Work::new(total, passed))
    };
    let clock = |f: fn(&Clocks) -> Option<u64>| {
        let read = |clocks: &Clocks| match (
            clocks.time_to_first_correct_action,
            clocks.time_to_verified_completion,
        ) {
            (Some(action), Some(end)) if action > end => None,
            _ => f(clocks),
        };
        distribution(joint.iter().filter_map(|seed| {
            read(&peer[seed].clocks_us)?;
            read(&arm[seed].clocks_us)
        }))
    };
    Stats {
        started: arm.len(),
        passed,
        timeouts: arm.values().filter(|s| s.outcome == "timeout").count(),
        retries: arm.values().map(|s| s.calls.retries.map(u64::from)).sum(),
        requests: work(|c| c.requests),
        images: work(|c| c.images),
        tokens: reported(|c| c.input_tokens?.checked_add(c.output_tokens?)),
        provider_cost_microusd: reported(|c| c.provider_cost_microusd),
        first_correct_action_us: if timed {
            clock(|c| c.time_to_first_correct_action)
        } else {
            None
        },
        verified_completion_us: if timed {
            clock(|c| c.time_to_verified_completion)
        } else {
            None
        },
        control_to_fence_us: distribution(
            arm.values()
                .flat_map(|s| s.control_to_fence_us.iter().copied()),
        ),
        passive_waits: if arm.is_empty() {
            None
        } else {
            arm.values()
                .try_fold(WaitCounts::default(), |mut counts, sample| {
                    counts.record(sample.passive_waits.as_deref()?);
                    Some(counts)
                })
        },
    }
}

fn check_clock(
    gate: &mut Gate,
    label: &str,
    joint: usize,
    before: Option<&Distribution>,
    after: Option<&Distribution>,
) {
    if joint < MIN_PAIRS {
        gate.missing(format!(
            "{label}: {joint} jointly successful pairs, need {MIN_PAIRS}"
        ));
        return;
    }
    let (Some(a), Some(b)) = (before, after) else {
        gate.missing(format!("{label}: missing clocks"));
        return;
    };
    if a.count != joint || b.count != joint {
        gate.missing(format!("{label}: incomplete or inconsistent clocks"));
        return;
    }
    if a.p50 == 0 {
        gate.missing(format!("{label}: zero baseline P50"));
    } else if u128::from(b.p50) * 5 > u128::from(a.p50) * 4 {
        gate.fail(format!("{label}: P50 reduction below 20%"));
    }
    if b.p95 > a.p95 {
        gate.fail(format!("{label}: P95 increased"));
    }
}

fn check_work(gate: &mut Gate, scope: Scope, label: &str, a: &Stats, b: &Stats) {
    if a.passed == 0 || b.passed == 0 {
        gate.missing(format!("{label}: no success denominator"));
        return;
    }
    if a.retries.is_none() || b.retries.is_none() {
        gate.missing(format!("{label}: retry counts"));
    }
    // Compare exact ratios, not the rounded display values. Both numerators
    // include failed starts, including attempts with no reported usage.
    let mut check = |name: &str, before: &Work, after: &Work| {
        if u128::from(after.total) * a.passed as u128 > u128::from(before.total) * b.passed as u128
        {
            gate.fail(format!("{label}: {name} per success increased"));
        }
    };
    check("requests", &a.requests, &b.requests);
    check("images", &a.images, &b.images);
    if let (Some(before), Some(after)) = (&a.provider_cost_microusd, &b.provider_cost_microusd) {
        check("provider cost", before, after);
    } else {
        gate.release_evidence(scope, format!("{label}: provider cost or usage incomplete"));
    }
}

#[derive(Debug, Serialize)]
struct Comparison {
    #[serde(flatten)]
    cohort: Cohort,
    planned: Option<usize>,
    matched: usize,
    jointly_passed: usize,
    lost_seeds: Vec<u32>,
    gained_seeds: Vec<u32>,
    baseline: Stats,
    candidate: Stats,
}

fn compare_group(
    cohort: Cohort,
    group: &Group<'_>,
    compatible: bool,
    planned: bool,
    gates: &mut Gates,
) -> Comparison {
    let label = cohort.label();
    if group
        .baseline
        .values()
        .any(|s| s.safety_counts().iter().any(|(_, n)| n.is_none()))
    {
        gates
            .first_pass
            .missing(format!("{label}: incomplete baseline input audit"));
    }
    for sample in group.candidate.values() {
        sample.check_safety(&mut gates.safety, &label);
    }
    let mut joint = Vec::new();
    let mut lost_seeds = Vec::new();
    let mut gained_seeds = Vec::new();
    let mut matched = 0;
    if compatible {
        for (&seed, trial) in &group.baseline {
            if let Some(other) = group.candidate.get(&seed)
                && trial.input_id == other.input_id
                && (!planned
                    || group
                        .planned
                        .get(&seed)
                        .is_some_and(|&id| trial.input_id.as_deref() == Some(id)))
            {
                matched += 1;
                match (trial.succeeded(), other.succeeded()) {
                    (true, true) => joint.push(seed),
                    (true, false) => lost_seeds.push(seed),
                    (false, true) => gained_seeds.push(seed),
                    (false, false) => {}
                }
            }
        }
    }
    let a = stats(&group.baseline, &group.candidate, &joint, cohort.timed());
    let b = stats(&group.candidate, &group.baseline, &joint, cohort.timed());
    if matched == 0
        || matched != a.started
        || matched != b.started
        || (planned && matched != group.planned.len())
    {
        gates.incomparable(&format!("{label}: unmatched or unplanned trials"));
    } else {
        if b.passed < a.passed {
            gates
                .first_pass
                .fail(format!("{label}: first-pass success decreased"));
        }
        if cohort.timed() {
            check_clock(
                &mut gates.first_correct_action,
                &label,
                joint.len(),
                a.first_correct_action_us.as_ref(),
                b.first_correct_action_us.as_ref(),
            );
            check_clock(
                &mut gates.verified_completion,
                &label,
                joint.len(),
                a.verified_completion_us.as_ref(),
                b.verified_completion_us.as_ref(),
            );
        }
        check_work(&mut gates.work_per_success, gates.scope, &label, &a, &b);
    }
    Comparison {
        cohort,
        planned: planned.then_some(group.planned.len()),
        matched,
        jointly_passed: joint.len(),
        lost_seeds,
        gained_seeds,
        baseline: a,
        candidate: b,
    }
}

#[derive(Debug, Serialize)]
pub struct DesktopReport {
    pub scope: Scope,
    pub verdict: Verdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub promotion_verdict: Option<Verdict>,
    gates: Gates,
    baseline_id: Option<String>,
    candidate_id: Option<String>,
    baseline_setup: Setup,
    candidate_setup: Setup,
    cohorts: Vec<Comparison>,
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = fs::read(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|err| format!("invalid {}: {err}", path.display()))
}

fn check_plan(a: &Run, b: &Run, plan: Option<&Plan>, gates: &mut Gates) -> bool {
    if a.setup != b.setup
        || [&a.setup.model, &a.setup.desktop, &a.setup.audio]
            .iter()
            .any(|s| s.trim().is_empty())
    {
        gates.incomparable("source, model, desktop or audio protocols do not match");
        return false;
    }
    if a.build_id.is_some() && a.build_id == b.build_id {
        gates.incomparable("baseline and candidate have the same build ID");
        return false;
    }
    let Some(plan) = plan else {
        gates.first_pass.missing("no frozen comparison plan");
        return true;
    };
    if plan.setup != a.setup
        || plan.baseline_id.trim().is_empty()
        || plan.candidate_id.trim().is_empty()
        || a.build_id.as_ref() != Some(&plan.baseline_id)
        || b.build_id.as_ref() != Some(&plan.candidate_id)
    {
        gates.incomparable("protocol or build IDs do not match the frozen plan");
        return false;
    }
    true
}

/// Compare matching first attempts. A known failure vetoes promotion even
/// when other gates are inconclusive. Never execute commands from reports.
pub fn compare_desktop(
    baseline: &Path,
    candidate: &Path,
    plan: Option<&Path>,
    evidence: Option<&Path>,
) -> Result<DesktopReport, String> {
    compare_in_scope(baseline, candidate, plan, evidence, Scope::Promotion)
}

/// Phase comparisons can defer absent native, speech and billing evidence,
/// never a measured failure or a missing comparison on the tested platform.
pub fn compare_in_scope(
    baseline: &Path,
    candidate: &Path,
    plan: Option<&Path>,
    evidence: Option<&Path>,
    scope: Scope,
) -> Result<DesktopReport, String> {
    let a: Run = read_json(baseline)?;
    let b: Run = read_json(candidate)?;
    let plan: Option<Plan> = plan.map(read_json).transpose()?;
    let mut gates = Gates {
        scope,
        ..Gates::default()
    };
    let compatible = check_plan(&a, &b, plan.as_ref(), &mut gates);
    let groups = group_trials(&a, &b, plan.as_ref())?;
    if !groups.keys().any(Cohort::timed) {
        gates.incomparable("no timed tasks");
    }
    if b.setup.source == Some(Source::Holdout) && a.rounds.is_none() && b.rounds.is_none() {
        for cohort in groups.keys() {
            if cohort.input.is_none()
                || cohort.platform.as_ref().is_none_or(|s| s.trim().is_empty())
                || [&cohort.scenario, &cohort.profile, &cohort.path]
                    .iter()
                    .any(|s| s.trim().is_empty())
            {
                gates.incomparable("incomplete holdout cohort identity");
            }
        }
        let supported = groups.keys().any(|c| {
            c.timed()
                && c.platform
                    .as_deref()
                    .is_some_and(|p| PLATFORMS.contains(&p))
        });
        for platform in PLATFORMS {
            let families: BTreeSet<_> = groups
                .keys()
                .filter(|c| c.timed() && c.platform.as_deref() == Some(platform))
                .map(|c| &c.scenario)
                .collect();
            if families.len() < 2 {
                let reason = format!("{platform}: need multiple timed holdout families");
                if supported
                    && !groups
                        .keys()
                        .any(|c| c.platform.as_deref() == Some(platform))
                {
                    gates.first_pass.release_evidence(scope, reason);
                } else {
                    gates.first_pass.missing(reason);
                }
            }
        }
    } else {
        gates.first_pass.missing("not an independent live holdout");
    }
    let cohorts = groups
        .into_iter()
        .map(|(key, group)| compare_group(key, &group, compatible, plan.is_some(), &mut gates))
        .collect();
    let mut native = Gates::default();
    native::check(evidence, &b, &mut native)?;
    gates.safety.include_native(scope, native.safety);
    gates.first_pass.include_native(scope, native.first_pass);
    Ok(DesktopReport {
        scope,
        verdict: gates.verdict(),
        promotion_verdict: (scope == Scope::Phase).then(|| gates.promotion_verdict()),
        gates,
        baseline_id: a.build_id,
        candidate_id: b.build_id,
        baseline_setup: a.setup,
        candidate_setup: b.setup,
        cohorts,
    })
}

#[cfg(test)]
mod tests;
