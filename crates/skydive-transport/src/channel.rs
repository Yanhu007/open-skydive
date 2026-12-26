//! In-process Sidecar transport, shared-memory ring buffer abstraction, and `RealtimeTransport`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use skydive_proto::{
    ClientEvent, ContextFrame, CursorCropPayload, MAX_CONTEXT_FRAMES, ScreenFramePayload,
    ServerEvent, SharedMemoryDescriptorPayload,
};
use tokio::sync::{mpsc, watch};

use crate::error::TransportError;
use crate::latest_slot::LatestFrameSlot;

/// Default bounded capacity for ordered lossless control-plane event channels.
pub const DEFAULT_CONTROL_CAPACITY: usize = 256;

/// Replaced as one value under backpressure: a preview never outruns its grounding frame.
#[derive(Debug)]
pub struct ScreenObservation {
    pub current: ScreenFramePayload,
    pub context: Vec<ContextFrame>,
}

/// Client-side handle for the `SkyLink v1` realtime transport.
///
/// Control events are delivered in-order and losslessly, while screen frames and
/// cursor crops use newest-frame replacement to keep capture-to-model latency minimal.
#[derive(Debug)]
pub struct ClientTransport {
    control_tx: mpsc::Sender<ClientEvent>,
    control_rx: mpsc::Receiver<ServerEvent>,
    cancelled_through: watch::Receiver<u64>,
    screen_slot: LatestFrameSlot<ScreenObservation>,
    crop_slot: LatestFrameSlot<CursorCropPayload>,
}

/// Server-side handle paired with a [`ClientTransport`].
#[derive(Debug)]
pub struct ServerTransport {
    control_tx: mpsc::Sender<ServerEvent>,
    control_rx: mpsc::Receiver<ClientEvent>,
    cancelled_through: watch::Sender<u64>,
    screen_slot: LatestFrameSlot<ScreenObservation>,
    crop_slot: LatestFrameSlot<CursorCropPayload>,
}

/// Creates a paired local in-memory `(ClientTransport, ServerTransport)` for Sidecar mode.
pub fn in_memory_pair(control_capacity: usize) -> (ClientTransport, ServerTransport) {
    let cap = control_capacity.max(1);
    let (c2s_tx, c2s_rx) = mpsc::channel(cap);
    let (s2c_tx, s2c_rx) = mpsc::channel(cap);
    let (cancel_tx, cancel_rx) = watch::channel(0);
    let screen_slot = LatestFrameSlot::new();
    let crop_slot = LatestFrameSlot::new();

    let client = ClientTransport {
        control_tx: c2s_tx,
        control_rx: s2c_rx,
        cancelled_through: cancel_rx,
        screen_slot: screen_slot.clone(),
        crop_slot: crop_slot.clone(),
    };
    let server = ServerTransport {
        control_tx: s2c_tx,
        control_rx: c2s_rx,
        cancelled_through: cancel_tx,
        screen_slot,
        crop_slot,
    };
    (client, server)
}

impl ClientTransport {
    /// Returns a cloneable sender for dispatching ordered lossless `ClientEvent`s concurrently
    /// while another task polls `recv_event`.
    pub fn control_sender(&self) -> mpsc::Sender<ClientEvent> {
        self.control_tx.clone()
    }

    /// Sends an ordered, lossless `ClientEvent` to the server.
    pub async fn send_event(&self, event: ClientEvent) -> Result<(), TransportError> {
        self.control_tx
            .send(event)
            .await
            .map_err(|_| TransportError::Closed)
    }

    /// Receives the next `ServerEvent` from the server.
    pub async fn recv_event(&mut self) -> Option<ServerEvent> {
        self.control_rx.recv().await
    }

    /// The cancellation watermark, even when its ordered notification is still queued.
    pub fn cancelled_through(&self) -> u64 {
        *self.cancelled_through.borrow()
    }

    /// Observe control-to-fence timing without taking ownership of the event receiver.
    pub fn cancellation_watch(&self) -> watch::Receiver<u64> {
        self.cancelled_through.clone()
    }

    /// Wake a pending action or settlement wait on batch retirement or peer disconnect.
    pub async fn batch_cancelled(&self, batch_seq: u64) {
        let mut watermark = self.cancelled_through.clone();
        let _ = watermark.wait_for(|&last| last >= batch_seq).await;
    }

    /// Drains any leftover server events queued from a previously completed goal before starting a new one.
    pub fn drain_stale_events(&mut self) {
        while self.control_rx.try_recv().is_ok() {}
    }

    /// Publishes a new screen frame, replacing any stale unconsumed frame.
    pub fn push_screen_frame(&self, frame: ScreenFramePayload) -> bool {
        self.push_observation(frame, Vec::new())
    }

    pub fn push_observation(
        &self,
        current: ScreenFramePayload,
        mut context: Vec<ContextFrame>,
    ) -> bool {
        context.retain(|sample| {
            let frame = &sample.frame;
            frame.display_id == current.display_id
                && frame.frame_generation == current.frame_generation
                && frame.capture_ntp_ms < current.capture_ntp_ms
                && !frame.webp_bytes.is_empty()
                && frame.width <= 320
                && frame.height <= 320
        });
        context.sort_by_key(|sample| sample.frame.capture_ntp_ms);
        context.dedup_by_key(|sample| sample.frame.capture_ntp_ms);
        context.truncate(MAX_CONTEXT_FRAMES);
        self.screen_slot
            .push(ScreenObservation { current, context })
    }

    /// Publishes a new 2x cursor crop frame, replacing any stale unconsumed crop.
    pub fn push_cursor_crop(&self, crop: CursorCropPayload) -> bool {
        self.crop_slot.push(crop)
    }

    /// Returns total number of stale screen frames dropped due to backpressure.
    pub fn dropped_screen_frames(&self) -> u64 {
        self.screen_slot.dropped_count()
    }
}

impl Drop for ClientTransport {
    fn drop(&mut self) {
        self.screen_slot.close();
        self.crop_slot.close();
    }
}

impl ServerTransport {
    /// Publish the cutoff before an ordered acknowledgement can block on a full queue.
    pub fn retire_through(&self, batch_seq: u64) {
        self.cancelled_through.send_if_modified(|last| {
            if batch_seq <= *last {
                return false;
            }
            *last = batch_seq;
            true
        });
    }

    /// Sends an ordered, lossless `ServerEvent` to the client.
    pub async fn send_event(&self, event: ServerEvent) -> Result<(), TransportError> {
        // The remote client bridge uses this path when cancellation crosses the wire.
        if let Some(batch_seq) = event.cancelled_batch() {
            self.retire_through(batch_seq);
        } else if matches!(event, ServerEvent::SessionClosed { .. }) {
            self.retire_through(u64::MAX);
        }
        self.control_tx
            .send(event)
            .await
            .map_err(|_| TransportError::Closed)
    }

    /// Receives the next `ClientEvent` from the client.
    pub async fn recv_event(&mut self) -> Option<ClientEvent> {
        tokio::select! {
            biased;
            () = self.control_tx.closed() => None,
            event = self.control_rx.recv() => event,
        }
    }

    /// Returns a cloned handle to the newest-frame screen slot for concurrent `select!` loops.
    pub fn screen_slot(&self) -> LatestFrameSlot<ScreenObservation> {
        self.screen_slot.clone()
    }

    pub fn try_take_observation(&self) -> Option<ScreenObservation> {
        self.screen_slot.try_take()
    }

    /// Takes the latest screen frame without waiting, if available.
    pub fn try_take_screen_frame(&self) -> Option<ScreenFramePayload> {
        self.try_take_observation().map(|obs| obs.current)
    }

    /// Waits for the latest screen frame.
    pub async fn recv_screen_frame(&self) -> Option<ScreenFramePayload> {
        self.screen_slot.recv().await.map(|obs| obs.current)
    }

    /// Takes the latest 2x cursor crop without waiting, if available.
    pub fn try_take_cursor_crop(&self) -> Option<CursorCropPayload> {
        self.crop_slot.try_take()
    }

    /// Waits for the latest 2x cursor crop.
    pub async fn recv_cursor_crop(&self) -> Option<CursorCropPayload> {
        self.crop_slot.recv().await
    }
}

/// Fixed-slot generation-checked ring buffer backing `SharedMemoryDescriptor` transfers.
#[derive(Debug, Clone)]
pub struct SharedFrameRing {
    slots: Arc<Vec<Mutex<RingSlot>>>,
    next_generation: Arc<AtomicU64>,
}

#[derive(Debug, Default)]
struct RingSlot {
    generation: u64,
    data: Bytes,
}

impl SharedFrameRing {
    /// Creates a ring buffer with `slot_count` pre-allocated slots (minimum 2).
    pub fn new(slot_count: usize) -> Self {
        let count = slot_count.max(2);
        let slots = (0..count)
            .map(|_| Mutex::new(RingSlot::default()))
            .collect();
        Self {
            slots: Arc::new(slots),
            next_generation: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Writes `payload` into the next ring slot and returns its wire descriptor.
    pub fn write(&self, payload: Bytes) -> SharedMemoryDescriptorPayload {
        let generation = self.next_generation.fetch_add(1, Ordering::AcqRel);
        let slot_idx = usize::try_from(generation).unwrap_or(0) % self.slots.len();
        let byte_len = u32::try_from(payload.len()).unwrap_or(u32::MAX);
        {
            let mut guard = self.slots[slot_idx]
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.generation = generation;
            guard.data = payload;
        }
        SharedMemoryDescriptorPayload {
            slot_generation: generation,
            ring_slot_index: u32::try_from(slot_idx).unwrap_or(0),
            byte_len,
        }
    }

    /// Reads the slot referenced by `desc`, verifying that it has not been overwritten.
    pub fn read(&self, desc: SharedMemoryDescriptorPayload) -> Result<Bytes, TransportError> {
        let slot_idx = desc.ring_slot_index as usize;
        let Some(slot_mutex) = self.slots.get(slot_idx) else {
            return Err(TransportError::StaleShmSlot {
                slot: desc.ring_slot_index,
                expected: desc.slot_generation,
            });
        };
        let guard = slot_mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.generation != desc.slot_generation {
            return Err(TransportError::StaleShmSlot {
                slot: desc.ring_slot_index,
                expected: desc.slot_generation,
            });
        }
        Ok(guard.data.clone())
    }
}
