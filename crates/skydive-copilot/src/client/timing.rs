//! Optional process-local measurements. No prompts, credentials or command arguments.

use std::sync::Arc;
use std::time::Instant;

use super::{CopilotResponsesClient, ResponseUsage, StreamedTurnItem};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputTransport {
    ReusedWs,
    NewWs,
    HttpSse,
}

/// Monotonic boundaries for the first parsed mutation, not evidence of dispatch.
/// The response boundary is the first WS text message or nonempty SSE body chunk.
#[derive(Debug, Clone, Copy)]
pub struct InputTiming {
    pub capture_ntp_ms: u64,
    pub transport: InputTransport,
    /// Prior response boundaries on this exact socket. A handshake alone is zero.
    pub prior_ws_responses: Option<u32>,
    pub attempts: usize,
    pub started: Instant,
    pub first_attempt: Instant,
    pub attempt: Instant,
    pub authorized: Instant,
    pub sending: Instant,
    /// WS write completion or HTTP response headers, not a server timestamp.
    pub sent: Instant,
    pub response: Instant,
    pub first_text: Instant,
    pub last_text: Instant,
    pub parsing: Instant,
    pub parsed: Instant,
    pub from_tail: bool,
}

pub type InputTimingObserver = Arc<dyn Fn(InputTiming) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestEnd {
    Response,
    Error,
    ReceiverClosed,
    Dropped,
}

/// Offsets in microseconds from the start of the logical request, not durations.
/// Missing boundaries were not observed. They must not be treated as zero.
#[derive(Debug, Default, serde::Serialize)]
pub struct AttemptTiming {
    pub transport: Option<InputTransport>,
    pub prior_ws_responses: Option<u32>,
    pub started_us: u64,
    pub authorized_us: Option<u64>,
    /// A new WS connection was attempted, even if interrupted before sending.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ws_connect_started_us: Option<u64>,
    pub sending_us: Option<u64>,
    pub sent_us: Option<u64>,
    pub response_us: Option<u64>,
    pub first_text_us: Option<u64>,
    pub first_command_us: Option<u64>,
    pub first_mutation_us: Option<u64>,
    pub last_command_us: Option<u64>,
    pub last_text_us: Option<u64>,
    pub ended_us: u64,
}

/// One logical call, including failed transport attempts and interrupted streams.
#[derive(Debug, serde::Serialize)]
pub struct RequestTiming {
    #[serde(skip)]
    pub started: Instant,
    #[serde(skip)]
    pub capture_ntp_ms: u64,
    /// Before the initial WS pool lookup, which can wait on a speech prewarm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ws_pool_lookup_us: Option<u64>,
    pub attempts: Vec<AttemptTiming>,
    pub end: RequestEnd,
    pub elapsed_us: u64,
    pub usage: Option<ResponseUsage>,
}

pub type RequestTimingObserver = Arc<dyn Fn(RequestTiming) + Send + Sync>;

fn micros(start: Instant, end: Instant) -> u64 {
    u64::try_from(end.duration_since(start).as_micros()).unwrap_or(u64::MAX)
}

pub(super) struct SendTiming {
    pub transport: InputTransport,
    pub prior_ws_responses: Option<u32>,
    pub authorized: Instant,
    pub sending: Instant,
    pub sent: Instant,
}

pub(super) struct Probe<'a> {
    observer: Option<&'a InputTimingObserver>,
    on_request: Option<&'a RequestTimingObserver>,
    capture_ntp_ms: u64,
    started: Instant,
    ws_pool_lookup_us: Option<u64>,
    first_attempt: Option<Instant>,
    attempts: usize,
    timeline: Vec<AttemptTiming>,
    pub end: RequestEnd,
    usage: Option<ResponseUsage>,
}

impl<'a> Probe<'a> {
    pub fn new(client: &'a CopilotResponsesClient, capture_ntp_ms: u64) -> Option<Self> {
        if client.input_observer.is_none() && client.request_observer.is_none() {
            return None;
        }
        Some(Self {
            observer: client.input_observer.as_ref(),
            on_request: client.request_observer.as_ref(),
            capture_ntp_ms,
            started: Instant::now(),
            ws_pool_lookup_us: None,
            first_attempt: None,
            attempts: 0,
            timeline: Vec::new(),
            end: RequestEnd::Dropped,
            usage: None,
        })
    }

    pub fn checking_pool(&mut self) {
        self.ws_pool_lookup_us = Some(micros(self.started, Instant::now()));
    }

    pub fn attempt(&mut self) -> Attempt<'_, 'a> {
        let now = Instant::now();
        let first = *self.first_attempt.get_or_insert(now);
        self.attempts += 1;
        Attempt {
            probe: self,
            first,
            started: now,
            response: None,
            first_text: None,
            last_text: None,
            marks: AttemptTiming::default(),
        }
    }
}

impl Drop for Probe<'_> {
    fn drop(&mut self) {
        if let Some(observer) = self.on_request {
            observer(RequestTiming {
                started: self.started,
                capture_ntp_ms: self.capture_ntp_ms,
                ws_pool_lookup_us: self.ws_pool_lookup_us,
                attempts: std::mem::take(&mut self.timeline),
                end: self.end,
                elapsed_us: micros(self.started, Instant::now()),
                usage: self.usage,
            });
        }
    }
}

pub(super) struct Attempt<'a, 'p> {
    probe: &'a mut Probe<'p>,
    first: Instant,
    started: Instant,
    response: Option<Instant>,
    first_text: Option<Instant>,
    last_text: Option<Instant>,
    marks: AttemptTiming,
}

impl Drop for Attempt<'_, '_> {
    fn drop(&mut self) {
        if self.probe.on_request.is_some() {
            let at = |t| micros(self.probe.started, t);
            self.marks.started_us = at(self.started);
            self.marks.response_us = self.response.map(at);
            self.marks.first_text_us = self.first_text.map(at);
            self.marks.last_text_us = self.last_text.map(at);
            self.marks.ended_us = at(Instant::now());
            self.probe.timeline.push(std::mem::take(&mut self.marks));
        }
    }
}

impl Attempt<'_, '_> {
    pub fn authorized(&mut self, at: Instant) {
        self.marks.authorized_us = Some(micros(self.probe.started, at));
    }

    pub fn connecting(&mut self, at: Instant) {
        self.marks.ws_connect_started_us = Some(micros(self.probe.started, at));
    }

    pub fn sending(&mut self, transport: InputTransport, prior: Option<u32>, at: Instant) {
        self.marks.transport = Some(transport);
        self.marks.prior_ws_responses = prior;
        self.marks.sending_us = Some(micros(self.probe.started, at));
    }

    pub fn sent(&mut self, at: Instant) {
        self.marks.sent_us = Some(micros(self.probe.started, at));
    }

    pub fn usage(&mut self, usage: ResponseUsage) {
        self.probe.usage = (usage.input_tokens > 0).then_some(usage);
    }

    pub fn response(&mut self) {
        self.response.get_or_insert_with(Instant::now);
    }

    pub fn text(&mut self, delta: &str) {
        if !delta.is_empty() {
            let now = Instant::now();
            self.first_text.get_or_insert(now);
            self.last_text = Some(now);
        }
    }

    fn record(&mut self, send: &SendTiming, tail: Option<Instant>, parsed: Instant) {
        let Some(observer) = self.probe.observer.take() else {
            return;
        };
        let (Some(response), Some(first_text), Some(last_text)) =
            (self.response, self.first_text, self.last_text)
        else {
            return;
        };
        observer(InputTiming {
            capture_ntp_ms: self.probe.capture_ntp_ms,
            transport: send.transport,
            prior_ws_responses: send.prior_ws_responses,
            attempts: self.probe.attempts,
            started: self.probe.started,
            first_attempt: self.first,
            attempt: self.started,
            authorized: send.authorized,
            sending: send.sending,
            sent: send.sent,
            response,
            first_text,
            last_text,
            parsing: tail.unwrap_or(last_text),
            parsed,
            from_tail: tail.is_some(),
        });
    }
}

pub(super) fn record_lines(
    probe: &mut Option<Attempt<'_, '_>>,
    lines: &[StreamedTurnItem],
    send: &SendTiming,
    tail: Option<Instant>,
) {
    let Some(attempt) = probe else { return };
    for line in lines {
        if let StreamedTurnItem::Command(cmd) = line {
            let now = Instant::now();
            let at = micros(attempt.probe.started, now);
            attempt.marks.first_command_us.get_or_insert(at);
            attempt.marks.last_command_us = Some(at);
            if attempt.marks.first_mutation_us.is_none() && cmd.mutates_desktop() {
                attempt.marks.first_mutation_us = Some(at);
                attempt.record(send, tail, now);
            }
        }
    }
}
