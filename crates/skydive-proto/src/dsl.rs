//! Line-streamed Action & Screen Annotation DSL parser, formatter, and incremental SSE stream.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::types::{InkTool, MouseButton, Point, Rect, is_valid_hex_color};

/// Maximum permitted duration for a `sleep` command in milliseconds.
pub const MAX_SLEEP_MS: u32 = 5_000;
/// A cue-triggered hold includes its own release, within the normal hold watchdog.
pub const MAX_CUE_HOLD_MS: u32 = 3_000;

/// A chromatic cue in a small, normalized region of the current display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CueColor {
    Red,
    Yellow,
    Green,
    Cyan,
    Blue,
    Magenta,
}

impl CueColor {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Cyan => "cyan",
            Self::Blue => "blue",
            Self::Magenta => "magenta",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VisualCue {
    pub color: CueColor,
    pub region: Rect,
    pub timeout_ms: u32,
}

impl VisualCue {
    pub fn valid(self) -> bool {
        let Rect { x1, y1, x2, y2 } = self.region;
        (1..=MAX_SLEEP_MS).contains(&self.timeout_ms)
            && x1 >= 0.0
            && y1 >= 0.0
            && x2 <= 1000.0
            && y2 <= 1000.0
            && (1.0..=200.0).contains(&(x2 - x1))
            && (1.0..=200.0).contains(&(y2 - y1))
    }
}

/// The input to verify on the next observation, not a claim of success.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VisualGesture {
    #[default]
    Idle,
    Dragged,
    Holding,
    Positioned,
    Activated,
}

/// Local batch state shared by the producer and executor, not a wire command.
#[derive(Debug, Clone, Copy, Default)]
pub struct VisualBatch {
    pub gesture: VisualGesture,
    pub last_drag: Option<(Point, Point)>,
}

impl VisualBatch {
    pub fn needs_observation(&self, next: &CommandBody) -> bool {
        use VisualGesture::{Dragged, Holding, Idle, Positioned};

        match next {
            CommandBody::Drag { from, to } if self.gesture == Dragged => {
                // Disjoint bounds only qualify the second path for a local
                // pixel check. Touching paths may depend on the first result.
                let separated = |a: f32, b: f32, c: f32, d: f32| {
                    a.max(b) + 8.0 < c.min(d) || c.max(d) + 8.0 < a.min(b)
                };
                !self.last_drag.is_some_and(|(a, b)| {
                    separated(a.x, b.x, from.x, to.x) || separated(a.y, b.y, from.y, to.y)
                })
            }
            CommandBody::Drag { .. } => !matches!(self.gesture, Idle | Holding),
            CommandBody::Hold { .. } => !matches!(self.gesture, Idle | Dragged),
            CommandBody::Press { .. }
            | CommandBody::Hotkey { .. }
            | CommandBody::Click { .. }
            | CommandBody::ClickElement { .. } => {
                matches!(self.gesture, Dragged | Holding | Positioned)
            }
            _ => false,
        }
    }

    pub fn record(&mut self, command: &CommandBody) {
        use VisualGesture::{Activated, Dragged, Holding, Idle, Positioned};

        if command.mutates_desktop() && !matches!(command, CommandBody::Hold { .. }) {
            self.last_drag = match command {
                CommandBody::Drag { from, to } => Some((*from, *to)),
                _ => None,
            };
        }
        self.gesture = match (self.gesture, command) {
            (Idle, CommandBody::Drag { .. }) => Dragged,
            (Idle, CommandBody::Hold { .. }) => Holding,
            (Holding, CommandBody::Release)
            | (
                _,
                CommandBody::Drag { .. }
                | CommandBody::Hold { .. }
                | CommandBody::KeyOnCue {
                    hold_ms: Some(_), ..
                },
            ) => Positioned,
            (_, CommandBody::KeyOnCue { .. } | CommandBody::Press { .. }) => Activated,
            _ => self.gesture,
        };
    }
}

impl CommandBody {
    pub const fn requires_visual_control(&self) -> bool {
        matches!(self, Self::Track { .. } | Self::KeyOnCue { .. })
    }

    /// Commands that need fresh desktop evidence, not just presentation feedback.
    pub const fn mutates_desktop(&self) -> bool {
        matches!(
            self,
            Self::Click { .. }
                | Self::ClickElement { .. }
                | Self::Drag { .. }
                | Self::Scroll { .. }
                | Self::Text { .. }
                | Self::TextElement { .. }
                | Self::FocusElement { .. }
                | Self::Press { .. }
                | Self::KeyOnCue { .. }
                | Self::Hold { .. }
                | Self::Hotkey { .. }
                | Self::OpenApp { .. }
                | Self::FocusApp { .. }
                | Self::OpenUri { .. }
        )
    }
}

/// Structured AST for a single line-streamed DSL command.
///
/// Every variant maps 1-to-1 losslessly to a single DSL line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CommandBody {
    /// Glide virtual/target cursor to `(x, y)`.
    Move {
        /// Destination point.
        point: Point,
    },
    /// Follow a visible patch with the pointer, without pressing a button.
    Track { point: Point },
    /// Click at current or specified point.
    Click {
        /// Mouse button (or double-click).
        button: MouseButton,
        /// Optional click target; if `None`, clicks at current cursor location.
        point: Option<Point>,
    },
    /// Click a compacted AX/UIA interactive element by 1-based `#id` (`click #3`).
    ClickElement {
        /// Mouse button (or double-click).
        button: MouseButton,
        /// 1-based element handle from the latest compacted AX/UIA snapshot.
        element_id: u32,
    },
    /// Press-drag-release gesture between two points.
    Drag {
        /// Start point.
        from: Point,
        /// End point.
        to: Point,
    },
    /// Scroll vertically and optionally horizontally at current cursor location.
    Scroll {
        /// Vertical scroll delta.
        dy: i32,
        /// Horizontal scroll delta.
        dx: i32,
    },
    /// Instant IME-immune Unicode text entry.
    Text {
        /// Text payload to inject.
        content: String,
    },
    /// Semantic text entry into compacted AX/UIA element `#id` (`text #4 "hello"`).
    TextElement {
        /// 1-based element handle from the latest compacted AX/UIA snapshot.
        element_id: u32,
        /// Text payload to inject.
        content: String,
    },
    /// Focus a compacted AX/UIA element by 1-based `#id` (`focus #4`).
    FocusElement {
        /// 1-based element handle from the latest compacted AX/UIA snapshot.
        element_id: u32,
    },
    /// Single key tap (e.g. `Return`, `Tab`, `Escape`).
    Press {
        /// Normalized key name.
        key: String,
    },
    /// One tap or self-releasing hold contingent on a fresh visual transition.
    KeyOnCue {
        key: String,
        cue: VisualCue,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hold_ms: Option<u32>,
    },
    /// Keyboard shortcut chord (e.g. `cmd+k`, `ctrl+shift+p`).
    Hotkey {
        /// Ordered chord components.
        keys: Vec<String>,
    },
    /// Hold one keyboard key across subsequent commands in this batch.
    Hold {
        /// Key identifier to hold.
        target: String,
    },
    /// Release all currently held keys and buttons.
    Release,
    /// Explicit bounded wait (`0..=5000` ms).
    Sleep {
        /// Wait duration in milliseconds.
        ms: u32,
    },
    /// Launch or activate a desktop application directly via OS shell (`open_app "calc"`).
    OpenApp {
        /// Application executable, alias, or command target.
        target: String,
    },
    /// Bring an existing visible window whose title matches `title` to the foreground.
    FocusApp {
        /// Case-insensitive window title substring.
        title: String,
    },
    /// Open an OS URI or Settings deep-link directly (`open_uri "ms-settings:about"`).
    OpenUri {
        /// URI string to launch.
        uri: String,
    },
    /// Fast local AX/UIA text assertion (`< 5 ms`) verifying `expected` appears in the frontmost app.
    VerifyUia {
        /// Expected substring to match in window title, focused element, or interactive nodes.
        expected: String,
    },
    /// Request the AX/UIA tree and a fresh screen with an optional native-resolution crop.
    Inspect,
    /// Pause and surface `GuardianCard` / Host approval before proceeding.
    Confirm {
        /// Human-readable reason for requiring confirmation.
        reason: String,
    },
    /// Mark current goal complete with a concise outcome summary.
    Done {
        /// Completion summary.
        summary: String,
    },
    /// Abort current goal as infeasible/impossible with a concise explanation.
    Fail {
        /// Failure / infeasibility reason.
        reason: String,
    },
    /// Floating status pill or callout badge near an optional point.
    Label {
        /// Callout or status text.
        title: String,
        /// Optional screen anchor point.
        at: Option<Point>,
    },
    /// Rounded glowing highlight rectangle on the click-through overlay.
    Box {
        /// Highlight rectangle bounds.
        rect: Rect,
        /// Optional `#RRGGBB` / `#RRGGBBAA` color.
        color: Option<String>,
    },
    /// Circular spotlight or ring on the click-through overlay.
    Circle {
        /// Circle center.
        center: Point,
        /// Circle radius.
        radius: f32,
        /// Optional `#RRGGBB` / `#RRGGBBAA` color.
        color: Option<String>,
    },
    /// Straight line annotation connecting two points.
    Line {
        /// Start point.
        from: Point,
        /// End point.
        to: Point,
        /// Optional `#RRGGBB` / `#RRGGBBAA` color.
        color: Option<String>,
    },
    /// Directional arrow annotation connecting two points.
    Arrow {
        /// Tail point.
        from: Point,
        /// Head point.
        to: Point,
        /// Optional `#RRGGBB` / `#RRGGBBAA` color.
        color: Option<String>,
    },
    /// Translucent floating markdown note card.
    Platter {
        /// Anchor point.
        at: Point,
        /// Markdown note text.
        markdown: String,
        /// Optional background color.
        bg_color: Option<String>,
        /// Optional text color.
        text_color: Option<String>,
    },
    /// Freehand smooth spline ink stroke.
    Ink {
        /// Ordered polyline control points (at least 2 points).
        points: Vec<Point>,
        /// Brush/tool variant.
        tool: InkTool,
        /// Optional `#RRGGBB` / `#RRGGBBAA` color.
        color: Option<String>,
    },
    /// Clear all active screen drawings and callouts.
    Clear,
}

/// Primary editing modifier as spelled in the cross-platform DSL.
pub fn primary_modifier(key: &str) -> bool {
    matches!(
        key,
        "ctrl" | "control" | "cmd" | "command" | "cmdorctrl" | "meta"
    )
}

impl CommandBody {
    /// `press Ctrl+A` and `hotkey Ctrl+A` reach the same keyboard backend.
    pub fn key_chord(&self) -> Option<String> {
        match self {
            Self::Press { key } => Some(key.to_ascii_lowercase()),
            Self::Hotkey { keys } => Some(keys.join("+").to_ascii_lowercase()),
            _ => None,
        }
    }

    /// Input which can replace or delete a selection, as opposed to copying it.
    pub fn replaces_selection(&self) -> bool {
        let Some(chord) = self.key_chord() else {
            return matches!(self, Self::Text { .. } | Self::TextElement { .. });
        };
        let (mods, key) = chord.rsplit_once('+').unwrap_or(("", &chord));
        matches!(
            key,
            "backspace" | "delete" | "forwarddelete" | "del" | "enter" | "return" | "space"
        ) || chord == "+"
            || (matches!(mods, "" | "shift")
                && (key.chars().count() == 1
                    || matches!(
                        key,
                        "plus"
                            | "minus"
                            | "equal"
                            | "slash"
                            | "period"
                            | "comma"
                            | "decimal"
                            | "add"
                            | "subtract"
                            | "multiply"
                            | "divide"
                    )))
            || (matches!(key, "x" | "v") && mods.split('+').any(primary_modifier))
            || (mods == "shift" && key == "insert")
    }
}

/// Errors produced when parsing a DSL line.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DslParseError {
    /// Unrecognized leading command verb.
    #[error("unknown DSL command: `{0}`")]
    UnknownCommand(String),
    /// Required arguments are missing or malformed.
    #[error("invalid arguments for `{command}`: {detail}")]
    InvalidArguments {
        /// The command verb.
        command: &'static str,
        /// Human-readable parse failure detail.
        detail: String,
    },
    /// Coordinate or numeric literal could not be parsed or was non-finite.
    #[error("invalid numeric value: `{0}`")]
    InvalidNumber(String),
    /// Quoted string literal was unclosed or had invalid escapes.
    #[error("invalid quoted string: {0}")]
    InvalidQuotedString(String),
    /// Hex color did not match `#RRGGBB` or `#RRGGBBAA`.
    #[error("invalid hex color: `{0}`")]
    InvalidColor(String),
    /// `sleep` duration exceeded `MAX_SLEEP_MS`.
    #[error("sleep duration {0}ms exceeds maximum {MAX_SLEEP_MS}ms")]
    SleepOutOfRange(u32),
}

/// Parses a single line of the `open-skydive` Action & Annotation DSL.
///
/// Returns `Ok(None)` for blank lines, `#` comments, and markdown code-fence lines (```` ``` ````).
pub fn parse_dsl_line(raw_line: &str) -> Result<Option<CommandBody>, DslParseError> {
    let line = raw_line.trim();
    if line.is_empty() || line.starts_with('#') || line.starts_with("```") {
        return Ok(None);
    }

    let (verb, rest) = split_first_word(line);
    let verb_lower = verb.to_ascii_lowercase();
    let rest = rest.trim();

    let cmd = match verb_lower.as_str() {
        "move" => parse_move(rest)?,
        "track" => {
            let point = parse_point(rest)?;
            if !(0.0..=1000.0).contains(&point.x) || !(0.0..=1000.0).contains(&point.y) {
                return Err(DslParseError::InvalidArguments {
                    command: "track",
                    detail: "expected a normalized point".into(),
                });
            }
            CommandBody::Track { point }
        }
        "click" => parse_click(rest)?,
        "drag" => parse_drag(rest)?,
        "scroll" => parse_scroll(rest)?,
        "text" => parse_text(rest)?,
        "press" => parse_key("press", rest)?,
        "hotkey" => parse_hotkey(rest)?,
        "hold" => parse_key("hold", rest)?,
        "release" => parse_no_args("release", rest, CommandBody::Release)?,
        "sleep" => parse_sleep(rest)?,
        "open_app" => CommandBody::OpenApp {
            target: parse_string_arg("open_app", rest)?,
        },
        "focus_app" => CommandBody::FocusApp {
            title: parse_string_arg("focus_app", rest)?,
        },
        "focus" => CommandBody::FocusElement {
            element_id: parse_element_ref("focus", rest)?,
        },
        "open_uri" => CommandBody::OpenUri {
            uri: parse_string_arg("open_uri", rest)?,
        },
        "verify_uia" => CommandBody::VerifyUia {
            expected: parse_string_arg("verify_uia", rest)?,
        },
        "inspect" => parse_no_args("inspect", rest, CommandBody::Inspect)?,
        "confirm" => CommandBody::Confirm {
            reason: parse_string_arg("confirm", rest)?,
        },
        "done" => CommandBody::Done {
            summary: parse_string_arg("done", rest)?,
        },
        "fail" => CommandBody::Fail {
            reason: parse_string_arg("fail", rest)?,
        },
        "label" => parse_label(rest)?,
        "box" => parse_box(rest)?,
        "circle" => parse_circle(rest)?,
        "line" => parse_segment("line", rest, false)?,
        "arrow" => parse_segment("arrow", rest, true)?,
        "platter" => parse_platter(rest)?,
        "ink" => parse_ink(rest)?,
        "clear" => parse_no_args("clear", rest, CommandBody::Clear)?,
        _ => return Err(DslParseError::UnknownCommand(verb.to_owned())),
    };

    Ok(Some(cmd))
}

/// Formats a [`CommandBody`] into its canonical single-line DSL representation.
#[allow(clippy::too_many_lines)]
pub fn format_dsl_line(cmd: &CommandBody) -> String {
    match cmd {
        CommandBody::Move { point } => format!("move {}", format_point(*point)),
        CommandBody::Track { point } => format!("track {}", format_point(*point)),
        CommandBody::Click { button, point } => {
            let btn = format_button(*button);
            match point {
                Some(p) => format!("click {btn} {}", format_point(*p)),
                None => format!("click {btn}"),
            }
        }
        CommandBody::ClickElement { button, element_id } => {
            let btn = format_button(*button);
            format!("click {btn} #{element_id}")
        }
        CommandBody::Drag { from, to } => {
            format!("drag {} {}", format_point(*from), format_point(*to))
        }
        CommandBody::Scroll { dy, dx } => {
            if *dx == 0 {
                format!("scroll {dy}")
            } else {
                format!("scroll {dy},{dx}")
            }
        }
        CommandBody::Text { content } => format!("text {}", quote_json_string(content)),
        CommandBody::TextElement {
            element_id,
            content,
        } => format!("text #{element_id} {}", quote_json_string(content)),
        CommandBody::FocusElement { element_id } => format!("focus #{element_id}"),
        CommandBody::Press { key } => format!("press {key}"),
        CommandBody::KeyOnCue { key, cue, hold_ms } => {
            let r = cue.region;
            let action =
                hold_ms.map_or_else(|| format!("press {key}"), |ms| format!("hold {key} {ms}"));
            format!(
                "{action} when {} {} {} {}",
                cue.color.name(),
                format_point(Point::new(r.x1, r.y1)),
                format_point(Point::new(r.x2, r.y2)),
                cue.timeout_ms
            )
        }
        CommandBody::Hotkey { keys } => format!("hotkey {}", keys.join("+")),
        CommandBody::Hold { target } => format!("hold {target}"),
        CommandBody::Release => "release".to_owned(),
        CommandBody::Sleep { ms } => format!("sleep {ms}"),
        CommandBody::OpenApp { target } => format!("open_app {}", quote_json_string(target)),
        CommandBody::FocusApp { title } => format!("focus_app {}", quote_json_string(title)),
        CommandBody::OpenUri { uri } => format!("open_uri {}", quote_json_string(uri)),
        CommandBody::VerifyUia { expected } => {
            format!("verify_uia {}", quote_json_string(expected))
        }
        CommandBody::Inspect => "inspect".to_owned(),
        CommandBody::Confirm { reason } => format!("confirm {}", quote_json_string(reason)),
        CommandBody::Done { summary } => format!("done {}", quote_json_string(summary)),
        CommandBody::Fail { reason } => format!("fail {}", quote_json_string(reason)),
        CommandBody::Label { title, at } => match at {
            Some(p) => format!("label {} @{}", quote_json_string(title), format_point(*p)),
            None => format!("label {}", quote_json_string(title)),
        },
        CommandBody::Box { rect, color } => {
            let mut out = format!(
                "box {} {}",
                format_point(Point::new(rect.x1, rect.y1)),
                format_point(Point::new(rect.x2, rect.y2))
            );
            if let Some(c) = color {
                let _ = write!(out, " color={c}");
            }
            out
        }
        CommandBody::Circle {
            center,
            radius,
            color,
        } => {
            let mut out = format!("circle {} {}", format_point(*center), format_coord(*radius));
            if let Some(c) = color {
                let _ = write!(out, " color={c}");
            }
            out
        }
        CommandBody::Line { from, to, color } => {
            format_segment("line", *from, *to, color.as_deref())
        }
        CommandBody::Arrow { from, to, color } => {
            format_segment("arrow", *from, *to, color.as_deref())
        }
        CommandBody::Platter {
            at,
            markdown,
            bg_color,
            text_color,
        } => {
            let mut out = format!(
                "platter {} {}",
                format_point(*at),
                quote_json_string(markdown)
            );
            if let Some(bg) = bg_color {
                let _ = write!(out, " bg={bg}");
            }
            if let Some(fg) = text_color {
                let _ = write!(out, " color={fg}");
            }
            out
        }
        CommandBody::Ink {
            points,
            tool,
            color,
        } => {
            let mut out = String::from("ink stroke [");
            for (idx, p) in points.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                let _ = write!(out, "({})", format_point(*p));
            }
            out.push(']');
            let tool_name = match tool {
                InkTool::Pen => "pen",
                InkTool::Highlighter => "highlighter",
                InkTool::Marker => "marker",
            };
            let _ = write!(out, " tool={tool_name}");
            if let Some(c) = color {
                let _ = write!(out, " color={c}");
            }
            out
        }
        CommandBody::Clear => "clear".to_owned(),
    }
}

/// Incremental line-stream parser for SSE `response.output_text.delta` chunks.
///
/// Emits each [`CommandBody`] as soon as a `\n` delimiter arrives so the client
/// can begin moving the cursor while the model is still generating subsequent lines.
#[derive(Debug, Default, Clone)]
pub struct DslLineStream {
    buffer: String,
}

impl DslLineStream {
    /// Creates an empty incremental DSL stream parser.
    pub const fn new() -> Self {
        Self {
            buffer: String::new(),
        }
    }

    /// Appends a text delta chunk and returns all newly completed commands.
    pub fn push_chunk(&mut self, delta: &str) -> Vec<Result<CommandBody, DslParseError>> {
        self.push_lines(delta, |line| parse_dsl_line(line).transpose())
    }

    /// Processes complete lines in order, including optional model-only comments.
    pub fn push_lines<T>(
        &mut self,
        delta: &str,
        mut parse: impl FnMut(&str) -> Option<T>,
    ) -> Vec<T> {
        self.buffer.push_str(delta);
        let mut results = Vec::new();
        while let Some(newline_idx) = self.buffer.find('\n') {
            let line: String = self.buffer.drain(..=newline_idx).collect();
            if let Some(item) = parse(line.trim_end()) {
                results.push(item);
            }
        }
        results
    }

    /// Flushes any remaining partial line at end-of-stream.
    pub fn finish(&mut self) -> Option<Result<CommandBody, DslParseError>> {
        if self.buffer.is_empty() {
            return None;
        }
        let remainder = std::mem::take(&mut self.buffer);
        match parse_dsl_line(&remainder) {
            Ok(Some(cmd)) => Some(Ok(cmd)),
            Ok(None) => None,
            Err(err) => Some(Err(err)),
        }
    }

    /// Clears any buffered partial line (e.g. on mid-flight stream abort).
    pub fn reset(&mut self) {
        self.buffer.clear();
    }
}

fn split_first_word(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(idx) => (&s[..idx], &s[idx..]),
        None => (s, ""),
    }
}

fn parse_no_args(
    command: &'static str,
    rest: &str,
    value: CommandBody,
) -> Result<CommandBody, DslParseError> {
    if rest.is_empty() {
        Ok(value)
    } else {
        Err(DslParseError::InvalidArguments {
            command,
            detail: format!("unexpected trailing arguments: `{rest}`"),
        })
    }
}

fn parse_coord(token: &str) -> Result<f32, DslParseError> {
    let val: f32 = token
        .trim()
        .parse()
        .map_err(|_| DslParseError::InvalidNumber(token.to_owned()))?;
    if !val.is_finite() {
        return Err(DslParseError::InvalidNumber(token.to_owned()));
    }
    Ok(val)
}

fn parse_point(token: &str) -> Result<Point, DslParseError> {
    let (x_str, y_str) = token
        .split_once(',')
        .ok_or_else(|| DslParseError::InvalidNumber(token.to_owned()))?;
    if y_str.contains(',') {
        return Err(DslParseError::InvalidNumber(token.to_owned()));
    }
    Ok(Point::new(parse_coord(x_str)?, parse_coord(y_str)?))
}

fn parse_move(rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() != 1 {
        return Err(DslParseError::InvalidArguments {
            command: "move",
            detail: "expected `<x>,<y>`".to_owned(),
        });
    }
    Ok(CommandBody::Move {
        point: parse_point(tokens[0])?,
    })
}

fn format_button(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        MouseButton::Double => "double",
    }
}

fn parse_element_ref(command: &'static str, token: &str) -> Result<u32, DslParseError> {
    let trimmed = token.trim();
    let Some(digits) = trimmed.strip_prefix('#') else {
        return Err(DslParseError::InvalidArguments {
            command,
            detail: format!("expected element handle `#<id>`, got `{trimmed}`"),
        });
    };
    let id: u32 = digits
        .parse()
        .map_err(|_| DslParseError::InvalidArguments {
            command,
            detail: format!("invalid element handle `{trimmed}`"),
        })?;
    if id == 0 {
        return Err(DslParseError::InvalidArguments {
            command,
            detail: "element handle `#id` is 1-based (`#1`, `#2`, ...)".to_owned(),
        });
    }
    Ok(id)
}

fn parse_click(rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    match tokens.as_slice() {
        [] => Ok(CommandBody::Click {
            button: MouseButton::Left,
            point: None,
        }),
        [first] => {
            if let Some(button) = parse_button(first) {
                Ok(CommandBody::Click {
                    button,
                    point: None,
                })
            } else if first.starts_with('#') {
                Ok(CommandBody::ClickElement {
                    button: MouseButton::Left,
                    element_id: parse_element_ref("click", first)?,
                })
            } else {
                Ok(CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(parse_point(first)?),
                })
            }
        }
        [btn, target] => {
            let button = parse_button(btn).ok_or_else(|| DslParseError::InvalidArguments {
                command: "click",
                detail: format!("unknown mouse button `{btn}`"),
            })?;
            if target.starts_with('#') {
                Ok(CommandBody::ClickElement {
                    button,
                    element_id: parse_element_ref("click", target)?,
                })
            } else {
                Ok(CommandBody::Click {
                    button,
                    point: Some(parse_point(target)?),
                })
            }
        }
        _ => Err(DslParseError::InvalidArguments {
            command: "click",
            detail: "expected `[left|right|middle|double] [<x>,<y>|#<id>]`".to_owned(),
        }),
    }
}

fn parse_button(token: &str) -> Option<MouseButton> {
    match token.to_ascii_lowercase().as_str() {
        "left" => Some(MouseButton::Left),
        "right" => Some(MouseButton::Right),
        "middle" => Some(MouseButton::Middle),
        "double" => Some(MouseButton::Double),
        _ => None,
    }
}

fn parse_drag(rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() != 2 {
        return Err(DslParseError::InvalidArguments {
            command: "drag",
            detail: "expected `<x1>,<y1> <x2>,<y2>`".to_owned(),
        });
    }
    Ok(CommandBody::Drag {
        from: parse_point(tokens[0])?,
        to: parse_point(tokens[1])?,
    })
}

fn parse_scroll(rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() != 1 {
        return Err(DslParseError::InvalidArguments {
            command: "scroll",
            detail: "expected `<dy>[,<dx>]`".to_owned(),
        });
    }
    if let Some((dy_str, dx_str)) = tokens[0].split_once(',') {
        let dy = dy_str
            .parse::<i32>()
            .map_err(|_| DslParseError::InvalidNumber(dy_str.to_owned()))?;
        let dx = dx_str
            .parse::<i32>()
            .map_err(|_| DslParseError::InvalidNumber(dx_str.to_owned()))?;
        Ok(CommandBody::Scroll { dy, dx })
    } else {
        let dy = tokens[0]
            .parse::<i32>()
            .map_err(|_| DslParseError::InvalidNumber(tokens[0].to_owned()))?;
        Ok(CommandBody::Scroll { dy, dx: 0 })
    }
}

fn parse_text(rest: &str) -> Result<CommandBody, DslParseError> {
    if rest.is_empty() {
        return Err(DslParseError::InvalidArguments {
            command: "text",
            detail: "expected a string payload".to_owned(),
        });
    }
    if rest.starts_with('#')
        && let Some((elem_tok, text_rest)) = rest.split_once(char::is_whitespace)
    {
        let element_id = parse_element_ref("text", elem_tok)?;
        let content = parse_text_payload(text_rest.trim())?;
        return Ok(CommandBody::TextElement {
            element_id,
            content,
        });
    }
    let content = parse_text_payload(rest)?;
    Ok(CommandBody::Text { content })
}

fn parse_text_payload(rest: &str) -> Result<String, DslParseError> {
    if rest.is_empty() {
        return Err(DslParseError::InvalidArguments {
            command: "text",
            detail: "expected a string payload".to_owned(),
        });
    }
    if rest.starts_with('"') {
        match parse_leading_json_string(rest) {
            Ok((parsed, trailing)) if trailing.trim().is_empty() => Ok(parsed),
            _ if rest.len() >= 2 && rest.ends_with('"') => {
                // Graceful fallback when model mixes Windows single-backslash paths (`C:\Windows\...`)
                // with escaped or unescaped inner quotes: unescape `\"` without breaking `\W`/`\T`.
                Ok(rest[1..rest.len() - 1].replace("\\\"", "\""))
            }
            Err(err) => Err(err),
            Ok((_, trailing)) => Err(DslParseError::InvalidArguments {
                command: "text",
                detail: format!("unexpected trailing text after quoted string: `{trailing}`"),
            }),
        }
    } else {
        Ok(rest.to_owned())
    }
}

fn strip_angle_brackets(token: &str) -> &str {
    token
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(token)
}

fn parse_key(command: &'static str, rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if let [token] = tokens.as_slice() {
        let key = strip_angle_brackets(token).to_owned();
        return Ok(if command == "press" {
            CommandBody::Press { key }
        } else {
            CommandBody::Hold { target: key }
        });
    }
    let invalid = || DslParseError::InvalidArguments {
        command,
        detail: "expected a single key or a bounded visual key condition".into(),
    };
    let (key, hold_ms, condition) = match (command, tokens.as_slice()) {
        ("press", [key, "when", tail @ ..]) => (key, None, tail),
        ("hold", [key, duration, "when", tail @ ..]) => {
            let ms = duration.parse::<u32>().map_err(|_| invalid())?;
            if !(1..=MAX_CUE_HOLD_MS).contains(&ms) {
                return Err(invalid());
            }
            (key, Some(ms), tail)
        }
        _ => return Err(invalid()),
    };
    let [color, start, end, ms] = condition else {
        return Err(invalid());
    };
    let key = strip_angle_brackets(key);
    let color = match *color {
        "red" => CueColor::Red,
        "yellow" => CueColor::Yellow,
        "green" => CueColor::Green,
        "cyan" => CueColor::Cyan,
        "blue" => CueColor::Blue,
        "magenta" => CueColor::Magenta,
        _ => return Err(invalid()),
    };
    let a = parse_point(start)?;
    let b = parse_point(end)?;
    let cue = VisualCue {
        color,
        region: Rect::new(a.x, a.y, b.x, b.y),
        timeout_ms: ms.parse().map_err(|_| invalid())?,
    };
    if key.is_empty() || key.contains('+') || !cue.valid() {
        return Err(invalid());
    }
    Ok(CommandBody::KeyOnCue {
        key: key.into(),
        cue,
        hold_ms,
    })
}

fn parse_hotkey(rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() != 1 {
        return Err(DslParseError::InvalidArguments {
            command: "hotkey",
            detail: "expected `<Mod+Key>`".to_owned(),
        });
    }
    let chord = strip_angle_brackets(tokens[0]);
    let keys: Vec<String> = chord
        .split('+')
        .map(|part| strip_angle_brackets(part.trim()))
        .filter(|part| !part.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if keys.len() < 2 {
        return Err(DslParseError::InvalidArguments {
            command: "hotkey",
            detail: "hotkey must contain at least two `+`-separated keys".to_owned(),
        });
    }
    Ok(CommandBody::Hotkey { keys })
}

fn parse_sleep(rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() != 1 {
        return Err(DslParseError::InvalidArguments {
            command: "sleep",
            detail: "expected `<ms>`".to_owned(),
        });
    }
    let ms = tokens[0]
        .parse::<u32>()
        .map_err(|_| DslParseError::InvalidNumber(tokens[0].to_owned()))?;
    if ms > MAX_SLEEP_MS {
        return Err(DslParseError::SleepOutOfRange(ms));
    }
    Ok(CommandBody::Sleep { ms })
}

fn parse_string_arg(command: &'static str, rest: &str) -> Result<String, DslParseError> {
    if rest.is_empty() {
        return Err(DslParseError::InvalidArguments {
            command,
            detail: "expected a quoted string".to_owned(),
        });
    }
    if rest.starts_with('"') {
        match parse_leading_json_string(rest) {
            Ok((parsed, trailing)) if trailing.trim().is_empty() => Ok(parsed),
            _ if rest.len() >= 2 && rest.ends_with('"') => {
                // Graceful fallback when model emits Windows single-backslash paths (`C:\Windows\...`)
                // or unescaped inner quotes inside `done`, `verify_uia`, `open_app`, etc.
                Ok(rest[1..rest.len() - 1].replace("\\\"", "\""))
            }
            Err(err) => Err(err),
            Ok((_, trailing)) => Err(DslParseError::InvalidArguments {
                command,
                detail: format!("unexpected trailing arguments: `{trailing}`"),
            }),
        }
    } else {
        Ok(rest.to_owned())
    }
}

fn parse_label(rest: &str) -> Result<CommandBody, DslParseError> {
    if !rest.starts_with('"') {
        return Err(DslParseError::InvalidArguments {
            command: "label",
            detail: "expected `\"<title>\" [@<x>,<y>]`".to_owned(),
        });
    }
    let (title, trailing) = parse_leading_json_string(rest)?;
    let trailing = trailing.trim();
    let at = if trailing.is_empty() {
        None
    } else if let Some(coords) = trailing.strip_prefix('@') {
        Some(parse_point(coords)?)
    } else {
        return Err(DslParseError::InvalidArguments {
            command: "label",
            detail: format!("expected optional `@<x>,<y>`, found `{trailing}`"),
        });
    };
    Ok(CommandBody::Label { title, at })
}

fn parse_box(rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() < 2 || tokens.len() > 3 {
        return Err(DslParseError::InvalidArguments {
            command: "box",
            detail: "expected `<x1>,<y1> <x2>,<y2> [color=#hex]`".to_owned(),
        });
    }
    let p1 = parse_point(tokens[0])?;
    let p2 = parse_point(tokens[1])?;
    let color = if let Some(opt) = tokens.get(2) {
        Some(parse_color_opt("box", opt)?)
    } else {
        None
    };
    Ok(CommandBody::Box {
        rect: Rect::new(p1.x, p1.y, p2.x, p2.y),
        color,
    })
}

fn parse_circle(rest: &str) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() < 2 || tokens.len() > 3 {
        return Err(DslParseError::InvalidArguments {
            command: "circle",
            detail: "expected `<cx>,<cy> <radius> [color=#hex]`".to_owned(),
        });
    }
    let center = parse_point(tokens[0])?;
    let radius = parse_coord(tokens[1])?;
    if radius <= 0.0 {
        return Err(DslParseError::InvalidArguments {
            command: "circle",
            detail: "radius must be positive".to_owned(),
        });
    }
    let color = if let Some(opt) = tokens.get(2) {
        Some(parse_color_opt("circle", opt)?)
    } else {
        None
    };
    Ok(CommandBody::Circle {
        center,
        radius,
        color,
    })
}

fn parse_segment(
    command: &'static str,
    rest: &str,
    is_arrow: bool,
) -> Result<CommandBody, DslParseError> {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() < 2 || tokens.len() > 3 {
        return Err(DslParseError::InvalidArguments {
            command,
            detail: "expected `<x1>,<y1> <x2>,<y2> [color=#hex]`".to_owned(),
        });
    }
    let from = parse_point(tokens[0])?;
    let to = parse_point(tokens[1])?;
    let color = if let Some(opt) = tokens.get(2) {
        Some(parse_color_opt(command, opt)?)
    } else {
        None
    };
    if is_arrow {
        Ok(CommandBody::Arrow { from, to, color })
    } else {
        Ok(CommandBody::Line { from, to, color })
    }
}

fn parse_platter(rest: &str) -> Result<CommandBody, DslParseError> {
    let (pt_token, after_pt) = split_first_word(rest);
    if pt_token.is_empty() {
        return Err(DslParseError::InvalidArguments {
            command: "platter",
            detail: "expected `<x>,<y> \"<markdown>\" [bg=#hex] [color=#hex]`".to_owned(),
        });
    }
    let at = parse_point(pt_token)?;
    let after_pt = after_pt.trim();
    if !after_pt.starts_with('"') {
        return Err(DslParseError::InvalidArguments {
            command: "platter",
            detail: "expected quoted markdown note".to_owned(),
        });
    }
    let (markdown, trailing) = parse_leading_json_string(after_pt)?;
    let mut bg_color = None;
    let mut text_color = None;
    for opt in trailing.split_whitespace() {
        if let Some(bg) = opt.strip_prefix("bg=") {
            validate_color(bg)?;
            bg_color = Some(bg.to_owned());
        } else if let Some(fg) = opt.strip_prefix("color=") {
            validate_color(fg)?;
            text_color = Some(fg.to_owned());
        } else {
            return Err(DslParseError::InvalidArguments {
                command: "platter",
                detail: format!("unknown option `{opt}`"),
            });
        }
    }
    Ok(CommandBody::Platter {
        at,
        markdown,
        bg_color,
        text_color,
    })
}

fn parse_ink(rest: &str) -> Result<CommandBody, DslParseError> {
    let after_stroke = rest
        .strip_prefix("stroke")
        .ok_or_else(|| DslParseError::InvalidArguments {
            command: "ink",
            detail: "expected `ink stroke [(x,y)...] [tool=pen] [color=#hex]`".to_owned(),
        })?
        .trim();

    let Some(bracket_rest) = after_stroke.strip_prefix('[') else {
        return Err(DslParseError::InvalidArguments {
            command: "ink",
            detail: "expected `[` starting point list".to_owned(),
        });
    };
    let Some(close_idx) = bracket_rest.find(']') else {
        return Err(DslParseError::InvalidArguments {
            command: "ink",
            detail: "unclosed `[` in point list".to_owned(),
        });
    };
    let points_str = &bracket_rest[..close_idx];
    let trailing = &bracket_rest[close_idx + 1..];

    let points = parse_ink_points(points_str)?;
    if points.len() < 2 {
        return Err(DslParseError::InvalidArguments {
            command: "ink",
            detail: "ink stroke requires at least 2 points".to_owned(),
        });
    }

    let mut tool = InkTool::Pen;
    let mut color = None;
    for opt in trailing.split_whitespace() {
        if let Some(t) = opt.strip_prefix("tool=") {
            tool = match t.to_ascii_lowercase().as_str() {
                "pen" => InkTool::Pen,
                "highlighter" => InkTool::Highlighter,
                "marker" => InkTool::Marker,
                _ => {
                    return Err(DslParseError::InvalidArguments {
                        command: "ink",
                        detail: format!("unknown ink tool `{t}`"),
                    });
                }
            };
        } else if let Some(c) = opt.strip_prefix("color=") {
            validate_color(c)?;
            color = Some(c.to_owned());
        } else {
            return Err(DslParseError::InvalidArguments {
                command: "ink",
                detail: format!("unknown option `{opt}`"),
            });
        }
    }

    Ok(CommandBody::Ink {
        points,
        tool,
        color,
    })
}

fn parse_ink_points(s: &str) -> Result<Vec<Point>, DslParseError> {
    let mut points = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() {
            break;
        }
        let Some(after_open) = rest.strip_prefix('(') else {
            return Err(DslParseError::InvalidArguments {
                command: "ink",
                detail: format!("expected `(x,y)` near `{rest}`"),
            });
        };
        let Some(close) = after_open.find(')') else {
            return Err(DslParseError::InvalidArguments {
                command: "ink",
                detail: "unclosed `(` in ink point".to_owned(),
            });
        };
        points.push(parse_point(&after_open[..close])?);
        rest = &after_open[close + 1..];
    }
    Ok(points)
}

fn parse_color_opt(command: &'static str, opt: &str) -> Result<String, DslParseError> {
    let color = opt
        .strip_prefix("color=")
        .ok_or_else(|| DslParseError::InvalidArguments {
            command,
            detail: format!("expected `color=#hex`, found `{opt}`"),
        })?;
    validate_color(color)?;
    Ok(color.to_owned())
}

fn validate_color(color: &str) -> Result<(), DslParseError> {
    if is_valid_hex_color(color) {
        Ok(())
    } else {
        Err(DslParseError::InvalidColor(color.to_owned()))
    }
}

fn parse_leading_json_string(s: &str) -> Result<(String, &str), DslParseError> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'"') {
        return Err(DslParseError::InvalidQuotedString(
            "missing opening quote".to_owned(),
        ));
    }
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            let literal = &s[..=idx];
            let parsed: String = serde_json::from_str(literal)
                .map_err(|e| DslParseError::InvalidQuotedString(e.to_string()))?;
            return Ok((parsed, &s[idx + 1..]));
        }
    }
    Err(DslParseError::InvalidQuotedString(
        "unterminated quoted string".to_owned(),
    ))
}

fn quote_json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn format_coord(v: f32) -> String {
    if v.fract() == 0.0 && v.abs() < 1e7 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

fn format_point(p: Point) -> String {
    format!("{},{}", format_coord(p.x), format_coord(p.y))
}

fn format_segment(name: &str, from: Point, to: Point, color: Option<&str>) -> String {
    let mut out = format!("{name} {} {}", format_point(from), format_point(to));
    if let Some(c) = color {
        let _ = write!(out, " color={c}");
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn visual_controls_round_trip_without_downgrading_an_invalid_condition_to_a_tap() {
        for line in [
            "track 420,510",
            "press Space when green 460,410 540,490 1400",
            "hold Right 450 when yellow 460,410 540,490 800",
        ] {
            let cmd = parse_dsl_line(line).unwrap().unwrap();
            assert!(cmd.requires_visual_control());
            assert_eq!(format_dsl_line(&cmd), line);
        }
        for line in [
            "track 42,1001",
            "press Space when green 100,100 900,900 50",
            "press Space when red 100,100 130,130 5001",
            "press Ctrl+S when blue 40,30 65,45 500",
            "press Return when green 40,30 65,45",
            "hold Alt 3001 when red 40,30 65,45 500",
        ] {
            assert!(parse_dsl_line(line).is_err(), "{line}");
        }
    }

    #[test]
    fn parses_all_pointer_keyboard_and_control_commands() {
        let cases = [
            (
                "move 318,942",
                CommandBody::Move {
                    point: Point::new(318.0, 942.0),
                },
            ),
            (
                "click",
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: None,
                },
            ),
            (
                "click right 100,200",
                CommandBody::Click {
                    button: MouseButton::Right,
                    point: Some(Point::new(100.0, 200.0)),
                },
            ),
            (
                "click double",
                CommandBody::Click {
                    button: MouseButton::Double,
                    point: None,
                },
            ),
            (
                "click 42.5,88.25",
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: Some(Point::new(42.5, 88.25)),
                },
            ),
            (
                "drag 10,20 300,400",
                CommandBody::Drag {
                    from: Point::new(10.0, 20.0),
                    to: Point::new(300.0, 400.0),
                },
            ),
            ("scroll -120", CommandBody::Scroll { dy: -120, dx: 0 }),
            ("scroll 240,-40", CommandBody::Scroll { dy: 240, dx: -40 }),
            (
                "text \"=SUM(B2:B48)\"",
                CommandBody::Text {
                    content: "=SUM(B2:B48)".to_owned(),
                },
            ),
            (
                "text \"你好世界 🚀\"",
                CommandBody::Text {
                    content: "你好世界 🚀".to_owned(),
                },
            ),
            (
                "press Return",
                CommandBody::Press {
                    key: "Return".to_owned(),
                },
            ),
            (
                "hotkey ctrl+shift+p",
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "shift".to_owned(), "p".to_owned()],
                },
            ),
            (
                "hold Shift",
                CommandBody::Hold {
                    target: "Shift".to_owned(),
                },
            ),
            ("release", CommandBody::Release),
            ("sleep 250", CommandBody::Sleep { ms: 250 }),
            ("inspect", CommandBody::Inspect),
            (
                "confirm \"Send email to external recipients?\"",
                CommandBody::Confirm {
                    reason: "Send email to external recipients?".to_owned(),
                },
            ),
            (
                "done \"Created Q4 revenue bar chart\"",
                CommandBody::Done {
                    summary: "Created Q4 revenue bar chart".to_owned(),
                },
            ),
        ];

        for (line, expected) in cases {
            let parsed = parse_dsl_line(line).unwrap().unwrap();
            assert_eq!(parsed, expected, "line: {line}");
        }
    }

    #[test]
    fn parses_all_overlay_and_ink_commands() {
        let cases = [
            (
                "label \"Selecting Q4 Revenue sheet\"",
                CommandBody::Label {
                    title: "Selecting Q4 Revenue sheet".to_owned(),
                    at: None,
                },
            ),
            (
                "label \"Click here\" @842,118",
                CommandBody::Label {
                    title: "Click here".to_owned(),
                    at: Some(Point::new(842.0, 118.0)),
                },
            ),
            (
                "box 100,120 400,260 color=#00E5FF",
                CommandBody::Box {
                    rect: Rect::new(100.0, 120.0, 400.0, 260.0),
                    color: Some("#00E5FF".to_owned()),
                },
            ),
            (
                "circle 842,118 28 color=#FF4081CC",
                CommandBody::Circle {
                    center: Point::new(842.0, 118.0),
                    radius: 28.0,
                    color: Some("#FF4081CC".to_owned()),
                },
            ),
            (
                "line 10,10 90,90",
                CommandBody::Line {
                    from: Point::new(10.0, 10.0),
                    to: Point::new(90.0, 90.0),
                    color: None,
                },
            ),
            (
                "arrow 780,165 842,118 color=#FFFFFF",
                CommandBody::Arrow {
                    from: Point::new(780.0, 165.0),
                    to: Point::new(842.0, 118.0),
                    color: Some("#FFFFFF".to_owned()),
                },
            ),
            (
                "platter 780,165 \"**Click** Layer Mask\" bg=#111827EE color=#F9FAFB",
                CommandBody::Platter {
                    at: Point::new(780.0, 165.0),
                    markdown: "**Click** Layer Mask".to_owned(),
                    bg_color: Some("#111827EE".to_owned()),
                    text_color: Some("#F9FAFB".to_owned()),
                },
            ),
            (
                "ink stroke [(10,20),(30,40),(50,60)] tool=highlighter color=#FACC15",
                CommandBody::Ink {
                    points: vec![
                        Point::new(10.0, 20.0),
                        Point::new(30.0, 40.0),
                        Point::new(50.0, 60.0),
                    ],
                    tool: InkTool::Highlighter,
                    color: Some("#FACC15".to_owned()),
                },
            ),
            ("clear", CommandBody::Clear),
        ];

        for (line, expected) in cases {
            let parsed = parse_dsl_line(line).unwrap().unwrap();
            assert_eq!(parsed, expected, "line: {line}");
            let formatted = format_dsl_line(&parsed);
            assert_eq!(parse_dsl_line(&formatted).unwrap().unwrap(), expected);
        }
    }

    #[test]
    fn incremental_line_stream_handles_fragmented_sse_chunks() {
        let mut stream = DslLineStream::new();
        assert!(stream.push_chunk("label \"Step ").is_empty());
        let first = stream.push_chunk("1\"\nmov");
        assert_eq!(first.len(), 1);
        assert_eq!(
            first[0].as_ref().unwrap(),
            &CommandBody::Label {
                title: "Step 1".to_owned(),
                at: None
            }
        );

        let second = stream.push_chunk("e 500,500\n# comment\n\nclick left\n");
        assert_eq!(second.len(), 2);
        assert_eq!(
            second[0].as_ref().unwrap(),
            &CommandBody::Move {
                point: Point::new(500.0, 500.0)
            }
        );
        assert_eq!(
            second[1].as_ref().unwrap(),
            &CommandBody::Click {
                button: MouseButton::Left,
                point: None
            }
        );

        assert!(stream.push_chunk("done \"ok\"").is_empty());
        let tail = stream.finish().unwrap().unwrap();
        assert_eq!(
            tail,
            CommandBody::Done {
                summary: "ok".to_owned()
            }
        );
    }

    #[test]
    fn rejects_out_of_range_sleep_and_invalid_colors() {
        assert_eq!(
            parse_dsl_line("sleep 5001"),
            Err(DslParseError::SleepOutOfRange(5001))
        );
        assert!(matches!(
            parse_dsl_line("box 0,0 10,10 color=red"),
            Err(DslParseError::InvalidColor(_))
        ));
    }

    #[test]
    fn parses_text_with_unescaped_inner_quotes_gracefully() {
        let parsed = parse_dsl_line("text \"powershell -Command \"Set-Content a.txt ok\"\"")
            .unwrap()
            .unwrap();
        assert_eq!(
            parsed,
            CommandBody::Text {
                content: "powershell -Command \"Set-Content a.txt ok\"".to_owned()
            }
        );

        let win_ps = parse_dsl_line(
            r#"text "powershell -Command \"$p='C:\Windows\TEMP\note.txt'; Set-Content $p 'ok'\"""#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            win_ps,
            CommandBody::Text {
                content:
                    r#"powershell -Command "$p='C:\Windows\TEMP\note.txt'; Set-Content $p 'ok'""#
                        .to_owned()
            }
        );

        let done_win = parse_dsl_line(
            r##"done "Created C:\Windows\TEMP\skydive-waa-eval\RELEASE.md with heading \"# Release Notes\"""##,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            done_win,
            CommandBody::Done {
                summary:
                    r##"Created C:\Windows\TEMP\skydive-waa-eval\RELEASE.md with heading "# Release Notes""##
                        .to_owned()
            }
        );

        assert_eq!(
            parse_dsl_line("click #3").unwrap().unwrap(),
            CommandBody::ClickElement {
                button: MouseButton::Left,
                element_id: 3,
            }
        );
        assert_eq!(
            parse_dsl_line("click double #7").unwrap().unwrap(),
            CommandBody::ClickElement {
                button: MouseButton::Double,
                element_id: 7,
            }
        );
        assert_eq!(
            parse_dsl_line("text #4 \"hello world\"").unwrap().unwrap(),
            CommandBody::TextElement {
                element_id: 4,
                content: "hello world".to_owned(),
            }
        );
        assert_eq!(
            parse_dsl_line("focus #2").unwrap().unwrap(),
            CommandBody::FocusElement { element_id: 2 }
        );
        assert_eq!(
            format_dsl_line(&CommandBody::ClickElement {
                button: MouseButton::Left,
                element_id: 3,
            }),
            "click left #3"
        );
        assert_eq!(
            format_dsl_line(&CommandBody::TextElement {
                element_id: 4,
                content: "hi".to_owned(),
            }),
            "text #4 \"hi\""
        );
        assert_eq!(
            format_dsl_line(&CommandBody::FocusElement { element_id: 2 }),
            "focus #2"
        );
    }

    fn arb_coord() -> impl Strategy<Value = f32> {
        (0u16..=1000).prop_map(f32::from)
    }

    fn arb_point() -> impl Strategy<Value = Point> {
        (arb_coord(), arb_coord()).prop_map(|(x, y)| Point::new(x, y))
    }

    fn arb_color() -> impl Strategy<Value = Option<String>> {
        prop_oneof![
            Just(None),
            (any::<u8>(), any::<u8>(), any::<u8>())
                .prop_map(|(r, g, b)| Some(format!("#{r:02X}{g:02X}{b:02X}"))),
        ]
    }

    fn arb_command() -> impl Strategy<Value = CommandBody> {
        prop_oneof![
            arb_point().prop_map(|point| CommandBody::Move { point }),
            (
                prop_oneof![
                    Just(MouseButton::Left),
                    Just(MouseButton::Right),
                    Just(MouseButton::Middle),
                    Just(MouseButton::Double),
                ],
                proptest::option::of(arb_point()),
            )
                .prop_map(|(button, point)| CommandBody::Click { button, point }),
            (arb_point(), arb_point()).prop_map(|(from, to)| CommandBody::Drag { from, to }),
            (-1000i32..=1000, -1000i32..=1000).prop_map(|(dy, dx)| CommandBody::Scroll { dy, dx }),
            ".{0,48}".prop_map(|content| CommandBody::Text { content }),
            "[A-Za-z0-9_]{1,12}".prop_map(|key| CommandBody::Press { key }),
            proptest::collection::vec("[a-z0-9]{1,8}", 2..=4)
                .prop_map(|keys| CommandBody::Hotkey { keys }),
            (0u32..=MAX_SLEEP_MS).prop_map(|ms| CommandBody::Sleep { ms }),
            Just(CommandBody::Release),
            Just(CommandBody::Inspect),
            Just(CommandBody::Clear),
            (".{0,32}", proptest::option::of(arb_point()))
                .prop_map(|(title, at)| CommandBody::Label { title, at }),
            (arb_point(), arb_point(), arb_color()).prop_map(|(p1, p2, color)| {
                CommandBody::Box {
                    rect: Rect::new(p1.x, p1.y, p2.x, p2.y),
                    color,
                }
            }),
            (arb_point(), 1u16..=500, arb_color()).prop_map(|(center, r, color)| {
                CommandBody::Circle {
                    center,
                    radius: f32::from(r),
                    color,
                }
            }),
            (
                proptest::collection::vec(arb_point(), 2..=6),
                prop_oneof![
                    Just(InkTool::Pen),
                    Just(InkTool::Highlighter),
                    Just(InkTool::Marker),
                ],
                arb_color(),
            )
                .prop_map(|(points, tool, color)| CommandBody::Ink {
                    points,
                    tool,
                    color,
                }),
        ]
    }

    proptest! {
        #[test]
        fn dsl_format_parse_roundtrip(cmd in arb_command()) {
            let line = format_dsl_line(&cmd);
            let parsed = parse_dsl_line(&line).expect("formatted DSL must parse");
            prop_assert_eq!(parsed, Some(cmd));
        }
    }
}
