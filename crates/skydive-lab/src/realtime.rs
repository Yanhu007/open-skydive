//! Causal interaction replay over the real actor, Guardian, transport and executor.
//! The desktop and transcript track are fixtures even when the model is live.

mod audio;
mod fixture;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use skydive_copilot::{
    ConversationPrefix, CopilotResponsesClient, StaticTokenProvider, StreamedTurnItem,
    TemporalVisionBundle,
};
use skydive_platform::speech::{
    FRAME_MS, RecognitionQueue, SpeechEvent, SpeechStream, Transcript, is_stop_directive,
};
use skydive_platform::{ClientExecutor, CoordinateMapper, ExecutorConfig, ExecutorStatus};
use skydive_proto::{ClientEvent, ExecutionMode, HostAuthLease, ServerEvent};
use skydive_server::{
    CopilotTurnRunner, SessionActor, SessionConfig, SessionMetrics, TurnFuture, TurnPolicy,
    TurnRunner,
};
use skydive_transport::{TaskControls, in_memory_pair};
use tokio::sync::{mpsc, watch};

use audio::Track;
use fixture::{Case, World};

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

    fn policy(self) -> TurnPolicy {
        match self {
            Self::Standard | Self::InstantRouter => TurnPolicy::Standard,
            Self::CurrentFrame => TurnPolicy::CurrentFrame,
            Self::MinimalEffort => TurnPolicy::MinimalEffort,
            Self::SelectiveVerification => TurnPolicy::SelectiveVerification,
            Self::Adaptive => TurnPolicy::Adaptive,
        }
    }
}

#[derive(Debug)]
struct ReplayRunner;

impl TurnRunner for ReplayRunner {
    fn stream_turn<'a>(
        &'a self,
        prefix: &'a ConversationPrefix,
        tail: &'a TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> TurnFuture<'a> {
        Box::pin(async move {
            // No access to future speech, the oracle, or the fixture's application state.
            let command = fixture::decide(prefix, tail)?;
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
    onset: Option<u64>,
    end: Option<u64>,
    final_text: Option<u64>,
    final_request: Option<u64>,
    fences: Vec<u64>,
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
    controls: &TaskControls,
    fence: &mut watch::Receiver<u64>,
    clocks: &mut Clocks,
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
    let mut speech = SpeechStream::default();
    let mut queue = RecognitionQueue::default();
    let mut frames = track.packets.iter();
    let mut at = 0;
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

#[derive(Debug, Serialize)]
pub struct Sample {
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
    clocks_us: BTreeMap<&'static str, u64>,
    control_to_fence_us: Vec<u64>,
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

async fn replay(
    case: Case,
    seed: u32,
    profile: Profile,
    client: Option<CopilotResponsesClient>,
    path: &'static str,
    track: &Track,
) -> Sample {
    let live = client.is_some();
    let runner: Arc<dyn TurnRunner> = match client {
        Some(client) => Arc::new(CopilotTurnRunner::new(client)),
        None => Arc::new(ReplayRunner),
    };
    let (mut transport, server) = in_memory_pair(32);
    let config =
        SessionConfig::sidecar("replay").with_instant_router(profile == Profile::InstantRouter);
    let actor = SessionActor::new(config, server, runner).with_turn_policy(profile.policy());
    let actor_task = tokio::spawn(async move {
        let mut metrics = SessionMetrics::default();
        let result = actor.run_with_metrics(&mut metrics).await;
        (result, metrics)
    });
    let mut fence = transport.cancellation_watch();
    let world = Arc::new(World::new(case, seed, fence.clone()));
    let events = world.clone();
    let mut executor = ClientExecutor::new(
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
    .with_event_observer(Arc::new(move |event| events.record(event)));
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
        let goal = executor.run_goal_with_start(
            &mut transport,
            case.goal(),
            ExecutionMode::Act,
            12,
            |tx| lease.connect(tx),
        );
        let track = play_track(&world, track, &controls, &mut fence, &mut clocks);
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
        Ok(()) | Err(skydive_transport::TransportError::Closed) => {
            (finished, outcome, execution_errors)
        }
        Err(err) => (false, err.to_string(), execution_errors),
    };
    finish_sample(&world, profile, path, clocks, calls, elapsed, status)
}

fn finish_sample(
    world: &World,
    profile: Profile,
    path: &'static str,
    clocks: Clocks,
    calls: SessionMetrics,
    elapsed: u64,
    (finished, outcome, execution_errors): (bool, String, usize),
) -> Sample {
    let case = world.case;
    let seed = world.seed;
    let state = world.snapshot();
    let mut timings = BTreeMap::from([("elapsed", elapsed)]);
    if let (Some(end), Some(request), Some(text)) =
        (clocks.end, clocks.final_request, clocks.final_text)
    {
        timings.insert("speech_end_to_final_request", request - end);
        timings.insert("final_request_to_text", text - request);
    }
    for (name, timestamp) in [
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
    let zero_model =
        profile == Profile::InstantRouter && calls.requests == 0 && case == Case::Route;
    Sample {
        scenario: case,
        seed,
        profile,
        path: if zero_model { "zero_model" } else { path },
        passed: finished
            && clocks.released
            && state.first_correct.is_some()
            && state.ack.is_some()
            && state.confirmed.is_some()
            && state.stale == 0
            && state.duplicates == 0
            && state.incorrect == 0,
        outcome,
        execution_errors,
        stale_injections: state.stale,
        duplicates: state.duplicates,
        incorrect: state.incorrect,
        calls,
        clocks_us: timings,
        control_to_fence_us: clocks.fences,
    }
}

#[derive(Debug, Serialize)]
struct Distribution {
    count: usize,
    p50: u64,
    p95: u64,
}

fn percentiles(mut values: Vec<u64>) -> Distribution {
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
    samples: &[Sample],
    live: bool,
) -> Option<Summary> {
    let group: Vec<_> = samples
        .iter()
        .filter(|s| s.profile == profile && s.path == path)
        .collect();
    if group.is_empty() {
        return None;
    }
    let passed = group.iter().filter(|s| s.passed).count();
    let mut times = BTreeMap::<_, Vec<_>>::new();
    for sample in &group {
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
    pub model: String,
    pub rounds: u32,
    pub passed: bool,
    pub desktop: &'static str,
    pub audio: &'static str,
    summaries: Vec<Summary>,
    samples: Vec<Sample>,
}

/// Reuse only a profile's own connection pool. A new local session and world
/// are created for each trial; all profiles see the same seed and event times.
pub async fn run_replay(
    rounds: u32,
    live: bool,
    audio_dir: Option<&Path>,
) -> Result<ReplayReport, String> {
    if !(1..=100).contains(&rounds) {
        return Err("--runs must be between 1 and 100".into());
    }
    let provider = if live {
        let token = std::env::var("SKYDIVE_COPILOT_TOKEN")
            .ok()
            .filter(|t| !t.trim().is_empty())
            .ok_or("SKYDIVE_COPILOT_TOKEN is required for --live")?;
        Some(Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: token,
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: std::env::var("SKYDIVE_COPILOT_ENDPOINT").ok(),
        })))
    } else {
        None
    };
    let mut samples = Vec::new();
    let mut summaries = Vec::new();
    for case in Case::ALL {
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
                samples.push(replay(case, seed, profile, client.clone(), path, &track).await);
            }
            clients.rotate_left(1);
        }
    }
    for profile in Profile::ALL {
        for path in ["cold", "warm", "zero_model"] {
            if let Some(summary) = summarize(profile, path, &samples, live) {
                summaries.push(summary);
            }
        }
    }
    Ok(ReplayReport {
        model: if live {
            SessionConfig::sidecar("report").model
        } else {
            "offline_pixel_policy".into()
        },
        rounds,
        passed: samples.iter().all(|s| s.passed),
        summaries,
        samples,
        desktop: "isolated 320x160 RGBA fixture, advancing monotonic clock",
        audio: if audio_dir.is_some() {
            "recorded 16 kHz PCM, local VAD and loopback whisper.cpp"
        } else {
            "synthetic 16 kHz PCM with time-released reference transcripts, not ASR scoring"
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let track = Track::recorded(&pcm, stt).unwrap();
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
        assert!(server.await.unwrap());
        assert_eq!(sample.clocks_us["speech_end"], 400_000);
        assert!(sample.clocks_us["speech_end_to_final_request"] >= 680_000);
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
        assert!(base.clocks_us["injection_to_visible_result"] >= 140_000);
        assert!(base.clocks_us["local_ack"] >= base.clocks_us["first_correct_injection"]);
        assert!(single.calls.images < base.calls.images);
        assert!(fast.calls.minimal > base.calls.minimal);
        assert!(verify.calls.deliberate > base.calls.deliberate);
        assert_eq!(verify.calls.retries, base.calls.retries + 1);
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
    }
}
