//! Fast `< 1 ms` Windows accessibility hit-testing and frontmost window inspection.

#![allow(unsafe_code)]

use skydive_proto::{InteractiveNode, RectPx};
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint,
};
use windows_sys::core::BOOL;

use crate::traits::{AccessibilityProvider, AccessibilitySnapshot, PlatformError};

/// Win32 `ES_PASSWORD` edit control style bit (`0x0020`).
const ES_PASSWORD_STYLE: i32 = 0x0020;

/// Maximum interactive child nodes collected per `inspect_frontmost` call.
const MAX_INSPECT_NODES: usize = 64;

/// Low-latency Windows accessibility provider backed by Win32 window hierarchy & control queries.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32AccessibilityProvider;

impl Win32AccessibilityProvider {
    /// Creates a new Windows accessibility provider.
    pub const fn new() -> Self {
        Self
    }
}

impl AccessibilityProvider for Win32AccessibilityProvider {
    #[allow(clippy::cast_possible_truncation)]
    fn element_at_point(&self, x: f32, y: f32) -> Result<Option<InteractiveNode>, PlatformError> {
        let pt = POINT {
            x: x.round() as i32,
            y: y.round() as i32,
        };
        // SAFETY: `WindowFromPoint` is a read-only Win32 hit-test returning a window handle or null.
        let hwnd = unsafe { WindowFromPoint(pt) };
        if hwnd.is_null() {
            return Ok(None);
        }
        Ok(hwnd_to_node(hwnd))
    }

    fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
        // SAFETY: `GetForegroundWindow` is a read-only Win32 query.
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() {
            return Ok(AccessibilitySnapshot::default());
        }

        let frontmost_app = query_process_exe_name(fg).unwrap_or_else(|| read_window_text(fg));
        let window_bounds = read_window_rect(fg).unwrap_or_default();

        let mut nodes: Vec<InteractiveNode> = Vec::new();
        let lparam = (&raw mut nodes) as LPARAM;
        // SAFETY: `EnumChildWindows` synchronously invokes `enum_child_proc` with `lparam`.
        unsafe {
            EnumChildWindows(fg, Some(enum_child_proc), lparam);
        }

        let focused_element = hwnd_to_node(fg);
        Ok(AccessibilitySnapshot {
            frontmost_app,
            window_bounds,
            focused_element,
            interactive_nodes: nodes,
        })
    }
}

unsafe extern "system" fn enum_child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list_ptr = lparam as *mut Vec<InteractiveNode>;
    if list_ptr.is_null() {
        return 0;
    }
    // SAFETY: `list_ptr` is uniquely borrowed during synchronous `EnumChildWindows`.
    let list = unsafe { &mut *list_ptr };
    if list.len() >= MAX_INSPECT_NODES {
        return 0;
    }
    // SAFETY: Read-only visibility check.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return 1;
    }
    if let Some(node) = hwnd_to_node(hwnd)
        && (!node.name.is_empty() || node.is_password)
    {
        list.push(node);
    }
    1
}

fn hwnd_to_node(hwnd: HWND) -> Option<InteractiveNode> {
    let bounds = read_window_rect(hwnd)?;
    let role = read_class_name(hwnd);
    let name = read_window_text(hwnd);
    // SAFETY: Read-only Win32 window state queries.
    let enabled = unsafe { IsWindowEnabled(hwnd) } != 0;
    // SAFETY: Read-only Win32 style query.
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) };
    let role_lower = role.to_ascii_lowercase();
    let is_password = (role_lower.contains("edit") && (style & ES_PASSWORD_STYLE) != 0)
        || role_lower.contains("password");

    Some(InteractiveNode {
        role,
        name,
        bounds,
        enabled,
        is_password,
    })
}

fn read_window_rect(hwnd: HWND) -> Option<RectPx> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rect` is valid stack memory.
    if unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
        return None;
    }
    Some(RectPx {
        x: rect.left,
        y: rect.top,
        width: u32::try_from(rect.right.saturating_sub(rect.left)).unwrap_or(0),
        height: u32::try_from(rect.bottom.saturating_sub(rect.top)).unwrap_or(0),
    })
}

fn read_window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: `buf` has 256 UTF-16 code units.
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 256) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..usize::try_from(len).unwrap_or(0)])
}

fn read_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: `buf` has 128 UTF-16 code units.
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), 128) };
    if len <= 0 {
        return "Window".to_owned();
    }
    String::from_utf16_lossy(&buf[..usize::try_from(len).unwrap_or(0)])
}

fn query_process_exe_name(hwnd: HWND) -> Option<String> {
    let mut pid: u32 = 0;
    // SAFETY: Read-only Win32 PID query.
    unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    if pid == 0 {
        return None;
    }
    // SAFETY: Opens limited query handle and closes it immediately after reading path.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 512];
        let mut size = u32::try_from(buf.len()).unwrap_or(512);
        let ok =
            QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &raw mut size);
        CloseHandle(handle);
        if ok == 0 || size == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        let exe = full.rsplit('\\').next().unwrap_or(&full);
        let stem = exe.strip_suffix(".exe").unwrap_or(exe);
        Some(stem.to_owned())
    }
}
