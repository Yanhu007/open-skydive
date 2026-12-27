//! Shared primitive value types used across the `open-skydive` wire protocol.

use serde::{Deserialize, Serialize};

/// A 2D coordinate point in the active coordinate space (normalized `[0, 1000]` by default).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// Horizontal coordinate.
    pub x: f32,
    /// Vertical coordinate.
    pub y: f32,
}

impl Point {
    /// Creates a new 2D point.
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// An axis-aligned rectangle defined by two opposite corners.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    /// Top-left X coordinate.
    pub x1: f32,
    /// Top-left Y coordinate.
    pub y1: f32,
    /// Bottom-right X coordinate.
    pub x2: f32,
    /// Bottom-right Y coordinate.
    pub y2: f32,
}

impl Rect {
    /// Creates a new rectangle.
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }
}

/// Coordinate space used by model-emitted commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordMode {
    /// Canonical normalized `[0.0, 1000.0] x [0.0, 1000.0]` space scoped to `display_id`.
    #[default]
    Normalized1000,
    /// Logical display pixel space.
    LogicalPx,
}

/// Mouse button variants supported by `click` commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    /// Primary (left) button single click.
    #[default]
    Left,
    /// Secondary (right) button click.
    Right,
    /// Middle button click.
    Middle,
    /// Primary button double click.
    Double,
}

/// Execution mode for a user or host instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Execute pointer and keyboard actions directly on the desktop.
    #[default]
    Act,
    /// Teach and highlight via screen overlays without taking input control.
    Guide,
    /// Full capture, planning, and virtual-cursor/overlay preview without injecting any OS input.
    DryRun,
}

/// Decoupled virtual cursor animation speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorSpeed {
    /// Slow, easy-to-follow motion for teaching and demonstration.
    Deliberate,
    /// Default smooth interactive speed.
    #[default]
    Balanced,
    /// Near-instantaneous workflow execution.
    Fast,
}

/// Deployment topology reported by `skydive-server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerMode {
    /// Embedded local sidecar communicating over UDS/NamedPipe + shared memory.
    Sidecar,
    /// Standalone remote server communicating over HTTP/2 WebSocket binary mux.
    Remote,
}

/// Adaptive reasoning effort tier for `gpt-6.1-terra` `/responses` turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    /// Lowest-TTFT tier for routine visual navigation (90%+ of turns).
    #[default]
    Minimal,
    /// Escalated tier after a `nack` or minor ambiguity.
    Low,
    /// Deep recovery tier after repeated failures or complex `inspect` trees.
    Medium,
    /// Opt-in deliberation for planning or independent review.
    High,
}

/// Drawing tool style for freehand `ink` strokes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InkTool {
    /// Crisp tapered pen stroke.
    #[default]
    Pen,
    /// Wide translucent highlighter stroke.
    Highlighter,
    /// Bold solid marker stroke.
    Marker,
}

/// Validates a `#RRGGBB` or `#RRGGBBAA` hex color string.
pub fn is_valid_hex_color(value: &str) -> bool {
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    (hex.len() == 6 || hex.len() == 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}
