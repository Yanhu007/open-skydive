//! macOS native accessibility hit-testing and frontmost window inspection backed by
//! `ApplicationServices` (`AXUIElement`).

#![allow(unsafe_code)]

use std::collections::VecDeque;
use std::ffi::{CStr, c_char, c_void};
use std::ptr::null;

use skydive_proto::{InteractiveNode, RectPx};

use crate::macos_capture::{CGPoint, CGSize};
use crate::traits::{AccessibilityId, AccessibilityProvider, AccessibilitySnapshot, PlatformError};

type AXUIElementRef = *const c_void;
type AXValueRef = *const c_void;
type AXError = i32;
type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFBooleanRef = *const c_void;
type CFTypeID = usize;

const K_AX_ERROR_SUCCESS: AXError = 0;
const K_AX_ERROR_INVALID_UI_ELEMENT: AXError = -25_202;
const K_AX_ERROR_ATTRIBUTE_UNSUPPORTED: AXError = -25_205;
const K_AX_ERROR_NO_VALUE: AXError = -25_212;
const K_AX_VALUE_CGPOINT_TYPE: u32 = 1;
const K_AX_VALUE_CGSIZE_TYPE: u32 = 2;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

/// Maximum interactive nodes collected per `inspect_frontmost` call.
const MAX_INSPECT_NODES: usize = 64;
/// Maximum BFS traversal depth inside the frontmost window (covers Electron/WebView trees).
const MAX_TRAVERSAL_DEPTH: usize = 8;
/// Maximum AX nodes visited per `inspect_frontmost` call to keep latency bounded.
const MAX_VISITED_NODES: usize = 512;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCopyElementAtPosition(
        application: AXUIElementRef,
        x: f32,
        y: f32,
        element: *mut AXUIElementRef,
    ) -> AXError;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> AXError;
    fn AXValueGetValue(value: AXValueRef, the_type: u32, value_ptr: *mut c_void) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: CFBooleanRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
    fn CFStringGetTypeID() -> CFTypeID;
    fn CFBooleanGetTypeID() -> CFTypeID;
    fn CFArrayGetTypeID() -> CFTypeID;
    fn CFBooleanGetValue(boolean: CFBooleanRef) -> bool;
    fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: isize) -> *const c_void;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
}

/// RAII wrapper around an owned CoreFoundation / `AXUIElement` reference.
struct OwnedCf(CFTypeRef);

impl OwnedCf {
    fn from_raw(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    const fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for OwnedCf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `OwnedCf` holds a retained CoreFoundation reference.
            unsafe { CFRelease(self.0) };
        }
    }
}

/// An owned AX reference used only for identity and liveness, never for dispatch.
pub struct AxIdentity(OwnedCf);

// SAFETY: Retained AX references are immutable. Uses are limited to CFEqual,
// read-only AXRole / AXElementBusy lookups and CFRelease; no action is exposed.
unsafe impl Send for AxIdentity {}
unsafe impl Sync for AxIdentity {}

impl PartialEq for AxIdentity {
    fn eq(&self, other: &Self) -> bool {
        // SAFETY: Both non-null CF references remain owned for the comparison.
        unsafe { CFEqual(self.0.as_ptr(), other.0.as_ptr()) != 0 }
    }
}

impl Eq for AxIdentity {}

impl std::fmt::Debug for AxIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AxIdentity(..)")
    }
}

fn cf_str(s: &CStr) -> Option<OwnedCf> {
    // SAFETY: `s` is a valid NUL-terminated C string.
    let ptr = unsafe { CFStringCreateWithCString(null(), s.as_ptr(), K_CF_STRING_ENCODING_UTF8) };
    OwnedCf::from_raw(ptr)
}

fn copy_ax_attr(el: AXUIElementRef, attr: &CStr) -> Option<OwnedCf> {
    copy_ax_attr_result(el, attr).ok().flatten()
}

fn copy_ax_attr_result(el: AXUIElementRef, attr: &CStr) -> Result<Option<OwnedCf>, AXError> {
    let Some(key) = cf_str(attr) else {
        return Ok(None);
    };
    let mut out: CFTypeRef = null();
    // SAFETY: `el` and `key` are valid non-null CF/AX references.
    let err = unsafe { AXUIElementCopyAttributeValue(el, key.as_ptr(), &raw mut out) };
    if err != K_AX_ERROR_SUCCESS {
        return Err(err);
    }
    Ok(OwnedCf::from_raw(out))
}

fn cf_to_string(val: CFTypeRef) -> Option<String> {
    if val.is_null() {
        return None;
    }
    // SAFETY: Read-only CFTypeID comparison before calling `CFStringGetCString`.
    let is_str = unsafe { CFGetTypeID(val) == CFStringGetTypeID() };
    if !is_str {
        return None;
    }
    let mut buf = [0i8; 512];
    // SAFETY: `val` is verified to be a `CFStringRef`, `buf` is 512 bytes.
    let ok = unsafe {
        CFStringGetCString(
            val,
            buf.as_mut_ptr(),
            isize::try_from(buf.len()).unwrap_or(512),
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if !ok {
        return None;
    }
    // SAFETY: `CFStringGetCString` NUL-terminates `buf` on success.
    let cstr = unsafe { CStr::from_ptr(buf.as_ptr()) };
    Some(cstr.to_string_lossy().into_owned())
}

fn copy_ax_string(el: AXUIElementRef, attr: &CStr) -> Option<String> {
    let val = copy_ax_attr(el, attr)?;
    cf_to_string(val.as_ptr())
}

fn copy_ax_bool(el: AXUIElementRef, attr: &CStr) -> Option<bool> {
    let val = copy_ax_attr(el, attr)?;
    cf_bool(&val)
}

fn cf_bool(val: &OwnedCf) -> Option<bool> {
    // SAFETY: Verify `CFBoolean` type ID before calling `CFBooleanGetValue`.
    let is_bool = unsafe { CFGetTypeID(val.as_ptr()) == CFBooleanGetTypeID() };
    if !is_bool {
        return None;
    }
    // SAFETY: Verified `CFBooleanRef`.
    Some(unsafe { CFBooleanGetValue(val.as_ptr()) })
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn copy_ax_bounds(el: AXUIElementRef) -> Option<RectPx> {
    let pos_val = copy_ax_attr(el, c"AXPosition")?;
    let size_val = copy_ax_attr(el, c"AXSize")?;
    let mut pt = CGPoint::default();
    let mut sz = CGSize::default();
    // SAFETY: `AXValueGetValue` validates the wrapped type internally before writing.
    let ok_pt = unsafe {
        AXValueGetValue(
            pos_val.as_ptr(),
            K_AX_VALUE_CGPOINT_TYPE,
            (&raw mut pt).cast::<c_void>(),
        )
    };
    // SAFETY: Same as above for `CGSize`.
    let ok_sz = unsafe {
        AXValueGetValue(
            size_val.as_ptr(),
            K_AX_VALUE_CGSIZE_TYPE,
            (&raw mut sz).cast::<c_void>(),
        )
    };
    if !ok_pt || !ok_sz {
        return None;
    }
    Some(RectPx {
        x: pt.x.round() as i32,
        y: pt.y.round() as i32,
        width: sz.width.round().max(0.0) as u32,
        height: sz.height.round().max(0.0) as u32,
    })
}

fn is_password_element(role: &str, subrole: Option<&str>) -> bool {
    role == "AXSecureTextField" || subrole == Some("AXSecureTextField")
}

fn is_interactive_role(role: &str) -> bool {
    matches!(
        role,
        "AXButton"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXPopUpButton"
            | "AXComboBox"
            | "AXTextField"
            | "AXSecureTextField"
            | "AXTextArea"
            | "AXLink"
            | "AXMenuItem"
            | "AXMenuButton"
            | "AXTabGroup"
            | "AXSlider"
            | "AXSwitch"
            | "AXDisclosureTriangle"
            | "AXRow"
            | "AXCell"
    )
}

fn ax_element_to_node(el: AXUIElementRef) -> InteractiveNode {
    let role = copy_ax_string(el, c"AXRole").unwrap_or_else(|| "AXUnknown".to_owned());
    let subrole = copy_ax_string(el, c"AXSubrole");
    let is_password = is_password_element(&role, subrole.as_deref());
    let name = copy_ax_string(el, c"AXTitle")
        .filter(|s| !s.is_empty())
        .or_else(|| copy_ax_string(el, c"AXDescription").filter(|s| !s.is_empty()))
        .or_else(|| {
            if is_password {
                None
            } else {
                copy_ax_string(el, c"AXValue").filter(|s| !s.is_empty() && s.len() <= 80)
            }
        })
        .unwrap_or_default();
    let bounds = copy_ax_bounds(el).unwrap_or_default();
    let enabled = copy_ax_bool(el, c"AXEnabled").unwrap_or(true);

    InteractiveNode {
        role,
        name,
        bounds,
        enabled,
        is_password,
    }
}

/// Low-latency macOS accessibility provider backed by `AXUIElement`.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacOsAccessibilityProvider;

impl MacOsAccessibilityProvider {
    /// Creates a new macOS accessibility provider.
    pub const fn new() -> Self {
        Self
    }

    /// Returns `true` if macOS Accessibility TCC permission is currently granted.
    pub fn is_trusted() -> bool {
        // SAFETY: Read-only ApplicationServices trust check.
        unsafe { AXIsProcessTrusted() }
    }

    fn hit(x: f32, y: f32) -> Result<Option<OwnedCf>, PlatformError> {
        if !Self::is_trusted() {
            return Err(PlatformError::Accessibility(
                "macOS Accessibility permission not granted (System Settings -> Privacy & Security -> Accessibility)".to_owned(),
            ));
        }

        // SAFETY: `AXUIElementCreateSystemWide` returns an owned `AXUIElementRef`.
        let sys = OwnedCf::from_raw(unsafe { AXUIElementCreateSystemWide() }).ok_or_else(|| {
            PlatformError::Accessibility("AXUIElementCreateSystemWide returned null".to_owned())
        })?;

        let mut hit: AXUIElementRef = null();
        // SAFETY: `sys` is valid and `hit` is a valid out-pointer.
        let err = unsafe { AXUIElementCopyElementAtPosition(sys.as_ptr(), x, y, &raw mut hit) };
        if err != K_AX_ERROR_SUCCESS {
            return Ok(None);
        }
        Ok(OwnedCf::from_raw(hit))
    }

    fn snapshot(
        require_focus: bool,
    ) -> Result<(AccessibilitySnapshot, Option<OwnedCf>), PlatformError> {
        if !Self::is_trusted() {
            return Err(PlatformError::Accessibility(
                "macOS Accessibility permission not granted".to_owned(),
            ));
        }

        // SAFETY: `AXUIElementCreateSystemWide` returns an owned `AXUIElementRef`.
        let sys = OwnedCf::from_raw(unsafe { AXUIElementCreateSystemWide() }).ok_or_else(|| {
            PlatformError::Accessibility("AXUIElementCreateSystemWide returned null".to_owned())
        })?;

        let Some(app) = copy_ax_attr(sys.as_ptr(), c"AXFocusedApplication") else {
            return Ok((AccessibilitySnapshot::default(), None));
        };
        let frontmost_app = copy_ax_string(app.as_ptr(), c"AXTitle").unwrap_or_default();

        // Proactive `AXEnablementAssertion`: activate lazy accessibility trees on Electron /
        // Chromium processes (`AXManualAccessibility` + `AXEnhancedUserInterface`) before traversal.
        if skydive_proto::is_electron_or_chromium_app(&frontmost_app) {
            enable_lazy_accessibility(app.as_ptr());
        }

        let focused_element = copy_ax_attr(sys.as_ptr(), c"AXFocusedUIElement")
            .map(|el| ax_element_to_node(el.as_ptr()));

        let focused_window = match copy_ax_attr(app.as_ptr(), c"AXFocusedWindow") {
            None if require_focus => return Err(PlatformError::WindowChanged),
            None => copy_ax_attr(app.as_ptr(), c"AXMainWindow"),
            window => window,
        };

        let window_bounds = focused_window
            .as_ref()
            .and_then(|w| copy_ax_bounds(w.as_ptr()))
            .unwrap_or_default();

        let mut nodes = Vec::new();
        if let Some(win) = &focused_window {
            collect_interactive_nodes(win.as_ptr(), &mut nodes);
        }

        let snapshot = AccessibilitySnapshot {
            frontmost_app,
            window_bounds,
            focused_element,
            interactive_nodes: nodes,
        };
        Ok((snapshot, focused_window))
    }

    fn check_focus(self, window: &AccessibilityId) -> Result<(), PlatformError> {
        // The focused window can change within one app during traversal or hit testing.
        if &self.foreground_window_identity()? != window {
            return Err(PlatformError::WindowChanged);
        }
        Ok(())
    }
}

impl AccessibilityProvider for MacOsAccessibilityProvider {
    fn element_at_point(&self, x: f32, y: f32) -> Result<Option<InteractiveNode>, PlatformError> {
        Ok(Self::hit(x, y)?.map(|el| ax_element_to_node(el.as_ptr())))
    }

    fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
        Self::snapshot(false).map(|(snapshot, _)| snapshot)
    }

    fn inspect_button_window(
        &self,
    ) -> Result<(AccessibilitySnapshot, AccessibilityId), PlatformError> {
        let (snapshot, window) = Self::snapshot(true)?;
        let id = AccessibilityId::Ax(AxIdentity(window.ok_or(PlatformError::WindowChanged)?));
        self.check_focus(&id)?;
        Ok((snapshot, id))
    }

    fn foreground_window_identity(&self) -> Result<AccessibilityId, PlatformError> {
        // SAFETY: `AXUIElementCreateSystemWide` returns an owned reference.
        let current = OwnedCf::from_raw(unsafe { AXUIElementCreateSystemWide() })
            .and_then(|sys| copy_ax_attr(sys.as_ptr(), c"AXFocusedApplication"))
            .and_then(|app| copy_ax_attr(app.as_ptr(), c"AXFocusedWindow"))
            .ok_or(PlatformError::WindowChanged)?;
        Ok(AccessibilityId::Ax(AxIdentity(current)))
    }

    fn focused_input_identity(&self) -> Result<(AccessibilityId, AccessibilityId), PlatformError> {
        if !Self::is_trusted() || crate::input_guards::is_os_secure_input_enabled() {
            return Err(PlatformError::StaleTarget);
        }
        // SAFETY: The system-wide element and copied attributes are owned references.
        let sys = OwnedCf::from_raw(unsafe { AXUIElementCreateSystemWide() })
            .ok_or(PlatformError::WindowChanged)?;
        let focused = copy_ax_attr(sys.as_ptr(), c"AXFocusedUIElement")
            .ok_or(PlatformError::WindowChanged)?;
        let role = copy_ax_string(focused.as_ptr(), c"AXRole").ok_or(PlatformError::StaleTarget)?;
        let subrole = copy_ax_string(focused.as_ptr(), c"AXSubrole");
        if is_password_element(&role, subrole.as_deref()) {
            return Err(PlatformError::StaleTarget);
        }
        let owner =
            copy_ax_attr(focused.as_ptr(), c"AXWindow").ok_or(PlatformError::WindowChanged)?;
        let window = AccessibilityId::Ax(AxIdentity(owner));
        self.check_focus(&window)?;
        let focused = AxIdentity(focused);
        if copy_ax_attr(sys.as_ptr(), c"AXFocusedUIElement")
            .map(AxIdentity)
            .as_ref()
            != Some(&focused)
            || crate::input_guards::is_os_secure_input_enabled()
        {
            return Err(PlatformError::WindowChanged);
        }
        Ok((window, AccessibilityId::Ax(focused)))
    }

    fn identify_button(
        &self,
        window: &AccessibilityId,
        (x, y): (f32, f32),
        expected: &InteractiveNode,
    ) -> Result<AccessibilityId, PlatformError> {
        let hit = Self::hit(x, y)?.ok_or(PlatformError::StaleTarget)?;
        let owner = copy_ax_attr(hit.as_ptr(), c"AXWindow").ok_or(PlatformError::WindowChanged)?;
        if &AccessibilityId::Ax(AxIdentity(owner)) != window {
            return Err(PlatformError::WindowChanged);
        }
        if copy_ax_bool(hit.as_ptr(), c"AXEnabled") != Some(true)
            || ax_element_to_node(hit.as_ptr()) != *expected
        {
            return Err(PlatformError::StaleTarget);
        }
        self.check_focus(window)?;
        Ok(AccessibilityId::Ax(AxIdentity(hit)))
    }

    fn button_identity_retired(&self, original: &AccessibilityId) -> bool {
        let AccessibilityId::Ax(AxIdentity(element)) = original else {
            return false;
        };
        matches!(
            copy_ax_attr_result(element.as_ptr(), c"AXRole"),
            Err(K_AX_ERROR_INVALID_UI_ELEMENT)
        )
    }

    fn button_window_busy(&self, window: &AccessibilityId) -> Result<Option<bool>, PlatformError> {
        let AccessibilityId::Ax(AxIdentity(element)) = window else {
            return Err(PlatformError::WindowChanged);
        };
        let busy = match copy_ax_attr_result(element.as_ptr(), c"AXElementBusy") {
            Ok(Some(value)) => Some(cf_bool(&value).ok_or_else(|| {
                PlatformError::Accessibility("Invalid AXElementBusy value".into())
            })?),
            Ok(None) | Err(K_AX_ERROR_ATTRIBUTE_UNSUPPORTED | K_AX_ERROR_NO_VALUE) => None,
            Err(K_AX_ERROR_INVALID_UI_ELEMENT) => return Err(PlatformError::WindowChanged),
            Err(code) => {
                return Err(PlatformError::Accessibility(format!(
                    "AXElementBusy query failed ({code})"
                )));
            }
        };
        self.check_focus(window)?;
        Ok(busy)
    }

    fn frontmost_app_name(&self) -> Option<String> {
        if !Self::is_trusted() {
            return None;
        }
        // SAFETY: Read-only AX query.
        let sys = OwnedCf::from_raw(unsafe { AXUIElementCreateSystemWide() })?;
        let app = copy_ax_attr(sys.as_ptr(), c"AXFocusedApplication")?;
        copy_ax_string(app.as_ptr(), c"AXTitle").filter(|s| !s.is_empty())
    }

    fn is_focused_password(&self) -> bool {
        if !Self::is_trusted() {
            return false;
        }
        // SAFETY: Read-only AX query.
        let Some(sys) = OwnedCf::from_raw(unsafe { AXUIElementCreateSystemWide() }) else {
            return false;
        };
        let Some(el) = copy_ax_attr(sys.as_ptr(), c"AXFocusedUIElement") else {
            return false;
        };
        let role = copy_ax_string(el.as_ptr(), c"AXRole").unwrap_or_default();
        let subrole = copy_ax_string(el.as_ptr(), c"AXSubrole");
        is_password_element(&role, subrole.as_deref())
    }

    fn try_background_invoke(&self, x: f32, y: f32) -> Result<bool, PlatformError> {
        if !Self::is_trusted() {
            return Ok(false);
        }
        // SAFETY: Hit-test element at `(x, y)` and attempt `AXPress` without warping cursor.
        let Some(sys) = OwnedCf::from_raw(unsafe { AXUIElementCreateSystemWide() }) else {
            return Ok(false);
        };
        let mut hit: AXUIElementRef = null();
        if unsafe { AXUIElementCopyElementAtPosition(sys.as_ptr(), x, y, &raw mut hit) }
            != K_AX_ERROR_SUCCESS
        {
            return Ok(false);
        }
        let Some(el) = OwnedCf::from_raw(hit) else {
            return Ok(false);
        };
        let Some(action) = cf_str(c"AXPress") else {
            return Ok(false);
        };
        let err = unsafe { AXUIElementPerformAction(el.as_ptr(), action.as_ptr()) };
        Ok(err == K_AX_ERROR_SUCCESS)
    }

    fn try_background_set_value(&self, text: &str) -> Result<bool, PlatformError> {
        if !Self::is_trusted() {
            return Ok(false);
        }
        if crate::input_guards::is_os_secure_input_enabled() {
            return Err(PlatformError::InputInjection(
                "blocked AXValue write while macOS Secure Input is active".to_owned(),
            ));
        }
        let Some(sys) = OwnedCf::from_raw(unsafe { AXUIElementCreateSystemWide() }) else {
            return Ok(false);
        };
        let Some(el) = copy_ax_attr(sys.as_ptr(), c"AXFocusedUIElement") else {
            return Ok(false);
        };
        let role = copy_ax_string(el.as_ptr(), c"AXRole").unwrap_or_default();
        let subrole = copy_ax_string(el.as_ptr(), c"AXSubrole");
        if is_password_element(&role, subrole.as_deref()) {
            return Err(PlatformError::InputInjection(
                "blocked AXValue write on AXSecureTextField".to_owned(),
            ));
        }
        let Ok(c_text) = std::ffi::CString::new(text) else {
            return Ok(false);
        };
        let Some(val_cf) = cf_str(&c_text) else {
            return Ok(false);
        };
        let Some(attr_cf) = cf_str(c"AXValue") else {
            return Ok(false);
        };
        // SAFETY: Valid retained AX/CF references.
        let err =
            unsafe { AXUIElementSetAttributeValue(el.as_ptr(), attr_cf.as_ptr(), val_cf.as_ptr()) };
        Ok(err == K_AX_ERROR_SUCCESS)
    }
}

fn enable_lazy_accessibility(app: AXUIElementRef) {
    for attr in [c"AXManualAccessibility", c"AXEnhancedUserInterface"] {
        if let Some(key) = cf_str(attr) {
            // SAFETY: `app`, `key`, and CoreFoundation's `kCFBooleanTrue` are valid non-null refs.
            let _ = unsafe { AXUIElementSetAttributeValue(app, key.as_ptr(), kCFBooleanTrue) };
        }
    }
}

fn collect_interactive_nodes(root: AXUIElementRef, out: &mut Vec<InteractiveNode>) {
    let mut queue: VecDeque<(OwnedCf, usize)> = VecDeque::new();
    // SAFETY: Retain `root` so the queue owns all entries uniformly.
    let retained_root = unsafe { CFRetain(root) };
    if let Some(owned) = OwnedCf::from_raw(retained_root) {
        queue.push_back((owned, 0));
    }

    let mut visited = 0usize;
    while let Some((el, depth)) = queue.pop_front() {
        if out.len() >= MAX_INSPECT_NODES || visited >= MAX_VISITED_NODES {
            break;
        }
        visited += 1;

        if depth > 0 {
            let node = ax_element_to_node(el.as_ptr());
            if is_interactive_role(&node.role) && node.bounds.width > 0 && node.bounds.height > 0 {
                out.push(node);
                if out.len() >= MAX_INSPECT_NODES {
                    break;
                }
            }
        }

        if depth >= MAX_TRAVERSAL_DEPTH {
            continue;
        }

        if let Some(children) = copy_ax_attr(el.as_ptr(), c"AXChildren") {
            // SAFETY: Verify `CFArray` type ID before accessing elements.
            let is_arr = unsafe { CFGetTypeID(children.as_ptr()) == CFArrayGetTypeID() };
            if !is_arr {
                continue;
            }
            // SAFETY: Verified `CFArrayRef`.
            let count = unsafe { CFArrayGetCount(children.as_ptr()) }.min(32);
            for i in 0..count {
                // SAFETY: `i` is in `0..count`.
                let child = unsafe { CFArrayGetValueAtIndex(children.as_ptr(), i) };
                if !child.is_null() {
                    // SAFETY: Retain child for queue ownership.
                    let retained = unsafe { CFRetain(child) };
                    if let Some(owned_child) = OwnedCf::from_raw(retained) {
                        queue.push_back((owned_child, depth + 1));
                    }
                }
            }
        }
    }
}
