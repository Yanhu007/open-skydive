//! Real-desktop OS input safety guards:
//! - [`is_os_secure_input_enabled`]: macOS system-wide `IsSecureEventInputEnabled()` check
//!   (`SecureInputFocus`) paired with per-control `AXSecureTextField` / UIA `IsPassword`.
//! - [`PeriodSubstitutionGuard`]: RAII guard preventing OS double-space-to-period, smart-quote,
//!   and smart-dash substitution from mangling synthetic text input.

/// Returns `true` if `text` contains sequences vulnerable to OS automatic text substitution
/// (double spaces -> period, ASCII quotes -> smart quotes, or double dashes -> em-dash).
pub fn needs_period_substitution_guard(text: &str) -> bool {
    text.contains("  ") || text.contains('"') || text.contains('\'') || text.contains("--")
}

/// Checks whether the OS currently enforces system-wide Secure Event Input (for example a macOS
/// password prompt, sudo TTY, or locked keychain dialog).
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn is_os_secure_input_enabled() -> bool {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn IsSecureEventInputEnabled() -> bool;
    }
    // SAFETY: Read-only Carbon HIToolbox query.
    unsafe { IsSecureEventInputEnabled() }
}

/// On non-macOS platforms, system-wide secure input is enforced per focused UI element
/// (`IUIAutomation::CurrentIsPassword` / Win32 `ES_PASSWORD`).
#[cfg(not(target_os = "macos"))]
pub const fn is_os_secure_input_enabled() -> bool {
    false
}

/// RAII guard that temporarily suspends macOS automatic period/quote/dash text substitution
/// during synthetic typing and restores exact prior user preferences on [`Drop`].
#[derive(Debug)]
pub struct PeriodSubstitutionGuard {
    active: bool,
    #[cfg(target_os = "macos")]
    restored_keys: Vec<(&'static std::ffi::CStr, bool)>,
}

impl PeriodSubstitutionGuard {
    /// Enters the guard if `text` contains substitution-sensitive sequences.
    #[must_use]
    pub fn enter_for_text(text: &str) -> Self {
        if !needs_period_substitution_guard(text) {
            return Self {
                active: false,
                #[cfg(target_os = "macos")]
                restored_keys: Vec::new(),
            };
        }
        Self::enter()
    }

    /// Unconditionally enters the text-substitution guard.
    #[must_use]
    pub fn enter() -> Self {
        #[cfg(target_os = "macos")]
        {
            let restored_keys = macos_prefs::suspend_auto_substitutions();
            Self {
                active: true,
                restored_keys,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self { active: true }
        }
    }

    /// Returns `true` if the guard was activated for this text injection.
    pub const fn is_active(&self) -> bool {
        self.active
    }
}

impl Drop for PeriodSubstitutionGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if self.active && !self.restored_keys.is_empty() {
            macos_prefs::restore_auto_substitutions(&self.restored_keys);
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_prefs {
    #![allow(unsafe_code)]

    use std::ffi::{CStr, c_char, c_void};
    use std::ptr::null;

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFBooleanRef = *const c_void;
    type CFTypeID = usize;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanFalse: CFBooleanRef;
        static kCFBooleanTrue: CFBooleanRef;
        static kCFPreferencesAnyApplication: CFStringRef;
        fn CFRelease(cf: CFTypeRef);
        fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
        fn CFBooleanGetTypeID() -> CFTypeID;
        fn CFBooleanGetValue(boolean: CFBooleanRef) -> bool;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> CFStringRef;
        fn CFPreferencesCopyAppValue(key: CFStringRef, application_id: CFStringRef) -> CFTypeRef;
        fn CFPreferencesSetAppValue(
            key: CFStringRef,
            value: CFTypeRef,
            application_id: CFStringRef,
        );
        fn CFPreferencesAppSynchronize(application_id: CFStringRef) -> bool;
    }

    const SUBSTITUTION_KEYS: &[&CStr] = &[
        c"NSAutomaticPeriodSubstitutionEnabled",
        c"NSAutomaticQuoteSubstitutionEnabled",
        c"NSAutomaticDashSubstitutionEnabled",
    ];

    pub(super) fn suspend_auto_substitutions() -> Vec<(&'static CStr, bool)> {
        let mut modified = Vec::new();
        for &key_cstr in SUBSTITUTION_KEYS {
            // SAFETY: Valid static NUL-terminated C string.
            let key_cf = unsafe {
                CFStringCreateWithCString(null(), key_cstr.as_ptr(), K_CF_STRING_ENCODING_UTF8)
            };
            if key_cf.is_null() {
                continue;
            }
            // SAFETY: Read-only CFPreferences query on `NSGlobalDomain` (`kCFPreferencesAnyApplication`).
            let prev = unsafe { CFPreferencesCopyAppValue(key_cf, kCFPreferencesAnyApplication) };
            let was_enabled = if prev.is_null() {
                false
            } else {
                // SAFETY: Verified non-null `CFTypeRef`.
                let enabled =
                    unsafe { CFGetTypeID(prev) == CFBooleanGetTypeID() && CFBooleanGetValue(prev) };
                // SAFETY: Owned result of `CFPreferencesCopyAppValue`.
                unsafe { CFRelease(prev) };
                enabled
            };
            if was_enabled {
                // SAFETY: Temporarily set preference to `false`; restored on Drop.
                unsafe {
                    CFPreferencesSetAppValue(key_cf, kCFBooleanFalse, kCFPreferencesAnyApplication);
                }
                modified.push((key_cstr, true));
            }
            // SAFETY: Owned `CFStringRef`.
            unsafe { CFRelease(key_cf) };
        }
        if !modified.is_empty() {
            // SAFETY: Flush updated global preferences.
            unsafe {
                let _ = CFPreferencesAppSynchronize(kCFPreferencesAnyApplication);
            }
        }
        modified
    }

    pub(super) fn restore_auto_substitutions(keys: &[(&'static CStr, bool)]) {
        for &(key_cstr, prev_val) in keys {
            // SAFETY: Valid static C string.
            let key_cf = unsafe {
                CFStringCreateWithCString(null(), key_cstr.as_ptr(), K_CF_STRING_ENCODING_UTF8)
            };
            if key_cf.is_null() {
                continue;
            }
            // SAFETY: Restore previous boolean preference value.
            unsafe {
                let val = if prev_val {
                    kCFBooleanTrue
                } else {
                    kCFBooleanFalse
                };
                CFPreferencesSetAppValue(key_cf, val, kCFPreferencesAnyApplication);
                CFRelease(key_cf);
            }
        }
        // SAFETY: Synchronize restored global preferences.
        unsafe {
            let _ = CFPreferencesAppSynchronize(kCFPreferencesAnyApplication);
        }
    }
}

/// Default lightweight pre-click pacing countdown duration in milliseconds (`ClickPacing`).
pub const DEFAULT_CLICK_PACING_MS: u32 = 800;

/// Medium-risk UI action keywords eligible for lightweight pre-click `ClickPacing` countdown
/// (where physical pointer motion or `Esc` immediately cancels before committing).
const CLICK_PACING_KEYWORDS: &[&str] = &[
    "overwrite",
    "uninstall",
    "reset",
    "sign out",
    "log out",
    "logout",
    "clear all",
    "restart",
    "shut down",
    "shutdown",
    "discard",
    "archive",
    "remove",
];

/// Returns `true` if `label` names a medium-risk target that benefits from lightweight
/// `ClickPacing` pre-click countdown before committing.
pub fn is_click_pacing_target(label: &str) -> bool {
    let lower = label.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    CLICK_PACING_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn period_substitution_guard_detects_sensitive_sequences_and_runs_raii() {
        assert!(!needs_period_substitution_guard("hello world"));
        assert!(needs_period_substitution_guard("hello  world"));
        assert!(needs_period_substitution_guard("say \"hi\""));
        assert!(needs_period_substitution_guard("git commit --amend"));

        let inactive = PeriodSubstitutionGuard::enter_for_text("plain");
        assert!(!inactive.is_active());
        drop(inactive);

        let active = PeriodSubstitutionGuard::enter_for_text("foo  bar --flag");
        assert!(active.is_active());
        drop(active);
    }

    #[test]
    fn click_pacing_matches_medium_risk_controls_without_flagging_benign_buttons() {
        assert!(is_click_pacing_target("Reset to Defaults"));
        assert!(is_click_pacing_target("Sign Out"));
        assert!(is_click_pacing_target("Overwrite existing file"));
        assert!(!is_click_pacing_target("Open"));
        assert!(!is_click_pacing_target("Next"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn win32_unicode_inputs_preserve_double_spaces_quotes_and_dashes_verbatim() {
        let tag = crate::SyntheticEventTag::from_nonce(0xABCD);
        let text = "a  b \"quoted\" --flag 'single' 中文";
        let inputs = crate::windows::build_unicode_inputs(text, tag);
        assert_eq!(inputs.len(), text.encode_utf16().count() * 2);
    }
}
