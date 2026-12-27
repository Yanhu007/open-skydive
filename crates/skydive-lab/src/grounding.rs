//! L1 Offline UI Grounding evaluator compatible with `ScreenSpot-Pro` and `OSWorld-G` datasets.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use skydive_copilot::{
    ConversationPrefix, CopilotResponsesClient, DEFAULT_COPILOT_MODEL, StreamedTurnItem,
    TemporalVisionBundle,
};
use skydive_proto::{CommandBody, ExecutionMode, Point};
use tokio::sync::mpsc;

/// One sample in a `ScreenSpot-Pro` / `OSWorld-G` JSON dataset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroundingSample {
    /// Optional sample identifier.
    #[serde(default)]
    pub id: String,
    /// Relative image filename under the images directory.
    pub img_filename: String,
    /// Natural-language target control instruction.
    pub instruction: String,
    /// Ground-truth bounding box `[x1, y1, x2, y2]` in either `[0, 1]` normalized or raw pixels.
    pub bbox: [f32; 4],
    /// Optional original image dimensions `[width, height]` (required when `bbox` is in pixels).
    #[serde(default)]
    pub img_size: Option<[u32; 2]>,
    /// Application domain (e.g. `vscode`, `excel`, `photoshop`, `os`).
    #[serde(default = "default_unknown")]
    pub application: String,
    /// UI control type (`text` or `icon`).
    #[serde(default = "default_unknown")]
    pub ui_type: String,
}

fn default_unknown() -> String {
    "unknown".to_owned()
}

/// Outcome of evaluating a single [`GroundingSample`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroundingSampleOutcome {
    /// Sample ID or filename.
    pub id: String,
    /// Application bucket.
    pub application: String,
    /// UI control type bucket.
    pub ui_type: String,
    /// Natural-language instruction for error analysis.
    #[serde(default)]
    pub instruction: String,
    /// Canonical `[0, 1000]` ground-truth bbox `[x1, y1, x2, y2]`.
    #[serde(default)]
    pub gt_bbox_1000: [f32; 4],
    /// Predicted point in `[0, 1000]` normalized space (if parsed).
    pub predicted: Option<(f32, f32)>,
    /// Whether the predicted point landed inside the ground-truth bounding box.
    pub hit: bool,
    /// Whether the model emitted an out-of-bounds coordinate (`< 0` or `> 1000`).
    pub out_of_bounds: bool,
    /// Whether no coordinate command could be parsed from the model response.
    pub parse_failure: bool,
    /// Model TTFT in milliseconds (0 for offline runs).
    pub ttft_ms: u64,
}

/// Per-bucket accuracy summary.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BucketStats {
    /// Total samples in bucket.
    pub total: usize,
    /// Hit samples in bucket.
    pub hits: usize,
}

impl BucketStats {
    /// Returns accuracy in `[0.0, 100.0]`.
    #[allow(clippy::cast_precision_loss)]
    pub fn accuracy_pct(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.hits as f64 / self.total as f64) * 100.0
        }
    }
}

/// Aggregated L1 grounding evaluation report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroundingReport {
    /// Total evaluated samples.
    pub total: usize,
    /// Samples where predicted point landed inside ground-truth bbox.
    pub hits: usize,
    /// Overall Acc@1 percentage (`0.0..=100.0`).
    pub acc_at_1_pct: f64,
    /// Count of samples with out-of-bounds (`<0` or `>1000`) predicted coordinates.
    pub oob_count: usize,
    /// Count of samples where no click/move coordinate was parsed.
    pub parse_failures: usize,
    /// Median TTFT in milliseconds across samples with timing.
    pub median_ttft_ms: u64,
    /// Accuracy breakdown by application.
    pub by_application: BTreeMap<String, BucketStats>,
    /// Accuracy breakdown by UI control type (`text` / `icon`).
    pub by_ui_type: BTreeMap<String, BucketStats>,
    /// Detailed list of missed samples for root-cause error analysis.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub misses: Vec<GroundingSampleOutcome>,
}

/// Loads a `ScreenSpot-Pro` / `OSWorld-G` JSON array from `path`.
pub fn load_grounding_dataset(path: &Path) -> Result<Vec<GroundingSample>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("failed to read dataset: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid grounding dataset JSON: {e}"))
}

/// Converts a sample's `bbox` into canonical `[0.0, 1000.0]` normalized `[x1, y1, x2, y2]`.
#[allow(clippy::cast_precision_loss)]
pub fn normalize_bbox_to_1000(sample: &GroundingSample) -> [f32; 4] {
    let [x1, y1, x2, y2] = sample.bbox;
    let is_unit_norm = x1 <= 1.0 && y1 <= 1.0 && x2 <= 1.0 && y2 <= 1.0 && x1 >= 0.0 && y1 >= 0.0;
    if is_unit_norm {
        return [x1 * 1000.0, y1 * 1000.0, x2 * 1000.0, y2 * 1000.0];
    }
    if let Some([w, h]) = sample.img_size
        && w > 0
        && h > 0
    {
        return [
            (x1 / w as f32) * 1000.0,
            (y1 / h as f32) * 1000.0,
            (x2 / w as f32) * 1000.0,
            (y2 / h as f32) * 1000.0,
        ];
    }
    // Already in [0, 1000] space.
    [x1, y1, x2, y2]
}

/// Evaluates a single predicted [`Point`] (or `None` on parse failure) against `sample`.
pub fn score_grounding_prediction(
    sample: &GroundingSample,
    predicted: Option<Point>,
    ttft_ms: u64,
) -> GroundingSampleOutcome {
    let id = if sample.id.is_empty() {
        sample.img_filename.clone()
    } else {
        sample.id.clone()
    };
    let gt_bbox_1000 = normalize_bbox_to_1000(sample);
    let Some(pt) = predicted else {
        return GroundingSampleOutcome {
            id,
            application: sample.application.clone(),
            ui_type: sample.ui_type.clone(),
            instruction: sample.instruction.clone(),
            gt_bbox_1000,
            predicted: None,
            hit: false,
            out_of_bounds: false,
            parse_failure: true,
            ttft_ms,
        };
    };

    let oob = pt.x < 0.0 || pt.x > 1000.0 || pt.y < 0.0 || pt.y > 1000.0;
    let [x1, y1, x2, y2] = gt_bbox_1000;
    let min_x = x1.min(x2);
    let max_x = x1.max(x2);
    let min_y = y1.min(y2);
    let max_y = y1.max(y2);
    let hit = !oob && pt.x >= min_x && pt.x <= max_x && pt.y >= min_y && pt.y <= max_y;

    GroundingSampleOutcome {
        id,
        application: sample.application.clone(),
        ui_type: sample.ui_type.clone(),
        instruction: sample.instruction.clone(),
        gt_bbox_1000,
        predicted: Some((pt.x, pt.y)),
        hit,
        out_of_bounds: oob,
        parse_failure: false,
        ttft_ms,
    }
}

/// Aggregates per-sample outcomes into a [`GroundingReport`].
#[allow(clippy::cast_precision_loss)]
pub fn aggregate_grounding_report(outcomes: &[GroundingSampleOutcome]) -> GroundingReport {
    let total = outcomes.len();
    let mut hits = 0usize;
    let mut oob_count = 0usize;
    let mut parse_failures = 0usize;
    let mut ttfts: Vec<u64> = Vec::new();
    let mut by_application: BTreeMap<String, BucketStats> = BTreeMap::new();
    let mut by_ui_type: BTreeMap<String, BucketStats> = BTreeMap::new();
    let mut misses: Vec<GroundingSampleOutcome> = Vec::new();

    for o in outcomes {
        if o.hit {
            hits += 1;
        } else {
            misses.push(o.clone());
        }
        if o.out_of_bounds {
            oob_count += 1;
        }
        if o.parse_failure {
            parse_failures += 1;
        }
        if o.ttft_ms > 0 {
            ttfts.push(o.ttft_ms);
        }
        let app_entry = by_application.entry(o.application.clone()).or_default();
        app_entry.total += 1;
        if o.hit {
            app_entry.hits += 1;
        }
        let ui_entry = by_ui_type.entry(o.ui_type.clone()).or_default();
        ui_entry.total += 1;
        if o.hit {
            ui_entry.hits += 1;
        }
    }

    ttfts.sort_unstable();
    let median_ttft_ms = if ttfts.is_empty() {
        0
    } else {
        ttfts[ttfts.len() / 2]
    };
    let acc_at_1_pct = if total == 0 {
        0.0
    } else {
        (hits as f64 / total as f64) * 100.0
    };

    GroundingReport {
        total,
        hits,
        acc_at_1_pct,
        oob_count,
        parse_failures,
        median_ttft_ms,
        by_application,
        by_ui_type,
        misses,
    }
}

/// Runs a live grounding evaluation over `samples` against GitHub Copilot `gpt-6.1-terra`.
pub async fn evaluate_grounding_live(
    client: Arc<CopilotResponsesClient>,
    samples: &[GroundingSample],
    images_dir: &Path,
    limit: Option<usize>,
) -> GroundingReport {
    let count = limit.map_or(samples.len(), |l| l.min(samples.len()));
    let mut outcomes = Vec::with_capacity(count);

    for sample in &samples[..count] {
        let img_path = images_dir.join(&sample.img_filename);
        let Ok(raw_bytes) = fs::read(&img_path) else {
            outcomes.push(score_grounding_prediction(sample, None, 0));
            continue;
        };
        let webp =
            convert_image_bytes_to_webp(&raw_bytes).unwrap_or_else(|| Bytes::from(raw_bytes));

        let prompt = format!(
            "Locate and click the UI element matching: {}. Emit only a single `click left <x>,<y>` line.",
            sample.instruction
        );
        let prefix = ConversationPrefix::new(DEFAULT_COPILOT_MODEL, &prompt, ExecutionMode::Act);
        let bundle = TemporalVisionBundle {
            prev_keyframe_webp: None,
            curr_screen_webp: webp,
            cursor_crop_2x_webp: None,
            inspect_summary: None,
        };

        let (tx, mut rx) = mpsc::channel(16);
        let c = Arc::clone(&client);
        let handle = tokio::spawn(async move { c.stream_turn(&prefix, &bundle, tx).await });

        let mut pred_pt: Option<Point> = None;
        let mut ttft_ms = 0u64;
        while let Some(item) = rx.recv().await {
            match item {
                StreamedTurnItem::Command(cmd) => {
                    if pred_pt.is_none() {
                        pred_pt = extract_command_point(&cmd);
                    }
                }
                StreamedTurnItem::Completed { ttft_ms: t, .. } => {
                    ttft_ms = t;
                }
                StreamedTurnItem::ParseError(_) | StreamedTurnItem::Progress(_) => {}
            }
        }
        let _ = handle.await;
        outcomes.push(score_grounding_prediction(sample, pred_pt, ttft_ms));
    }

    aggregate_grounding_report(&outcomes)
}

/// Built-in deterministic smoke dataset validating both unit-normalized and pixel `bbox` formats.
pub fn builtin_grounding_smoke_samples() -> Vec<(GroundingSample, Option<Point>)> {
    vec![
        (
            GroundingSample {
                id: "ss-pro-vscode-1".to_owned(),
                img_filename: "vscode.png".to_owned(),
                instruction: "Click the Extensions icon in the Activity Bar".to_owned(),
                bbox: [0.0, 0.25, 0.04, 0.31],
                img_size: Some([1920, 1080]),
                application: "vscode".to_owned(),
                ui_type: "icon".to_owned(),
            },
            Some(Point::new(20.0, 280.0)),
        ),
        (
            GroundingSample {
                id: "ss-pro-excel-1".to_owned(),
                img_filename: "excel.png".to_owned(),
                instruction: "Click Insert Chart".to_owned(),
                bbox: [960.0, 108.0, 1152.0, 162.0],
                img_size: Some([1920, 1080]),
                application: "excel".to_owned(),
                ui_type: "text".to_owned(),
            },
            Some(Point::new(550.0, 125.0)),
        ),
        (
            GroundingSample {
                id: "osworld-g-oob-check".to_owned(),
                img_filename: "desktop.png".to_owned(),
                instruction: "Click Calculator on taskbar".to_owned(),
                bbox: [0.70, 0.95, 0.76, 1.0],
                img_size: Some([1512, 949]),
                application: "os".to_owned(),
                ui_type: "icon".to_owned(),
            },
            Some(Point::new(735.0, 975.0)),
        ),
    ]
}

fn extract_command_point(cmd: &CommandBody) -> Option<Point> {
    match cmd {
        CommandBody::Click { point: Some(p), .. } | CommandBody::Move { point: p } => Some(*p),
        CommandBody::Drag { from, .. } => Some(*from),
        _ => None,
    }
}

fn convert_image_bytes_to_webp(raw: &[u8]) -> Option<Bytes> {
    if raw.len() >= 12 && &raw[..4] == b"RIFF" && &raw[8..12] == b"WEBP" {
        return Some(Bytes::copy_from_slice(raw));
    }
    let dyn_img = image::load_from_memory(raw).ok()?;
    let rgba = dyn_img.to_rgba8();
    skydive_platform::encode_rgba_to_webp(rgba.width(), rgba.height(), rgba.as_raw()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grounding_evaluator_scores_unit_pixel_and_oob_predictions() {
        let smoke = builtin_grounding_smoke_samples();
        let outcomes: Vec<GroundingSampleOutcome> = smoke
            .iter()
            .map(|(s, p)| score_grounding_prediction(s, *p, 220))
            .collect();
        let report = aggregate_grounding_report(&outcomes);
        assert_eq!(report.total, 3);
        assert_eq!(report.hits, 3);
        assert_eq!(report.oob_count, 0);
        assert_eq!(report.median_ttft_ms, 220);

        // Out-of-bounds raw pixel coordinate must be flagged and counted as a miss.
        let oob = score_grounding_prediction(&smoke[2].0, Some(Point::new(1062.0, 881.0)), 180);
        assert!(!oob.hit);
        assert!(oob.out_of_bounds);
    }
}
