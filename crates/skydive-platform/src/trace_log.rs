//! Sanitized local JSONL session trace logger for debugging and post-run reflection.
//!
//! Never persists raw OAuth/Copilot bearer tokens or password-field text.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use skydive_proto::{CommandBody, StageTimings, format_dsl_line};

use crate::capture::current_unix_ms;

/// Default relative directory for local sanitized trace logs (already in `.gitignore`).
pub const DEFAULT_TRACE_DIR: &str = ".skydive-local/traces";

/// Single structured JSONL event written to a session trace file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraceRecord {
    /// Wall-clock Unix timestamp in milliseconds.
    pub ts_unix_ms: u64,
    /// Session identifier.
    pub session_id: String,
    /// Turn counter (0-based before first turn completes).
    pub turn: u32,
    /// Monotonic step counter within the session.
    pub step: usize,
    /// Event kind (`session_start`, `command`, `ui_event`, `nack`, `inspect`, `safety`, `session_end`).
    pub event: String,
    /// Sanitized single-line DSL or event summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dsl: Option<String>,
    /// Frontmost OS application name observed at execution time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frontmost_app: Option<String>,
    /// Model-emitted normalized `[0, 1000]` target point, if applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalized_point: Option<(f32, f32)>,
    /// Mapped global logical coordinates `(x, y)` before snapping.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mapped_logical: Option<(f32, f32)>,
    /// Snapped global logical coordinates `(x, y)` if `< 1 ms` magnetic snap moved the click.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapped_logical: Option<(f32, f32)>,
    /// Whether the step succeeded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    /// Sanitized error message if `ok == Some(false)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Execution duration in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exec_ms: Option<u32>,
    /// Optional 12-stage `AVASTiming`-style latency span breakdown for `telemetry` events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_timings: Option<StageTimings>,
}

/// Thread-safe append-only JSONL trace logger for a single desktop automation session.
#[derive(Debug)]
pub struct SessionTraceLogger {
    session_id: String,
    path: PathBuf,
    file: Mutex<File>,
}

impl SessionTraceLogger {
    /// Creates a new sanitized JSONL trace file inside `SKYDIVE_TRACE_DIR` or `.skydive-local/traces`.
    pub fn create_default(session_id: &str) -> io::Result<Self> {
        let dir = std::env::var("SKYDIVE_TRACE_DIR")
            .map_or_else(|_| PathBuf::from(DEFAULT_TRACE_DIR), PathBuf::from);
        Self::create_in_dir(&dir, session_id)
    }

    /// Creates a new sanitized JSONL trace file inside `dir`.
    pub fn create_in_dir(dir: &Path, session_id: &str) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let ts = current_unix_ms();
        let safe_id: String = session_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = dir.join(format!("session-{ts}-{safe_id}.jsonl"));
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            session_id: session_id.to_owned(),
            path,
            file: Mutex::new(file),
        })
    }

    /// Returns the filesystem path of this session's JSONL trace log.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one sanitized [`TraceRecord`] line and flushes it immediately so crashes still preserve history.
    pub fn write_record(&self, mut record: TraceRecord) {
        if record.session_id.is_empty() {
            record.session_id.clone_from(&self.session_id);
        }
        if let Some(dsl) = record.dsl.take() {
            record.dsl = Some(redact_secrets(&dsl));
        }
        if let Some(err) = record.error.take() {
            record.error = Some(redact_secrets(&err));
        }
        if let Ok(line) = serde_json::to_string(&record)
            && let Ok(mut guard) = self.file.lock()
        {
            let _ = writeln!(guard, "{line}");
            let _ = guard.flush();
        }
    }
}

/// Formats a [`CommandBody`] into a sanitized single-line DSL string suitable for persistent logs.
pub fn sanitize_command_for_log(cmd: &CommandBody, focused_is_password: bool) -> String {
    match cmd {
        CommandBody::Text { content } => {
            if focused_is_password || contains_secret_pattern(content) {
                format!("text \"[REDACTED:{} chars]\"", content.chars().count())
            } else {
                format_dsl_line(cmd)
            }
        }
        CommandBody::TextElement {
            element_id,
            content,
        } => {
            if focused_is_password || contains_secret_pattern(content) {
                format!(
                    "text #{element_id} \"[REDACTED:{} chars]\"",
                    content.chars().count()
                )
            } else {
                format_dsl_line(cmd)
            }
        }
        _ => redact_secrets(&format_dsl_line(cmd)),
    }
}

/// Redacts common credential/token patterns (`gho_`, `ghu_`, `ghp_`, `github_pat_`, `sk-`, `Bearer `).
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_owned();
    for prefix in [
        "github_pat_",
        "gho_",
        "ghu_",
        "ghp_",
        "ghs_",
        "ghr_",
        "sk-",
        "Bearer ",
        "bearer ",
    ] {
        while let Some(start) = out.find(prefix) {
            let after_prefix = start + prefix.len();
            let token_len = out[after_prefix..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '}' | ']'))
                .unwrap_or(out.len() - after_prefix);
            let end = after_prefix + token_len;
            out.replace_range(start..end, "[REDACTED]");
        }
    }
    out
}

fn contains_secret_pattern(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "gho_",
        "ghu_",
        "ghp_",
        "ghs_",
        "github_pat_",
        "sk-",
        "bearer ",
        "password=",
        "secret=",
        "token=",
    ]
    .iter()
    .any(|pat| lower.contains(pat))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_and_password_fields_in_jsonl_trace_log() {
        let dir = std::env::temp_dir().join(format!("skydive-trace-test-{}", current_unix_ms()));
        let logger = SessionTraceLogger::create_in_dir(&dir, "sess-redact").unwrap();

        let secret_cmd = CommandBody::Text {
            content: "export TOKEN=gho_SecretToken1234567890".to_owned(),
        };
        let pw_cmd = CommandBody::Text {
            content: "MyP@ssw0rd!".to_owned(),
        };

        logger.write_record(TraceRecord {
            ts_unix_ms: current_unix_ms(),
            session_id: String::new(),
            turn: 0,
            step: 1,
            event: "command".to_owned(),
            dsl: Some(sanitize_command_for_log(&secret_cmd, false)),
            frontmost_app: Some("WindowsTerminal".to_owned()),
            normalized_point: None,
            mapped_logical: None,
            snapped_logical: None,
            ok: Some(true),
            error: Some("Authorization: Bearer super_secret_jwt_xyz".to_owned()),
            exec_ms: Some(4),
            stage_timings: None,
        });
        logger.write_record(TraceRecord {
            ts_unix_ms: current_unix_ms(),
            session_id: String::new(),
            turn: 0,
            step: 2,
            event: "command".to_owned(),
            dsl: Some(sanitize_command_for_log(&pw_cmd, true)),
            frontmost_app: Some("Chrome".to_owned()),
            normalized_point: None,
            mapped_logical: None,
            snapped_logical: None,
            ok: Some(false),
            error: None,
            exec_ms: Some(1),
            stage_timings: None,
        });

        let content = fs::read_to_string(logger.path()).unwrap();
        assert!(!content.contains("gho_SecretToken1234567890"));
        assert!(!content.contains("super_secret_jwt_xyz"));
        assert!(!content.contains("MyP@ssw0rd!"));
        assert!(content.contains("[REDACTED"));

        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2);
        let parsed: TraceRecord = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(parsed.session_id, "sess-redact");
        assert_eq!(parsed.frontmost_app.as_deref(), Some("WindowsTerminal"));

        let _ = fs::remove_dir_all(&dir);
    }
}
