//! Optional process-local measurements. No prompts, credentials or command arguments.

use std::sync::Arc;
use std::time::Instant;

use super::StreamedTurnItem;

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

pub(super) struct SendTiming {
    pub transport: InputTransport,
    pub authorized: Instant,
    pub sending: Instant,
    pub sent: Instant,
}

pub(super) struct Probe<'a> {
    observer: &'a InputTimingObserver,
    capture_ntp_ms: u64,
    started: Instant,
    first_attempt: Option<Instant>,
    attempts: usize,
}

impl<'a> Probe<'a> {
    pub fn new(observer: &'a InputTimingObserver, capture_ntp_ms: u64) -> Self {
        Self {
            observer,
            capture_ntp_ms,
            started: Instant::now(),
            first_attempt: None,
            attempts: 0,
        }
    }

    pub fn attempt(&mut self) -> Attempt<'_> {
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
        }
    }
}

pub(super) struct Attempt<'a> {
    probe: &'a Probe<'a>,
    first: Instant,
    started: Instant,
    response: Option<Instant>,
    first_text: Option<Instant>,
    last_text: Option<Instant>,
}

impl Attempt<'_> {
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

    fn record(self, send: &SendTiming, tail: Option<Instant>) {
        let (Some(response), Some(first_text), Some(last_text)) =
            (self.response, self.first_text, self.last_text)
        else {
            return;
        };
        (self.probe.observer)(InputTiming {
            capture_ntp_ms: self.probe.capture_ntp_ms,
            transport: send.transport,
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
            parsed: Instant::now(),
            from_tail: tail.is_some(),
        });
    }
}

pub(super) fn record_input(
    probe: &mut Option<Attempt<'_>>,
    lines: &[StreamedTurnItem],
    send: &SendTiming,
    tail: Option<Instant>,
) {
    if probe.is_some()
        && lines
            .iter()
            .any(|line| matches!(line, StreamedTurnItem::Command(cmd) if cmd.mutates_desktop()))
        && let Some(probe) = probe.take()
    {
        probe.record(send, tail);
    }
}
