//! Persistent 30 fps zero-cold-start screen capture ring buffer.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::capture::CapturedRgbaFrame;
use crate::traits::{PlatformError, ScreenCaptureProvider};

struct DirectRead<'a>(&'a AtomicUsize);

impl Drop for DirectRead<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Background 30 fps capture ring serving instant (`0–4 ms`) latest frames without cold-start delay.
pub struct PersistentCaptureRing {
    source: Arc<dyn ScreenCaptureProvider>,
    display_id: u16,
    latest: Arc<RwLock<Option<CapturedRgbaFrame>>>,
    frames_captured: Arc<AtomicU64>,
    direct_reads: Arc<AtomicUsize>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for PersistentCaptureRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistentCaptureRing")
            .field("display_id", &self.display_id)
            .field(
                "frames_captured",
                &self.frames_captured.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl PersistentCaptureRing {
    /// Starts a dedicated background capture thread sampling `provider` at `target_fps` (default 30).
    pub fn start(
        provider: Arc<dyn ScreenCaptureProvider>,
        display_id: u16,
        target_fps: u32,
    ) -> Result<Self, PlatformError> {
        let interval = Duration::from_millis((1_000 / u64::from(target_fps.max(1))).max(1));
        let latest = Arc::new(RwLock::new(None));
        let frames_captured = Arc::new(AtomicU64::new(0));
        let direct_reads = Arc::new(AtomicUsize::new(0));
        let stop_flag = Arc::new(AtomicBool::new(false));

        // Prime the ring synchronously so the very first caller observes zero cold start.
        if let Ok(initial) = provider.capture_display(display_id)
            && let Ok(mut guard) = latest.write()
        {
            *guard = Some(initial);
            frames_captured.fetch_add(1, Ordering::Relaxed);
        }

        let latest_bg = Arc::clone(&latest);
        let source = Arc::clone(&provider);
        let counter_bg = Arc::clone(&frames_captured);
        let direct_bg = Arc::clone(&direct_reads);
        let stop_bg = Arc::clone(&stop_flag);

        let worker = thread::Builder::new()
            .name(format!("skydive-capture-ring-{display_id}"))
            .spawn(move || {
                while !stop_bg.load(Ordering::Acquire) {
                    let tick = Instant::now();
                    // A slow serial provider can exceed the tick and immediately
                    // reacquire its lock ahead of every waiting fresh pull.
                    if direct_bg.load(Ordering::Acquire) == 0
                        && let Ok(frame) = provider.capture_display(display_id)
                    {
                        if let Ok(mut guard) = latest_bg.write() {
                            *guard = Some(frame);
                        }
                        counter_bg.fetch_add(1, Ordering::Relaxed);
                    }
                    let elapsed = tick.elapsed();
                    if let Some(remaining) = interval.checked_sub(elapsed) {
                        thread::sleep(remaining);
                    }
                }
            })
            .map_err(|e| PlatformError::Capture(format!("failed to spawn capture ring: {e}")))?;

        Ok(Self {
            source,
            display_id,
            latest,
            frames_captured,
            direct_reads,
            stop_flag,
            worker: Some(worker),
        })
    }

    fn begin_direct_read(&self) -> DirectRead<'_> {
        self.direct_reads.fetch_add(1, Ordering::AcqRel);
        DirectRead(&self.direct_reads)
    }

    /// Returns the most recent captured frame in `< 0.5 ms`.
    pub fn latest_frame(&self) -> Option<CapturedRgbaFrame> {
        self.latest.read().ok().and_then(|g| g.clone())
    }

    /// Total frames captured by the background ring since startup.
    pub fn frames_captured(&self) -> u64 {
        self.frames_captured.load(Ordering::Relaxed)
    }
}

impl ScreenCaptureProvider for PersistentCaptureRing {
    fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        if display_id != self.display_id {
            let _priority = self.begin_direct_read();
            return self.source.capture_display(display_id);
        }
        self.latest_frame()
            .ok_or_else(|| PlatformError::Capture("capture ring has no frame yet".to_owned()))
    }

    fn capture_fresh(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        let _priority = self.begin_direct_read();
        self.source.capture_fresh(display_id)
    }
}

impl Drop for PersistentCaptureRing {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
