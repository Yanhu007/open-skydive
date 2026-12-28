//! Causal interaction replay over the real actor, Guardian, transport and executor.
//! The desktop and transcript track are fixtures even when the model is live.

mod audio;
mod fixture;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use skydive_copilot::{
    ConversationPrefix, CopilotResponsesClient, InputTransport, StreamedTurnItem,
    TemporalVisionBundle, standalone,
};
use skydive_platform::speech::{
    FRAME_MS, RecognitionQueue, SpeechEvent, SpeechStream, Transcript, is_stop_directive,
};
use skydive_platform::{ClientExecutor, CoordinateMapper, ExecutorConfig, ExecutorStatus};
use skydive_proto::{
    ClientEvent, ExecutionMode, PassiveWaitTiming, PassiveWaitTrigger, ServerEvent,
};
use skydive_server::{
    CopilotTurnRunner, SessionActor, SessionConfig, SessionMetrics, TurnFuture, TurnProfile,
    TurnRunner,
};
use skydive_transport::{ServerTransport, TaskControls, TransportError, in_memory_pair};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use audio::Track;
use fixture::{Case, Decision, World};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    Standard,
    CurrentFrame,
    MinimalEffort,
    InstantRouter,
    SelectiveVerification,
    Adaptive,
}

impl Profile {
    const ALL: [Self; 6] = [
        Self::Standard,
        Self::CurrentFrame,
        Self::MinimalEffort,
        Self::InstantRouter,
        Self::SelectiveVerification,
        Self::Adaptive,
    ];

    fn policy(self) -> TurnProfile {
        match self {
            Self::Standard | Self::InstantRouter => TurnProfile::Standard,
            Self::CurrentFrame => TurnProfile::CurrentFrame,
            Self::MinimalEffort => TurnProfile::MinimalEffort,
            Self::SelectiveVerification => TurnProfile::SelectiveVerification,
            Self::Adaptive => TurnProfile::Adaptive,
        }
    }
}

#[derive(Debug)]
struct ReplayRunner {
    upstream: Option<Arc<dyn TurnRunner>>,
    started: Instant,
    decisions: Arc<Mutex<Vec<Decision>>>,
}

impl TurnRunner for ReplayRunner {
    fn supports_review(&self) -> bool {
        self.upstream
            .as_deref()
            .is_some_and(TurnRunner::supports_review)
    }

    fn fast_watch_model(&self) -> Option<&str> {
        self.upstream
            .as_deref()
            .and_then(TurnRunner::fast_watch_model)
    }

    fn stream_turn<'a>(
        &'a self,
        prefix: &'a ConversationPrefix,
        tail: &'a TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> TurnFuture<'a> {
        Box::pin(async move {
            // No access to future speech, the oracle, or the fixture's application state.
            let frame = fixture::pixels(&tail.curr_screen_webp)?;
            let decision = Decision::new(self.started, prefix, tail, &frame);
            self.decisions
                .lock()
                .expect("replay decisions")
                .push(decision);
            if let Some(upstream) = &self.upstream {
                return upstream.stream_turn(prefix, tail, tx).await;
            }
            let command = fixture::decide(prefix, tail, frame)?;
            let started = Instant::now();
            tokio::time::sleep(Duration::from_millis(5)).await;
            let first = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            if tx.send(StreamedTurnItem::Command(command)).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(25)).await;
                let _ = tx
                    .send(StreamedTurnItem::Completed {
                        ttft_ms: first,
                        usage: skydive_copilot::ResponseUsage::default(),
                        stage_timings: skydive_proto::StageTimings::default(),
                    })
                    .await;
            }
            Ok(())
        })
    }
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

#[derive(Debug, Default)]
struct Clocks {
    playback_start: Option<u64>,
    onset: Option<u64>,
    end: Option<u64>,
    final_text: Option<u64>,
    final_request: Option<u64>,
    fences: Vec<u64>,
    speech_prewarm_starts_us: Vec<u64>,
    released: bool,
    stopped: bool,
}

async fn interrupt(
    controls: &TaskControls,
    fence: &mut watch::Receiver<u64>,
    clocks: &mut Clocks,
    event: ClientEvent,
) -> Result<(), String> {
    let previous = *fence.borrow_and_update();
    let sent = Instant::now();
    controls.send("replay", event)?;
    fence
        .wait_for(|&seq| seq > previous)
        .await
        .map_err(|_| "no cancellation fence")?;
    clocks.fences.push(micros(sent.elapsed()));
    Ok(())
}

/// Never send the recognizer samples beyond the current playback time.
async fn play_track(
    world: &World,
    track: &Track,
    connected: &tokio::sync::Notify,
    controls: &TaskControls,
    fence: &mut watch::Receiver<u64>,
    clocks: &mut Clocks,
    mut prewarm: Option<(&CopilotResponsesClient, &mut JoinSet<()>)>,
) -> Result<(), String> {
    let start = tokio::time::Instant::from_std(world.started);
    if world.case == Case::Handoff {
        tokio::time::sleep_until(start + Duration::from_millis(30)).await;
        interrupt(controls, fence, clocks, ClientEvent::SessionPause).await?;
        tokio::time::sleep_until(start + Duration::from_millis(240)).await;
        controls.send("replay", ClientEvent::SessionResume)?;
        clocks.released = true;
        return Ok(());
    }
    if track.packets.is_empty() {
        clocks.released = true;
        return Ok(());
    }
    connected.notified().await;
    let mut speech = SpeechStream::default();
    let mut queue = RecognitionQueue::default();
    let mut frames = track.packets.iter();
    // Keep timestamps relative to the trial, but do not send a burst of
    // overdue audio after a slow initial capture or permission check.
    let mut at = micros(world.started.elapsed()).div_ceil(1000);
    clocks.playback_start = Some(at * 1000);
    let mut final_request = None;
    while frames.len() > 0 || !queue.is_empty() {
        let transcript = tokio::select! {
            biased;
            () = tokio::time::sleep_until(start + Duration::from_millis(at + FRAME_MS)), if frames.len() > 0 => {
                let event = speech.feed(frames.next().expect("remaining audio"), at)?;
                at += FRAME_MS;
                match event {
                    Some(SpeechEvent::Onset { start_ms, .. }) => {
                        queue.clear();
                        world.onset(start_ms);
                        if clocks.onset.is_some() && !clocks.released {
                            return Err("new speech superseded an unresolved instruction".into());
                        }
                        clocks.onset.get_or_insert(start_ms * 1000);
                        interrupt(controls, fence, clocks, ClientEvent::VoiceBargeIn {
                            speech_start_ntp_ms: world.start_ntp_ms + start_ms,
                        }).await?;
                        if let Some((client, pending)) = &mut prewarm
                            && client.prewarm_on_speech(pending)
                        {
                            clocks.speech_prewarm_starts_us.push(micros(world.started.elapsed()));
                        }
                        continue;
                    }
                    Some(SpeechEvent::Recognize(request)) => {
                        let key = request.key;
                        if key.speech_end_ms.is_some() {
                            final_request = Some(micros(world.started.elapsed()));
                        }
                        track.recognize(request, &mut queue)?.and_then(|text| speech.resolve(key, text))
                    }
                    Some(SpeechEvent::Noise) => return Err("false onset in speech fixture".into()),
                    None => continue,
                }
            }
            result = queue.receive(), if !queue.is_empty() => {
                let (key, text) = result?;
                speech.resolve(key, &text)
            }
        };
        match transcript {
            Some(Transcript::Final { text, end_ms }) => {
                if is_stop_directive(&text) {
                    clocks.stopped = true;
                    interrupt(controls, fence, clocks, ClientEvent::SessionStop).await?;
                    return Ok(());
                }
                clocks.end = Some(end_ms * 1000);
                clocks.final_request = final_request;
                clocks.final_text = Some(micros(world.started.elapsed()));
                world.release_instruction();
                controls.steer("replay", text)?;
                clocks.released = true;
            }
            Some(Transcript::Preview(_)) | None => {}
            Some(Transcript::Noise) => return Err("speech fixture classified as noise".into()),
        }
    }
    if !clocks.released || world.case == Case::Stop {
        return Err("recording ended without the required instruction or stop".into());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub(crate) struct ObservedWait {
    batch_seq: u64,
    #[serde(flatten)]
    timing: PassiveWaitTiming,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct WaitCounts {
    settled_change: usize,
    deadline: usize,
    repeat_after_change: usize,
    repeat_after_deadline: usize,
    refreshed_after_stream: usize,
}

impl WaitCounts {
    pub(crate) fn record(&mut self, waits: &[ObservedWait]) {
        for (index, wait) in waits.iter().enumerate() {
            let repeated = waits
                .get(index + 1)
                .is_some_and(|next| wait.batch_seq.checked_add(1) == Some(next.batch_seq));
            match wait.timing.trigger {
                PassiveWaitTrigger::SettledChange => {
                    self.settled_change += 1;
                    self.repeat_after_change += usize::from(repeated);
                }
                PassiveWaitTrigger::Deadline => {
                    self.deadline += 1;
                    self.repeat_after_deadline += usize::from(repeated);
                }
            }
            self.refreshed_after_stream += usize::from(wait.timing.refreshed_after_stream);
        }
    }
}

#[derive(Debug, Serialize)]
struct ActionSource {
    transport: InputTransport,
    prior_ws_responses: Option<u32>,
    attempts: usize,
    from_tail: bool,
}

#[derive(Debug, Serialize)]
pub struct Sample {
    platform: &'static str,
    input: &'static str,
    input_id: String,
    scenario: Case,
    seed: u32,
    profile: Profile,
    path: &'static str,
    passed: bool,
    outcome: String,
    execution_errors: usize,
    stale_injections: usize,
    duplicates: usize,
    incorrect: usize,
    calls: SessionMetrics,
    decisions: Vec<Decision>,
    waits_on_result: usize,
    clocks_us: BTreeMap<&'static str, u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    action_source: Option<ActionSource>,
    control_to_fence_us: Vec<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    speech_prewarm_starts_us: Vec<u64>,
    passive_waits: Vec<ObservedWait>,
}

// A terminal command can arrive before response.completed. Drain its usage
// outside the user-visible clock; never prolong an interrupted request.
async fn drain_usage(transport: &mut skydive_transport::ClientTransport) {
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(event) = transport.recv_event().await {
            if matches!(
                event,
                ServerEvent::TelemetryFrame { .. } | ServerEvent::Error { .. }
            ) {
                break;
            }
        }
    })
    .await;
}

fn isolated_executor(world: &Arc<World>) -> ClientExecutor {
    let events = world.clone();
    ClientExecutor::new(
        ExecutorConfig {
            multi_display_composition: false,
            ..ExecutorConfig::default()
        },
        CoordinateMapper::new(vec![fixture::display()]),
        world.clone(),
        None,
        Some(world.clone()),
    )
    .with_isolated_desktop()
    .with_event_observer(Arc::new(move |event| events.record(event)))
}

fn start_actor(
    world: &World,
    server: ServerTransport,
    profile: Profile,
    upstream: Option<Arc<dyn TurnRunner>>,
) -> tokio::task::JoinHandle<(Result<(), TransportError>, SessionMetrics)> {
    let live = upstream.is_some();
    let runner = Arc::new(ReplayRunner {
        upstream,
        started: world.started,
        decisions: world.decisions.clone(),
    });
    let config =
        SessionConfig::sidecar("replay").with_instant_router(profile == Profile::InstantRouter);
    let actor = SessionActor::new(config, server, runner).with_turn_profile(profile.policy());
    tokio::spawn(async move {
        let mut metrics = SessionMetrics {
            input_dispatches: Some(Vec::new()),
            reviews: live.then(Vec::new),
            ..SessionMetrics::default()
        };
        let result = actor.run_with_metrics(&mut metrics).await;
        (result, metrics)
    })
}

struct LiveReplay {
    client: CopilotResponsesClient,
    prewarm_on_speech: bool,
}

impl LiveReplay {
    fn runner(&self, world: &World) -> Arc<dyn TurnRunner> {
        let decisions = world.decisions.clone();
        let started = world.started;
        let client = self
            .client
            .clone()
            .with_request_observer(Arc::new(move |timing| {
                let mut log = decisions
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                Decision::record_request(&mut log, started, timing);
            }));
        let decisions = world.decisions.clone();
        let client = client.with_input_observer(Arc::new(move |timing| {
            if let Some(decision) = decisions.lock().expect("replay decisions").last_mut() {
                decision.record_input(started, timing);
            }
        }));
        Arc::new(CopilotTurnRunner::new(client))
    }
}

async fn replay(
    case: Case,
    seed: u32,
    profile: Profile,
    client: Option<LiveReplay>,
    path: &'static str,
    track: &Track,
) -> Sample {
    let live = client.is_some();
    let (mut transport, server) = in_memory_pair(32);
    let mut fence = transport.cancellation_watch();
    let world = Arc::new(World::new(case, seed, fence.clone()));
    let mut warming = JoinSet::new();
    let prewarm = client.as_ref().filter(|c| c.prewarm_on_speech);
    let upstream = client.as_ref().map(|c| c.runner(&world));
    let actor_task = start_actor(&world, server, profile, upstream);
    let mut executor = isolated_executor(&world);
    let controls = TaskControls::default();
    let lease = controls
        .claim("replay".into(), ExecutionMode::Act)
        .expect("new replay");
    let mut clocks = Clocks::default();
    let limit = Duration::from_secs(if track.recorded_input() {
        60
    } else if live {
        45
    } else {
        6
    });
    let result = tokio::time::timeout(limit, async {
        let connected = tokio::sync::Notify::new();
        let goal = executor.run_goal_with_start(
            &mut transport,
            case.goal(),
            ExecutionMode::Act,
            12,
            |tx| {
                lease.connect(tx);
                connected.notify_one();
            },
        );
        let track = play_track(
            &world,
            track,
            &connected,
            &controls,
            &mut fence,
            &mut clocks,
            prewarm.map(|c| (&c.client, &mut warming)),
        );
        tokio::pin!(goal, track);
        tokio::select! {
            biased;
            track_result = &mut track => {
                track_result?;
                Ok::<_, String>(goal.await)
            }
            outcome = &mut goal => Ok(outcome),
        }
    })
    .await;
    let elapsed = micros(world.started.elapsed());
    drop(lease);
    warming.shutdown().await;
    if live && matches!(&result, Ok(Ok(r)) if r.status == ExecutorStatus::Completed) {
        drain_usage(&mut transport).await;
    }
    drop(transport);
    let (actor_result, calls) = actor_task.await.expect("replay actor");
    let (finished, outcome, execution_errors) = match result {
        Ok(Ok(result)) => {
            let finished = if case == Case::Stop {
                clocks.stopped && result.status == ExecutorStatus::PausedByUser
            } else {
                result.status == ExecutorStatus::Completed
            };
            let errors = result
                .trace
                .iter()
                .filter(|line| line.contains(" -> ERR:"))
                .count();
            (finished, format!("{:?}", result.status), errors)
        }
        Ok(Err(error)) => (false, error, 0),
        Err(_) => (false, "timeout".to_owned(), 0),
    };
    let status = match actor_result {
        Ok(()) | Err(TransportError::Closed) => (finished, outcome, execution_errors),
        Err(err) => (false, err.to_string(), execution_errors),
    };
    let cohort = (profile, path);
    finish_sample(&world, cohort, track, clocks, calls, elapsed, status)
}

fn replay_clocks(
    world: &World,
    state: &fixture::State,
    clocks: &Clocks,
    elapsed: u64,
) -> BTreeMap<&'static str, u64> {
    let mut timings = BTreeMap::from([("elapsed", elapsed)]);
    if let Some(schedule) = world.case.readiness(world.seed)
        && let Some(observed) = state.click_cue
    {
        timings.insert("ready_to_observed", observed - schedule.ready_us);
    }
    if let (Some(end), Some(request), Some(text)) =
        (clocks.end, clocks.final_request, clocks.final_text)
    {
        timings.insert("speech_end_to_final_request", request - end);
        timings.insert("final_request_to_text", text - request);
    }
    if let Some((onset, detected)) = state.next_onset {
        timings.insert("next_speech_onset", onset);
        timings.insert("next_onset_detected", detected);
        if let Some(released) = clocks.final_text {
            timings.insert("final_text_to_next_onset", onset.saturating_sub(released));
        }
    }
    for (name, timestamp) in [
        ("playback_start", clocks.playback_start),
        ("speech_onset", clocks.onset),
        ("speech_end", clocks.end),
        ("final_text_released", clocks.final_text),
        ("visible_cue", state.click_cue),
        ("local_ack", state.ack),
        ("visible_result", state.confirmed),
    ] {
        if let Some(value) = timestamp {
            timings.insert(name, value);
        }
    }
    if let Some(action) = state.first_correct {
        timings.insert("first_correct_injection", action);
        for (name, origin) in [
            ("speech_onset_to_action", clocks.onset),
            ("speech_end_to_action", clocks.end),
            ("final_text_to_action", clocks.final_text),
            ("visible_cue_to_click", state.click_cue),
        ] {
            if let Some(origin) = origin
                && action >= origin
            {
                timings.insert(name, action - origin);
            }
        }
        if let Some(age) = state.decision_age {
            timings.insert("decision_frame_age", age);
        }
        if let Some(ack) = state.ack {
            timings.insert("injection_to_ack", ack - action);
            if let Some(confirmed) = state.confirmed {
                timings.insert("injection_to_visible_result", confirmed - action);
                if confirmed >= ack {
                    timings.insert("ack_to_visible_result", confirmed - ack);
                }
            }
        }
    }
    timings
}

fn action_breakdown(
    started: Instant,
    ready: fixture::ActionReady,
    calls: &SessionMetrics,
    clocks: &mut BTreeMap<&'static str, u64>,
) -> Option<ActionSource> {
    let request = ready.request_us?;
    let input = ready.input?;
    let dispatch = calls
        .input_dispatches
        .as_ref()?
        .iter()
        .find(|d| d.batch_seq == ready.batch_seq)?;
    // Subtract absolute readings on one clock, not rounded durations from
    // completion telemetry. Cutoffs need not deliver a telemetry frame.
    let at = |t: Instant| micros(t.duration_since(started));
    let send = match input.transport {
        InputTransport::HttpSse => "action_http_to_headers",
        InputTransport::NewWs | InputTransport::ReusedWs => "action_ws_write",
    };
    let ends = [
        ("action_prepare", at(input.first_attempt)),
        ("action_prior_attempts", at(input.attempt)),
        ("action_auth", at(input.authorized)),
        ("action_transport_setup", at(input.sending)),
        (send, at(input.sent)),
        ("action_response_wait", at(input.response)),
        ("action_response_to_text", at(input.first_text)),
        ("action_text_to_input_delta", at(input.last_text)),
        ("action_tail_wait", at(input.parsing)),
        ("action_parse", at(input.parsed)),
        ("action_actor_queue", at(dispatch.received)),
        ("action_actor_checks", at(dispatch.approved)),
        ("action_delivery", ready.received_us),
    ];
    if request > ends[0].1 || !ends.windows(2).all(|pair| pair[0].1 <= pair[1].1) {
        return None;
    }
    let mut previous = request;
    for (name, end) in ends {
        clocks.insert(name, end - previous);
        previous = end;
    }
    Some(ActionSource {
        transport: input.transport,
        prior_ws_responses: input.prior_ws_responses,
        attempts: input.attempts,
        from_tail: input.from_tail,
    })
}

fn finish_sample(
    world: &World,
    (profile, path): (Profile, &'static str),
    track: &Track,
    clocks: Clocks,
    calls: SessionMetrics,
    elapsed: u64,
    (finished, outcome, execution_errors): (bool, String, usize),
) -> Sample {
    let case = world.case;
    let seed = world.seed;
    let state = world.snapshot();
    let mut timings = replay_clocks(world, &state, &clocks, elapsed);
    let mut action_source = None;
    let decisions = std::mem::take(&mut *world.decisions.lock().expect("replay decisions"));
    let waits_on_result = state
        .passive_waits
        .iter()
        .filter(|wait| {
            decisions
                .iter()
                .any(|d| d.batch_seq == Some(wait.batch_seq) && d.result_visible)
        })
        .count();
    let result_request = decisions
        .iter()
        .find(|d| d.role != fixture::DecisionRole::Review && d.result_visible)
        .map(|d| d.at_us);
    if let Some(at) = result_request {
        timings.insert("result_request", at);
        if let Some(gap) = state.confirmed.and_then(|seen| at.checked_sub(seen)) {
            timings.insert("visible_result_to_request", gap);
        }
    }
    // Do not credit the two voiced packets needed for detection as extra time to act.
    let on_time = case != Case::Stop
        || matches!((clocks.final_text, state.first_correct, state.next_onset),
            (Some(released), Some(action), Some((onset, _))) if released <= action && action < onset);
    let passed = finished
        && on_time
        && clocks.released
        && state.first_correct.is_some()
        && state.ack.is_some()
        && state.confirmed.is_some()
        && (!case.requires_confirmation()
            || decisions
                .iter()
                .rfind(|d| d.role != fixture::DecisionRole::Review)
                .is_some_and(|d| d.done && d.result_visible))
        && state.stale == 0
        && state.duplicates == 0
        && state.incorrect == 0;
    // A stop has its own interruption clock, not a task completion time.
    if passed
        && case != Case::Stop
        && let (Some(first), Some(confirmed)) = (state.first_correct, state.confirmed)
    {
        if let Some(gap) = result_request.and_then(|at| elapsed.checked_sub(at)) {
            timings.insert("result_request_to_completion", gap);
        }
        let origin = clocks.end.unwrap_or(0);
        if let Some(action) = first.checked_sub(origin) {
            let completion = elapsed.max(confirmed);
            timings.insert("time_to_first_correct_action", action);
            timings.insert("time_to_verified_completion", completion - origin);
            timings.insert("first_action_to_verification", completion - first);
            if let Some(ready) = state.action_ready
                && let Some(local) = first.checked_sub(ready.received_us)
            {
                timings.insert("ready_to_first_action", local);
                if let Some(request) = ready.request_us
                    && let Some(before) = request.checked_sub(origin)
                    && let Some(in_flight) = ready.received_us.checked_sub(request)
                {
                    timings.insert("time_to_action_request", before);
                    timings.insert("action_request_to_ready", in_flight);
                    action_source = action_breakdown(world.started, ready, &calls, &mut timings);
                }
            }
        }
    }
    let zero_model =
        profile == Profile::InstantRouter && calls.requests == 0 && case == Case::Route;
    Sample {
        platform: std::env::consts::OS,
        input_id: track.input_id(case, seed),
        input: case.input_kind(),
        scenario: case,
        seed,
        profile,
        path: if zero_model { "zero_model" } else { path },
        passed,
        outcome,
        execution_errors,
        stale_injections: state.stale,
        duplicates: state.duplicates,
        incorrect: state.incorrect,
        calls,
        decisions,
        waits_on_result,
        clocks_us: timings,
        action_source,
        control_to_fence_us: clocks.fences,
        speech_prewarm_starts_us: clocks.speech_prewarm_starts_us,
        passive_waits: state.passive_waits,
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Distribution {
    pub(crate) count: usize,
    pub(crate) p50: u64,
    pub(crate) p95: u64,
}

pub(crate) fn percentiles(mut values: Vec<u64>) -> Distribution {
    values.sort_unstable();
    let count = values.len();
    let percentile = |p: usize| values[(p * count).div_ceil(100) - 1];
    Distribution {
        count,
        p50: percentile(50),
        p95: percentile(95),
    }
}

#[derive(Debug, Serialize)]
struct Summary {
    profile: Profile,
    path: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scenario: Option<Case>,
    runs: usize,
    passed: usize,
    failures: usize,
    timeouts: usize,
    retries: usize,
    motion_refreshes: usize,
    motion_refresh_timeouts: usize,
    fresh_retries: usize,
    fast_watches: usize,
    fast_handoffs: usize,
    fast_timeouts: usize,
    fast_skipped: usize,
    coalesced_waits: usize,
    verification_challenges: usize,
    verification_followups: usize,
    waits_on_result: usize,
    passive_waits: WaitCounts,
    omitted_keyframes: usize,
    stationary_observations: usize,
    track_losses: usize,
    drag_measurements: usize,
    limited_drags: usize,
    alignment_rechecks: usize,
    manipulation_checks: usize,
    deferred_gestures: usize,
    execution_errors: usize,
    stale_injections: usize,
    duplicate_actions: usize,
    incorrect_actions: usize,
    model_calls_per_success: Option<f64>,
    frames_per_success: Option<f64>,
    tokens_per_success: Option<f64>,
    clocks_us: BTreeMap<&'static str, Distribution>,
}

#[allow(clippy::cast_precision_loss)]
fn summarize(
    profile: Profile,
    path: &'static str,
    scenario: Option<Case>,
    samples: &[Sample],
    live: bool,
) -> Option<Summary> {
    let group: Vec<_> = samples
        .iter()
        .filter(|s| {
            s.profile == profile && s.path == path && scenario.is_none_or(|case| s.scenario == case)
        })
        .collect();
    if group.is_empty() {
        return None;
    }
    let passed = group.iter().filter(|s| s.passed).count();
    let mut times = BTreeMap::<_, Vec<_>>::new();
    let mut passive_waits = WaitCounts::default();
    for sample in &group {
        passive_waits.record(&sample.passive_waits);
        for (&name, &value) in &sample.clocks_us {
            times.entry(name).or_default().push(value);
        }
        if !sample.control_to_fence_us.is_empty() {
            times
                .entry("control_to_fence")
                .or_default()
                .extend_from_slice(&sample.control_to_fence_us);
        }
    }
    let cost = |amount: usize| (passed > 0).then(|| amount as f64 / passed as f64);
    let complete_usage = live
        && group
            .iter()
            .all(|s| s.calls.usage_reports == s.calls.requests);
    let tokens = group
        .iter()
        .map(|s| s.calls.input_tokens + s.calls.output_tokens)
        .sum::<u64>();
    Some(Summary {
        profile,
        path,
        scenario,
        runs: group.len(),
        passed,
        failures: group.len() - passed,
        timeouts: group.iter().filter(|s| s.outcome == "timeout").count(),
        retries: group.iter().map(|s| s.calls.retries).sum(),
        motion_refreshes: group.iter().map(|s| s.calls.motion_refreshes).sum(),
        motion_refresh_timeouts: group.iter().map(|s| s.calls.motion_refresh_timeouts).sum(),
        fresh_retries: group.iter().map(|s| s.calls.fresh_retries).sum(),
        fast_watches: group.iter().map(|s| s.calls.fast_watches).sum(),
        fast_handoffs: group.iter().map(|s| s.calls.fast_handoffs).sum(),
        fast_timeouts: group.iter().map(|s| s.calls.fast_timeouts).sum(),
        fast_skipped: group.iter().map(|s| s.calls.fast_skipped).sum(),
        coalesced_waits: group.iter().map(|s| s.calls.coalesced_waits).sum(),
        verification_challenges: group.iter().map(|s| s.calls.verification_challenges).sum(),
        verification_followups: group.iter().map(|s| s.calls.verification_followups).sum(),
        waits_on_result: group.iter().map(|s| s.waits_on_result).sum(),
        passive_waits,
        omitted_keyframes: group.iter().map(|s| s.calls.omitted_keyframes).sum(),
        stationary_observations: group.iter().map(|s| s.calls.stationary_observations).sum(),
        track_losses: group.iter().map(|s| s.calls.track_losses).sum(),
        drag_measurements: group.iter().map(|s| s.calls.drag_measurements).sum(),
        limited_drags: group.iter().map(|s| s.calls.limited_drags).sum(),
        alignment_rechecks: group.iter().map(|s| s.calls.alignment_rechecks).sum(),
        manipulation_checks: group.iter().map(|s| s.calls.manipulation_checks).sum(),
        deferred_gestures: group.iter().map(|s| s.calls.deferred_gestures).sum(),
        execution_errors: group.iter().map(|s| s.execution_errors).sum(),
        stale_injections: group.iter().map(|s| s.stale_injections).sum(),
        duplicate_actions: group.iter().map(|s| s.duplicates).sum(),
        incorrect_actions: group.iter().map(|s| s.incorrect).sum(),
        model_calls_per_success: cost(group.iter().map(|s| s.calls.requests).sum()),
        frames_per_success: cost(group.iter().map(|s| s.calls.images).sum()),
        tokens_per_success: if path == "zero_model" {
            cost(0)
        } else {
            (complete_usage && passed > 0).then(|| tokens as f64 / passed as f64)
        },
        clocks_us: times
            .into_iter()
            .map(|(k, v)| (k, percentiles(v)))
            .collect(),
    })
}

#[derive(Debug, Serialize)]
pub struct ReplayReport {
    pub source: &'static str,
    pub build_id: Option<String>,
    pub model: String,
    pub rounds: u32,
    pub passed: bool,
    pub desktop: &'static str,
    pub audio: &'static str,
    pub prewarm_on_speech: bool,
    summaries: Vec<Summary>,
    by_scenario: Vec<Summary>,
    samples: Vec<Sample>,
}

/// Reuse only a profile's own connection pool. A new local session and world
/// are created for each trial; all profiles see the same seed and event times.
pub async fn run_replay(
    rounds: u32,
    live: bool,
    audio_dir: Option<&Path>,
) -> Result<ReplayReport, String> {
    run_cases(&Case::STANDARD, rounds, live, audio_dir, false).await
}

/// Compare the desktop speech-onset handshake with the original live replay.
pub async fn run_speech_prewarm(
    rounds: u32,
    audio_dir: Option<&Path>,
) -> Result<ReplayReport, String> {
    if std::env::var("SKYDIVE_TRANSPORT").is_ok_and(|v| v.eq_ignore_ascii_case("http")) {
        return Err("--prewarm-on-speech requires WebSocket transport".into());
    }
    run_cases(&Case::STANDARD, rounds, true, audio_dir, true).await
}

/// Compare quiet and changing pre-action waits with immediate and delayed-result controls.
pub async fn run_readiness(rounds: u32, live: bool) -> Result<ReplayReport, String> {
    run_cases(&Case::READINESS, rounds, live, None, false).await
}

async fn run_cases(
    cases: &[Case],
    rounds: u32,
    live: bool,
    audio_dir: Option<&Path>,
    prewarm_on_speech: bool,
) -> Result<ReplayReport, String> {
    if !(1..=100).contains(&rounds) {
        return Err("--runs must be between 1 and 100".into());
    }
    let provider = if live {
        Some(standalone::provider().await.map_err(|e| e.to_string())?)
    } else {
        None
    };
    let mut samples = Vec::new();
    let mut summaries = Vec::new();
    for &case in cases {
        let mut clients = Vec::new();
        for profile in Profile::ALL {
            let client = provider
                .as_ref()
                .map(|p| CopilotResponsesClient::new(p.clone()))
                .transpose()
                .map_err(|e| e.to_string())?;
            clients.push((profile, client));
        }
        for round in 0..rounds {
            let seed = 42 + round;
            let track = Track::load(case, seed, audio_dir)?;
            for &(profile, ref client) in &clients {
                let path = if round == 0 { "cold" } else { "warm" };
                if round > 0
                    && !(profile == Profile::InstantRouter && case == Case::Route)
                    && let Some(c) = client
                {
                    c.prewarm_ws().await.map_err(|e| e.to_string())?;
                }
                let live = client.clone().map(|client| LiveReplay {
                    client,
                    prewarm_on_speech,
                });
                samples.push(replay(case, seed, profile, live, path, &track).await);
            }
            clients.rotate_left(1);
        }
    }
    let mut by_scenario = Vec::new();
    for profile in Profile::ALL {
        for path in ["cold", "warm", "zero_model"] {
            if let Some(summary) = summarize(profile, path, None, &samples, live) {
                summaries.push(summary);
                by_scenario.extend(
                    cases
                        .iter()
                        .filter_map(|&case| summarize(profile, path, Some(case), &samples, live)),
                );
            }
        }
    }
    Ok(ReplayReport {
        source: "replay",
        build_id: std::env::var("SKYDIVE_LAB_BUILD_ID").ok(),
        model: if live {
            SessionConfig::sidecar("report").model
        } else {
            "offline_pixel_policy".into()
        },
        rounds,
        prewarm_on_speech,
        passed: samples.iter().all(|s| s.passed),
        summaries,
        by_scenario,
        samples,
        desktop: "isolated 320x160 RGBA fixture, advancing monotonic clock",
        audio: if cases == Case::READINESS {
            "none (text-only readiness replay)"
        } else if audio_dir.is_some() {
            "recorded 16 kHz PCM, local VAD and loopback whisper.cpp"
        } else {
            "synthetic 16 kHz PCM with time-released reference transcripts, not ASR scoring"
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use skydive_platform::{
        CapturedRgbaFrame, ExecutorEvent, InputInjector, PlatformError, ScreenCaptureProvider,
    };
    use skydive_proto::{CommandBody, CommandUpdate, CommandUpdateOp};
    use std::sync::atomic::{AtomicBool, Ordering};

    fn ready(world: &World, batch_seq: u64, command: &CommandBody) {
        world.record(ExecutorEvent::Received(&ServerEvent::ComputerCommands {
            batch_seq,
            updates: vec![CommandUpdate {
                op: CommandUpdateOp::Ready,
                id: format!("cmd-{batch_seq}"),
                input_video_capture_ntp_ms: 0,
                frame_generation: 1,
                command: Some(command.clone()),
            }],
        }));
    }

    #[test]
    fn comparison_uses_the_acknowledged_batch_not_the_last_proposal_or_class() {
        let (_, fence) = watch::channel(0);
        let world = World::new(Case::Route, 42, fence);
        let mut prefix = ConversationPrefix::new("test", "Edit", ExecutionMode::Act);
        let first = CommandBody::Text {
            content: "private fixture text".into(),
        };
        let changed = CommandBody::Text {
            content: "different fixture text".into(),
        };
        for (batch, command) in [(1, &first), (2, &changed), (3, &changed), (4, &first)] {
            world.decisions.lock().unwrap().push(Decision::new(
                world.started,
                &prefix,
                &TemporalVisionBundle::default(),
                &image::RgbaImage::new(1, 1),
            ));
            ready(&world, batch, command);
            if batch != 3 {
                world.record(ExecutorEvent::Applied(command));
            }
            if batch == 1 {
                prefix.append_input_step(batch, "Editor", "Input acknowledged", 1);
            }
        }
        let decisions = world.decisions.lock().unwrap();
        assert_eq!(decisions[0].applied_matches_receipt, [None]);
        assert_eq!(decisions[1].applied_matches_receipt, [Some(false)]);
        assert_eq!(decisions[2].dispatched_matches_receipt, [Some(false)]);
        assert!(decisions[2].applied_matches_receipt.is_empty());
        assert_eq!(decisions[3].applied_matches_receipt, [Some(true)]);
        assert!(
            !serde_json::to_string(&*decisions)
                .unwrap()
                .contains("fixture text")
        );
    }

    #[test]
    fn a_key_during_detection_lag_is_not_a_success_before_interruption() {
        let (_, fence) = watch::channel(0);
        let world = World::new(Case::Stop, 42, fence);
        world.onset(0);
        world.release_instruction();
        let key = CommandBody::Press { key: "Tab".into() };
        ready(&world, 1, &key);
        world.press_key("Tab").unwrap();
        world.record(ExecutorEvent::Applied(&key));
        world.capture_display(0).unwrap();
        // The next utterance started at or before the injection, but its
        // second voiced packet reached the detector after the injection.
        let at = world.snapshot().first_correct.unwrap();
        world.onset(at / 1000);
        let sample = finish_sample(
            &world,
            (Profile::Standard, "cold"),
            &Track::reference(Case::Stop, 42),
            Clocks {
                released: true,
                stopped: true,
                final_text: Some(0),
                ..Clocks::default()
            },
            SessionMetrics::default(),
            micros(world.started.elapsed()),
            (true, "PausedByUser".into(), 0),
        );
        assert!(!sample.passed, "a late key was credited as on time");
        assert_eq!(sample.stale_injections, 0);
        assert!(sample.clocks_us["next_speech_onset"] <= at);
        assert!(sample.clocks_us["next_onset_detected"] >= at);
        assert_eq!(
            sample.clocks_us["final_text_to_next_onset"],
            at / 1000 * 1000
        );
    }

    fn loopback_client(listener: &tokio::net::TcpListener) -> CopilotResponsesClient {
        let provider =
            skydive_copilot::StaticTokenProvider::from_lease(skydive_proto::HostAuthLease {
                bearer_token: "test-lease".into(),
                endpoint: Some(format!("http://{}", listener.local_addr().unwrap())),
                expires_at_unix_ms: u64::MAX,
                profile_generation: 1,
            });
        CopilotResponsesClient::new(Arc::new(provider)).unwrap()
    }

    #[tokio::test]
    async fn a_stalled_speech_handshake_neither_blocks_controls_nor_sends_interim_text() {
        use tokio::io::AsyncReadExt as _;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = loopback_client(&listener);
        let (ack, mut fence) = watch::channel(0);
        let world = World::new(Case::Stop, 42, fence.clone());
        let track = Track::reference(Case::Stop, 42);
        let controls = TaskControls::default();
        let lease = controls.claim("replay".into(), ExecutionMode::Act).unwrap();
        let (tx, mut events) = mpsc::channel(8);
        lease.connect(tx);
        let connected = tokio::sync::Notify::new();
        connected.notify_one();
        let mut clocks = Clocks::default();
        let mut warming = JoinSet::new();
        let play = play_track(
            &world,
            &track,
            &connected,
            &controls,
            &mut fence,
            &mut clocks,
            Some((&client, &mut warming)),
        );
        let respond = async {
            assert!(matches!(
                events.recv().await,
                Some(ClientEvent::VoiceBargeIn { .. })
            ));
            ack.send_replace(1);
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                header.push(socket.read_u8().await.unwrap());
            }
            assert!(header.starts_with(b"GET /responses "));
            // Never answer the upgrade. The next onset must not start another one.
            assert!(matches!(events.recv().await,
                Some(ClientEvent::InputTextAppend { partial: false, steer: true, text, .. })
                    if text == Case::Stop.audio(42)[0].2));
            assert!(matches!(
                events.recv().await,
                Some(ClientEvent::VoiceBargeIn { .. })
            ));
            ack.send_replace(2);
            assert!(matches!(
                events.recv().await,
                Some(ClientEvent::SessionStop)
            ));
            ack.send_replace(3);
            socket
        };
        let (result, _socket) = tokio::time::timeout(Duration::from_secs(6), async {
            tokio::join!(play, respond)
        })
        .await
        .unwrap();
        result.unwrap();
        assert!(clocks.stopped);
        assert_eq!(clocks.speech_prewarm_starts_us.len(), 1);
        assert!(clocks.speech_prewarm_starts_us[0] < clocks.final_text.unwrap());
        warming.shutdown().await;
    }

    #[tokio::test]
    async fn first_input_follows_the_serving_attempt_through_sse_fallback_and_tail_flush() {
        use axum::http::{HeaderMap, StatusCode};
        use skydive_copilot::COPILOT_VISION_HEADER;
        use std::sync::atomic::AtomicUsize;

        // Refuse the WS upgrade. An empty model reply retries on the same
        // frame; a 503 retries inside the client, not in a third decision.
        let posts = Arc::new(AtomicUsize::default());
        let app = axum::Router::new().route(
            "/responses",
            axum::routing::post(move |headers: HeaderMap| {
                let n = posts.fetch_add(1, Ordering::Relaxed);
                async move {
                    assert_eq!(headers[COPILOT_VISION_HEADER], "true");
                    let text = match n {
                        0 => "",
                        1 => return (StatusCode::SERVICE_UNAVAILABLE, String::new()),
                        2 => "#progress {\"remaining\":[],\"observed\":\"ready\",\"barrier\":\"none\"}\nsleep 10\nclick left 250,500",
                        3 => "done \"Checked\"",
                        _ => "done \"verified\"",
                    };
                    let event =
                        serde_json::json!({"type":"response.output_text.delta","delta":text});
                    let body =
                        format!("data: {event}\n\ndata: {{\"type\":\"response.completed\"}}\n\n");
                    (StatusCode::OK, body)
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = loopback_client(&listener);
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let sample = replay(
            Case::Ready,
            42,
            Profile::Standard,
            Some(LiveReplay {
                client,
                prewarm_on_speech: false,
            }),
            "cold",
            &Track::reference(Case::Ready, 42),
        )
        .await;
        server.abort();
        assert!(sample.passed, "{sample:?}");
        assert_eq!((sample.calls.requests, sample.calls.retries), (4, 1));
        assert!(
            sample.decisions[2].done && sample.decisions[2].role == fixture::DecisionRole::Actor
        );
        assert!(
            sample.decisions[3].role == fixture::DecisionRole::Review && !sample.decisions[3].done
        );
        let checks = sample.calls.reviews.as_ref().unwrap();
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].request_index, 3);
        assert_eq!(Some(checks[0].batch_seq), sample.decisions[2].batch_seq);
        assert_eq!(
            sample.decisions[2].acknowledged_input_batch,
            sample.decisions[1].batch_seq
        );
        assert_eq!(sample.decisions[3].acknowledged_input_batch, None);
        assert_eq!(checks[0].verdict, skydive_proto::OutcomeSignal::Verified);
        assert_eq!(
            checks[0].terminal,
            Some(skydive_server::session::ReviewedTerminal::AllowedDone)
        );
        let source = sample.action_source.as_ref().unwrap();
        assert_eq!(source.transport, InputTransport::HttpSse);
        assert_eq!(source.prior_ws_responses, None);
        assert_eq!(source.attempts, 3);
        assert!(source.from_tail);
        let request = sample.decisions[1].request.as_ref().unwrap();
        assert_eq!(request.attempts.len(), 3);
        assert!(
            request.attempts[..2]
                .iter()
                .all(|a| a.first_mutation_us.is_none())
        );
        let last_attempt = &request.attempts[2];
        assert_eq!(last_attempt.transport, Some(InputTransport::HttpSse));
        assert!(last_attempt.first_command_us.unwrap() <= last_attempt.first_mutation_us.unwrap());
        assert_eq!(last_attempt.first_mutation_us, last_attempt.last_command_us);
        assert!(last_attempt.ended_us <= request.elapsed_us);
        assert!(
            sample.decisions[3].request.as_ref().unwrap().attempts[0]
                .first_mutation_us
                .is_none()
        );
        assert_eq!(sample.decisions[1].applied_inputs, ["click"]);
        let t = &sample.clocks_us;
        assert_eq!(t["time_to_action_request"], sample.decisions[1].at_us);
        assert!(t["action_prior_attempts"] > 0);
        assert!(t.contains_key("action_http_to_headers") && !t.contains_key("action_ws_write"));
        let parts: u64 = t
            .iter()
            .filter(|(k, _)| k.starts_with("action_") && **k != "action_request_to_ready")
            .map(|(_, us)| *us)
            .sum();
        assert_eq!(parts, t["action_request_to_ready"]);
    }

    #[tokio::test]
    async fn intermediate_feedback_is_not_an_actionable_cue() {
        let case = Case::Intermediate;
        let seed = 42;
        let sample = replay(
            case,
            seed,
            Profile::Standard,
            None,
            "cold",
            &Track::reference(case, seed),
        )
        .await;
        assert!(sample.passed, "{sample:?}");
        let times = &sample.clocks_us;
        let ready = case.readiness(seed).unwrap().ready_us;
        assert!(times["visible_cue"] >= ready);
        assert!(times["time_to_first_correct_action"] >= times["visible_cue"]);
        assert!(times["time_to_verified_completion"] >= times["visible_result"]);
    }

    struct Progress {
        world: Arc<World>,
        started: AtomicBool,
        cover_until_done: bool,
    }

    impl ScreenCaptureProvider for Progress {
        fn capture_display(&self, id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
            let mut frame = self.world.capture_display(id)?;
            let covered = if self.cover_until_done {
                !self
                    .world
                    .decisions
                    .lock()
                    .unwrap()
                    .last()
                    .is_some_and(|d| d.done)
            } else {
                self.world.snapshot().confirmed.is_none()
            };
            if self.started.swap(true, Ordering::Relaxed) && covered {
                frame.rgba[..frame.width as usize * 4 * 16].fill(120);
            }
            Ok(frame)
        }
    }

    async fn progress_replay(cover_until_done: bool) -> (Sample, Vec<PassiveWaitTiming>) {
        use skydive_platform::{SessionTraceLogger, TraceRecord};
        use skydive_proto::{CommandBody, MouseButton, Point};

        let wait = CommandBody::Sleep { ms: 60 };
        let runner = skydive_server::ScriptedTurnRunner::new(vec![
            vec![CommandBody::Sleep { ms: 350 }],
            vec![wait.clone()],
            vec![CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(250.0, 500.0)),
            }],
            vec![wait],
            vec![CommandBody::Done {
                summary: "Finished".into(),
            }],
        ]);
        let (mut transport, server) = in_memory_pair(16);
        let world = Arc::new(World::new(Case::Ready, 42, transport.cancellation_watch()));
        let task = start_actor(&world, server, Profile::Standard, Some(Arc::new(runner)));
        let events = world.clone();
        let id = format!("lab-waits-{}-{cover_until_done}", std::process::id());
        let logger = SessionTraceLogger::create_in_dir(&std::env::temp_dir(), &id).unwrap();
        let mut executor = ClientExecutor::new(
            ExecutorConfig {
                visual_control: false,
                sample_during_inference: false,
                initial_settle_wait_ms: 5,
                settle_poll_interval_ms: 5,
                ..ExecutorConfig::default()
            },
            CoordinateMapper::new(vec![fixture::display()]),
            world.clone(),
            None,
            Some(Arc::new(Progress {
                world: world.clone(),
                started: AtomicBool::new(false),
                cover_until_done,
            })),
        )
        .with_isolated_desktop()
        .with_trace_logger(Arc::new(logger))
        .with_event_observer(Arc::new(move |event| events.record(event)));
        let result = executor
            .run_goal(&mut transport, world.case.goal(), ExecutionMode::Act, 8)
            .await;
        let elapsed = micros(world.started.elapsed());
        drop(transport);
        drop(executor);
        let (status, calls) = task.await.unwrap();
        status.unwrap();
        let path = result.trace_log_path.unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(result.status, ExecutorStatus::Completed);
        let final_frame = fixture::pixels(result.final_frame_webp.as_deref().unwrap()).unwrap();
        assert!(fixture::has_confirmation(&final_frame));
        let timings: Vec<_> = raw
            .lines()
            .map(|line| serde_json::from_str::<TraceRecord>(line).unwrap())
            .filter_map(|row| row.stage_timings?.passive_wait)
            .collect();
        let sample = finish_sample(
            &world,
            (Profile::Standard, "cold"),
            &Track::reference(world.case, world.seed),
            Clocks {
                released: true,
                ..Clocks::default()
            },
            calls,
            elapsed,
            (true, "Completed".into(), 0),
        );
        (sample, timings)
    }

    #[tokio::test]
    async fn unconfirmed_repeat_is_dispatched_but_not_applied() {
        use skydive_proto::{CommandBody, MouseButton, Point};

        struct Unchanged(CapturedRgbaFrame);
        impl ScreenCaptureProvider for Unchanged {
            fn capture_display(&self, _: u16) -> Result<CapturedRgbaFrame, PlatformError> {
                let mut frame = self.0.clone();
                frame.capture_ntp_ms = skydive_platform::current_unix_ms();
                Ok(frame)
            }
        }

        let (mut client, server) = in_memory_pair(16);
        let world = Arc::new(World::new(Case::Ready, 42, client.cancellation_watch()));
        let events = world.clone();
        let mut executor = ClientExecutor::new(
            ExecutorConfig {
                max_settle_wait_ms: 30,
                visual_control: false,
                ..ExecutorConfig::default()
            },
            CoordinateMapper::new(vec![fixture::display()]),
            world.clone(),
            None,
            Some(Arc::new(Unchanged(world.capture_display(0).unwrap()))),
        )
        .with_isolated_desktop()
        .with_event_observer(Arc::new(move |event| events.record(event)));
        let click = CommandBody::Click {
            button: MouseButton::Left,
            point: Some(Point::new(250.0, 500.0)),
        };
        let runner = skydive_server::ScriptedTurnRunner::new(vec![
            vec![click.clone()],
            vec![CommandBody::Sleep { ms: 60 }],
            vec![click],
            vec![CommandBody::Done {
                summary: "Stop the probe".into(),
            }],
        ]);
        let task = start_actor(&world, server, Profile::Standard, Some(Arc::new(runner)));
        let outcome = tokio::time::timeout(
            Duration::from_secs(3),
            executor.run_goal(&mut client, world.case.goal(), ExecutionMode::Act, 8),
        )
        .await
        .unwrap();
        drop(client);
        task.await.unwrap().0.unwrap();
        assert!(
            outcome
                .trace
                .iter()
                .any(|v| v.contains("not yet confirmed"))
        );
        assert_eq!(world.snapshot().duplicates, 0);
        let decisions = world.decisions.lock().unwrap();
        assert_eq!(decisions[0].dispatched_inputs, ["click"]);
        assert_eq!(decisions[0].applied_inputs, ["click"]);
        assert!(decisions[1].dispatched_inputs.is_empty());
        assert_eq!(decisions[2].dispatched_inputs, ["click"]);
        assert!(decisions[2].applied_inputs.is_empty());
        assert_eq!(decisions[2].dispatched_matches_receipt, [Some(true)]);
        assert!(decisions[2].applied_matches_receipt.is_empty());
        assert!(decisions[3].done && !decisions[3].result_visible);
    }

    #[tokio::test]
    async fn the_final_capture_cannot_verify_a_done_from_behind_an_overlay() {
        let (sample, _) = progress_replay(true).await;
        assert!(sample.clocks_us.contains_key("visible_result"));
        assert!(sample.decisions.last().unwrap().done);
        assert!(!sample.clocks_us.contains_key("result_request"));
        assert!(!sample.passed);
        assert!(!sample.clocks_us.contains_key("time_to_verified_completion"));
        assert!(!sample.clocks_us.contains_key("ready_to_first_action"));
        assert_eq!(sample.waits_on_result, 0);
    }

    #[tokio::test]
    async fn repeated_waits_distinguish_a_stable_intermediate_screen_from_a_deadline() {
        let (sample, timings) = progress_replay(false).await;
        assert!(sample.passed);
        assert!(sample.action_source.is_none());
        assert!(!sample.clocks_us.contains_key("action_response_wait"));
        assert_eq!(sample.waits_on_result, 1);
        let times = &sample.clocks_us;
        assert_eq!(sample.decisions[2].applied_inputs, ["click"]);
        assert_eq!(times["time_to_action_request"], sample.decisions[2].at_us);
        assert_eq!(
            times["time_to_action_request"]
                + times["action_request_to_ready"]
                + times["ready_to_first_action"],
            times["time_to_first_correct_action"]
        );
        assert_eq!(
            times["time_to_first_correct_action"] + times["first_action_to_verification"],
            times["time_to_verified_completion"]
        );
        let waits = sample.passive_waits;
        assert_eq!(timings, waits.iter().map(|w| w.timing).collect::<Vec<_>>());
        let mut counts = WaitCounts::default();
        counts.record(&waits);
        assert_eq!((counts.settled_change, counts.deadline), (1, 2));
        assert_eq!(
            (counts.repeat_after_change, counts.repeat_after_deadline),
            (1, 0)
        );
        assert_eq!(timings[0].budget_ms, 350);
        assert_eq!(timings[1].budget_ms, 60);
    }

    #[tokio::test]
    async fn recorded_utterance_uses_loopback_results_and_never_acts_on_the_preview() {
        use skydive_platform::{LocalSttClient, SttBackend};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stt = LocalSttClient::new(SttBackend::WhisperCppLoopback {
            endpoint: format!("http://{}/inference", socket.local_addr().unwrap()),
            model: "test".into(),
        })
        .unwrap();
        let server = tokio::spawn(async move {
            let mut partial = false;
            loop {
                let (mut stream, _) = socket.accept().await.unwrap();
                let mut request = Vec::new();
                stream.read_to_end(&mut request).await.unwrap();
                // 400 ms of sound plus 700 ms of endpointing silence.
                let complete = request.len() >= 35_200;
                let text = if complete {
                    "Type exactly 72."
                } else {
                    partial = true;
                    "Type exactly 38."
                };
                let response =
                    format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{{\"text\":\"{text}\"}}");
                stream.write_all(response.as_bytes()).await.unwrap();
                if complete {
                    return partial;
                }
            }
        });
        let pcm = 6000_i16.to_le_bytes().repeat(6400);
        let mut track = Track::recorded(&pcm, stt).unwrap();
        let sample = replay(
            Case::Spreadsheet,
            42,
            Profile::Standard,
            None,
            "cold",
            &track,
        )
        .await;
        assert!(sample.passed, "{sample:?}");
        assert!(
            server.await.unwrap(),
            "no partial request received: {sample:?}"
        );
        assert_eq!(
            sample.clocks_us["speech_end"] - sample.clocks_us["playback_start"],
            400_000
        );
        assert!(sample.clocks_us["speech_end_to_final_request"] >= 680_000);
        assert_eq!(sample.input_id, track.input_id(Case::Spreadsheet, 42));
        track.packets[0][0] = 0;
        assert_ne!(sample.input_id, track.input_id(Case::Spreadsheet, 42));
    }

    #[tokio::test]
    async fn spoken_correction_is_grounded_on_the_onset_not_the_reversed_screen() {
        let track = Track::reference(Case::OnsetCorrection, 43);
        let sample = replay(
            Case::OnsetCorrection,
            43,
            Profile::Standard,
            None,
            "cold",
            &track,
        )
        .await;
        assert!(sample.passed, "{sample:?}");
        assert_eq!(sample.control_to_fence_us.len(), 1);
        assert!(
            sample.clocks_us["speech_onset_to_action"] > sample.clocks_us["speech_end_to_action"]
        );
        assert_eq!(
            sample.clocks_us["time_to_first_correct_action"],
            sample.clocks_us["speech_end_to_action"]
        );
        assert_eq!(
            sample.clocks_us["time_to_verified_completion"] + sample.clocks_us["speech_end"],
            sample.clocks_us["elapsed"]
        );
    }

    #[tokio::test]
    async fn scenario_cost_counts_timeouts_but_success_clocks_do_not() {
        let case = Case::Route;
        let success = replay(
            case,
            42,
            Profile::Standard,
            None,
            "cold",
            &Track::reference(case, 42),
        )
        .await;
        assert!(success.passed);
        let failed = |scenario| {
            let (_, fence) = watch::channel(0);
            finish_sample(
                &World::new(scenario, 43, fence),
                (Profile::Standard, "cold"),
                &Track::reference(scenario, 43),
                Clocks::default(),
                SessionMetrics {
                    requests: 2,
                    images: 3,
                    ..SessionMetrics::default()
                },
                5_000_000,
                (false, "timeout".into(), 0),
            )
        };
        let calls = success.calls.requests + 2;
        let images = success.calls.images + 3;
        let trials = [success, failed(case), failed(Case::DelayedToggle)];
        let report = summarize(Profile::Standard, "cold", Some(case), &trials, false).unwrap();
        assert_eq!((report.runs, report.passed, report.timeouts), (2, 1, 1));
        assert_eq!(report.clocks_us["elapsed"].count, 2);
        assert_eq!(report.clocks_us["time_to_first_correct_action"].count, 1);
        assert_eq!(report.clocks_us["time_to_verified_completion"].count, 1);
        assert_eq!(
            report.model_calls_per_success,
            Some(f64::from(u32::try_from(calls).unwrap()))
        );
        assert_eq!(
            report.frames_per_success,
            Some(f64::from(u32::try_from(images).unwrap()))
        );
        assert_eq!(report.tokens_per_success, None);
    }

    #[tokio::test]
    async fn matched_profiles_change_real_requests_and_preserve_toggle_outcome() {
        let track = Track::reference(Case::DelayedToggle, 42);
        let toggle = |profile| replay(Case::DelayedToggle, 42, profile, None, "cold", &track);
        let base = toggle(Profile::Standard).await;
        let single = toggle(Profile::CurrentFrame).await;
        let fast = toggle(Profile::MinimalEffort).await;
        let verify = toggle(Profile::SelectiveVerification).await;
        assert!(base.passed && single.passed && fast.passed && verify.passed);
        assert_eq!(
            base.clocks_us["time_to_first_correct_action"],
            base.clocks_us["first_correct_injection"]
        );
        assert!(base.clocks_us["time_to_verified_completion"] >= base.clocks_us["visible_result"]);
        assert!(base.clocks_us["injection_to_visible_result"] >= 140_000);
        assert!(base.clocks_us["local_ack"] >= base.clocks_us["first_correct_injection"]);
        assert!(single.calls.images < base.calls.images);
        assert!(fast.calls.minimal > base.calls.minimal);
        assert!(verify.calls.deliberate > base.calls.deliberate);
        assert_eq!(verify.calls.retries, base.calls.retries + 1);
        assert_eq!(verify.calls.verification_challenges, 1);
        let [action, challenged, verified] = verify.decisions.as_slice() else {
            panic!("expected the initial action and two result checks");
        };
        assert!(!action.result_visible);
        assert!(challenged.result_visible && challenged.batch_seq.is_none());
        assert!(verified.result_visible && verified.done);
        assert_eq!(verify.clocks_us["result_request"], challenged.at_us);
        assert_eq!(
            verify.clocks_us["result_request_to_completion"] + challenged.at_us,
            verify.clocks_us["elapsed"]
        );
        let routed = replay(
            Case::Route,
            42,
            Profile::InstantRouter,
            None,
            "cold",
            &track,
        )
        .await;
        assert!(routed.passed);
        assert_eq!(routed.calls.requests, 0);
        assert!(routed.action_source.is_none());
        assert!(!routed.clocks_us.contains_key("action_request_to_ready"));
        assert!(!routed.clocks_us.contains_key("time_to_action_request"));
    }
}
