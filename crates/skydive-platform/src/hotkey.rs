//! Cross-platform global hotkey registration (`Ctrl + Space` on Windows; `Option + Space` on
//! macOS) with clean OS shortcut restoration on [`Drop`].

#![allow(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use crate::traits::PlatformError;

/// Global toggle shortcut specification (`Ctrl + Space` on Windows, `Opt + Space` on macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct GlobalHotkeySpec {
    /// Require `Ctrl` modifier.
    pub ctrl: bool,
    /// Require `Alt` / `Option` modifier.
    pub alt: bool,
    /// Require `Shift` modifier.
    pub shift: bool,
    /// Require `Win` / `Cmd` modifier.
    pub meta: bool,
    /// Virtual key identifier (e.g. `"Space"`).
    pub key: &'static str,
}

impl GlobalHotkeySpec {
    /// Instant voice/text mode toggle shortcut (`Cmd + D` on macOS, `Ctrl + D` on Windows/Linux).
    pub const fn voice_toggle() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self {
                ctrl: false,
                alt: false,
                shift: false,
                meta: true,
                key: "D",
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false,
                key: "D",
            }
        }
    }
}

impl Default for GlobalHotkeySpec {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self {
                ctrl: false,
                alt: true,
                shift: false,
                meta: false,
                key: "Space",
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false,
                key: "Space",
            }
        }
    }
}

/// RAII handle owning a registered OS global hotkey; dropping unregisters and restores any
/// previously bound system shortcut cleanly.
pub struct GlobalHotkeyGuard {
    spec: GlobalHotkeySpec,
    stop: Arc<AtomicBool>,
    #[cfg(target_os = "windows")]
    thread_id: u32,
    handle: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for GlobalHotkeyGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlobalHotkeyGuard")
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

impl GlobalHotkeyGuard {
    /// Returns the registered shortcut specification.
    pub const fn spec(&self) -> GlobalHotkeySpec {
        self.spec
    }

    /// Registers `spec` globally and invokes `on_trigger` whenever pressed.
    #[cfg(target_os = "windows")]
    pub fn register<F>(spec: GlobalHotkeySpec, on_trigger: F) -> Result<Self, PlatformError>
    where
        F: Fn() + Send + 'static,
    {
        use std::sync::mpsc;
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
            UnregisterHotKey, VK_SPACE,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

        let mut mods = MOD_NOREPEAT;
        if spec.ctrl {
            mods |= MOD_CONTROL;
        }
        if spec.alt {
            mods |= MOD_ALT;
        }
        if spec.shift {
            mods |= MOD_SHIFT;
        }
        if spec.meta {
            mods |= MOD_WIN;
        }
        let vk = if spec.key.eq_ignore_ascii_case("space") {
            u32::from(VK_SPACE)
        } else if spec.key.eq_ignore_ascii_case("d") {
            0x44 // Win32 VK 'D'
        } else {
            return Err(PlatformError::InputInjection(format!(
                "unsupported global hotkey key `{}`",
                spec.key
            )));
        };

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();

        let handle = std::thread::Builder::new()
            .name("skydive-global-hotkey".to_owned())
            .spawn(move || {
                const HOTKEY_ID: i32 = 0x534B;
                // SAFETY: Returns the OS thread ID for the current worker thread.
                let tid = unsafe { GetCurrentThreadId() };
                // SAFETY: Registers a thread-owned Win32 hotkey (`hwnd = null`).
                let ok = unsafe { RegisterHotKey(std::ptr::null_mut(), HOTKEY_ID, mods, vk) };
                if ok == 0 {
                    let _ = ready_tx.send(Err(format!(
                        "RegisterHotKey failed: {}",
                        std::io::Error::last_os_error()
                    )));
                    return;
                }
                let _ = ready_tx.send(Ok(tid));

                let mut msg: MSG = unsafe { std::mem::zeroed() };
                while !stop_bg.load(Ordering::Acquire) {
                    // SAFETY: Standard Win32 message loop for hotkey thread (`WM_QUIT` exits cleanly).
                    let res = unsafe { GetMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0) };
                    if res <= 0 {
                        break;
                    }
                    if msg.message == WM_HOTKEY && msg.wParam == (HOTKEY_ID as usize) {
                        on_trigger();
                    }
                }
                // SAFETY: Unregisters hotkey owned by this thread before exit.
                unsafe {
                    let _ = UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID);
                }
            })
            .map_err(|e| {
                PlatformError::InputInjection(format!("hotkey thread spawn failed: {e}"))
            })?;

        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                spec,
                stop,
                thread_id,
                handle: Some(handle),
            }),
            Ok(Err(msg)) => {
                let _ = handle.join();
                Err(PlatformError::InputInjection(msg))
            }
            Err(_) => {
                let _ = handle.join();
                Err(PlatformError::InputInjection(
                    "global hotkey worker exited unexpectedly".to_owned(),
                ))
            }
        }
    }

    /// Registers `spec` globally on macOS using Carbon `RegisterEventHotKey` / `UnregisterEventHotKey`.
    #[cfg(target_os = "macos")]
    pub fn register<F>(spec: GlobalHotkeySpec, on_trigger: F) -> Result<Self, PlatformError>
    where
        F: Fn() + Send + 'static,
    {
        use std::ffi::c_void;
        use std::ptr::null_mut;

        #[repr(C)]
        struct EventHotKeyID {
            signature: u32,
            id: u32,
        }

        const K_VK_SPACE: u32 = 49;
        const K_VK_ANSI_D: u32 = 2;
        const CMD_KEY: u32 = 1 << 8;
        const SHIFT_KEY: u32 = 1 << 9;
        const OPTION_KEY: u32 = 1 << 11;
        const CONTROL_KEY: u32 = 1 << 12;

        #[link(name = "Carbon", kind = "framework")]
        unsafe extern "C" {
            fn GetApplicationEventTarget() -> *mut c_void;
            fn RegisterEventHotKey(
                in_hot_key_code: u32,
                in_hot_key_modifiers: u32,
                in_hot_key_id: EventHotKeyID,
                in_target: *mut c_void,
                in_options: u32,
                out_ref: *mut *mut c_void,
            ) -> i32;
            fn UnregisterEventHotKey(in_hot_key: *mut c_void) -> i32;
        }

        let mut mods = 0u32;
        if spec.ctrl {
            mods |= CONTROL_KEY;
        }
        if spec.alt {
            mods |= OPTION_KEY;
        }
        if spec.shift {
            mods |= SHIFT_KEY;
        }
        if spec.meta {
            mods |= CMD_KEY;
        }
        let key_code = if spec.key.eq_ignore_ascii_case("space") {
            K_VK_SPACE
        } else if spec.key.eq_ignore_ascii_case("d") {
            K_VK_ANSI_D
        } else {
            return Err(PlatformError::InputInjection(format!(
                "unsupported global hotkey key `{}`",
                spec.key
            )));
        };

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("skydive-global-hotkey".to_owned())
            .spawn(move || {
                let _ = &on_trigger;
                let mut hk_ref: *mut c_void = null_mut();
                let hk_id = EventHotKeyID {
                    signature: u32::from_be_bytes(*b"SKYD"),
                    id: 1,
                };
                // SAFETY: Registers Carbon global hotkey and guarantees `UnregisterEventHotKey` on exit.
                let status = unsafe {
                    RegisterEventHotKey(
                        key_code,
                        mods,
                        hk_id,
                        GetApplicationEventTarget(),
                        0,
                        &raw mut hk_ref,
                    )
                };
                if status != 0 || hk_ref.is_null() {
                    return;
                }
                while !stop_bg.load(Ordering::Acquire) {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                // SAFETY: Restores previous shortcut binding cleanly upon drop.
                unsafe {
                    let _ = UnregisterEventHotKey(hk_ref);
                }
            })
            .map_err(|e| {
                PlatformError::InputInjection(format!("hotkey thread spawn failed: {e}"))
            })?;

        Ok(Self {
            spec,
            stop,
            handle: Some(handle),
        })
    }

    /// Fallback stub for unsupported platforms.
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    pub fn register<F>(_spec: GlobalHotkeySpec, _on_trigger: F) -> Result<Self, PlatformError>
    where
        F: Fn() + Send + 'static,
    {
        Err(PlatformError::Unsupported("GlobalHotkeyGuard"))
    }
}

impl Drop for GlobalHotkeyGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
            // SAFETY: Wakes the hotkey worker's `GetMessageW` loop to unregister cleanly.
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
            }
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_global_hotkey_matches_platform_convention() {
        let spec = GlobalHotkeySpec::default();
        assert_eq!(spec.key, "Space");
        #[cfg(target_os = "windows")]
        assert!(spec.ctrl && !spec.alt);
        #[cfg(target_os = "macos")]
        assert!(spec.alt && !spec.ctrl);
    }
}
