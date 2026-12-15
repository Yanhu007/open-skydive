//! Standard MCP tool definitions and schemas (`computer_task`, `computer_steer`,
//! `computer_annotate`, `computer_clear_annotations`, `computer_inspect`).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use skydive_proto::{CursorSpeed, ExecutionMode};

/// Descriptor returned in MCP `tools/list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDescriptor {
    /// Tool identifier.
    pub name: &'static str,
    /// Human-readable description.
    pub description: &'static str,
    /// JSON Schema for tool arguments.
    pub input_schema: Value,
}

/// Typed arguments for `computer_task`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerTaskArgs {
    /// Natural-language desktop goal.
    pub goal: String,
    /// Execution mode (`act` or `guide`).
    #[serde(default)]
    pub mode: ExecutionMode,
    /// Decoupled virtual cursor speed.
    #[serde(default)]
    pub speed: CursorSpeed,
    /// Optional target application hint.
    #[serde(default)]
    pub target_app: Option<String>,
    /// Maximum interactive turns (default 30).
    #[serde(default = "default_max_steps")]
    pub max_steps: u32,
}

const fn default_max_steps() -> u32 {
    30
}

/// Typed arguments for `computer_steer`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerSteerArgs {
    /// Active task identifier.
    pub task_id: String,
    /// Mid-flight steering refinement.
    pub instruction: String,
}

/// Typed arguments for `computer_annotate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerAnnotateArgs {
    /// Overlay drawing primitives (`circle`, `box`, `arrow`, `line`, `platter`, `label`).
    pub drawings: Vec<Value>,
}

/// Typed arguments for `computer_inspect`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComputerInspectArgs {
    /// Include an unoccluded WebP screenshot from the persistent ring buffer.
    #[serde(default = "default_true")]
    pub include_screenshot: bool,
    /// Include a bounded AX/UIA interactive element list.
    #[serde(default = "default_true")]
    pub include_ax_tree: bool,
}

const fn default_true() -> bool {
    true
}

/// Returns the canonical list of 5 `open-skydive` MCP tools.
pub fn tool_catalog() -> Vec<McpToolDescriptor> {
    vec![
        McpToolDescriptor {
            name: "computer_task",
            description: "Run a high-speed real-time Computer Use task via open-skydive without flooding host context.",
            input_schema: json!({
                "type": "object",
                "required": ["goal"],
                "properties": {
                    "goal": { "type": "string" },
                    "mode": { "type": "string", "enum": ["act", "guide"], "default": "act" },
                    "speed": { "type": "string", "enum": ["deliberate", "balanced", "fast"], "default": "balanced" },
                    "target_app": { "type": "string" },
                    "max_steps": { "type": "integer", "minimum": 1, "maximum": 200, "default": 30 }
                }
            }),
        },
        McpToolDescriptor {
            name: "computer_steer",
            description: "Inject a mid-flight steering refinement into an active open-skydive task (<10ms preemption).",
            input_schema: json!({
                "type": "object",
                "required": ["task_id", "instruction"],
                "properties": {
                    "task_id": { "type": "string" },
                    "instruction": { "type": "string" }
                }
            }),
        },
        McpToolDescriptor {
            name: "computer_annotate",
            description: "Draw click-through teaching overlays (boxes, circles, arrows, platters) on the live screen without taking mouse control.",
            input_schema: json!({
                "type": "object",
                "required": ["drawings"],
                "properties": {
                    "drawings": { "type": "array", "items": { "type": "object" } }
                }
            }),
        },
        McpToolDescriptor {
            name: "computer_clear_annotations",
            description: "Clear all active screen annotations and callouts.",
            input_schema: json!({
                "type": "object",
                "properties": {}
            }),
        },
        McpToolDescriptor {
            name: "computer_inspect",
            description: "Return an instant zero-cold-start unoccluded screenshot and/or concise AX/UIA interactive element list.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "include_screenshot": { "type": "boolean", "default": true },
                    "include_ax_tree": { "type": "boolean", "default": true }
                }
            }),
        },
    ]
}
