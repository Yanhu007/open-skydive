//! Windows low-level HID hook (`WH_MOUSE_LL` + `WH_KEYBOARD_LL`) enforcing `< 5 ms`
//! human input priority yield and unconditional double-`Esc` abort.

#![allow(unsafe_code)]

use std::ptr::null_mut;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
    PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_KEYDOWN, WM_MOUSEMOVE, WM_QUIT, WM_SYSKEYDOWN,
};

use crate::magic_tag::{RawInputEvent, SyntheticEventTag, YieldAction, YieldDetector};
use crate::traits::PlatformError;

type YieldCallback = Arc<dyn Fn(YieldAction) + Send + Sync>;

struct ActiveHookState {
    detector: YieldDetector,
    on_action: YieldCallback,
    last_physical_pt: Option<(i32, i32)>,
    last_injected_mouse_at: Option<Instant>,
    injected_left_down: bool,
    consecutive_physical_moves: u8,
    last_physical_move_at: Option<Instant>,
}

static HOOK_STATE: OnceLock<Mutex<Option<ActiveHookState>>> = OnceLock::new();

fn hook_state_cell() -> &'static Mutex<Option<ActiveHookState>> {
    HOOK_STATE.get_or_init(|| Mutex::new(None))
}

/// Active Windows low-level mouse & keyboard monitor running on a dedicated Win32 message thread.
///
/// Automatically unhooks and joins its background thread when dropped.
pub struct Win32PhysicalInputMonitor {
    thread_id: u32,
    join_handle: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for Win32PhysicalInputMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Win32PhysicalInputMonitor")
            .field("thread_id", &self.thread_id)
            .finish_non_exhaustive()
    }
}

impl Win32PhysicalInputMonitor {
    /// Starts the low-level mouse & keyboard hook thread, invoking `on_action` whenever
    /// untagged physical input or double-`Esc` is observed.
    pub fn start<F>(tag: SyntheticEventTag, on_action: F) -> Result<Self, PlatformError>
    where
        F: Fn(YieldAction) + Send + Sync + 'static,
    {
        {
            let mut guard = hook_state_cell()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some(ActiveHookState {
                detector: YieldDetector::new(tag),
                on_action: Arc::new(on_action),
                last_physical_pt: None,
                last_injected_mouse_at: None,
                injected_left_down: false,
                consecutive_physical_moves: 0,
                last_physical_move_at: None,
            });
        }

        let (tx, rx) = std::sync::mpsc::channel::<Result<u32, String>>();
        let join_handle = thread::Builder::new()
            .name("skydive-win32-input-hook".to_owned())
            .spawn(move || run_hook_loop(&tx))
            .map_err(|e| {
                PlatformError::InputInjection(format!("failed to spawn hook thread: {e}"))
            })?;

        let thread_id = rx
            .recv()
            .map_err(|_| PlatformError::InputInjection("hook thread exited early".to_owned()))?
            .map_err(PlatformError::InputInjection)?;

        Ok(Self {
            thread_id,
            join_handle: Some(join_handle),
        })
    }
}

impl Drop for Win32PhysicalInputMonitor {
    fn drop(&mut self) {
        // SAFETY: Posting `WM_QUIT` cleanly terminates `GetMessageW` on our hook thread.
        unsafe {
            PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
        let mut guard = hook_state_cell()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = None;
    }
}

fn run_hook_loop(ready_tx: &std::sync::mpsc::Sender<Result<u32, String>>) {
    // SAFETY: Installs process-owned low-level mouse/keyboard hooks and runs a standard Win32 message loop.
    unsafe {
        let tid = GetCurrentThreadId();
        let hmod = GetModuleHandleW(null_mut());
        let mouse_hook = SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), hmod, 0);
        if mouse_hook.is_null() {
            let _ = ready_tx.send(Err(format!(
                "SetWindowsHookExW(WH_MOUSE_LL) failed: {}",
                std::io::Error::last_os_error()
            )));
            return;
        }
        let kb_hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), hmod, 0);
        if kb_hook.is_null() {
            UnhookWindowsHookEx(mouse_hook);
            let _ = ready_tx.send(Err(format!(
                "SetWindowsHookExW(WH_KEYBOARD_LL) failed: {}",
                std::io::Error::last_os_error()
            )));
            return;
        }

        let _ = ready_tx.send(Ok(tid));

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&raw mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }

        UnhookWindowsHookEx(kb_hook);
        UnhookWindowsHookEx(mouse_hook);
    }
}

/// Win32 `LLMHF_INJECTED` flag on `MSLLHOOKSTRUCT.flags` indicating a software-injected pointer event.
const LLMHF_INJECTED: u32 = 0x0000_0001;

/// Win32 `LLKHF_INJECTED` flag on `KBDLLHOOKSTRUCT.flags` indicating a software-injected key event.
const LLKHF_INJECTED: u32 = 0x0000_0010;

/// Minimum physical pointer movement (px) on `WM_MOUSEMOVE` to ignore optical sensor micro-jitter
/// and virtual-display/remote cursor sync drift.
const PHYSICAL_MOVE_DEADZONE_PX: i32 = 24;

const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MOUSEWHEEL: u32 = 0x020A;

unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam != 0 {
        // SAFETY: Win32 guarantees `lparam` points to `MSLLHOOKSTRUCT` when `code >= 0`.
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let msg = u32::try_from(wparam).unwrap_or(0);
        if (info.flags & LLMHF_INJECTED) != 0 {
            sync_injected_pointer_position(msg, info.pt.x, info.pt.y);
        } else {
            let should_yield = match msg {
                WM_MOUSEMOVE => check_physical_move_exceeds_deadzone(info.pt.x, info.pt.y),
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL => true,
                _ => false,
            };
            if should_yield {
                dispatch_raw_event(RawInputEvent::Pointer {
                    source_tag: info.dwExtraInfo as u64,
                });
            }
        }
    }
    // SAFETY: Always chain to the next hook in the OS hook chain.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

fn sync_injected_pointer_position(msg: u32, x: i32, y: i32) {
    let mut guard = hook_state_cell()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(state) = guard.as_mut() {
        match msg {
            WM_LBUTTONDOWN => state.injected_left_down = true,
            WM_LBUTTONUP => state.injected_left_down = false,
            _ => {}
        }
        state.last_physical_pt = Some((x, y));
        state.last_injected_mouse_at = Some(Instant::now());
        state.consecutive_physical_moves = 0;
    }
}

fn check_physical_move_exceeds_deadzone(x: i32, y: i32) -> bool {
    let mut guard = hook_state_cell()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(state) = guard.as_mut() else {
        return false;
    };
    // During a drag every synthetic move restarts the rebound window.
    // Never let it mask physical takeover while the button is held.
    if state.injected_left_down {
        return true;
    }
    let now = Instant::now();
    // Ignore isolated cursor-sync rebounds emitted by remote/virtual display drivers right after
    // synthetic mouse injection.
    if state
        .last_injected_mouse_at
        .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(350))
    {
        state.last_physical_pt = Some((x, y));
        state.consecutive_physical_moves = 0;
        return false;
    }
    match state.last_physical_pt {
        None => {
            state.last_physical_pt = Some((x, y));
            state.last_physical_move_at = Some(now);
            state.consecutive_physical_moves = 0;
            false
        }
        Some((px, py)) => {
            let dx = x.saturating_sub(px).abs();
            let dy = y.saturating_sub(py).abs();
            if dx >= PHYSICAL_MOVE_DEADZONE_PX || dy >= PHYSICAL_MOVE_DEADZONE_PX {
                let is_continuous = state
                    .last_physical_move_at
                    .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(250));
                state.consecutive_physical_moves = if is_continuous {
                    state.consecutive_physical_moves.saturating_add(1)
                } else {
                    1
                };
                state.last_physical_move_at = Some(now);
                state.last_physical_pt = Some((x, y));
                // Require 2 consecutive physical move events to distinguish real human motion
                // (125-1000 Hz) from a single isolated OS/RDP cursor jump.
                state.consecutive_physical_moves >= 2
            } else {
                false
            }
        }
    }
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam != 0 {
        let msg = u32::try_from(wparam).unwrap_or(0);
        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            // SAFETY: Win32 guarantees `lparam` points to `KBDLLHOOKSTRUCT` when `code >= 0`.
            let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            if (info.flags & LLKHF_INJECTED) == 0 {
                let is_escape = info.vkCode == u32::from(VK_ESCAPE);
                dispatch_raw_event(RawInputEvent::KeyDown {
                    source_tag: info.dwExtraInfo as u64,
                    is_escape,
                });
            }
        }
    }
    // SAFETY: Always chain to the next hook in the OS hook chain.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

fn dispatch_raw_event(event: RawInputEvent) {
    let callback_and_action = {
        let mut guard = hook_state_cell()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.as_mut().map(|state| {
            let action = state.detector.observe(event, Instant::now());
            (action, Arc::clone(&state.on_action))
        })
    };
    if let Some((action, cb)) = callback_and_action
        && action != YieldAction::IgnoreSynthetic
    {
        cb(action);
    }
}
