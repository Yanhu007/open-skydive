//! Windows native backend: Per-Monitor DPI v2, `WDA_EXCLUDEFROMCAPTURE` self-exclusion,
//! magic-tagged `SendInput`, and IME-immune `KEYEVENTF_UNICODE` surrogate-pair text injection.

#![allow(unsafe_code)]

use std::mem::size_of;

use skydive_proto::MouseButton;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VK_ADD,
    VK_BACK, VK_CONTROL, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
    VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_F10, VK_F11, VK_F12, VK_HOME,
    VK_LEFT, VK_LWIN, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
    VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_SUBTRACT, VK_TAB,
    VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW,
    HWND_TOPMOST, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    WDA_EXCLUDEFROMCAPTURE, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT,
};

use crate::held_key::KeyLatch;
use crate::magic_tag::SyntheticEventTag;
use crate::traits::{DragEvent, InputInjector, PlatformError};

/// Enables `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` for the current process.
pub fn enable_per_monitor_dpi_v2() -> bool {
    // SAFETY: Standard Win32 process-level DPI awareness call; returns 0 if already set.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0 }
}

/// Returns the current foreground window `HWND` as an opaque `isize` (0 if none).
pub fn capture_foreground_hwnd() -> isize {
    // SAFETY: Read-only Win32 query.
    unsafe { GetForegroundWindow() as isize }
}

/// Restores focus to a previously captured foreground `HWND` so `WebView2` startup never steals focus.
pub fn restore_foreground_hwnd(hwnd: isize) {
    if hwnd != 0 {
        // SAFETY: Best-effort Win32 focus restoration to the user's prior foreground window.
        unsafe {
            SetForegroundWindow(hwnd as HWND);
        }
    }
}

/// Excludes a native `HWND` (HUD pill or full-screen overlay) from OS screen capture
/// via `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`.
pub fn exclude_hwnd_from_capture(hwnd: isize) -> Result<(), PlatformError> {
    let raw_hwnd = hwnd as HWND;
    // SAFETY: Caller supplies a valid top-level HWND owned by the current process.
    let ok = unsafe { SetWindowDisplayAffinity(raw_hwnd, WDA_EXCLUDEFROMCAPTURE) };
    if ok == 0 {
        return Err(PlatformError::WindowExclusion(
            std::io::Error::last_os_error().to_string(),
        ));
    }
    Ok(())
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: HWND,
        dw_attribute: u32,
        pv_attribute: *const std::ffi::c_void,
        cb_attribute: u32,
    ) -> i32;
}

/// Strips non-client border/caption bits and disables Windows 11 DWM border & corner rounding
/// so transparent HUD/overlay windows never render a faint rectangular frame around their bounds.
#[allow(clippy::cast_possible_wrap)]
fn strip_dwm_frame_and_border(raw_hwnd: HWND) {
    const GWL_STYLE_IDX: i32 = -16;
    const WS_CAPTION_MASK: isize = 0x00C4_0000; // WS_BORDER | WS_DLGFRAME | WS_THICKFRAME
    const WS_EX_EDGE_MASK: isize = 0x0000_0300; // WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_DONOTROUND: u32 = 1;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

    // SAFETY: Caller supplies a valid top-level HWND owned by the current process.
    unsafe {
        let style = GetWindowLongPtrW(raw_hwnd, GWL_STYLE_IDX);
        SetWindowLongPtrW(raw_hwnd, GWL_STYLE_IDX, style & !WS_CAPTION_MASK);
        let ex_style = GetWindowLongPtrW(raw_hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(raw_hwnd, GWL_EXSTYLE, ex_style & !WS_EX_EDGE_MASK);
        let corner = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            raw_hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&corner).cast(),
            u32::try_from(size_of::<u32>()).unwrap_or(4),
        );
        let border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            raw_hwnd,
            DWMWA_BORDER_COLOR,
            std::ptr::from_ref(&border).cast(),
            u32::try_from(size_of::<u32>()).unwrap_or(4),
        );
    }
}

/// Applies non-activating topmost HUD styles (`WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`),
/// removes Windows 11 DWM border/frame artifacts, excludes the HUD `HWND` from OS screen capture,
/// and promotes it to topmost Z-order without stealing focus.
#[allow(clippy::cast_possible_wrap)]
pub fn apply_non_activating_hud_styles(hwnd: isize) -> Result<(), PlatformError> {
    let raw_hwnd = hwnd as HWND;
    let extra = (WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW) as isize;
    strip_dwm_frame_and_border(raw_hwnd);
    // SAFETY: Caller supplies a valid top-level HWND owned by the current process.
    unsafe {
        let current = GetWindowLongPtrW(raw_hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(raw_hwnd, GWL_EXSTYLE, current | extra);
        SetWindowPos(
            raw_hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        );
        ShowWindow(raw_hwnd, SW_SHOWNOACTIVATE);
    }
    exclude_hwnd_from_capture(hwnd)
}

/// Applies click-through full-screen overlay styles
/// (`WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOPMOST`),
/// removes Windows 11 DWM border/frame artifacts, excludes the overlay `HWND` from OS screen capture,
/// and promotes it to topmost Z-order without stealing focus.
#[allow(clippy::cast_possible_wrap)]
pub fn apply_click_through_overlay_styles(hwnd: isize) -> Result<(), PlatformError> {
    let raw_hwnd = hwnd as HWND;
    let extra = (WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOPMOST) as isize;
    strip_dwm_frame_and_border(raw_hwnd);
    // SAFETY: Caller supplies a valid top-level HWND owned by the current process.
    unsafe {
        let current = GetWindowLongPtrW(raw_hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(raw_hwnd, GWL_EXSTYLE, current | extra);
        SetWindowPos(
            raw_hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        );
        ShowWindow(raw_hwnd, SW_SHOWNOACTIVATE);
    }
    exclude_hwnd_from_capture(hwnd)
}

/// Encodes a UTF-8 string into `INPUT` key-down/key-up pairs, stamping every event with `tag`
/// in `dwExtraInfo`.
///
/// Uses `KEYEVENTF_UNICODE` for letters, CJK, Emoji, and general symbols (completely bypassing
/// active Windows CJK IMEs), while mapping ASCII digits `0–9` and arithmetic operators
/// (`*`, `+`, `-`, `/`) to virtual key codes so non-text UWP apps such as Windows Calculator
/// also accept them without IME interference.
pub fn build_unicode_inputs(text: &str, tag: SyntheticEventTag) -> Vec<INPUT> {
    let extra = tag.as_usize();
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let mut inputs = Vec::with_capacity(utf16.len() * 2);
    for code_unit in utf16 {
        if let Some(vk) = ascii_digit_or_math_vk(code_unit) {
            inputs.push(make_vk_input(vk, false, extra));
            inputs.push(make_vk_input(vk, true, extra));
        } else {
            inputs.push(make_unicode_input(code_unit, false, extra));
            inputs.push(make_unicode_input(code_unit, true, extra));
        }
    }
    inputs
}

const fn ascii_digit_or_math_vk(code_unit: u16) -> Option<u16> {
    match code_unit {
        0x30..=0x39 => Some(code_unit), // '0'..='9'
        0x2A => Some(VK_MULTIPLY),      // '*'
        0x2B => Some(VK_ADD),           // '+'
        0x2D => Some(VK_SUBTRACT),      // '-'
        0x2F => Some(VK_DIVIDE),        // '/'
        _ => None,
    }
}

/// Windows `SendInput`-backed [`InputInjector`] stamping `dwExtraInfo` with [`SyntheticEventTag`].
#[derive(Debug, Clone)]
pub struct Win32InputInjector {
    tag: SyntheticEventTag,
    held_key: KeyLatch,
}

impl Win32InputInjector {
    /// Creates a new Win32 input injector using `tag`.
    pub fn new(tag: SyntheticEventTag) -> Self {
        Self {
            tag,
            held_key: KeyLatch::default(),
        }
    }

    fn dispatch(inputs: &[INPUT]) -> Result<(), PlatformError> {
        if inputs.is_empty() {
            return Ok(());
        }
        let count = u32::try_from(inputs.len())
            .map_err(|_| PlatformError::InputInjection("input batch too large".to_owned()))?;
        let cb_size = i32::try_from(size_of::<INPUT>())
            .map_err(|_| PlatformError::InputInjection("invalid INPUT struct size".to_owned()))?;
        // SAFETY: `inputs` is a valid contiguous slice of `INPUT` structs with exact `cb_size`.
        let sent = unsafe { SendInput(count, inputs.as_ptr(), cb_size) };
        if sent != count {
            return Err(PlatformError::InputInjection(format!(
                "SendInput dispatched {sent}/{count} events: {}",
                std::io::Error::last_os_error()
            )));
        }
        Ok(())
    }
}

impl InputInjector for Win32InputInjector {
    fn event_tag(&self) -> SyntheticEventTag {
        self.tag
    }

    #[allow(clippy::cast_precision_loss)]
    fn cursor_position(&self) -> Result<Option<(f32, f32)>, PlatformError> {
        let mut point = POINT { x: 0, y: 0 };
        // SAFETY: GetCursorPos writes one POINT to this stack allocation.
        if unsafe { GetCursorPos(&raw mut point) } == 0 {
            return Err(PlatformError::InputInjection(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        Ok(Some((point.x as f32, point.y as f32)))
    }

    fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError> {
        Self::dispatch(&[absolute_move(x, y, self.tag)])
    }

    fn drag_event(&self, event: DragEvent) -> Result<(), PlatformError> {
        let extra = self.tag.as_usize();
        let input = match event {
            DragEvent::Press(x, y) => {
                let (x, y) = logical_to_win32_virtual_desktop(x, y);
                make_mouse_input(
                    x,
                    y,
                    0,
                    MOUSEEVENTF_MOVE
                        | MOUSEEVENTF_ABSOLUTE
                        | MOUSEEVENTF_VIRTUALDESK
                        | MOUSEEVENTF_LEFTDOWN,
                    extra,
                )
            }
            DragEvent::Move(x, y) => return self.move_cursor(x, y),
            DragEvent::Release(_) => make_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTUP, extra),
        };
        Self::dispatch(&[input])
    }

    fn click(&self, button: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
        if let Some((x, y)) = at {
            self.move_cursor(x, y)?;
        }
        let extra = self.tag.as_usize();
        let inputs = match button {
            MouseButton::Left => vec![
                make_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTDOWN, extra),
                make_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTUP, extra),
            ],
            MouseButton::Right => vec![
                make_mouse_input(0, 0, 0, MOUSEEVENTF_RIGHTDOWN, extra),
                make_mouse_input(0, 0, 0, MOUSEEVENTF_RIGHTUP, extra),
            ],
            MouseButton::Middle => vec![
                make_mouse_input(0, 0, 0, MOUSEEVENTF_MIDDLEDOWN, extra),
                make_mouse_input(0, 0, 0, MOUSEEVENTF_MIDDLEUP, extra),
            ],
            MouseButton::Double => vec![
                make_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTDOWN, extra),
                make_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTUP, extra),
                make_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTDOWN, extra),
                make_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTUP, extra),
            ],
        };
        Self::dispatch(&inputs)
    }

    #[allow(clippy::cast_sign_loss)]
    fn scroll(&self, dy: i32, _dx: i32) -> Result<(), PlatformError> {
        let input = make_mouse_input(0, 0, dy as u32, MOUSEEVENTF_WHEEL, self.tag.as_usize());
        Self::dispatch(&[input])
    }

    fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError> {
        const CHUNK_EVENTS: usize = 64;
        let inputs = build_unicode_inputs(text, self.tag);
        // Dispatch in 64-event (32-char) chunks with a brief 2 ms yield for long strings
        // so Win32 dialogs (Run/Notepad/Terminal) never drop characters from input queue overflow.
        if inputs.len() <= CHUNK_EVENTS {
            return Self::dispatch(&inputs);
        }
        for (idx, chunk) in inputs.chunks(CHUNK_EVENTS).enumerate() {
            if idx > 0 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Self::dispatch(chunk)?;
        }
        Ok(())
    }

    fn press_key(&self, key: &str) -> Result<(), PlatformError> {
        if let Some(vk) = map_key_name_to_vk(key) {
            let extra = self.tag.as_usize();
            return Self::dispatch(&[
                make_vk_input(vk, false, extra),
                make_vk_input(vk, true, extra),
            ]);
        }
        // Fallback: single printable Unicode character (e.g. `*`, `+`, `=`) via KEYEVENTF_UNICODE.
        if key.chars().count() == 1 {
            return self.inject_unicode_text(key);
        }
        Err(PlatformError::InputInjection(format!(
            "unmapped key `{key}`"
        )))
    }

    fn hold_key(&self, key: &str) -> Result<(), PlatformError> {
        let vk = map_key_name_to_vk(key)
            .ok_or_else(|| PlatformError::InputInjection(format!("unmapped key `{key}`")))?;
        self.held_key.press(vk, || {
            // SAFETY: The high bit reports a currently pressed virtual key.
            if unsafe { GetAsyncKeyState(i32::from(vk)) } < 0 {
                return Err(PlatformError::InputInjection("key already down".into()));
            }
            Self::dispatch(&[make_vk_input(vk, false, self.tag.as_usize())])
        })
    }

    fn hotkey(&self, keys: &[String]) -> Result<(), PlatformError> {
        let mut vks = Vec::with_capacity(keys.len());
        for k in keys {
            let vk = map_key_name_to_vk(k)
                .ok_or_else(|| PlatformError::InputInjection(format!("unmapped key `{k}`")))?;
            vks.push(vk);
        }
        let extra = self.tag.as_usize();
        let mut inputs = Vec::with_capacity(vks.len() * 2);
        for &vk in &vks {
            inputs.push(make_vk_input(vk, false, extra));
        }
        for &vk in vks.iter().rev() {
            inputs.push(make_vk_input(vk, true, extra));
        }
        Self::dispatch(&inputs)
    }

    fn release_all(&self) -> Result<(), PlatformError> {
        let extra = self.tag.as_usize();
        if self
            .held_key
            .release(|vk| Self::dispatch(&[make_vk_input(vk, true, extra)]))?
        {
            return Ok(());
        }
        let inputs = [
            make_vk_input(VK_SHIFT, true, extra),
            make_vk_input(VK_CONTROL, true, extra),
            make_vk_input(VK_MENU, true, extra),
            make_mouse_input(0, 0, 0, MOUSEEVENTF_LEFTUP, extra),
            make_mouse_input(0, 0, 0, MOUSEEVENTF_RIGHTUP, extra),
            make_mouse_input(0, 0, 0, MOUSEEVENTF_MIDDLEUP, extra),
        ];
        Self::dispatch(&inputs)
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn logical_to_win32_virtual_desktop(x: f32, y: f32) -> (i32, i32) {
    // SAFETY: `GetSystemMetrics` is a pure read-only Win32 query.
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2),
        )
    };
    let abs_x = (((x - vx as f32) / (vw - 1) as f32) * 65_535.0)
        .clamp(0.0, 65_535.0)
        .round() as i32;
    let abs_y = (((y - vy as f32) / (vh - 1) as f32) * 65_535.0)
        .clamp(0.0, 65_535.0)
        .round() as i32;
    (abs_x, abs_y)
}

fn absolute_move(x: f32, y: f32, tag: SyntheticEventTag) -> INPUT {
    let (abs_x, abs_y) = logical_to_win32_virtual_desktop(x, y);
    make_mouse_input(
        abs_x,
        abs_y,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        tag.as_usize(),
    )
}

fn make_mouse_input(dx: i32, dy: i32, mouse_data: u32, flags: u32, extra: usize) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: extra,
            },
        },
    }
}

fn make_unicode_input(code_unit: u16, key_up: bool, extra: usize) -> INPUT {
    let flags = if key_up {
        KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
    } else {
        KEYEVENTF_UNICODE
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: 0,
                wScan: code_unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: extra,
            },
        },
    }
}

fn make_vk_input(vk: u16, key_up: bool, extra: usize) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: extra,
            },
        },
    }
}

fn map_key_name_to_vk(key: &str) -> Option<u16> {
    match key.to_ascii_lowercase().as_str() {
        "return" | "enter" => Some(VK_RETURN),
        "tab" => Some(VK_TAB),
        "escape" | "esc" => Some(VK_ESCAPE),
        "space" => Some(VK_SPACE),
        "backspace" => Some(VK_BACK),
        "delete" | "del" => Some(VK_DELETE),
        "arrowup" | "up" => Some(VK_UP),
        "arrowdown" | "down" => Some(VK_DOWN),
        "arrowleft" | "left" => Some(VK_LEFT),
        "arrowright" | "right" => Some(VK_RIGHT),
        "home" => Some(VK_HOME),
        "end" => Some(VK_END),
        "pageup" => Some(VK_PRIOR),
        "pagedown" => Some(VK_NEXT),
        "shift" => Some(VK_SHIFT),
        "ctrl" | "control" | "cmdorctrl" => Some(VK_CONTROL),
        "alt" | "option" => Some(VK_MENU),
        "win" | "lwin" | "windows" | "super" | "meta" | "cmd" | "command" => Some(VK_LWIN),
        "rwin" => Some(VK_RWIN),
        "f1" => Some(VK_F1),
        "f2" => Some(VK_F2),
        "f3" => Some(VK_F3),
        "f4" => Some(VK_F4),
        "f5" => Some(VK_F5),
        "f6" => Some(VK_F6),
        "f7" => Some(VK_F7),
        "f8" => Some(VK_F8),
        "f9" => Some(VK_F9),
        "f10" => Some(VK_F10),
        "f11" => Some(VK_F11),
        "f12" => Some(VK_F12),
        "*" | "multiply" => Some(VK_MULTIPLY),
        "+" | "add" => Some(VK_ADD),
        "-" | "subtract" => Some(VK_SUBTRACT),
        "/" | "divide" => Some(VK_DIVIDE),
        "=" | "equal" => Some(VK_OEM_PLUS),
        "." | "period" => Some(VK_OEM_PERIOD),
        "," | "comma" => Some(VK_OEM_COMMA),
        "minus" => Some(VK_OEM_MINUS),
        "decimal" => Some(VK_DECIMAL),
        single if single.len() == 1 => {
            let b = single.as_bytes()[0];
            if b.is_ascii_alphanumeric() {
                Some(u16::from(b.to_ascii_uppercase()))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Restores and brings the first visible top-level desktop window whose title contains `query`
/// (case-insensitive) to the foreground (`< 10 ms`), using `AttachThreadInput` to reliably cross
/// Windows' foreground lock from a headless MCP process.
pub fn focus_window_by_title(query: &str) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW,
        GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOW, SWP_NOMOVE,
        SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos, ShowWindow,
        WS_EX_TOOLWINDOW,
    };
    use windows::core::BOOL;

    struct SearchState {
        needle: String,
        found: Option<HWND>,
    }

    #[allow(clippy::cast_sign_loss)]
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut SearchState) };
        if unsafe { !IsWindowVisible(hwnd).as_bool() } {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &raw mut rect) }.is_ok() {
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 120 || h < 80 {
                return BOOL(1);
            }
        }
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return BOOL(1);
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied > 0 {
            let title = String::from_utf16_lossy(&buf[..copied as usize]).to_lowercase();
            if title.contains(&state.needle) {
                state.found = Some(hwnd);
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    let mut state = SearchState {
        needle,
        found: None,
    };
    let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM((&raw mut state) as isize)) };
    let Some(hwnd) = state.found else {
        return false;
    };

    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if fg.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(fg, None)
        };
        let attached =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if GetForegroundWindow() != hwnd {
            // Generic Z-order promotion when Windows foreground lock blocks a headless process
            // from raising an occluded window above a full-screen foreground app.
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
            let _ = SetForegroundWindow(hwnd);
        }
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
        true
    }
}

/// Launches an application or OS URI (such as `ms-settings:about`) directly via Win32
/// `ShellExecuteW` without spawning intermediate `cmd.exe` or `explorer.exe` subprocesses.
pub fn shell_open_target(target: &str) -> Result<(), PlatformError> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt as _;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    let verb: Vec<u16> = OsStr::new("open")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let file: Vec<u16> = OsStr::new(target)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let hinst = unsafe {
        ShellExecuteW(
            Some(HWND::default()),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (hinst.0 as isize) <= 32 {
        return Err(PlatformError::InputInjection(format!(
            "ShellExecuteW failed for `{target}` (code {})",
            hinst.0 as isize
        )));
    }
    Ok(())
}

/// Returns the bounding rectangle `(left, top, right, bottom)` in screen pixels of the current
/// foreground window when it is a normal visible desktop window.
pub fn frontmost_window_rect() -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, IsIconic};

    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() || unsafe { IsIconic(hwnd).as_bool() } {
        return None;
    }
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &raw mut rect) }.is_err() {
        return None;
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w < 120 || h < 80 {
        return None;
    }
    Some((rect.left, rect.top, rect.right, rect.bottom))
}

/// Lists up to `limit` visible top-level desktop window titles (`< 2 ms`, excludes tool/tiny windows).
pub fn list_visible_window_titles(limit: usize) -> Vec<String> {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
        GetWindowTextW, IsWindowVisible, WS_EX_TOOLWINDOW,
    };
    use windows::core::BOOL;

    struct CollectState {
        titles: Vec<String>,
        limit: usize,
    }

    #[allow(clippy::cast_sign_loss)]
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut CollectState) };
        if state.titles.len() >= state.limit {
            return BOOL(0);
        }
        if unsafe { !IsWindowVisible(hwnd).as_bool() } {
            return BOOL(1);
        }
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &raw mut rect) }.is_ok()
            && ((rect.right - rect.left) < 120 || (rect.bottom - rect.top) < 80)
        {
            return BOOL(1);
        }
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return BOOL(1);
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied > 0 {
            let title = String::from_utf16_lossy(&buf[..copied as usize])
                .trim()
                .to_owned();
            if !title.is_empty() && !state.titles.contains(&title) {
                state.titles.push(title.chars().take(48).collect());
            }
        }
        BOOL(1)
    }

    let mut state = CollectState {
        titles: Vec::with_capacity(limit),
        limit,
    };
    let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM((&raw mut state) as isize)) };
    state.titles
}
