//! Exactly-once streaming text guard (`StreamGuard`) protecting line-streamed DSL execution
//! against duplicate chunks, out-of-order delivery, and plan divergence across transport retries
//! (`ws:/responses` reconnect or HTTP/2 POST SSE fallback).

use std::collections::BTreeMap;

/// Maximum buffered out-of-order chunks waiting for a missing gap before aborting the stream.
pub const MAX_PENDING_CHUNKS: usize = 256;

/// Indexed stream delta carrying its retry `attempt` and byte `offset` within that attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexedDelta<'a> {
    /// Retry attempt counter (`0` = initial stream, `1+` = reconnected/fallback attempt).
    pub attempt: u32,
    /// Byte offset inside the current attempt's full response text.
    pub offset: usize,
    /// UTF-8 text chunk.
    pub text: &'a str,
}

/// Guarantees that each streamed DSL character/line is emitted at most once and halts
/// (`diverged`) if a retried stream disagrees with lines that have already been dispatched.
#[derive(Debug, Default, Clone)]
pub struct StreamGuard {
    emitted: String,
    attempt: u32,
    contiguous: String,
    pending: BTreeMap<usize, String>,
    repeats: usize,
    reordered: usize,
    restarts: usize,
    diverged: Option<String>,
}

impl StreamGuard {
    /// Creates a new [`StreamGuard`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the divergence reason if the stream was halted due to conflicting retry text.
    pub fn diverged_reason(&self) -> Option<&str> {
        self.diverged.as_deref()
    }

    /// Returns total duplicate chunks dropped.
    pub const fn repeats(&self) -> usize {
        self.repeats
    }

    /// Returns total out-of-order chunks reordered.
    pub const fn reordered(&self) -> usize {
        self.reordered
    }

    /// Returns total retry attempts observed after attempt `0`.
    pub const fn restarts(&self) -> usize {
        self.restarts
    }

    /// Feeds a plain un-indexed delta on the active attempt (appending directly to `contiguous`).
    pub fn feed_plain(&mut self, delta: &str) -> String {
        if self.diverged.is_some() || delta.is_empty() {
            return String::new();
        }
        self.contiguous.push_str(delta);
        self.emit_suffix()
    }

    /// Feeds an indexed delta `(attempt, offset, text)` and returns only the newly verified
    /// suffix beyond everything already emitted.
    pub fn feed_indexed(&mut self, delta: IndexedDelta<'_>) -> String {
        if self.diverged.is_some() || delta.text.is_empty() {
            return String::new();
        }
        if delta.attempt < self.attempt {
            self.repeats += 1;
            return String::new();
        }
        if delta.attempt > self.attempt {
            self.attempt = delta.attempt;
            self.restarts += 1;
            self.contiguous.clear();
            self.pending.clear();
        }

        let have = self.contiguous.len();
        let end = delta.offset.saturating_add(delta.text.len());

        if end <= have {
            if &self.contiguous[delta.offset..end] != delta.text {
                return self.halt("duplicate chunk offset disagreed with previously received text");
            }
            self.repeats += 1;
            return String::new();
        }

        if delta.offset > have {
            if let Some(existing) = self.pending.get(&delta.offset) {
                if existing != delta.text {
                    return self.halt("conflicting buffered chunk at same offset");
                }
                self.repeats += 1;
                return String::new();
            }
            if self.pending.len() >= MAX_PENDING_CHUNKS {
                return self.halt("too many out-of-order chunks waiting for a missing gap");
            }
            self.pending.insert(delta.offset, delta.text.to_owned());
            self.reordered += 1;
            return String::new();
        }

        let overlap = have - delta.offset;
        if self.contiguous[delta.offset..] != delta.text[..overlap] {
            return self.halt("overlapping chunk disagreed with previously received text");
        }
        self.contiguous.push_str(&delta.text[overlap..]);
        self.drain_pending();
        self.emit_suffix()
    }

    fn drain_pending(&mut self) {
        while let Some((&offset, _)) = self.pending.first_key_value() {
            let have = self.contiguous.len();
            if offset > have {
                break;
            }
            let Some((_, chunk)) = self.pending.pop_first() else {
                break;
            };
            let end = offset.saturating_add(chunk.len());
            if end <= have {
                if self.contiguous[offset..end] != chunk {
                    let _ = self.halt("reordered chunk disagreed with contiguous prefix");
                    return;
                }
                self.repeats += 1;
                continue;
            }
            let overlap = have - offset;
            if self.contiguous[offset..] != chunk[..overlap] {
                let _ = self.halt("reordered overlapping chunk disagreed with contiguous prefix");
                return;
            }
            self.contiguous.push_str(&chunk[overlap..]);
        }
    }

    fn emit_suffix(&mut self) -> String {
        if self.diverged.is_some() {
            return String::new();
        }
        let emitted_len = self.emitted.len();
        if self.contiguous.len() <= emitted_len {
            if !self.emitted.starts_with(&self.contiguous) {
                return self.halt("retried stream diverged from already-dispatched commands");
            }
            return String::new();
        }
        if !self.contiguous.starts_with(&self.emitted) {
            return self.halt("retried stream diverged from already-dispatched commands");
        }
        let fresh = self.contiguous[emitted_len..].to_owned();
        self.emitted.push_str(&fresh);
        fresh
    }

    fn halt(&mut self, reason: &str) -> String {
        self.diverged = Some(reason.to_owned());
        self.pending.clear();
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_guard_deduplicates_reorders_and_resumes_cleanly_on_matching_retry() {
        let mut guard = StreamGuard::new();

        // Out-of-order arrival: chunk 1 arrives before chunk 0.
        assert_eq!(
            guard.feed_indexed(IndexedDelta {
                attempt: 0,
                offset: 5,
                text: "10,20\n",
            }),
            ""
        );
        assert_eq!(
            guard.feed_indexed(IndexedDelta {
                attempt: 0,
                offset: 0,
                text: "move ",
            }),
            "move 10,20\n"
        );
        assert_eq!(guard.reordered(), 1);

        // Duplicate delivery is ignored.
        assert_eq!(
            guard.feed_indexed(IndexedDelta {
                attempt: 0,
                offset: 0,
                text: "move ",
            }),
            ""
        );
        assert_eq!(guard.repeats(), 1);

        // Retry attempt 1 repeats executed prefix, then emits only new line.
        assert_eq!(
            guard.feed_indexed(IndexedDelta {
                attempt: 1,
                offset: 0,
                text: "move 10,20\nclick left\n",
            }),
            "click left\n"
        );
        assert_eq!(guard.restarts(), 1);
        assert!(guard.diverged_reason().is_none());
    }

    #[test]
    fn stream_guard_halts_immediately_when_retry_diverges_from_executed_prefix() {
        let mut guard = StreamGuard::new();
        assert_eq!(
            guard.feed_indexed(IndexedDelta {
                attempt: 0,
                offset: 0,
                text: "move 10,20\n",
            }),
            "move 10,20\n"
        );

        // Attempt 1 proposes a different plan than what already ran -> MUST diverge & emit nothing.
        assert_eq!(
            guard.feed_indexed(IndexedDelta {
                attempt: 1,
                offset: 0,
                text: "move 99,99\nclick left\n",
            }),
            ""
        );
        assert!(guard.diverged_reason().is_some());
    }
}
