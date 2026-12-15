//! Backpressure-safe newest-frame replacement slot.
//!
//! Dropping stale unconsumed screen frames prevents latency queues from building up
//! under slow upstream inference while keeping the consumer on the freshest state.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

/// Single-slot newest-value mailbox that overwrites unconsumed frames instead of queuing.
#[derive(Debug)]
pub struct LatestFrameSlot<T> {
    inner: Arc<SlotInner<T>>,
}

#[derive(Debug)]
struct SlotInner<T> {
    value: Mutex<Option<T>>,
    notify: Notify,
    closed: AtomicBool,
    dropped: AtomicU64,
}

impl<T> Clone for LatestFrameSlot<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T> Default for LatestFrameSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> LatestFrameSlot<T> {
    /// Creates an empty newest-frame slot.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(SlotInner {
                value: Mutex::new(None),
                notify: Notify::new(),
                closed: AtomicBool::new(false),
                dropped: AtomicU64::new(0),
            }),
        }
    }

    /// Stores `item`, overwriting any unconsumed previous frame.
    ///
    /// Returns `true` if a stale frame was overwritten.
    pub fn push(&self, item: T) -> bool {
        let replaced = {
            let mut guard = self
                .inner
                .value
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.replace(item).is_some()
        };
        if replaced {
            self.inner.dropped.fetch_add(1, Ordering::Relaxed);
        }
        self.inner.notify.notify_one();
        replaced
    }

    /// Takes the latest available frame without waiting, if one is present.
    pub fn try_take(&self) -> Option<T> {
        let mut guard = self
            .inner
            .value
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.take()
    }

    /// Waits asynchronously until a frame is available or the slot is closed.
    pub async fn recv(&self) -> Option<T> {
        loop {
            let notified = self.inner.notify.notified();
            if let Some(item) = self.try_take() {
                return Some(item);
            }
            if self.inner.closed.load(Ordering::Acquire) {
                return None;
            }
            notified.await;
        }
    }

    /// Marks the slot closed and wakes any waiting receiver.
    pub fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
        self.inner.notify.notify_waiters();
    }

    /// Number of stale unconsumed frames overwritten since creation.
    pub fn dropped_count(&self) -> u64 {
        self.inner.dropped.load(Ordering::Relaxed)
    }
}
