//! Windows accessibility hit-testing and frontmost window inspection backed by
//! `IUIAutomation` COM (covering UWP, Chromium, Electron, Office, and Win32) with
//! automatic Win32 fallback.

#![allow(unsafe_code)]

use skydive_proto::{InteractiveNode, RectPx};
use windows::Win32::Foundation::{HWND as WinHwnd, POINT as WinPoint};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize,
    SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayGetVartype,
};
use windows::Win32::System::Variant::VT_I4;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
    IUIAutomationLegacyIAccessiblePattern, IUIAutomationTextPattern, IUIAutomationValuePattern,
    TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_EditControlTypeId, UIA_HyperlinkControlTypeId,
    UIA_InvokePatternId, UIA_IsLegacyIAccessiblePatternAvailablePropertyId,
    UIA_LegacyIAccessiblePatternId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId,
    UIA_RadioButtonControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId,
    UIA_TextPatternId, UIA_TreeItemControlTypeId, UIA_ValuePatternId,
};
use windows::core::BSTR;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GA_ROOT, GUITHREADINFO, GWL_STYLE, GetAncestor, GetClassNameW,
    GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, STATE_SYSTEM_BUSY, WindowFromPoint,
};
use windows_sys::core::BOOL;

use crate::traits::{AccessibilityId, AccessibilityProvider, AccessibilitySnapshot, PlatformError};

/// Win32 `ES_PASSWORD` edit control style bit (`0x0020`).
const ES_PASSWORD_STYLE: i32 = 0x0020;

/// Maximum interactive child nodes collected per `inspect_frontmost` call.
const MAX_INSPECT_NODES: usize = 96;

/// Low-latency Windows accessibility provider backed by `IUIAutomation` COM with Win32 fallback.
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
        let px = x.round() as i32;
        let py = y.round() as i32;
        if let Some(node) = uia_element_at_point(px, py)
            .as_ref()
            .and_then(uia_elem_to_node)
        {
            return Ok(Some(node));
        }

        let pt = POINT { x: px, y: py };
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

        Ok(window_snapshot(fg))
    }

    fn inspect_button_window(
        &self,
    ) -> Result<(AccessibilitySnapshot, AccessibilityId), PlatformError> {
        // SAFETY: Read-only foreground query; the handle is never dereferenced.
        let fg = unsafe { GetForegroundWindow() };
        let id = window_id(fg)?;
        let snapshot = window_snapshot(fg);
        if window_id(unsafe { GetForegroundWindow() })? != id {
            return Err(PlatformError::WindowChanged);
        }
        Ok((snapshot, id))
    }

    fn foreground_window_identity(&self) -> Result<AccessibilityId, PlatformError> {
        // SAFETY: Read-only foreground query; never dereference the HWND.
        window_id(unsafe { GetForegroundWindow() })
    }

    fn focused_input_identity(&self) -> Result<(AccessibilityId, AccessibilityId), PlatformError> {
        let uia = create_uia().ok_or(PlatformError::WindowChanged)?;
        // SAFETY: Query the foreground input queue and UIA on this thread. Keep
        // only the host handle and copied runtime ID, not the COM interface.
        unsafe {
            let fg = GetForegroundWindow();
            let window = window_id(fg)?;
            let focused = uia
                .GetFocusedElement()
                .map_err(|_| PlatformError::WindowChanged)?;
            let runtime_id = runtime_id(&focused).ok_or(PlatformError::StaleTarget)?;
            let mut info = GUITHREADINFO {
                cbSize: u32::try_from(size_of::<GUITHREADINFO>()).expect("GUI thread info size"),
                ..Default::default()
            };
            if !focused.CurrentIsPassword().is_ok_and(|pw| !pw.as_bool())
                || !focused
                    .CurrentHasKeyboardFocus()
                    .is_ok_and(windows::core::BOOL::as_bool)
                || GetGUIThreadInfo(0, &raw mut info) == 0
                || info.hwndFocus.is_null()
                || GetAncestor(info.hwndFocus, GA_ROOT) != fg
                || window_id(GetForegroundWindow())? != window
            {
                return Err(PlatformError::WindowChanged);
            }
            Ok((
                window,
                AccessibilityId::Hosted {
                    handle: info.hwndFocus as usize,
                    runtime_id,
                },
            ))
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn identify_button(
        &self,
        window: &AccessibilityId,
        (x, y): (f32, f32),
        expected: &InteractiveNode,
    ) -> Result<AccessibilityId, PlatformError> {
        let point = POINT {
            x: x.round() as i32,
            y: y.round() as i32,
        };
        let AccessibilityId::Window { process_id, .. } = window else {
            return Err(PlatformError::WindowChanged);
        };
        // SAFETY: All window and UIA lookups are read-only on this thread.
        unsafe {
            let host = WindowFromPoint(point);
            let root = GetAncestor(host, GA_ROOT);
            if &window_id(root)? != window || root != GetForegroundWindow() {
                return Err(PlatformError::WindowChanged);
            }
            let hit = uia_element_at_point(point.x, point.y).ok_or(PlatformError::StaleTarget)?;
            if hit
                .CurrentProcessId()
                .ok()
                .and_then(|id| u32::try_from(id).ok())
                != Some(*process_id)
                || read_uia_node(&hit, true).as_ref() != Some(expected)
                || !hit.CurrentIsOffscreen().is_ok_and(|value| !value.as_bool())
            {
                return Err(PlatformError::StaleTarget);
            }
            let id = runtime_id(&hit).ok_or(PlatformError::StaleTarget)?;
            if &window_id(GetForegroundWindow())? != window
                || WindowFromPoint(point) != host
                || GetAncestor(host, GA_ROOT) != root
            {
                return Err(PlatformError::WindowChanged);
            }
            // UIA can reuse a runtime ID after a child HWND is destroyed.
            Ok(AccessibilityId::Hosted {
                handle: host as usize,
                runtime_id: id,
            })
        }
    }

    fn button_window_busy(&self, window: &AccessibilityId) -> Result<Option<bool>, PlatformError> {
        let AccessibilityId::Window { process_id, .. } = window else {
            return Err(PlatformError::WindowChanged);
        };
        let uia =
            create_uia().ok_or_else(|| PlatformError::Accessibility("UIA unavailable".into()))?;
        // SAFETY: Read only the current foreground root, checking its owner
        // before and after querying the optional legacy accessibility pattern.
        unsafe {
            let fg = GetForegroundWindow();
            if &window_id(fg)? != window {
                return Err(PlatformError::WindowChanged);
            }
            let root = uia
                .ElementFromHandle(WinHwnd(fg))
                .map_err(|_| PlatformError::WindowChanged)?;
            if root
                .CurrentProcessId()
                .ok()
                .and_then(|id| u32::try_from(id).ok())
                != Some(*process_id)
            {
                return Err(PlatformError::WindowChanged);
            }
            let available = root
                .GetCurrentPropertyValue(UIA_IsLegacyIAccessiblePatternAvailablePropertyId)
                .and_then(|value| bool::try_from(&value))
                .map_err(|_| {
                    PlatformError::Accessibility("Failed to query window activity support".into())
                })?;
            let busy = if available {
                let state = root
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                        UIA_LegacyIAccessiblePatternId,
                    )
                    .and_then(|pattern| pattern.CurrentState())
                    .map_err(|_| {
                        PlatformError::Accessibility("Failed to read window activity".into())
                    })?;
                Some(state & STATE_SYSTEM_BUSY != 0)
            } else {
                None
            };
            if &window_id(GetForegroundWindow())? != window {
                return Err(PlatformError::WindowChanged);
            }
            Ok(busy)
        }
    }

    fn frontmost_app_name(&self) -> Option<String> {
        // SAFETY: Read-only Win32 foreground window query (< 0.1 ms, never blocks on cross-process UIA).
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() {
            return None;
        }
        let name = query_process_exe_name(fg).unwrap_or_else(|| read_window_text(fg));
        if name.is_empty() { None } else { Some(name) }
    }

    fn is_focused_password(&self) -> bool {
        // SAFETY: Single-node `GetFocusedElement` check without full-window `FindAll` traversal.
        if let Some(uia) = create_uia()
            && let Ok(el) = unsafe { uia.GetFocusedElement() }
            && let Ok(is_pw) = unsafe { el.CurrentIsPassword() }
        {
            return is_pw.as_bool();
        }
        // Fallback to Win32 `ES_PASSWORD` style check on foreground HWND.
        // SAFETY: Read-only Win32 query.
        let fg = unsafe { GetForegroundWindow() };
        !fg.is_null() && hwnd_to_node(fg).is_some_and(|n| n.is_password)
    }

    #[allow(clippy::cast_possible_truncation)]
    fn try_background_invoke(&self, x: f32, y: f32) -> Result<bool, PlatformError> {
        let Some(uia) = create_uia() else {
            return Ok(false);
        };
        let pt = WinPoint {
            x: x.round() as i32,
            y: y.round() as i32,
        };
        // SAFETY: Read-only UIA hit-test followed by standard `InvokePattern::Invoke`.
        let Ok(el) = (unsafe { uia.ElementFromPoint(pt) }) else {
            return Ok(false);
        };
        let Ok(invoke) =
            (unsafe { el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) })
        else {
            return Ok(false);
        };
        match unsafe { invoke.Invoke() } {
            Ok(()) => Ok(true),
            Err(_) => Ok(false),
        }
    }

    fn try_background_set_value(&self, text: &str) -> Result<bool, PlatformError> {
        let Some(uia) = create_uia() else {
            return Ok(false);
        };
        // SAFETY: Queries focused element and guards against password or read-only controls.
        let Ok(el) = (unsafe { uia.GetFocusedElement() }) else {
            return Ok(false);
        };
        if unsafe { el.CurrentIsPassword() }.is_ok_and(windows::core::BOOL::as_bool) {
            return Err(PlatformError::InputInjection(
                "blocked UIA ValuePattern write on password control".to_owned(),
            ));
        }
        let Ok(val_pat) =
            (unsafe { el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) })
        else {
            return Ok(false);
        };
        if unsafe { val_pat.CurrentIsReadOnly() }.is_ok_and(windows::core::BOOL::as_bool) {
            return Ok(false);
        }
        let bstr = BSTR::from(text);
        match unsafe { val_pat.SetValue(&bstr) } {
            Ok(()) => Ok(true),
            Err(_) => Ok(false),
        }
    }
}

fn window_id(handle: HWND) -> Result<AccessibilityId, PlatformError> {
    let mut pid = 0;
    // SAFETY: Valid out-parameter; a missing or invalid window is rejected.
    if handle.is_null()
        || unsafe { GetWindowThreadProcessId(handle, &raw mut pid) } == 0
        || pid == 0
    {
        return Err(PlatformError::WindowChanged);
    }
    Ok(AccessibilityId::Window {
        handle: handle as usize,
        process_id: pid,
    })
}

fn window_snapshot(fg: HWND) -> AccessibilitySnapshot {
    let frontmost_app = query_process_exe_name(fg).unwrap_or_else(|| read_window_text(fg));
    let window_bounds = read_window_rect(fg).unwrap_or_default();
    let (focused_uia, mut nodes) = uia_inspect_window(fg);
    if nodes.is_empty() {
        let lparam = (&raw mut nodes) as LPARAM;
        // SAFETY: `EnumChildWindows` synchronously invokes `enum_child_proc` with `lparam`.
        unsafe {
            EnumChildWindows(fg, Some(enum_child_proc), lparam);
        }
    }
    AccessibilitySnapshot {
        frontmost_app,
        window_bounds,
        focused_element: focused_uia.or_else(|| hwnd_to_node(fg)),
        interactive_nodes: nodes,
    }
}

/// Copy the UIA runtime ID, not the apartment-local COM interface.
fn runtime_id(element: &IUIAutomationElement) -> Option<Vec<i32>> {
    struct OwnedArray(*mut SAFEARRAY);
    impl Drop for OwnedArray {
        fn drop(&mut self) {
            // SAFETY: GetRuntimeId transfers a non-null, unlocked array to the caller.
            unsafe {
                if let Err(err) = SafeArrayDestroy(self.0) {
                    tracing::warn!(%err, "could not release UIA runtime ID");
                }
            }
        }
    }
    // SAFETY: Validate dimensions, type and bounds before reading each i32.
    unsafe {
        let raw = element.GetRuntimeId().ok()?;
        if raw.is_null() {
            return None;
        }
        let array = OwnedArray(raw);
        if SafeArrayGetDim(array.0) != 1
            || SafeArrayGetVartype(array.0).ok()? != VT_I4
            || SafeArrayGetElemsize(array.0) as usize != size_of::<i32>()
        {
            return None;
        }
        let first = SafeArrayGetLBound(array.0, 1).ok()?;
        let last = SafeArrayGetUBound(array.0, 1).ok()?;
        if !(0..128).contains(&last.checked_sub(first)?) {
            return None;
        }
        let mut id = Vec::new();
        for index in first..=last {
            let mut part = 0_i32;
            SafeArrayGetElement(array.0, &raw const index, (&raw mut part).cast()).ok()?;
            id.push(part);
        }
        Some(id)
    }
}

fn create_uia() -> Option<IUIAutomation> {
    // SAFETY: Standard COM initialization on current thread (S_OK, S_FALSE, or RPC_E_CHANGED_MODE
    // all indicate COM is usable on this thread) followed by `CUIAutomation` instantiation.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()
    }
}

fn uia_element_at_point(x: i32, y: i32) -> Option<IUIAutomationElement> {
    let uia = create_uia()?;
    // SAFETY: `ElementFromPoint` is a read-only UIA COM call.
    unsafe { uia.ElementFromPoint(WinPoint { x, y }).ok() }
}

fn uia_inspect_window(fg: HWND) -> (Option<InteractiveNode>, Vec<InteractiveNode>) {
    let Some(uia) = create_uia() else {
        return (None, Vec::new());
    };
    // SAFETY: Read-only UIA COM queries on the foreground HWND.
    unsafe {
        let focused_el = uia.GetFocusedElement().ok();
        let focused = focused_el.as_ref().and_then(uia_elem_to_node);

        let mut nodes = Vec::new();
        let mut seen_texts = std::collections::HashSet::new();

        // Extract live document/terminal buffer text via `IUIAutomationTextPattern` /
        // `IUIAutomationValuePattern` on the focused non-password control (covers WindowsTerminal,
        // Notepad/RichEdit, code editors, and document panes whose buffer is not exposed as child `Text` nodes).
        if let Some(el) = &focused_el
            && let Some(text_node) = extract_element_document_text_node(el)
            && seen_texts.insert(text_node.name.clone())
        {
            nodes.push(text_node);
        }

        let Ok(root) = uia.ElementFromHandle(WinHwnd(fg)) else {
            return (focused, nodes);
        };
        let Ok(true_cond) = uia.CreateTrueCondition() else {
            return (focused, nodes);
        };
        let Ok(arr) = root.FindAll(TreeScope_Descendants, &true_cond) else {
            return (focused, nodes);
        };
        let len = arr.Length().unwrap_or(0).clamp(0, 512);
        for i in 0..len {
            if nodes.len() >= MAX_INSPECT_NODES {
                break;
            }
            if let Ok(el) = arr.GetElement(i)
                && let Some(node) = uia_elem_to_node(&el)
                && (!node.name.is_empty() || node.is_password)
            {
                if node.role == "Text" && !seen_texts.insert(node.name.clone()) {
                    continue;
                }
                nodes.push(node);
            }
        }
        (focused, nodes)
    }
}

/// Extracts up to the trailing `2048` characters from a non-password control exposing
/// `IUIAutomationTextPattern` (e.g., Windows Terminal, `RichEdit`, Word, browsers) or
/// `IUIAutomationValuePattern` (e.g., Notepad, single/multi-line edits).
fn extract_element_document_text_node(el: &IUIAutomationElement) -> Option<InteractiveNode> {
    const MAX_TAIL_CHARS: usize = 2048;

    // SAFETY: Read-only UIA COM property and pattern queries with explicit password guard.
    unsafe {
        if el
            .CurrentIsPassword()
            .is_ok_and(windows::core::BOOL::as_bool)
        {
            return None;
        }
        let raw_text = if let Ok(text_pat) =
            el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            && let Ok(range) = text_pat.DocumentRange()
            && let Ok(bstr) = range.GetText(-1)
        {
            bstr.to_string()
        } else if let Ok(val_pat) =
            el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            && let Ok(bstr) = val_pat.CurrentValue()
        {
            bstr.to_string()
        } else {
            return None;
        };

        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let tail = take_trailing_chars(trimmed, MAX_TAIL_CHARS);
        let rect = el.CurrentBoundingRectangle().unwrap_or_default();
        let width = u32::try_from(rect.right.saturating_sub(rect.left)).unwrap_or(0);
        let height = u32::try_from(rect.bottom.saturating_sub(rect.top)).unwrap_or(0);

        Some(InteractiveNode {
            role: "Text".to_owned(),
            name: tail,
            bounds: RectPx {
                x: rect.left,
                y: rect.top,
                width: width.max(1),
                height: height.max(1),
            },
            enabled: true,
            is_password: false,
        })
    }
}

fn take_trailing_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        return s.to_owned();
    }
    s.chars().skip(total - max_chars).collect()
}

fn uia_elem_to_node(el: &IUIAutomationElement) -> Option<InteractiveNode> {
    read_uia_node(el, false)
}

fn read_uia_node(el: &IUIAutomationElement, require_state: bool) -> Option<InteractiveNode> {
    // SAFETY: All calls are standard read-only `IUIAutomationElement` property getters.
    unsafe {
        let ctrl_type = el.CurrentControlType().ok()?;
        let is_text = ctrl_type.0 == UIA_TextControlTypeId.0;
        let rect = el.CurrentBoundingRectangle().ok()?;
        let width = u32::try_from(rect.right.saturating_sub(rect.left)).unwrap_or(0);
        let height = u32::try_from(rect.bottom.saturating_sub(rect.top)).unwrap_or(0);
        // Allow off-screen/below-the-fold read-only `Text` nodes so scrollable pages (Settings,
        // documents, dialogs) expose their full text via UIA without redundant scroll turns.
        if (width == 0 || height == 0) && !is_text {
            return None;
        }
        let role = control_type_name(ctrl_type.0).to_owned();
        let name = el
            .CurrentName()
            .map(|b| b.to_string())
            .unwrap_or_default()
            .trim()
            .to_owned();
        let enabled = el.CurrentIsEnabled();
        let is_password = el.CurrentIsPassword();
        if require_state && (enabled.is_err() || is_password.is_err()) {
            return None;
        }

        Some(InteractiveNode {
            role,
            name,
            bounds: RectPx {
                x: rect.left,
                y: rect.top,
                width,
                height,
            },
            enabled: enabled.map_or(true, windows::core::BOOL::as_bool),
            is_password: is_password.is_ok_and(windows::core::BOOL::as_bool),
        })
    }
}

fn control_type_name(id: i32) -> &'static str {
    if id == UIA_ButtonControlTypeId.0 {
        "Button"
    } else if id == UIA_EditControlTypeId.0 {
        "Edit"
    } else if id == UIA_TextControlTypeId.0 {
        "Text"
    } else if id == UIA_MenuItemControlTypeId.0 {
        "MenuItem"
    } else if id == UIA_CheckBoxControlTypeId.0 {
        "CheckBox"
    } else if id == UIA_ComboBoxControlTypeId.0 {
        "ComboBox"
    } else if id == UIA_TabItemControlTypeId.0 {
        "TabItem"
    } else if id == UIA_ListItemControlTypeId.0 {
        "ListItem"
    } else if id == UIA_TreeItemControlTypeId.0 {
        "TreeItem"
    } else if id == UIA_HyperlinkControlTypeId.0 {
        "Hyperlink"
    } else if id == UIA_RadioButtonControlTypeId.0 {
        "RadioButton"
    } else {
        "Control"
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_trailing_chars_preserves_unicode_and_caps_tail_length() {
        assert_eq!(take_trailing_chars("short", 10), "short");
        assert_eq!(
            take_trailing_chars("历史输出\n你好Skydive2026", 13),
            "你好Skydive2026"
        );
    }
}
