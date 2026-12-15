//! Error types for `skydive-transport`.

use skydive_proto::FrameCodecError;
use thiserror::Error;

/// Errors returned by `RealtimeTransport` operations.
#[derive(Debug, Error)]
pub enum TransportError {
    /// The underlying transport channel or peer has closed.
    #[error("transport channel closed")]
    Closed,
    /// Binary `SkyLink v1` framing error.
    #[error("frame codec error: {0}")]
    Codec(#[from] FrameCodecError),
    /// Control-plane JSON serialization or deserialization failed.
    #[error("control JSON error: {0}")]
    Json(#[from] serde_json::Error),
    /// Underlying OS I/O error.
    #[error("transport I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Shared-memory ring slot descriptor referenced an invalid or overwritten generation.
    #[error("stale or invalid shared-memory slot {slot} (expected generation {expected})")]
    StaleShmSlot {
        /// Ring slot index.
        slot: u32,
        /// Requested generation.
        expected: u64,
    },
}
