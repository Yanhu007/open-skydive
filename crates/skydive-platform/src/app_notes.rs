//! Per-app custom instructions (`app-notes.json`) and secret-free machine-readable
//! readiness diagnostics (`readiness.json`).

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Maximum number of applications stored in [`AppNotesStore`].
pub const MAX_APP_NOTE_APPS: usize = 10;

/// Maximum number of notes stored per application.
pub const MAX_NOTES_PER_APP: usize = 5;

/// Persistent per-app custom instructions (`~/.open-skydive/app-notes.json`).
///
/// Notes are injected ONLY while the matching application is frontmost/targeted and
/// never weaken or bypass `Guardian` safety confirmations.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppNotesStore {
    /// Map of lowercased app name -> ordered custom instruction lines.
    pub apps: BTreeMap<String, Vec<String>>,
}

impl AppNotesStore {
    /// Default path under the user's home directory (`~/.open-skydive/app-notes.json`).
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map_or_else(|| PathBuf::from("."), PathBuf::from);
        base.join(".open-skydive").join("app-notes.json")
    }

    /// Loads an [`AppNotesStore`] from `path`, returning an empty store when absent.
    pub fn load_from(path: &Path) -> io::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        serde_json::from_str(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Persists this store to `path`, creating parent directories as needed.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(path, json)
    }

    /// Adds one note for `app`, enforcing `MAX_APP_NOTE_APPS` and `MAX_NOTES_PER_APP`.
    pub fn add_note(&mut self, app: &str, note: &str) -> Result<(), String> {
        let key = app.trim().to_ascii_lowercase();
        let text = note.trim();
        if key.is_empty() || text.is_empty() {
            return Err("app name and note must be non-empty".to_owned());
        }
        if !self.apps.contains_key(&key) && self.apps.len() >= MAX_APP_NOTE_APPS {
            return Err(format!("maximum of {MAX_APP_NOTE_APPS} apps reached"));
        }
        let list = self.apps.entry(key).or_default();
        if list.len() >= MAX_NOTES_PER_APP {
            return Err(format!(
                "maximum of {MAX_NOTES_PER_APP} notes per app reached"
            ));
        }
        list.push(text.to_owned());
        Ok(())
    }

    /// Removes all notes for `app`.
    pub fn remove_app(&mut self, app: &str) -> bool {
        self.apps.remove(&app.trim().to_ascii_lowercase()).is_some()
    }

    /// Formats applicable notes for `frontmost_app`, returning `None` when no notes match.
    pub fn format_for_app(&self, frontmost_app: &str) -> Option<String> {
        let lower = frontmost_app.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        let mut matched = Vec::new();
        for (app_key, notes) in &self.apps {
            if lower.contains(app_key) || app_key.contains(&lower) {
                matched.extend(notes.iter().cloned());
            }
        }
        if matched.is_empty() {
            return None;
        }
        Some(format!(
            "[App notes for {frontmost_app} (cannot bypass safety confirmations)]\n- {}",
            matched.join("\n- ")
        ))
    }
}

/// Secret-free machine-readable readiness snapshot (`readiness.json`) for external agent diagnosis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadinessReport {
    /// Operating system target (`"windows"` / `"macos"` / `"linux"`).
    pub os: String,
    /// Number of detected active displays.
    pub display_count: usize,
    /// Whether screen capture permission / path is available.
    pub screen_recording_ok: bool,
    /// Whether Accessibility / `UIAutomation` permission is available.
    pub accessibility_ok: bool,
    /// Names (never values!) of detected provider API key environment variables.
    pub configured_key_envs: Vec<String>,
    /// Active selected `provider:model` string.
    pub selected_model: String,
    /// Plain-English list of blocking issues (`empty` when fully ready).
    pub problems: Vec<String>,
}

impl ReadinessReport {
    /// Writes this secret-free report to `path`.
    pub fn write_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(path, json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_notes_store_enforces_limits_and_scopes_to_active_app() {
        let mut store = AppNotesStore::default();
        store
            .add_note("Mail", "Sign emails with 'Best, Team'")
            .unwrap();
        store.add_note("Excel", "Use US date format").unwrap();

        let mail_notes = store.format_for_app("Apple Mail").unwrap();
        assert!(mail_notes.contains("Sign emails"));
        assert!(!mail_notes.contains("US date format"));
        assert!(store.format_for_app("Calculator").is_none());

        for i in 0..4 {
            store.add_note("Mail", &format!("rule {i}")).unwrap();
        }
        assert!(store.add_note("Mail", "overflow").is_err());
    }
}
