//! Incremental SSE parser for GitHub Copilot `/responses` streams.

use serde_json::Value;

/// Usage metrics extracted from a `response.completed` SSE event.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct ResponseUsage {
    /// Total input tokens billed.
    pub input_tokens: u64,
    /// Prompt-cached input tokens (KV-cache hits).
    pub cached_input_tokens: u64,
    /// Output tokens generated.
    pub output_tokens: u64,
}

/// Parsed events emitted from a `/responses` SSE stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseResponseEvent {
    /// Incremental text delta from `response.output_text.delta`.
    TextDelta(String),
    /// Stream completed with token usage summary.
    Completed(ResponseUsage),
    /// Upstream error event.
    Error(String),
}

/// Stateful incremental SSE parser handling arbitrary TCP/HTTP2 chunk boundaries.
#[derive(Debug, Default)]
pub struct SseEventParser {
    buffer: String,
}

impl SseEventParser {
    /// Creates an empty SSE parser.
    pub const fn new() -> Self {
        Self {
            buffer: String::new(),
        }
    }

    /// Feeds a raw UTF-8 chunk from the HTTP/2 stream and returns all completed SSE events.
    pub fn push_chunk(&mut self, chunk: &str) -> Vec<SseResponseEvent> {
        self.buffer.push_str(chunk);
        let mut events = Vec::new();

        while let Some(boundary) = find_event_boundary(&self.buffer) {
            let raw_block: String = self.buffer.drain(..boundary.end).collect();
            let block = &raw_block[..boundary.content_end];
            if let Some(ev) = parse_sse_block(block) {
                events.push(ev);
            }
        }
        events
    }
}

struct Boundary {
    content_end: usize,
    end: usize,
}

fn find_event_boundary(s: &str) -> Option<Boundary> {
    let lf = s.find("\n\n").map(|i| Boundary {
        content_end: i,
        end: i + 2,
    });
    let crlf = s.find("\r\n\r\n").map(|i| Boundary {
        content_end: i,
        end: i + 4,
    });
    match (lf, crlf) {
        (Some(a), Some(b)) => Some(if a.content_end <= b.content_end { a } else { b }),
        (a, b) => a.or(b),
    }
}

fn parse_sse_block(block: &str) -> Option<SseResponseEvent> {
    let mut data_lines = Vec::new();
    for line in block.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.trim_start());
        }
    }
    if data_lines.is_empty() {
        return None;
    }
    let data = data_lines.join("\n");
    if data == "[DONE]" {
        return None;
    }

    let val: Value = serde_json::from_str(&data).ok()?;
    let event_type = val.get("type").and_then(Value::as_str)?;
    match event_type {
        "response.output_text.delta" => val
            .get("delta")
            .and_then(Value::as_str)
            .map(|s| SseResponseEvent::TextDelta(s.to_owned())),
        "response.completed" => {
            let usage = val.get("response").and_then(|r| r.get("usage"));
            let input_tokens = usage
                .and_then(|u| u.get("input_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cached_input_tokens = usage
                .and_then(|u| u.get("input_tokens_details"))
                .and_then(|d| d.get("cached_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let output_tokens = usage
                .and_then(|u| u.get("output_tokens"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            Some(SseResponseEvent::Completed(ResponseUsage {
                input_tokens,
                cached_input_tokens,
                output_tokens,
            }))
        }
        "error" | "response.failed" => {
            let msg = val
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .or_else(|| val.get("message").and_then(Value::as_str))
                .unwrap_or("upstream /responses error");
            Some(SseResponseEvent::Error(msg.to_owned()))
        }
        _ => None,
    }
}
