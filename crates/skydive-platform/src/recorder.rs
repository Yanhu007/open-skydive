//! Pure-Rust dev/test session recorder that captures desktop frames at configurable FPS,
//! burns in the live virtual cursor and click highlights for post-run visual verification,
//! and writes timestamped WebP frames + `manifest.json` + a self-contained HTML5 `replay.html`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use skydive_proto::Point;

use crate::capture::{current_unix_ms, downscale_rgba_if_needed, encode_rgba_to_webp};
use crate::traits::{PlatformError, ScreenCaptureProvider};

/// Default directory for dev/test recordings (already ignored by `.gitignore`).
pub const DEFAULT_RECORDINGS_DIR: &str = ".skydive-local/recordings";

/// Metadata for a single recorded frame in `manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedFrameMeta {
    /// Zero-based frame index.
    pub index: usize,
    /// Relative filename inside the recording directory (e.g. `frame-0001.webp`).
    pub file: String,
    /// Offset from recording start in milliseconds.
    pub elapsed_ms: u64,
    /// Virtual cursor normalized position `[0, 1000]` at capture time, if active.
    pub cursor_norm: Option<(f32, f32)>,
    /// Most recent sanitized action label/DSL shown on the HUD.
    pub last_action: String,
}

#[derive(Debug, Default, Clone)]
struct OverlayBurnInState {
    cursor_norm: Option<(f32, f32)>,
    recent_clicks: Vec<(f32, f32, Instant)>,
    last_action: String,
}

/// Thread-safe handle allowing `ClientExecutor` / `skydive-desktop` to feed virtual cursor
/// positions, click rings, and action captions into an active [`SessionRecorder`].
#[derive(Debug, Clone, Default)]
pub struct RecorderOverlayHandle {
    state: Arc<Mutex<OverlayBurnInState>>,
}

impl RecorderOverlayHandle {
    /// Updates the virtual cursor normalized `[0, 1000]` position for subsequent recorded frames.
    pub fn set_cursor(&self, pt: Point) {
        if let Ok(mut g) = self.state.lock() {
            g.cursor_norm = Some((pt.x, pt.y));
        }
    }

    /// Records a click ring highlight at normalized `[0, 1000]` `pt`.
    pub fn record_click(&self, pt: Point) {
        if let Ok(mut g) = self.state.lock() {
            g.cursor_norm = Some((pt.x, pt.y));
            g.recent_clicks.push((pt.x, pt.y, Instant::now()));
            if g.recent_clicks.len() > 8 {
                g.recent_clicks.remove(0);
            }
        }
    }

    /// Updates the current sanitized action caption.
    pub fn set_action(&self, label: impl Into<String>) {
        if let Ok(mut g) = self.state.lock() {
            g.last_action = label.into();
        }
    }
}

/// Active background dev/test session recorder.
///
/// Automatically finalizes `manifest.json` and `replay.html` when [`SessionRecorder::finish`]
/// is called (or on `Drop`).
pub struct SessionRecorder {
    dir: PathBuf,
    overlay: RecorderOverlayHandle,
    stop_flag: Arc<AtomicBool>,
    frames: Arc<Mutex<Vec<RecordedFrameMeta>>>,
    worker: Option<JoinHandle<()>>,
    fps: u32,
}

impl std::fmt::Debug for SessionRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRecorder")
            .field("dir", &self.dir)
            .field("fps", &self.fps)
            .finish_non_exhaustive()
    }
}

impl SessionRecorder {
    /// Starts recording `display_id` from `capture` into `.skydive-local/recordings/session-<ts>-<id>/`.
    pub fn start_default(
        session_id: &str,
        capture: Arc<dyn ScreenCaptureProvider>,
        display_id: u16,
        fps: u32,
    ) -> Result<Self, PlatformError> {
        let base = std::env::var("SKYDIVE_RECORDINGS_DIR")
            .map_or_else(|_| PathBuf::from(DEFAULT_RECORDINGS_DIR), PathBuf::from);
        let dir = base.join(format!("session-{}-{session_id}", current_unix_ms()));
        Self::start_in_dir(dir, capture, display_id, fps)
    }

    /// Starts recording into an explicit directory `dir`.
    pub fn start_in_dir(
        dir: PathBuf,
        capture: Arc<dyn ScreenCaptureProvider>,
        display_id: u16,
        fps: u32,
    ) -> Result<Self, PlatformError> {
        fs::create_dir_all(&dir)
            .map_err(|e| PlatformError::Capture(format!("failed to create recording dir: {e}")))?;

        let fps = fps.clamp(1, 15);
        let interval = Duration::from_millis(1_000 / u64::from(fps));
        let overlay = RecorderOverlayHandle::default();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let frames = Arc::new(Mutex::new(Vec::new()));

        let dir_bg = dir.clone();
        let overlay_bg = overlay.clone();
        let stop_bg = Arc::clone(&stop_flag);
        let frames_bg = Arc::clone(&frames);

        let worker = thread::Builder::new()
            .name("skydive-session-recorder".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let mut idx = 0usize;
                while !stop_bg.load(Ordering::Acquire) {
                    let tick = Instant::now();
                    if let Ok(raw) = capture.capture_display(display_id) {
                        let (w, h, mut scaled) =
                            downscale_rgba_if_needed(raw.width, raw.height, &raw.rgba, 1280);
                        let snap = overlay_bg
                            .state
                            .lock()
                            .map(|g| g.clone())
                            .unwrap_or_default();

                        // Burn in recent click rings (within last 1.5s) and cyan virtual cursor.
                        let now = Instant::now();
                        for &(cx, cy, ts) in &snap.recent_clicks {
                            if now.saturating_duration_since(ts) <= Duration::from_millis(1_500) {
                                burn_ring(&mut scaled, w, h, cx, cy, 18, [34, 211, 238, 255]);
                            }
                        }
                        if let Some((cx, cy)) = snap.cursor_norm {
                            burn_dot(&mut scaled, w, h, cx, cy, 8, [34, 211, 238, 255]);
                            burn_ring(&mut scaled, w, h, cx, cy, 10, [15, 23, 42, 255]);
                        }

                        if let Ok(webp) = encode_rgba_to_webp(w, h, &scaled) {
                            idx += 1;
                            let filename = format!("frame-{idx:04}.webp");
                            if fs::write(dir_bg.join(&filename), &webp).is_ok()
                                && let Ok(mut list) = frames_bg.lock()
                            {
                                list.push(RecordedFrameMeta {
                                    index: idx,
                                    file: filename,
                                    elapsed_ms: u64::try_from(started.elapsed().as_millis())
                                        .unwrap_or(u64::MAX),
                                    cursor_norm: snap.cursor_norm,
                                    last_action: snap.last_action,
                                });
                            }
                        }
                    }
                    if let Some(rem) = interval.checked_sub(tick.elapsed()) {
                        thread::sleep(rem);
                    }
                }
            })
            .map_err(|e| PlatformError::Capture(format!("failed to spawn recorder thread: {e}")))?;

        Ok(Self {
            dir,
            overlay,
            stop_flag,
            frames,
            worker: Some(worker),
            fps,
        })
    }

    /// Returns a cloneable handle for feeding virtual cursor/click burn-in updates.
    pub fn overlay_handle(&self) -> RecorderOverlayHandle {
        self.overlay.clone()
    }

    /// Returns the recording output directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Stops recording, writes `manifest.json` and `replay.html`, and returns the `replay.html` path.
    pub fn finish(mut self) -> PathBuf {
        self.stop_and_flush()
    }

    fn stop_and_flush(&mut self) -> PathBuf {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }

        let list = self.frames.lock().map(|g| g.clone()).unwrap_or_default();
        let manifest_json = serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_owned());
        let _ = fs::write(self.dir.join("manifest.json"), &manifest_json);

        let replay_path = self.dir.join("replay.html");
        let html = build_replay_html(&manifest_json, self.fps);
        let _ = fs::write(&replay_path, html);
        replay_path
    }
}

impl Drop for SessionRecorder {
    fn drop(&mut self) {
        if self.worker.is_some() {
            let _ = self.stop_and_flush();
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn burn_dot(rgba: &mut [u8], w: u32, h: u32, nx: f32, ny: f32, radius: i32, color: [u8; 4]) {
    let cx = ((nx.clamp(0.0, 1000.0) / 1000.0) * (w.saturating_sub(1)) as f32).round() as i32;
    let cy = ((ny.clamp(0.0, 1000.0) / 1000.0) * (h.saturating_sub(1)) as f32).round() as i32;
    let r2 = radius * radius;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy <= r2 {
                put_pixel(rgba, w, h, cx + dx, cy + dy, color);
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn burn_ring(rgba: &mut [u8], w: u32, h: u32, nx: f32, ny: f32, radius: i32, color: [u8; 4]) {
    let cx = ((nx.clamp(0.0, 1000.0) / 1000.0) * (w.saturating_sub(1)) as f32).round() as i32;
    let cy = ((ny.clamp(0.0, 1000.0) / 1000.0) * (h.saturating_sub(1)) as f32).round() as i32;
    let r_outer = radius * radius;
    let r_inner = (radius - 3).max(0) * (radius - 3).max(0);
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let d2 = dx * dx + dy * dy;
            if d2 <= r_outer && d2 >= r_inner {
                put_pixel(rgba, w, h, cx + dx, cy + dy, color);
            }
        }
    }
}

#[allow(clippy::cast_sign_loss)]
fn put_pixel(rgba: &mut [u8], w: u32, h: u32, x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || (x as u32) >= w || (y as u32) >= h {
        return;
    }
    let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
    if idx + 4 <= rgba.len() {
        rgba[idx..idx + 4].copy_from_slice(&color);
    }
}

fn build_replay_html(manifest_json: &str, fps: u32) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>open-skydive Session Replay</title>
<style>
  body {{ margin: 0; background: #0f172a; color: #f8fafc; font-family: -apple-system, BlinkMacSystemFont, Segoe UI, sans-serif; display: flex; flex-direction: column; align-items: center; padding: 16px; gap: 12px; }}
  img {{ max-width: 96vw; max-height: 78vh; border: 1px solid #334155; border-radius: 8px; background: #000; }}
  .bar {{ display: flex; align-items: center; gap: 10px; width: min(960px, 96vw); }}
  input[type=range] {{ flex: 1; }}
  button {{ padding: 6px 12px; border-radius: 6px; border: 1px solid #475569; background: #1e293b; color: #f8fafc; cursor: pointer; }}
  .meta {{ font-size: 13px; color: #38bdf8; }}
</style>
</head>
<body>
  <div class="meta" id="meta">Loading replay...</div>
  <img id="frame" alt="Recorded frame" />
  <div class="bar">
    <button id="toggle">Pause</button>
    <input id="scrub" type="range" min="0" value="0" />
    <span id="counter">0 / 0</span>
  </div>
<script>
const FRAMES = {manifest_json};
const FPS = {fps};
const img = document.getElementById("frame");
const scrub = document.getElementById("scrub");
const counter = document.getElementById("counter");
const meta = document.getElementById("meta");
const toggle = document.getElementById("toggle");
let idx = 0, playing = true;
scrub.max = Math.max(0, FRAMES.length - 1);
function show(i) {{
  if (!FRAMES.length) return;
  idx = Math.max(0, Math.min(FRAMES.length - 1, i));
  const f = FRAMES[idx];
  img.src = f.file;
  scrub.value = idx;
  counter.textContent = `${{idx + 1}} / ${{FRAMES.length}} (${{f.elapsed_ms}}ms)`;
  meta.textContent = `Action: ${{f.last_action || "(idle)"}} | Cursor: ${{f.cursor_norm ? f.cursor_norm.map(v => v.toFixed(0)).join(",") : "none"}}`;
}}
scrub.addEventListener("input", () => {{ playing = false; toggle.textContent = "Play"; show(Number(scrub.value)); }});
toggle.addEventListener("click", () => {{ playing = !playing; toggle.textContent = playing ? "Pause" : "Play"; }});
setInterval(() => {{ if (playing && FRAMES.length) show((idx + 1) % FRAMES.length); }}, Math.max(50, Math.floor(1000 / FPS)));
show(0);
</script>
</body>
</html>"#
    )
}
