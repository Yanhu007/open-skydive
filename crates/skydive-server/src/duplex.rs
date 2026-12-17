//! Realtime multimodal full-duplex orchestration, parallel background sandboxes, and
//! Guide Mode walkthrough export (Stage 11.6).

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use skydive_proto::{CommandBody, ExecutionMode, RectPx};
use tokio::sync::Semaphore;

/// Configuration for the realtime multimodal full-duplex lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullDuplexConfig {
    /// Target frame cadence when both screen and voice are idle (e.g. `1` fps).
    pub idle_fps: u8,
    /// Target frame cadence while user is speaking or screen has active dirty tiles (e.g. `6` fps).
    pub active_fps: u8,
    /// Maximum number of dirty-region crops packed per observation bundle.
    pub max_dirty_crops: usize,
}

impl Default for FullDuplexConfig {
    fn default() -> Self {
        Self {
            idle_fps: 1,
            active_fps: 6,
            max_dirty_crops: 4,
        }
    }
}

/// Bounding rectangle of a changed screen region derived from the `16x16` dirty-tile bitmask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyCropRegion {
    /// Pixel bounding box on the captured frame.
    pub bounds: RectPx,
    /// Number of dirty tiles covered by this crop.
    pub dirty_tile_count: u16,
}

/// Tracks variable-FPS cadence, dirty-region crop extraction, full-duplex barge-in interruptions,
/// and the `speech_end -> first_action` negative-latency metric ("Act While You Speak").
#[derive(Debug, Clone)]
pub struct FullDuplexController {
    config: FullDuplexConfig,
    voice_active: bool,
    last_speech_end_ms: Option<u64>,
    first_action_ms: Option<u64>,
    barge_in_count: u64,
}

impl FullDuplexController {
    /// Creates a new full-duplex controller.
    pub const fn new(config: FullDuplexConfig) -> Self {
        Self {
            config,
            voice_active: false,
            last_speech_end_ms: None,
            first_action_ms: None,
            barge_in_count: 0,
        }
    }

    /// Computes the recommended frame interval (ms) given current voice activity and dirty-tile count.
    pub fn next_frame_interval_ms(&self, dirty_tiles: u16) -> u64 {
        let fps = if self.voice_active || dirty_tiles > 0 {
            self.config.active_fps.max(1)
        } else {
            self.config.idle_fps.max(1)
        };
        1_000 / u64::from(fps)
    }

    /// Marks voice speech as active or idle.
    pub const fn set_voice_active(&mut self, active: bool) {
        self.voice_active = active;
    }

    /// Records a barge-in interruption, resetting per-utterance action timing.
    pub const fn record_barge_in(&mut self) {
        self.voice_active = true;
        self.last_speech_end_ms = None;
        self.first_action_ms = None;
        self.barge_in_count += 1;
    }

    /// Returns how many barge-in interruptions occurred in this session.
    pub const fn barge_in_count(&self) -> u64 {
        self.barge_in_count
    }

    /// Records the timestamp of the first action dispatched for the current utterance.
    pub const fn record_first_action(&mut self, action_ntp_ms: u64) {
        if self.first_action_ms.is_none() {
            self.first_action_ms = Some(action_ntp_ms);
        }
    }

    /// Records when the user finished speaking the current utterance.
    pub const fn record_speech_end(&mut self, speech_end_ntp_ms: u64) {
        self.voice_active = false;
        self.last_speech_end_ms = Some(speech_end_ntp_ms);
    }

    /// Computes `first_action_ms - speech_end_ms` (in milliseconds).
    ///
    /// A **negative** value proves "Act While You Speak" (execution began from a `partial: true`
    /// clause before the user stopped speaking).
    #[allow(clippy::cast_possible_wrap)]
    pub fn speech_end_to_first_action_ms(&self) -> Option<i64> {
        let speech_end = self.last_speech_end_ms?;
        let first_action = self.first_action_ms?;
        Some(first_action as i64 - speech_end as i64)
    }

    /// Extracts a merged dirty-region crop from a `16x16` dirty-tile bitmask (`256` bits).
    pub fn extract_dirty_crop(
        &self,
        dirty_grid_256bit: &[u8; 32],
        frame_width: u32,
        frame_height: u32,
    ) -> Option<DirtyCropRegion> {
        let mut min_col = 16u32;
        let mut min_row = 16u32;
        let mut max_col = 0u32;
        let mut max_row = 0u32;
        let mut count = 0u16;

        for tile in 0..256usize {
            let byte = dirty_grid_256bit[tile / 8];
            if (byte & (1 << (tile % 8))) != 0 {
                let col = u32::try_from(tile % 16).unwrap_or(0);
                let row = u32::try_from(tile / 16).unwrap_or(0);
                min_col = min_col.min(col);
                min_row = min_row.min(row);
                max_col = max_col.max(col);
                max_row = max_row.max(row);
                count += 1;
            }
        }
        if count == 0 || frame_width == 0 || frame_height == 0 {
            return None;
        }

        let tile_w = (frame_width / 16).max(1);
        let tile_h = (frame_height / 16).max(1);
        let x = min_col * tile_w;
        let y = min_row * tile_h;
        let right = ((max_col + 1) * tile_w).min(frame_width);
        let bottom = ((max_row + 1) * tile_h).min(frame_height);

        Some(DirtyCropRegion {
            bounds: RectPx {
                x: i32::try_from(x).unwrap_or(0),
                y: i32::try_from(y).unwrap_or(0),
                width: right.saturating_sub(x),
                height: bottom.saturating_sub(y),
            },
            dirty_tile_count: count,
        })
    }
}

/// Specification for a single isolated offscreen/background sandbox task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxTaskSpec {
    /// Unique task identifier.
    pub task_id: String,
    /// Goal instruction to run inside the isolated sandbox.
    pub goal: String,
    /// Execution mode (`Act`, `Guide`, or `DryRun`).
    pub mode: ExecutionMode,
}

/// Completion outcome of an isolated background sandbox task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxTaskOutcome {
    /// Matching task identifier.
    pub task_id: String,
    /// Whether the sandbox task completed cleanly.
    pub ok: bool,
    /// Summary message or error explanation.
    pub summary: String,
}

/// Bounded parallel scheduler for running offscreen/background sandbox sessions concurrently.
#[derive(Debug, Clone)]
pub struct BackgroundSandboxPool {
    max_concurrency: usize,
}

impl BackgroundSandboxPool {
    /// Creates a new background sandbox pool with at least 1 concurrent worker slot.
    pub fn new(max_concurrency: usize) -> Self {
        Self {
            max_concurrency: max_concurrency.max(1),
        }
    }

    /// Executes `tasks` concurrently up to `max_concurrency`, preserving input task ordering.
    pub async fn run_all<F, Fut>(
        &self,
        tasks: Vec<SandboxTaskSpec>,
        worker: F,
    ) -> Vec<SandboxTaskOutcome>
    where
        F: Fn(SandboxTaskSpec) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = SandboxTaskOutcome> + Send + 'static,
    {
        let sem = Arc::new(Semaphore::new(self.max_concurrency));
        let worker = Arc::new(worker);
        let mut handles = Vec::with_capacity(tasks.len());

        for task in tasks {
            let sem_clone = Arc::clone(&sem);
            let worker_clone = Arc::clone(&worker);
            handles.push(tokio::spawn(async move {
                let _permit = sem_clone.acquire_owned().await;
                worker_clone(task).await
            }));
        }

        let mut outcomes = Vec::with_capacity(handles.len());
        for h in handles {
            match h.await {
                Ok(out) => outcomes.push(out),
                Err(e) => outcomes.push(SandboxTaskOutcome {
                    task_id: "panicked".to_owned(),
                    ok: false,
                    summary: format!("sandbox task join error: {e}"),
                }),
            }
        }
        outcomes
    }
}

/// A single recorded step inside a Guide Mode interactive walkthrough.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WalkthroughStep {
    /// 1-based step number.
    pub step_index: u32,
    /// Timestamp in Unix milliseconds.
    pub timestamp_ms: u64,
    /// Short step title (e.g. from `label` command or user prompt).
    pub title: String,
    /// Detailed guidance explanation.
    pub instruction: String,
    /// Visual overlay annotations emitted during this step (`box`, `circle`, `arrow`, `platter`, `ink`).
    pub annotations: Vec<CommandBody>,
}

/// Exports a Guide Mode session into a reusable Markdown walkthrough or structured JSON manifest.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WalkthroughExporter {
    /// Title of the recorded walkthrough.
    pub title: String,
    /// Ordered steps captured during Guide Mode.
    pub steps: Vec<WalkthroughStep>,
}

impl WalkthroughExporter {
    /// Creates a new walkthrough exporter with `title`.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            steps: Vec::new(),
        }
    }

    /// Appends a new step to the walkthrough.
    pub fn push_step(
        &mut self,
        timestamp_ms: u64,
        title: impl Into<String>,
        instruction: impl Into<String>,
        annotations: Vec<CommandBody>,
    ) {
        let step_index = u32::try_from(self.steps.len() + 1).unwrap_or(u32::MAX);
        self.steps.push(WalkthroughStep {
            step_index,
            timestamp_ms,
            title: title.into(),
            instruction: instruction.into(),
            annotations,
        });
    }

    /// Renders the recorded Guide Mode session as a clean Markdown tutorial.
    pub fn to_markdown(&self) -> String {
        use std::fmt::Write;

        let mut out = String::new();
        let _ = writeln!(out, "# {}\n", self.title);
        for step in &self.steps {
            let _ = writeln!(out, "## Step {}. {}", step.step_index, step.title);
            let _ = writeln!(out, "{}\n", step.instruction);
            if !step.annotations.is_empty() {
                let _ = writeln!(out, "Visual cues:");
                for ann in &step.annotations {
                    let serialized =
                        serde_json::to_string(ann).unwrap_or_else(|_| format!("{ann:?}"));
                    let _ = writeln!(out, "- `{serialized}`");
                }
                out.push('\n');
            }
        }
        out
    }

    /// Serializes the walkthrough into pretty-printed JSON for programmatic replay.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }
}

#[cfg(test)]
mod tests {
    use skydive_proto::{Point, Rect};

    use super::*;

    #[test]
    fn full_duplex_controller_tracks_variable_fps_dirty_crop_and_negative_latency() {
        let mut ctrl = FullDuplexController::new(FullDuplexConfig::default());
        assert_eq!(ctrl.next_frame_interval_ms(0), 1_000);

        ctrl.set_voice_active(true);
        assert_eq!(ctrl.next_frame_interval_ms(0), 166);

        // Model starts acting at t=1000ms from a partial clause, user finishes speaking at t=1240ms.
        ctrl.record_first_action(1_000);
        ctrl.record_speech_end(1_240);
        assert_eq!(ctrl.speech_end_to_first_action_ms(), Some(-240));

        // Barge-in resets utterance metrics and increments counter.
        ctrl.record_barge_in();
        assert_eq!(ctrl.barge_in_count(), 1);
        assert_eq!(ctrl.speech_end_to_first_action_ms(), None);

        // Dirty-tile bitmask extraction: tile (2,3) and tile (4,5) on 1600x960 frame.
        let mut grid = [0u8; 32];
        let t1 = 3 * 16 + 2;
        let t2 = 5 * 16 + 4;
        grid[t1 / 8] |= 1 << (t1 % 8);
        grid[t2 / 8] |= 1 << (t2 % 8);
        let crop = ctrl.extract_dirty_crop(&grid, 1600, 960).unwrap();
        assert_eq!(crop.dirty_tile_count, 2);
        assert_eq!(crop.bounds.x, 200);
        assert_eq!(crop.bounds.y, 180);
        assert_eq!(crop.bounds.width, 300);
        assert_eq!(crop.bounds.height, 180);
    }

    #[tokio::test]
    async fn background_sandbox_pool_runs_isolated_tasks_in_parallel() {
        let pool = BackgroundSandboxPool::new(2);
        let tasks = vec![
            SandboxTaskSpec {
                task_id: "sb-1".to_owned(),
                goal: "Check build".to_owned(),
                mode: ExecutionMode::DryRun,
            },
            SandboxTaskSpec {
                task_id: "sb-2".to_owned(),
                goal: "Export CSV".to_owned(),
                mode: ExecutionMode::Act,
            },
        ];
        let results = pool
            .run_all(tasks, |spec| async move {
                SandboxTaskOutcome {
                    task_id: spec.task_id,
                    ok: true,
                    summary: format!("completed: {}", spec.goal),
                }
            })
            .await;
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].task_id, "sb-1");
        assert!(results[0].ok);
        assert_eq!(results[1].task_id, "sb-2");
    }

    #[test]
    fn walkthrough_exporter_renders_markdown_and_json() {
        let mut exp = WalkthroughExporter::new("Enable Dark Mode");
        exp.push_step(
            1000,
            "Open Settings",
            "Click the gear icon in the sidebar.",
            vec![
                CommandBody::Box {
                    rect: Rect::new(10.0, 20.0, 80.0, 90.0),
                    color: Some("#38BDF8".to_owned()),
                },
                CommandBody::Arrow {
                    from: Point::new(120.0, 120.0),
                    to: Point::new(50.0, 55.0),
                    color: None,
                },
            ],
        );
        let md = exp.to_markdown();
        assert!(md.contains("# Enable Dark Mode"));
        assert!(md.contains("## Step 1. Open Settings"));
        assert!(md.contains("\"kind\":\"box\""));

        let json = exp.to_json().unwrap();
        assert!(json.contains("Enable Dark Mode"));
    }
}
