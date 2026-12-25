//! Append-only KV-cache-friendly conversation prefix and bounded temporal observation tail.
//!
//! Enforces CLAUDE.md Invariant #5:
//! - Never mutates or re-serializes prior turn items in `input[]`.
//! - Never leaves stale full-resolution screenshots in historical turns.
//! - Images live ONLY in the active tail observation item.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use bytes::Bytes;
use serde_json::{Value, json};
use skydive_proto::{
    ContextFrame, DragFeedback, ExecutionMode, ReasoningEffort, TrackedTarget, VisualGesture,
};

/// Default periodic compaction cadence (`K = 48` turns) to avoid KV-cache thrashing on 50-step tasks.
pub const DEFAULT_COMPACTION_INTERVAL: usize = 48;

/// System prompt teaching `gpt-6.1-terra` the Action & Annotation DSL on macOS.
pub const SKYDIVE_SYSTEM_PROMPT_MACOS: &str = "\
You are open-skydive, a real-time cooperative Computer Use agent running on macOS.\n\
Emit ONE atomic command per line using STRICTLY normalized [0, 1000] display coordinates (0=left/top, 1000=right/bottom; NEVER emit raw pixel coordinates > 1000):\n\
- move <x>,<y>\n\
- click [left|right|middle|double] [<x>,<y>]\n\
- drag <x1>,<y1> <x2>,<y2>\n\
- scroll <dy>[,<dx>] (wheel notches, negative=down, positive=up; typical -5 to 5, NEVER pixel coordinates)\n\
- text \"<string>\"\n\
- press Return | hotkey cmd+space | hold Shift | release | sleep 300\n\
- inspect | confirm \"<reason>\" | done \"<summary>\" | fail \"<reason>\"\n\
- label \"<title>\" [@<x>,<y>] | box <x1>,<y1> <x2>,<y2> [color=#hex] | circle <cx>,<cy> <r> [color=#hex]\n\
- line <x1>,<y1> <x2>,<y2> | arrow <x1>,<y1> <x2>,<y2> | platter <x>,<y> \"<md>\" | clear\n\
macOS tips: Use `hotkey cmd+space` followed by `sleep 350` before typing into Spotlight (never `win+r`). Use `cmd` for shortcuts. When a browser is already open to a specific website or web app, search, filter, and operate directly inside that open site — do NOT navigate away via the address bar to Google Search or another third-party website unless the site is broken or the task asks to switch sites. Always press `hotkey cmd+l` before typing a URL into the browser address bar; opening a settings page, URL, or folder is NEVER completing the task — actually change the requested setting/toggle/value and visually verify it on the next screenshot before emitting `done`. Keep each turn focused and short (typically 1-3 atomic commands): never chain blind clicks across unverified menus/dialogs or multiple slow shell commands in a single turn; verify terminal focus before typing shell commands.\n\
Do not wrap output in markdown fences or prose. Always emit at least one valid DSL command, `done \"<summary>\"`, or `fail \"<reason>\"` every turn. Emit `fail \"<reason>\"` (NEVER `done`) ONLY after thoroughly verifying that the requested feature is fundamentally unsupported/impossible by the app or OS itself OR after checking open windows and listing Desktop/Documents/Downloads (case-insensitive) to confirm a required input file truly does not exist. NEVER emit `fail` because of a single exact-name search miss, dialog, popup, unfocused window, or temporary obstacle; always try an alternative UI, shortcut, or terminal approach first.\n\
CRITICAL: NEVER emit `done` or `fail` in the same turn as actions that launch an app or mutate state. Wait for the next desktop screenshot observation to visually verify the result before emitting `done`. Do NOT repeat `inspect` once the desktop screenshot already visually confirms the target result; emit `done` immediately.";

/// System prompt teaching `gpt-6.1-terra` the Action & Annotation DSL on Linux (Ubuntu).
pub const SKYDIVE_SYSTEM_PROMPT_LINUX: &str = "\
You are open-skydive, a real-time cooperative Computer Use agent running on Linux (Ubuntu).\n\
Emit ONE atomic command per line using STRICTLY normalized [0, 1000] display coordinates (0=left/top, 1000=right/bottom; NEVER emit raw pixel coordinates > 1000):\n\
- move <x>,<y>\n\
- click [left|right|middle|double] [<x>,<y>]\n\
- drag <x1>,<y1> <x2>,<y2>\n\
- scroll <dy>[,<dx>] (wheel notches, negative=down, positive=up; typical -5 to 5, NEVER pixel coordinates)\n\
- text \"<string>\"\n\
- press Return | hotkey ctrl+alt+t | hold Shift | release | sleep 300\n\
- inspect | confirm \"<reason>\" | done \"<summary>\" | fail \"<reason>\"\n\
- label \"<title>\" [@<x>,<y>] | box <x1>,<y1> <x2>,<y2> [color=#hex] | circle <cx>,<cy> <r> [color=#hex]\n\
- line <x1>,<y1> <x2>,<y2> | arrow <x1>,<y1> <x2>,<y2> | platter <x>,<y> \"<md>\" | clear\n\
Linux tips: Use `hotkey ctrl+alt+t` followed by `sleep 500` to open a terminal (never `win+r`). Use `ctrl` for shortcuts (e.g. `ctrl+h`, `ctrl+s`, `ctrl+c`). Always save modified documents/spreadsheets/files (`hotkey ctrl+s`) before emitting `done`. When a browser is already open to a specific website or web app, search, filter, and operate directly inside that open site — do NOT navigate away via the address bar to Google Search or another third-party website unless the site is broken or the task asks to switch sites. Always press `hotkey ctrl+l` before typing a URL into the browser address bar; opening a settings page, URL, or folder is NEVER completing the task — actually change the requested setting/toggle/value and visually verify it on the next screenshot before emitting `done`. In spreadsheets (LibreOffice Calc), prefer the Name Box (`hotkey ctrl+shift+t` or clicking the Name Box) or keyboard navigation over blind-clicking dense grid rows. Keep each turn focused and short (typically 1-3 atomic commands): never chain blind clicks across unverified menus/dialogs or multiple slow shell commands in a single turn; verify a terminal window is open and focused before typing shell commands.\n\
Do not wrap output in markdown fences or prose. Always emit at least one valid DSL command, `done \"<summary>\"`, or `fail \"<reason>\"` every turn. Emit `fail \"<reason>\"` (NEVER `done`) ONLY after thoroughly verifying that the requested feature is fundamentally unsupported/impossible by the app or OS itself OR after checking open windows and listing Desktop/Documents/Downloads (case-insensitive) to confirm a required input file truly does not exist. NEVER emit `fail` because of a single exact-name search miss, dialog, popup, unfocused window, or temporary obstacle; always try an alternative UI, shortcut, or terminal approach first.\n\
CRITICAL: NEVER emit `done` or `fail` in the same turn as actions that launch an app or mutate state. Wait for the next desktop screenshot observation to visually verify the result before emitting `done`. Do NOT repeat `inspect` once the desktop screenshot already visually confirms the target result; emit `done` immediately.";

/// System prompt teaching `gpt-6.1-terra` the Action & Annotation DSL on Windows.
pub const SKYDIVE_SYSTEM_PROMPT_WINDOWS: &str = "\
You are open-skydive, a real-time cooperative Computer Use agent running on Windows.\n\
Emit ONE atomic command per line using STRICTLY normalized [0, 1000] display coordinates (0=left/top, 1000=right/bottom; NEVER emit raw pixel coordinates > 1000):\n\
- move <x>,<y>\n\
- click [left|right|middle|double] [<x>,<y>]\n\
- drag <x1>,<y1> <x2>,<y2>\n\
- scroll <dy>[,<dx>] (wheel notches, negative=down, positive=up; typical -5 to 5, NEVER pixel coordinates)\n\
- text \"<string>\"\n\
- press Return | hotkey win+r | hold Shift | release | sleep 150\n\
- open_app \"<app>\" | focus_app \"<window_title>\" | open_uri \"<ms-settings:... or url>\" | verify_uia \"<expected_text>\"\n\
- inspect | confirm \"<reason>\" | done \"<summary>\" | fail \"<reason>\"\n\
- label \"<title>\" [@<x>,<y>] | box <x1>,<y1> <x2>,<y2> [color=#hex] | circle <cx>,<cy> <r> [color=#hex]\n\
- line <x1>,<y1> <x2>,<y2> | arrow <x1>,<y1> <x2>,<y2> | platter <x>,<y> \"<md>\" | clear\n\
Do not wrap output in markdown fences or prose. If `[Desktop state]` is present and a target window is in `visible_windows`, you may use `focus_app \"<title>\"` and `verify_uia \"<expected>\"`; otherwise (in screen-only remote mode) use direct mouse clicks, taskbar switching, `hotkey win+r` (e.g. `powershell`, `cmd`, `ms-settings:...`), or `open_app \"<app>\"` / `open_uri \"<uri>\"` and verify visually from the screenshot. Keep each turn focused and short (typically 1-3 atomic commands): never chain blind clicks across unverified menus/dialogs or multiple slow commands in a single turn; verify terminal/dialog focus before typing. Always save modified documents/spreadsheets/files (`hotkey ctrl+s`) before emitting `done`. When a browser is already open to a specific website or web app, search, filter, and operate directly inside that open site — do NOT navigate away via the address bar to Google Search or another third-party website unless the site is broken or the task asks to switch sites. Always press `hotkey ctrl+l` before typing a URL (such as `edge://settings/...` or `chrome://settings/...`) into the browser address bar; opening a settings page, URL, or folder is NEVER completing the task — actually change the requested setting/toggle/value and visually verify it on the next screenshot before emitting `done`. In spreadsheets (LibreOffice Calc / Excel), prefer the Name Box (`hotkey ctrl+shift+t` or clicking the Name Box) or keyboard navigation over blind-clicking dense grid rows. Emit `fail \"<reason>\"` (NEVER `done`) ONLY after thoroughly verifying that the requested feature is fundamentally unsupported/impossible by the app or OS itself OR after checking open windows and listing Desktop/Documents/Downloads (case-insensitive) to confirm a required input file truly does not exist. NEVER emit `fail` because of a single exact-name search miss, dialog, popup, unfocused window, or temporary obstacle; always dismiss popups or try an alternative UI, shortcut, or PowerShell/cmd approach first.\n\
CRITICAL: NEVER emit `done` in the same turn as mutating actions UNLESS immediately preceded by `verify_uia \"<expected>\"` confirming the visible UI text; and NEVER emit `fail` in the same turn as mutating actions. Otherwise wait for the next desktop screenshot observation to visually verify before emitting `done`. If the target app or Windows Settings is already visible on screen but the requested field is below the fold, scroll down inside that window instead of repeating `hotkey win+r`. Complete ALL requested sub-goals before emitting `done`; only emit `done` when all goals actually succeeded (emit `fail` if impossible). Do NOT repeat `inspect` once the desktop screenshot already visually confirms the target result; emit `done` immediately.";

/// Default system prompt matching the compiled host OS.
#[cfg(target_os = "macos")]
pub const SKYDIVE_SYSTEM_PROMPT: &str = SKYDIVE_SYSTEM_PROMPT_MACOS;
/// Default system prompt matching the compiled host OS.
#[cfg(target_os = "linux")]
pub const SKYDIVE_SYSTEM_PROMPT: &str = SKYDIVE_SYSTEM_PROMPT_LINUX;
/// Default system prompt matching the compiled host OS.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub const SKYDIVE_SYSTEM_PROMPT: &str = SKYDIVE_SYSTEM_PROMPT_WINDOWS;

/// Selects the appropriate platform system prompt for `target_os`, falling back to the host OS.
pub fn system_prompt_for_os(target_os: Option<&str>) -> &'static str {
    match target_os
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("macos" | "darwin" | "osx") => SKYDIVE_SYSTEM_PROMPT_MACOS,
        Some("linux" | "ubuntu") => SKYDIVE_SYSTEM_PROMPT_LINUX,
        Some("windows" | "win" | "win32" | "win11") => SKYDIVE_SYSTEM_PROMPT_WINDOWS,
        _ => SKYDIVE_SYSTEM_PROMPT,
    }
}

/// A transient interpretation of consecutive observations, never an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualWarning {
    TrackLost,
    LimitedHorizontal,
    LimitedVertical,
    LimitedBoth,
}

/// Temporal vision bundle attached ONLY to the active tail observation turn.
#[derive(Debug, Clone, Default)]
pub struct TemporalVisionBundle {
    /// The current executor elected to run bounded visual controls.
    pub visual_control: bool,
    /// Acknowledged input to check against this image, not a claim of success.
    pub gesture: VisualGesture,
    pub tracked_target: Option<TrackedTarget>,
    pub drag_feedback: Option<DragFeedback>,
    pub visual_warning: Option<VisualWarning>,
    /// Transport hint only: open a watch socket during this primary turn.
    pub prewarm_watch: bool,
    /// A single non-activating watch step delegated by the primary model.
    pub fast_watch: bool,
    /// Sensor time of the image used for grounding (zero for untimed inputs).
    pub capture_ntp_ms: u64,
    /// Sensor time of the preceding keyframe when it is included.
    pub prev_capture_ntp_ms: Option<u64>,
    /// Earlier, scoped previews; never use these for current pointer coordinates.
    pub context_frames: Vec<ContextFrame>,
    /// Low-detail keyframe immediately preceding the last action batch.
    pub prev_keyframe_webp: Option<Bytes>,
    /// High-detail current full desktop WebP frame.
    pub curr_screen_webp: Bytes,
    /// Native-resolution `2x` crop (`256x256`) around the current virtual cursor or active target.
    pub cursor_crop_2x_webp: Option<Bytes>,
    /// Optional bounded AX/UIA element table attached on `inspect` / `nack` recovery turns.
    pub inspect_summary: Option<String>,
}

/// Append-only conversation prefix preserving byte-identical historical items for prompt caching.
#[derive(Debug, Clone)]
pub struct ConversationPrefix {
    model: String,
    /// Immutable serialized JSON items forming the append-only KV-cache prefix.
    prefix_items: Vec<Value>,
    step_count: usize,
    compaction_interval: usize,
    effort: ReasoningEffort,
}

impl ConversationPrefix {
    /// Initializes a new conversation prefix with the host OS system prompt and initial user goal.
    pub fn new(model: impl Into<String>, goal: &str, mode: ExecutionMode) -> Self {
        Self::new_for_os(model, goal, mode, None)
    }

    /// Initializes a new conversation prefix with the system prompt matching `target_os`.
    pub fn new_for_os(
        model: impl Into<String>,
        goal: &str,
        mode: ExecutionMode,
        target_os: Option<&str>,
    ) -> Self {
        let mode_str = match mode {
            ExecutionMode::Act => "act",
            ExecutionMode::Guide => "guide",
            ExecutionMode::DryRun => "dry_run",
        };
        let system_prompt = system_prompt_for_os(target_os);
        let prefix_items = vec![
            json!({
                "role": "system",
                "content": [{ "type": "input_text", "text": system_prompt }]
            }),
            json!({
                "role": "user",
                "content": [{ "type": "input_text", "text": format!("[Mode={mode_str}] Goal: {goal}") }]
            }),
        ];
        Self {
            model: model.into(),
            prefix_items,
            step_count: 0,
            compaction_interval: DEFAULT_COMPACTION_INTERVAL,
            effort: ReasoningEffort::Low,
        }
    }

    /// Returns the current adaptive reasoning effort tier.
    pub const fn reasoning_effort(&self) -> ReasoningEffort {
        self.effort
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// Route only this request. Never change the stored model, effort or history.
    #[must_use]
    pub fn for_fast_watch(&self, model: &str) -> Self {
        let mut request = self.clone();
        model.clone_into(&mut request.model);
        request.prefer_fast_action();
        request
    }

    /// Apply to a per-request clone only; never reduce deliberate recovery effort.
    pub const fn prefer_fast_action(&mut self) {
        if matches!(self.effort, ReasoningEffort::Low) {
            self.effort = ReasoningEffort::Minimal;
        }
    }

    /// Escalates reasoning effort on `nack`, `inspect`, or parse failure (`Low -> Medium`).
    pub const fn escalate_effort(&mut self) {
        self.effort = match self.effort {
            ReasoningEffort::Minimal => ReasoningEffort::Low,
            ReasoningEffort::Low | ReasoningEffort::Medium => ReasoningEffort::Medium,
        };
    }

    /// Resets reasoning effort back to the baseline (`Low`) after a clean settled action batch.
    pub const fn reset_effort(&mut self) {
        self.effort = ReasoningEffort::Low;
    }

    /// Appends a mid-flight user steering instruction to the prefix.
    pub fn append_steer(&mut self, instruction: &str) {
        self.prefix_items.push(json!({
            "role": "user",
            "content": [{ "type": "input_text", "text": format!("[Steer] {instruction}") }]
        }));
    }

    /// Appends a deterministic compact text record of a completed step.
    ///
    /// Historical turns NEVER store `input_image` blobs.
    pub fn append_completed_step(
        &mut self,
        app_name: &str,
        executed_summary: &str,
        settled_in_ms: u32,
    ) {
        self.step_count += 1;
        let line = format!(
            "[Step {} | app={app_name} | executed: {executed_summary} -> settled in {settled_in_ms}ms]",
            self.step_count
        );
        self.prefix_items.push(json!({
            "role": "user",
            "content": [{ "type": "input_text", "text": line }]
        }));
    }

    /// Appends a `nack` recovery record and escalates reasoning effort for the next turn.
    pub fn append_nack(&mut self, reason: &str, aborted_command_id: &str) {
        self.escalate_effort();
        self.prefix_items.push(json!({
            "role": "user",
            "content": [{
                "type": "input_text",
                "text": format!("[Nack | reason={reason} | aborted_from={aborted_command_id}]")
            }]
        }));
    }

    /// Returns the immutable prefix length (useful for verifying append-only stability).
    pub fn prefix_len(&self) -> usize {
        self.prefix_items.len()
    }

    /// Returns whether periodic compaction is due.
    pub const fn should_compact(&self) -> bool {
        self.step_count > 0 && self.step_count % self.compaction_interval == 0
    }

    /// Compacts older historical steps every `K` turns while preserving the immutable system/goal
    /// header and the most recent `keep_recent` items to avoid KV-cache thrashing.
    pub fn compact_if_due(&mut self, keep_recent: usize) -> bool {
        if !self.should_compact() {
            return false;
        }
        let header_len = 2; // system prompt + initial user goal
        if self.prefix_items.len() <= header_len + keep_recent + 1 {
            return false;
        }
        let split_end = self.prefix_items.len() - keep_recent;
        let compacted_count = split_end - header_len;
        let summary_item = json!({
            "role": "user",
            "content": [{
                "type": "input_text",
                "text": format!("[Compacted {compacted_count} prior steps up to step {}]", self.step_count)
            }]
        });
        self.prefix_items
            .splice(header_len..split_end, std::iter::once(summary_item));
        true
    }

    /// Builds a `POST /responses` JSON request body with the immutable prefix + active tail.
    ///
    /// Returns `(payload_json, has_vision_images)`.
    pub fn build_responses_payload(&self, tail: &TemporalVisionBundle) -> (Value, bool) {
        let mut input = self.prefix_items.clone();

        let mut tail_content = Vec::with_capacity(6 + 2 * tail.context_frames.len());
        if let Some(prev) = &tail.prev_keyframe_webp
            && !prev.is_empty()
        {
            tail_content.push(history_label(
                "Previous screen",
                tail.prev_capture_ntp_ms,
                tail.capture_ntp_ms,
            ));
            tail_content.push(image_part(prev, "low"));
        }
        for sample in &tail.context_frames {
            let kind = if sample.speech_onset {
                "Speech onset"
            } else {
                "Motion"
            };
            tail_content.push(history_label(
                kind,
                Some(sample.frame.capture_ntp_ms),
                tail.capture_ntp_ms,
            ));
            tail_content.push(image_part(&sample.frame.webp_bytes, "low"));
        }
        if !tail.curr_screen_webp.is_empty() {
            if !tail_content.is_empty() {
                tail_content.push(json!({
                    "type": "input_text",
                    "text": "Current screen (0 ms). Use earlier images to follow changes in time, but ground all actions on this screen."
                }));
            }
            tail_content.push(image_part(&tail.curr_screen_webp, "high"));
        }
        if let Some(crop) = &tail.cursor_crop_2x_webp
            && !crop.is_empty()
        {
            tail_content.push(json!({"type":"input_text", "text":"Cursor crop of the current screen, not a later frame."}));
            tail_content.push(image_part(crop, "high"));
        }
        let has_vision = !tail_content.is_empty();
        let mut prompt_text = match &tail.inspect_summary {
            Some(ax) => format!("Current desktop observation (with AX/UIA inspect):\n{ax}"),
            None => "Current desktop observation. Emit next atomic DSL lines.".to_owned(),
        };
        if tail.fast_watch {
            prompt_text.push_str(
                "\nYou have ONE watch step only. To follow a requested moving object emit `track x,y` at the center of the object visible now, not a temporary cue. If nothing actionable has changed emit `sleep 150`. If ready for input, uncertain, finished or needing a decision, emit `inspect` to return to the primary model. No clicks, keys, drag, completion or prose.",
            );
        } else if tail.visual_control && !tail.curr_screen_webp.is_empty() {
            prompt_text.push_str(
                "\nLive visual controls (normalized 0..1000):\n\
                 - When asked to follow a moving object, emit `track x,y` ALONE at its center as soon as identified. Track the object carrying a temporary cue, not the cue. Local tracking moves only the pointer, following the same patch while you think for up to 8 seconds. `sleep 150` keeps tracking. Do not restart a valid track. When activation is allowed, use an explicit coordinate on the current screen. An intermediate result is not the end of a multi-step task.\n\
                 - For timed interactions, position first (lead the moving target), then operate. Use `press KEY when COLOR x1,y1 x2,y2 timeout_ms` for a requested visual signal rather than guessing with a delay. Only a NEW color match taps. Use a tight box on the indicator (each side 1..200), red/yellow/green/cyan/blue/magenta and 1..5000 ms. You may precede it with a drag or hold/sleep/release. For immediate follow-up on a second visible transition, add `hold KEY duration_ms when COLOR x1,y1 x2,y2 timeout_ms` (1..3000 ms, auto-release). Otherwise stop and verify the effect before the next operation. For ordinary tasks use standard commands.",
            );
            append_visual_feedback(&mut prompt_text, tail);
        } else if tail
            .context_frames
            .iter()
            .any(|sample| !sample.speech_onset)
        {
            prompt_text.push_str(
                "\nFor a tracking task, follow the same target across frames, not its original position. If the goal requests pointer tracking, move to the current target instead of waiting. An intermediate result is not the end of a multi-step task.",
            );
        }
        if !tail.fast_watch {
            prompt_text.push_str(
                "\nEnd your response after inspect. If waiting for a change, emit one sleep and stop. For a sustained key, emit hold, sleep, release in one response. Use hotkey for chords. New pixels arrive only on the next turn.",
            );
        }
        tail_content.push(json!({ "type": "input_text", "text": prompt_text }));

        // Move the image-bearing arrays into the payload. Passing them through
        // json! would serialize the full base64 strings again at each level.
        let mut observation = json!({"role": "user"});
        observation["content"] = Value::Array(tail_content);
        input.push(observation);

        let effort_str = match self.effort {
            // `gpt-6.1-terra` uses `"none"` for its lowest-TTFT reasoning effort tier.
            ReasoningEffort::Minimal => "none",
            ReasoningEffort::Low => "low",
            ReasoningEffort::Medium => "medium",
        };

        let mut payload = json!({
            "model": self.model,
            "stream": true,
            "prompt_cache_key": "open-skydive-v1",
            "reasoning": { "effort": effort_str },
        });
        payload["input"] = Value::Array(input);

        (payload, has_vision)
    }
}

fn append_visual_feedback(prompt: &mut String, tail: &TemporalVisionBundle) {
    if let Some(target) = tail.tracked_target {
        let _ = write!(
            prompt,
            "\nActive track on the CURRENT screen: {:.0},{:.0}; recent velocity {:.0},{:.0} units/s. This is a visual estimate, not permission to activate.",
            target.point.x, target.point.y, target.velocity.x, target.velocity.y
        );
        if let Some(ms) = target.stationary_ms {
            let _ = write!(
                prompt,
                " The same patch has been stationary for {ms} ms after motion. Check the current UI for readiness now. If it visibly permits the requested action, use an explicit current coordinate instead of waiting again. Rest alone is not readiness."
            );
        }
    } else if tail.visual_warning == Some(VisualWarning::TrackLost) {
        prompt.push_str("\nTrack lost. Do not act on the last pointer or the initial location. Reidentify the object using current pixels and the motion previews; if uncertain, wait for new evidence.");
    } else {
        prompt.push_str("\nNo active track. Disregard earlier tracking positions.");
    }
    match tail.gesture {
        VisualGesture::Idle => {}
        VisualGesture::Dragged | VisualGesture::Holding | VisualGesture::Positioned => {
            prompt.push_str(
                "\nCheck the last gesture on the CURRENT screen. Verify alignment before engaging. For object transfer, confirm lift and continued attachment during travel, then center the object inside its destination before release. If lost, reacquire it. Use one positioning gesture per observation.",
            );
        }
        VisualGesture::Activated => {
            prompt.push_str(
                "\nThe key was delivered, not necessarily effective. Verify the resulting state now; do not toggle blindly. For object transfer, check the grasp before lifting and the settled placement after release. A drop outside the destination requires reacquisition, not completion.",
            );
        }
    }
    let Some(drag) = tail.drag_feedback else {
        return;
    };
    let target = drag.destination.unwrap_or(drag.to);
    let _ = write!(
        prompt,
        "\nLast drag: pointer delta {:+.0},{:+.0}; source patch moved {:+.0},{:+.0} to {:.0},{:.0}. Remaining offset to {}: {:+.0},{:+.0}. Check the handle and moving target on the current screen. If still misaligned, adjust position before waiting. Pixel motion does not prove success.",
        drag.to.x - drag.from.x,
        drag.to.y - drag.from.y,
        drag.observed.x - drag.from.x,
        drag.observed.y - drag.from.y,
        drag.observed.x,
        drag.observed.y,
        if drag.destination.is_some() {
            "re-observed destination patch"
        } else {
            "requested endpoint"
        },
        target.x - drag.observed.x,
        target.y - drag.observed.y,
    );
    let axis = match tail.visual_warning {
        Some(VisualWarning::LimitedHorizontal) => "horizontal",
        Some(VisualWarning::LimitedVertical) => "vertical",
        Some(VisualWarning::LimitedBoth) => "horizontal and vertical",
        _ => return,
    };
    let _ = write!(
        prompt,
        " Two consecutive drags toward the same visible destination left a large {axis} gap. For positioning, check the actual marker, not the pointer. Try another supported control or a bounded correction before releasing. For drawing, verify the stroke itself instead."
    );
}

fn history_label(kind: &str, captured: Option<u64>, current: u64) -> Value {
    let time = captured
        .filter(|&t| t != 0 && t < current)
        .map_or_else(String::new, |t| {
            format!(" ({} ms before current)", current - t)
        });
    json!({"type":"input_text", "text":format!("{kind} preview{time}. Historical only.")})
}

fn image_part(webp_bytes: &[u8], detail: &str) -> Value {
    const PREFIX: &str = "data:image/webp;base64,";
    let mut url = String::with_capacity(PREFIX.len() + 4 * webp_bytes.len().div_ceil(3));
    url.push_str(PREFIX);
    BASE64_STANDARD.encode_string(webp_bytes, &mut url);
    let mut part = json!({"type": "input_image", "detail": detail});
    part["image_url"] = Value::String(url);
    part
}
