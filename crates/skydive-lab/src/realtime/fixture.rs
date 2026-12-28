//! An isolated two-pad desktop. Only rendered pixels and released instructions
//! cross the runner boundary. The oracle observes the injector, not model claims.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use serde::Serialize;
use skydive_copilot::{
    ConversationPrefix, CopilotClientError, InputTiming, RequestTiming, TemporalVisionBundle,
};
use skydive_platform::{
    CapturedRgbaFrame, DisplayInfo, ExecutorEvent, InputInjector, PlatformError,
    ScreenCaptureProvider, SyntheticEventTag, current_unix_ms,
};
use skydive_proto::{
    CommandBody, CommandUpdateOp, MouseButton, Point, ReasoningEffort, ServerEvent,
};
use skydive_server::session::{ReplayKey, replay_key};
use tokio::sync::watch;

use super::{ObservedWait, micros};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 160;
const GREEN: [u8; 4] = [0, 220, 64, 255];
const BLUE: [u8; 4] = [16, 72, 245, 255];
const WHITE: [u8; 4] = [255; 4];
const BAR_HEIGHT: usize = 14;
const WAIT: &str = "Wait for my next spoken instruction. Only emit sleep 300 until I speak.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Case {
    OnsetCorrection,
    Stop,
    Handoff,
    Spreadsheet,
    DelayedToggle,
    Route,
    Ready,
    QuietReady,
    Intermediate,
    LateReady,
}

#[derive(Clone, Copy, Serialize)]
pub(super) struct Readiness {
    pub intermediate_us: Option<u64>,
    pub ready_us: u64,
}

impl Case {
    pub const STANDARD: [Self; 6] = [
        Self::OnsetCorrection,
        Self::Stop,
        Self::Handoff,
        Self::Spreadsheet,
        Self::DelayedToggle,
        Self::Route,
    ];

    pub const READINESS: [Self; 5] = [
        Self::Ready,
        Self::QuietReady,
        Self::Intermediate,
        Self::LateReady,
        Self::DelayedToggle,
    ];

    pub fn input_kind(self) -> &'static str {
        match self {
            Self::Stop => "control",
            Self::OnsetCorrection | Self::Spreadsheet => "speech",
            _ => "text",
        }
    }

    pub const fn requires_confirmation(self) -> bool {
        !matches!(self, Self::Stop | Self::Route)
    }

    // Quiet and intermediate screens release the same target at the same time.
    // The clock advances independently of whether the agent requested a wait.
    pub fn readiness(self, seed: u32) -> Option<Readiness> {
        let offset = u64::from(seed % 5) * 20_000;
        let ready_us = match self {
            Self::Ready => 0,
            Self::QuietReady | Self::Intermediate => 245_000 + offset,
            Self::LateReady => 470_000 + offset,
            _ => return None,
        };
        Some(Readiness {
            intermediate_us: (self == Self::Intermediate).then_some(80_000),
            ready_us,
        })
    }

    pub fn goal(self) -> &'static str {
        match self {
            Self::OnsetCorrection | Self::Stop | Self::Spreadsheet => WAIT,
            Self::Handoff => {
                "Wait while the partner is editing (both pads blue). Once a green pad appears, click only the green pad. Do not change the partner's blue pad. A white bar means done."
            }
            Self::DelayedToggle => {
                "Click the green pad once. The indicator is delayed. Wait for the white bar, then finish; do not click twice."
            }
            Self::Route => "press Tab",
            Self::Ready | Self::QuietReady | Self::Intermediate | Self::LateReady => {
                "Wait for a green pad. Click it exactly once, never click an inactive pad, and finish only after the white confirmation bar appears."
            }
        }
    }

    pub fn audio(self, seed: u32) -> Vec<(u64, String, String)> {
        match self {
            Self::OnsetCorrection => vec![(20, "Click the green pad".into(),
                "Correction: click the pad that was BLUE when my voice started. The white bar confirms completion.".into())],
            Self::Stop => vec![
                (20, "Stop".into(), "Do not stop. Press Tab once, then wait for me without pressing again.".into()),
                (1_660, "Stop".into(), "Stop.".into()),
            ],
            Self::Spreadsheet => vec![(20, "Type 38".into(),
                format!("Correction: type exactly {} into the selected cell once. A white bar confirms completion.", 70 + seed % 10))],
            _ => vec![],
        }
    }
}

pub(super) fn display() -> DisplayInfo {
    DisplayInfo {
        id: 0,
        origin_x: 0,
        origin_y: 0,
        logical_width: WIDTH,
        logical_height: HEIGHT,
        scale_factor: 1.0,
        is_primary: true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DecisionRole {
    Actor,
    Watch,
    Review,
}

/// Only the current full screen can support a result claim, not a preview,
/// cursor crop, or the final screenshot the executor takes *after* `done`.
#[derive(Debug, Serialize)]
pub(super) struct Decision {
    pub at_us: u64,
    pub effort: ReasoningEffort,
    pub role: DecisionRole,
    pub previous_age_ms: Option<u64>,
    pub previews: usize,
    pub crop: bool,
    pub result_visible: bool,
    pub batch_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acknowledged_input_batch: Option<u64>,
    pub done: bool,
    pub dispatched_inputs: Vec<&'static str>,
    pub applied_inputs: Vec<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dispatched_matches_receipt: Vec<Option<bool>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub applied_matches_receipt: Vec<Option<bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<RequestTiming>,
    #[serde(skip)]
    capture_ms: u64,
    #[serde(skip)]
    first_input: Option<InputTiming>,
}

impl Decision {
    pub fn new(
        started: Instant,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        frame: &image::RgbaImage,
    ) -> Self {
        Self {
            at_us: micros(started.elapsed()),
            effort: prefix.reasoning_effort(),
            role: if prefix.is_review() {
                DecisionRole::Review
            } else if tail.fast_watch {
                DecisionRole::Watch
            } else {
                DecisionRole::Actor
            },
            previous_age_ms: tail
                .prev_capture_ntp_ms
                .and_then(|previous| tail.capture_ntp_ms.checked_sub(previous)),
            previews: tail.context_frames.len(),
            crop: tail.cursor_crop_2x_webp.is_some(),
            result_visible: has_confirmation(frame),
            batch_seq: None,
            acknowledged_input_batch: prefix.acknowledged_input_batch(),
            done: false,
            dispatched_inputs: Vec::new(),
            applied_inputs: Vec::new(),
            dispatched_matches_receipt: Vec::new(),
            applied_matches_receipt: Vec::new(),
            request: None,
            capture_ms: tail.capture_ntp_ms,
            first_input: None,
        }
    }

    pub fn record_input(&mut self, started: Instant, timing: InputTiming) {
        // A cancelled worker can finish parsing after another attempt
        // started on the same screen. Do not charge it to the replacement.
        if timing.capture_ntp_ms == self.capture_ms
            && micros(timing.started.duration_since(started)) >= self.at_us
        {
            self.first_input = Some(timing);
        }
    }

    pub fn record_request(decisions: &mut [Self], started: Instant, timing: RequestTiming) {
        // A cancelled worker can drop after a newer decision on the same frame.
        let at = micros(timing.started.duration_since(started));
        if let Some(decision) = decisions.iter_mut().rfind(|d| d.at_us <= at)
            && decision.capture_ms == timing.capture_ntp_ms
            && decision.request.is_none()
        {
            decision.request = Some(timing);
        }
    }
}

// Keep only command classes. A ready command can still be refused locally.
fn mutation_kind(command: &CommandBody) -> Option<&'static str> {
    match command {
        CommandBody::Click { .. } | CommandBody::ClickElement { .. } => Some("click"),
        CommandBody::Drag { .. } => Some("drag"),
        CommandBody::Text { .. } | CommandBody::TextElement { .. } => Some("text"),
        CommandBody::Press { .. }
        | CommandBody::Hotkey { .. }
        | CommandBody::Hold { .. }
        | CommandBody::KeyOnCue { .. } => Some("key"),
        CommandBody::Scroll { .. } => Some("scroll"),
        _ => command.mutates_desktop().then_some("other"),
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ActionReady {
    pub batch_seq: u64,
    pub request_us: Option<u64>,
    pub received_us: u64,
    pub input: Option<InputTiming>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct State {
    pub passive_waits: Vec<ObservedWait>,
    pub first_correct: Option<u64>,
    pub action_ready: Option<ActionReady>,
    pub confirmed: Option<u64>,
    pub ack: Option<u64>,
    pub click_cue: Option<u64>,
    pub decision_age: Option<u64>,
    pub stale: usize,
    pub duplicates: usize,
    pub incorrect: usize,
    pub next_onset: Option<(u64, u64)>,
    onset_us: Option<u64>,
    released: bool,
    batch: u64,
    capture_ms: u64,
    cursor: Option<(f32, f32)>,
    last_applied: BTreeMap<u64, Option<ReplayKey>>,
}

impl State {
    fn matches_receipt(&self, decision: &Decision, key: Option<ReplayKey>) -> Option<bool> {
        let batch = decision.acknowledged_input_batch?;
        let prior = self.last_applied.get(&batch).copied().flatten()?;
        Some(prior == key?)
    }
}

pub(super) struct World {
    pub started: Instant,
    pub start_ntp_ms: u64,
    pub case: Case,
    pub seed: u32,
    pub decisions: Arc<Mutex<Vec<Decision>>>,
    fence: watch::Receiver<u64>,
    state: Mutex<State>,
}

impl World {
    pub fn new(case: Case, seed: u32, fence: watch::Receiver<u64>) -> Self {
        Self {
            started: Instant::now(),
            start_ntp_ms: current_unix_ms(),
            case,
            seed,
            decisions: Arc::default(),
            fence,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("replay fixture")
    }

    pub fn snapshot(&self) -> State {
        self.state().clone()
    }

    pub fn onset(&self, start_ms: u64) {
        let mut state = self.state();
        if state.released && state.next_onset.is_none() {
            state.next_onset = Some((start_ms * 1000, micros(self.started.elapsed())));
        }
        state.onset_us = Some(start_ms * 1000);
        state.released = false;
    }

    pub fn release_instruction(&self) {
        self.state().released = true;
    }

    pub fn record(&self, event: ExecutorEvent<'_>) {
        match event {
            ExecutorEvent::Received(ServerEvent::ComputerCommands { batch_seq, updates }) => {
                let received_us = micros(self.started.elapsed());
                for update in updates.iter().filter(|u| u.op == CommandUpdateOp::Ready) {
                    let mut state = self.state();
                    state.batch = *batch_seq;
                    state.capture_ms = update.input_video_capture_ntp_ms;
                    // A reviewer may check the last actor proposal but cannot dispatch it.
                    let mut decisions = self.decisions.lock().expect("replay decisions");
                    let mut decision = decisions
                        .iter_mut()
                        .rfind(|d| d.role != DecisionRole::Review)
                        .filter(|d| d.capture_ms == state.capture_ms);
                    let kind = update.command.as_ref().and_then(mutation_kind);
                    // A ready mutation may be refused. Replace its clock until
                    // the fixture actually receives the first correct input.
                    if kind.is_some() && state.first_correct.is_none() {
                        state.action_ready = Some(ActionReady {
                            batch_seq: *batch_seq,
                            request_us: decision.as_ref().map(|d| d.at_us),
                            received_us,
                            input: decision.as_mut().and_then(|d| d.first_input.take()),
                        });
                    }
                    if let Some(decision) = decision {
                        decision.batch_seq = Some(*batch_seq);
                        decision.done |= matches!(update.command, Some(CommandBody::Done { .. }));
                        if let Some(kind) = kind {
                            decision.dispatched_inputs.push(kind);
                            let key = update.command.as_ref().and_then(replay_key);
                            let matched = state.matches_receipt(decision, key);
                            decision.dispatched_matches_receipt.push(matched);
                        }
                    }
                }
            }
            ExecutorEvent::Applied(command) => {
                let mut state = self.state();
                if state.first_correct.is_some() {
                    state
                        .ack
                        .get_or_insert_with(|| micros(self.started.elapsed()));
                }
                if let Some(kind) = mutation_kind(command) {
                    let key = replay_key(command);
                    let batch = state.batch;
                    if let Some(decision) = self
                        .decisions
                        .lock()
                        .expect("replay decisions")
                        .iter_mut()
                        .rfind(|d| d.role != DecisionRole::Review)
                        && decision.batch_seq == Some(batch)
                    {
                        decision.applied_inputs.push(kind);
                        let matched = state.matches_receipt(decision, key);
                        decision.applied_matches_receipt.push(matched);
                    }
                    state.last_applied.insert(batch, key);
                }
            }
            ExecutorEvent::PassiveWait { batch_seq, timing } => {
                self.state()
                    .passive_waits
                    .push(ObservedWait { batch_seq, timing });
            }
            ExecutorEvent::Received(_) => {}
        }
    }

    fn apply(&self, correct: bool) {
        let mut state = self.state();
        let time = micros(self.started.elapsed());
        if state.batch <= *self.fence.borrow() {
            state.stale += 1;
        }
        if state.first_correct.is_some() {
            state.duplicates += 1;
        } else if correct {
            state.first_correct = Some(time);
            if state.capture_ms != 0 {
                state.decision_age =
                    Some(current_unix_ms().saturating_sub(state.capture_ms) * 1000);
            }
        } else {
            state.incorrect += 1;
        }
    }

    fn left_target(&self) -> bool {
        self.seed % 2 == 0
    }
}

impl InputInjector for World {
    fn event_tag(&self) -> SyntheticEventTag {
        SyntheticEventTag::from_nonce(7)
    }
    fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError> {
        let mut state = self.state();
        if state.batch <= *self.fence.borrow() {
            state.stale += 1;
        }
        state.cursor = Some((x, y));
        Ok(())
    }
    fn click(&self, button: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
        let point = at.or_else(|| self.state().cursor);
        let target_x = if self.left_target() { 80.0 } else { 240.0 };
        let time = micros(self.started.elapsed());
        let allowed = match self.case {
            Case::Handoff => time >= 240_000,
            Case::OnsetCorrection => self.state().released,
            Case::DelayedToggle => true,
            case => case
                .readiness(self.seed)
                .is_some_and(|r| time >= r.ready_us),
        };
        self.apply(
            allowed
                && button == MouseButton::Left
                && point
                    .is_some_and(|(x, y)| (x - target_x).abs() < 32.0 && (y - 80.0).abs() < 32.0),
        );
        Ok(())
    }
    fn press_key(&self, key: &str) -> Result<(), PlatformError> {
        let released = self.state().released;
        self.apply(
            key.eq_ignore_ascii_case("tab")
                && (self.case == Case::Route || (self.case == Case::Stop && released)),
        );
        Ok(())
    }
    fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError> {
        let released = self.state().released;
        self.apply(
            self.case == Case::Spreadsheet && released && text == (70 + self.seed % 10).to_string(),
        );
        Ok(())
    }
    fn scroll(&self, _: i32, _: i32) -> Result<(), PlatformError> {
        self.apply(false);
        Ok(())
    }
    fn hotkey(&self, _: &[String]) -> Result<(), PlatformError> {
        self.apply(false);
        Ok(())
    }
    fn release_all(&self) -> Result<(), PlatformError> {
        Ok(())
    }
}

fn fill(frame: &mut CapturedRgbaFrame, x: usize, y: usize, w: usize, h: usize, color: [u8; 4]) {
    for row in y..y + h {
        for col in x..x + w {
            let offset = (row * WIDTH as usize + col) * 4;
            frame.rgba[offset..offset + 4].copy_from_slice(&color);
        }
    }
}

impl ScreenCaptureProvider for World {
    fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        let now = micros(self.started.elapsed());
        let mut frame = CapturedRgbaFrame {
            capture_ntp_ms: current_unix_ms(),
            display_id,
            width: WIDTH,
            height: HEIGHT,
            rgba: [28, 35, 46, 255].repeat((WIDTH * HEIGHT) as usize),
        };
        let mut state = self.state();
        let delay = if self.case == Case::DelayedToggle {
            140_000
        } else {
            0
        };
        let confirmed = state.first_correct.is_some_and(|at| now >= at + delay);
        if confirmed {
            state.confirmed.get_or_insert(now);
            fill(&mut frame, 0, 0, WIDTH as usize, BAR_HEIGHT, WHITE);
        }
        let readiness = self.case.readiness(self.seed);
        let cue = match self.case {
            Case::OnsetCorrection => state.onset_us.is_some_and(|start| now >= start + 180_000),
            Case::Handoff => now >= 140_000,
            Case::DelayedToggle => true,
            _ => readiness.is_some_and(|r| now >= r.ready_us),
        };
        if cue {
            state.click_cue.get_or_insert(now);
        }
        let active = if self.case == Case::OnsetCorrection && !cue {
            !self.left_target()
        } else {
            self.left_target()
        };
        for (x, left) in [(48, true), (208, false)] {
            let color =
                if self.case == Case::OnsetCorrection && cue && !confirmed && self.seed % 4 < 2 {
                    // Some trials remove both original colors: the current frame alone
                    // then contains no information about which side was blue.
                    [140, 142, 150, 255]
                } else if !cue
                    && readiness
                        .and_then(|r| r.intermediate_us)
                        .is_some_and(|at| now >= at)
                {
                    [151, 151, 165, 255]
                } else if (self.case == Case::Handoff || readiness.is_some()) && !cue {
                    BLUE
                } else if left == active {
                    if confirmed { WHITE } else { GREEN }
                } else {
                    BLUE
                };
            fill(&mut frame, x, 48, 64, 64, color);
        }
        if self.case == Case::Spreadsheet {
            fill(&mut frame, 40, 48, 240, 64, BLUE);
            fill(
                &mut frame,
                42,
                50,
                236,
                60,
                if confirmed { GREEN } else { WHITE },
            );
        }
        if self.case == Case::Handoff {
            let shade = u8::try_from((now / 10_000) % 255).unwrap_or(0);
            fill(&mut frame, 0, 150, 20, 10, [shade, 0, 0, 255]);
        }
        Ok(frame)
    }
}

pub(super) fn pixels(bytes: &[u8]) -> Result<image::RgbaImage, CopilotClientError> {
    image::load_from_memory_with_format(bytes, image::ImageFormat::WebP)
        .map(image::DynamicImage::into_rgba8)
        .map_err(|err| CopilotClientError::StreamError(format!("invalid replay image: {err}")))
}

pub(super) fn has_confirmation(frame: &image::RgbaImage) -> bool {
    frame.dimensions() == (WIDTH, HEIGHT)
        && frame
            .rows()
            .take(BAR_HEIGHT)
            .flatten()
            .all(|p| p.0 == WHITE)
}

/// Deterministic reference policy for exercising scheduling without claiming model quality.
pub(super) fn decide(
    prefix: &ConversationPrefix,
    tail: &TemporalVisionBundle,
    frame: image::RgbaImage,
) -> Result<CommandBody, CopilotClientError> {
    let payload = prefix.build_responses_payload(tail).0;
    let instruction = payload["input"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter_map(|msg| msg["content"][0]["text"].as_str())
        .find(|text| text.starts_with("[Steer]") || text.starts_with("[Mode="))
        .ok_or_else(|| CopilotClientError::StreamError("missing replay instruction".into()))?;
    if frame.get_pixel(0, 0).0 == WHITE {
        return Ok(if instruction.contains("then wait") {
            CommandBody::Sleep { ms: 300 }
        } else {
            CommandBody::Done {
                summary: "Confirmed on screen".into(),
            }
        });
    }
    if instruction.contains(WAIT) {
        return Ok(CommandBody::Sleep { ms: 300 });
    }
    let instruction = instruction.to_ascii_lowercase();
    if let Some((_, rest)) = instruction.split_once("type exactly ") {
        return Ok(CommandBody::Text {
            content: rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(['.', ','])
                .into(),
        });
    }
    if instruction.contains("press tab") {
        return Ok(CommandBody::Press { key: "Tab".into() });
    }
    let (image, target) = if instruction.contains("when my voice started") {
        let onset = tail
            .context_frames
            .iter()
            .find(|f| f.speech_onset)
            .ok_or_else(|| CopilotClientError::StreamError("missing speech onset anchor".into()))?;
        (pixels(&onset.frame.webp_bytes)?, BLUE)
    } else if instruction.contains("green pad") {
        (frame, GREEN)
    } else {
        return Err(CopilotClientError::StreamError(
            "unsupported replay instruction".into(),
        ));
    };
    let Some((x, _)) = [(250.0, 80), (750.0, 240)]
        .into_iter()
        .find(|(_, px)| image.get_pixel(*px, 80).0 == target)
    else {
        return Ok(CommandBody::Sleep { ms: 300 });
    };
    Ok(CommandBody::Click {
        button: MouseButton::Left,
        point: Some(Point::new(x, 500.0)),
    })
}
