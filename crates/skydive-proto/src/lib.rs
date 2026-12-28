//! Zero-IO wire types: streaming single-line action DSL, `SkyLink v1` binary framing,
//! control event schemas, and bidirectional Host RPC contracts.

pub mod ax_compactor;
pub mod dsl;
pub mod events;
pub mod frame;
pub mod host_rpc;
pub mod types;

pub use ax_compactor::{
    AxDiffTracker, AxTreeDiff, MAX_COMPACT_AX_NODES, compact_accessibility_nodes, format_ax_diff,
    is_electron_or_chromium_app,
};

pub use dsl::{
    CommandBody, CueColor, DslLineStream, DslParseError, VisualBatch, VisualCue, VisualGesture,
    format_dsl_line, parse_dsl_line,
};
pub use events::{
    ApprovalScope, ClientEvent, CommandExecutionResult, CommandTiming, CommandUpdate,
    CommandUpdateOp, DragFeedback, InspectScope, InteractiveNode, MAX_MEMORY_ATTACHMENT_BYTES,
    MemoryHistoryEntry, ModelCall, NackReason, OutcomeSignal, PassiveWaitTiming,
    PassiveWaitTrigger, RectPx, RepeatTarget, SafetyOutcome, SafetyTier, ServerEvent,
    SessionCapabilities, StageTimings, TRACK_REST_MS, TrackedTarget,
};
pub use frame::{
    AudioOpusPayload, ContextFrame, CursorCropPayload, ENVELOPE_HEADER_LEN, Envelope,
    FrameCodecError, FrameFlags, FrameType, MAX_CONTEXT_FRAMES, MAX_CONTROL_JSON_LEN,
    MAX_PAYLOAD_LEN, MAX_TRACK_AGE_MS, MOTION_HORIZON_MS, SKYLINK_MAGIC, SKYLINK_VERSION,
    ScreenFramePayload, SharedMemoryDescriptorPayload,
};
pub use host_rpc::{
    HostAuthLease, HostRpcNotification, HostRpcRequest, HostRpcResponse, HostSettingsSchema,
    SettingControlDescriptor, SettingControlKind, UpgradeOutcome, default_host_settings_schema,
};
pub use types::{
    CoordMode, CursorSpeed, ExecutionMode, InkTool, MouseButton, Point, ReasoningEffort, Rect,
    ServerMode, is_valid_hex_color,
};
