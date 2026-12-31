//! macOS native backend: magic-tagged `CGEvent` input injection (`CGEventSourceUserData`),
//! IME-immune Unicode text injection (`CGEventKeyboardSetUnicodeString`), TCC permission checks,
//! excluded `CGWindowID` registry, and `NSWindow` zero-self-occlusion / non-activating helpers.

#![allow(unsafe_code)]

use std::collections::HashSet;
use std::ffi::{c_char, c_void};
use std::ptr::null_mut;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use skydive_proto::{InteractiveNode, MouseButton};

use crate::capture::CapturedRgbaFrame;
use crate::coordinates::DisplayInfo;
use crate::held_key::KeyLatch;
use crate::macos_accessibility::MacOsAccessibilityProvider;
use crate::macos_capture::{CGPoint, MacOsDesktopCapture, MacOsDisplayTopology};
use crate::magic_tag::SyntheticEventTag;
use crate::traits::{
    AccessibilityId, AccessibilityProvider, AccessibilitySnapshot, DisplayTopologyProvider,
    DragEvent, InputInjector, PlatformError, ScreenCaptureProvider,
};

type CGEventRef = *mut c_void;
type CGEventSourceRef = *mut c_void;
type CFTypeRef = *const c_void;

/// `kCGEventSourceStateHIDSystemState` (1).
const K_CG_EVENT_SOURCE_STATE_HID: u32 = 1;
/// `kCGHIDEventTap` (0).
const K_CG_HID_EVENT_TAP: u32 = 0;
/// `kCGEventSourceUserData` (42).
const K_CG_EVENT_SOURCE_USER_DATA: u32 = 42;
/// `kCGMouseEventClickState` (1).
const K_CG_MOUSE_EVENT_CLICK_STATE: u32 = 1;
/// `kCGScrollEventUnitLine` (1).
const K_CG_SCROLL_EVENT_UNIT_LINE: u32 = 1;

const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
pub(crate) const K_CG_EVENT_LEFT_MOUSE_DRAGGED: u32 = 6;
const K_CG_EVENT_OTHER_MOUSE_DOWN: u32 = 25;
const K_CG_EVENT_OTHER_MOUSE_UP: u32 = 26;

const K_CG_MOUSE_BUTTON_LEFT: u32 = 0;
const K_CG_MOUSE_BUTTON_RIGHT: u32 = 1;
const K_CG_MOUSE_BUTTON_CENTER: u32 = 2;

const K_CG_EVENT_FLAG_MASK_SHIFT: u64 = 0x0002_0000;
const K_CG_EVENT_FLAG_MASK_CONTROL: u64 = 0x0004_0000;
const K_CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 0x0008_0000;
const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;

/// Maximum UTF-16 code units per `CGEventKeyboardSetUnicodeString` call (Apple documented limit = 20).
const MAX_UNICODE_CHUNK: usize = 20;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceCreate(state_id: u32) -> CGEventSourceRef;
    fn CGEventSourceKeyState(state_id: u32, virtual_key: u16) -> bool;
    fn CGEventCreateMouseEvent(
        source: CGEventSourceRef,
        mouse_type: u32,
        mouse_cursor_position: CGPoint,
        mouse_button: u32,
    ) -> CGEventRef;
    fn CGEventCreateScrollWheelEvent(
        source: CGEventSourceRef,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        ...
    ) -> CGEventRef;
    fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: u16,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const u16,
    );
    fn CGEventSetFlags(event: CGEventRef, flags: u64);
    fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGEventPostToPid(pid: i32, event: CGEventRef);
    fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
}

/// Switches the current macOS `NSApplication` to `NSApplicationActivationPolicyAccessory` (`1`)
/// so the floating HUD shell does not steal the top menu bar or foreground app focus.
pub fn set_accessory_activation_policy() {
    // SAFETY: Standard AppKit main-thread call on the shared `NSApplication` singleton.
    unsafe {
        let cls = objc_getClass(c"NSApplication".as_ptr());
        if cls.is_null() {
            return;
        }
        let send_obj: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        let app = send_obj(cls, sel_registerName(c"sharedApplication".as_ptr()));
        if app.is_null() {
            return;
        }
        let send_policy: unsafe extern "C" fn(*mut c_void, *const c_void, isize) -> bool =
            std::mem::transmute(objc_msgSend as *const ());
        let _ = send_policy(app, sel_registerName(c"setActivationPolicy:".as_ptr()), 1);
    }
}

static EXCLUDED_WINDOWS: OnceLock<RwLock<HashSet<u32>>> = OnceLock::new();

fn excluded_windows_set() -> &'static RwLock<HashSet<u32>> {
    EXCLUDED_WINDOWS.get_or_init(|| RwLock::new(HashSet::new()))
}

/// Registers an own `CGWindowID` (HUD or overlay) to be excluded from screen capture.
pub fn register_excluded_window_id(window_id: u32) {
    if window_id == 0 {
        return;
    }
    let mut guard = excluded_windows_set()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.insert(window_id);
}

/// Unregisters a previously excluded `CGWindowID`.
pub fn unregister_excluded_window_id(window_id: u32) {
    let mut guard = excluded_windows_set()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.remove(&window_id);
}

/// Returns a snapshot of all currently excluded `CGWindowID`s.
pub fn excluded_window_ids() -> Vec<u32> {
    let guard = excluded_windows_set()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.iter().copied().collect()
}

/// macOS TCC permission status for `open-skydive`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacOsTccStatus {
    /// Whether Screen Recording (`CGPreflightScreenCaptureAccess`) is granted.
    pub screen_recording: bool,
    /// Whether Accessibility (`AXIsProcessTrusted`) is granted.
    pub accessibility: bool,
}

/// Queries current macOS Screen Recording and Accessibility TCC permissions.
pub fn check_tcc_permissions() -> MacOsTccStatus {
    MacOsTccStatus {
        screen_recording: MacOsDesktopCapture::has_screen_recording_permission(),
        accessibility: MacOsAccessibilityProvider::is_trusted(),
    }
}

/// Excludes a native `NSWindow*` from OS screen capture by setting `NSWindowSharingNone` (`0`)
/// and registering its `windowNumber` (`CGWindowID`) in the capture exclusion list.
pub fn exclude_ns_window_from_capture(ns_window_ptr: isize) -> Result<(), PlatformError> {
    if ns_window_ptr == 0 {
        return Err(PlatformError::WindowExclusion(
            "null NSWindow pointer".to_owned(),
        ));
    }
    let obj = ns_window_ptr as *mut c_void;
    // SAFETY: Caller supplies a valid `NSWindow*` owned by the current process on the main thread.
    unsafe {
        let sel_sharing = sel_registerName(c"setSharingType:".as_ptr());
        let send_u64: unsafe extern "C" fn(*mut c_void, *const c_void, u64) =
            std::mem::transmute(objc_msgSend as *const ());
        // `NSWindowSharingNone = 0` prevents screen capture / window sharing from seeing this window.
        send_u64(obj, sel_sharing, 0);

        let sel_win_num = sel_registerName(c"windowNumber".as_ptr());
        let send_isize: unsafe extern "C" fn(*mut c_void, *const c_void) -> isize =
            std::mem::transmute(objc_msgSend as *const ());
        let win_num = send_isize(obj, sel_win_num);
        if let Ok(wid) = u32::try_from(win_num)
            && wid > 0
        {
            register_excluded_window_id(wid);
        }
    }
    Ok(())
}

/// Applies floating topmost HUD properties (`NSFloatingWindowLevel`, joins all spaces,
/// non-activating panel behavior where supported) and excludes the HUD `NSWindow*` from capture.
pub fn apply_non_activating_hud_window(ns_window_ptr: isize) -> Result<(), PlatformError> {
    if ns_window_ptr == 0 {
        return Err(PlatformError::WindowExclusion(
            "null NSWindow pointer".to_owned(),
        ));
    }
    let obj = ns_window_ptr as *mut c_void;
    // SAFETY: Caller supplies a valid `NSWindow*` on the main thread.
    unsafe {
        let send_isize: unsafe extern "C" fn(*mut c_void, *const c_void, isize) =
            std::mem::transmute(objc_msgSend as *const ());
        let send_u64: unsafe extern "C" fn(*mut c_void, *const c_void, u64) =
            std::mem::transmute(objc_msgSend as *const ());
        let send_bool: unsafe extern "C" fn(*mut c_void, *const c_void, bool) =
            std::mem::transmute(objc_msgSend as *const ());

        // `NSStatusWindowLevel + 1 = 26` keeps the HUD pill above both target apps and the overlay.
        send_isize(obj, sel_registerName(c"setLevel:".as_ptr()), 26);
        // `NSWindowCollectionBehaviorCanJoinAllSpaces (1 << 0) | FullScreenAuxiliary (1 << 8)`
        send_u64(
            obj,
            sel_registerName(c"setCollectionBehavior:".as_ptr()),
            (1 << 0) | (1 << 8),
        );
        send_bool(obj, sel_registerName(c"setOpaque:".as_ptr()), false);
        send_bool(
            obj,
            sel_registerName(c"setHidesOnDeactivate:".as_ptr()),
            false,
        );
        // Show window without activating the app or stealing keyboard focus.
        let send_void: unsafe extern "C" fn(*mut c_void, *const c_void) =
            std::mem::transmute(objc_msgSend as *const ());
        send_void(obj, sel_registerName(c"orderFrontRegardless".as_ptr()));
    }
    exclude_ns_window_from_capture(ns_window_ptr)
}

/// Applies full-screen click-through overlay properties (`ignoresMouseEvents = true`,
/// screen-saver level above apps) and excludes the overlay `NSWindow*` from capture.
pub fn apply_click_through_overlay_window(ns_window_ptr: isize) -> Result<(), PlatformError> {
    if ns_window_ptr == 0 {
        return Err(PlatformError::WindowExclusion(
            "null NSWindow pointer".to_owned(),
        ));
    }
    let obj = ns_window_ptr as *mut c_void;
    // SAFETY: Caller supplies a valid `NSWindow*` on the main thread.
    unsafe {
        let send_isize: unsafe extern "C" fn(*mut c_void, *const c_void, isize) =
            std::mem::transmute(objc_msgSend as *const ());
        let send_u64: unsafe extern "C" fn(*mut c_void, *const c_void, u64) =
            std::mem::transmute(objc_msgSend as *const ());
        let send_bool: unsafe extern "C" fn(*mut c_void, *const c_void, bool) =
            std::mem::transmute(objc_msgSend as *const ());
        let send_void: unsafe extern "C" fn(*mut c_void, *const c_void) =
            std::mem::transmute(objc_msgSend as *const ());

        // `NSStatusWindowLevel = 25` keeps annotations above standard windows.
        send_isize(obj, sel_registerName(c"setLevel:".as_ptr()), 25);
        send_u64(
            obj,
            sel_registerName(c"setCollectionBehavior:".as_ptr()),
            (1 << 0) | (1 << 8),
        );
        send_bool(obj, sel_registerName(c"setOpaque:".as_ptr()), false);
        send_bool(obj, sel_registerName(c"setHasShadow:".as_ptr()), false);
        send_bool(
            obj,
            sel_registerName(c"setIgnoresMouseEvents:".as_ptr()),
            true,
        );
        send_bool(
            obj,
            sel_registerName(c"setHidesOnDeactivate:".as_ptr()),
            false,
        );
        send_void(obj, sel_registerName(c"orderFrontRegardless".as_ptr()));
    }
    exclude_ns_window_from_capture(ns_window_ptr)
}

/// Posts a synthetic `CGEvent` tagged with `tag` directly to `pid` (`CGEventPostToPid`)
/// for background-first targeted app delivery without stealing focus.
pub fn post_key_tap_to_pid(
    pid: i32,
    virtual_key: u16,
    tag: SyntheticEventTag,
) -> Result<(), PlatformError> {
    if pid <= 0 {
        return Err(PlatformError::InputInjection(
            "invalid target pid".to_owned(),
        ));
    }
    let src = create_event_source();
    // SAFETY: Standard CoreGraphics key event creation + tagged `CGEventPostToPid`.
    unsafe {
        let down = CGEventCreateKeyboardEvent(src, virtual_key, true);
        let up = CGEventCreateKeyboardEvent(src, virtual_key, false);
        release_source(src);
        if down.is_null() || up.is_null() {
            if !down.is_null() {
                CFRelease(down.cast_const());
            }
            if !up.is_null() {
                CFRelease(up.cast_const());
            }
            return Err(PlatformError::InputInjection(
                "CGEventCreateKeyboardEvent returned null".to_owned(),
            ));
        }
        #[allow(clippy::cast_possible_wrap)]
        let tag_i64 = tag.as_u64() as i64;
        CGEventSetIntegerValueField(down, K_CG_EVENT_SOURCE_USER_DATA, tag_i64);
        CGEventSetIntegerValueField(up, K_CG_EVENT_SOURCE_USER_DATA, tag_i64);
        CGEventPostToPid(pid, down);
        CGEventPostToPid(pid, up);
        CFRelease(down.cast_const());
        CFRelease(up.cast_const());
    }
    Ok(())
}

/// Splits a UTF-8 string into UTF-16 chunks (<= 20 code units each) suitable for
/// `CGEventKeyboardSetUnicodeString`, preserving UTF-16 surrogate pairs for Emoji/supplementary chars.
pub fn chunk_utf16_for_cgevent(text: &str) -> Vec<Vec<u16>> {
    let mut chunks = Vec::new();
    let mut current = Vec::with_capacity(MAX_UNICODE_CHUNK);
    for ch in text.chars() {
        let mut buf = [0u16; 2];
        let encoded = ch.encode_utf16(&mut buf);
        if current.len() + encoded.len() > MAX_UNICODE_CHUNK && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        current.extend_from_slice(encoded);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn current_mouse_location() -> Result<CGPoint, PlatformError> {
    // SAFETY: `CGEventCreate(null)` returns a transient event holding the current cursor position.
    let ev = unsafe { CGEventCreate(null_mut()) };
    if ev.is_null() {
        return Err(PlatformError::InputInjection(
            "Could not read the cursor position".into(),
        ));
    }
    // SAFETY: `ev` is non-null and released immediately after reading its location.
    unsafe {
        let p = CGEventGetLocation(ev);
        CFRelease(ev.cast_const());
        Ok(p)
    }
}

#[allow(clippy::cast_possible_wrap)]
fn stamp_and_post(ev: CGEventRef, tag: SyntheticEventTag) -> Result<(), PlatformError> {
    if ev.is_null() {
        return Err(PlatformError::InputInjection(
            "CoreGraphics returned null CGEventRef".to_owned(),
        ));
    }
    // SAFETY: `ev` is valid and owned by this function; released right after posting.
    unsafe {
        CGEventSetIntegerValueField(ev, K_CG_EVENT_SOURCE_USER_DATA, tag.as_u64() as i64);
        CGEventPost(K_CG_HID_EVENT_TAP, ev);
        CFRelease(ev.cast_const());
    }
    Ok(())
}

fn create_event_source() -> CGEventSourceRef {
    // SAFETY: Read-only HID event source allocation (caller releases if non-null).
    unsafe { CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_HID) }
}

fn release_source(src: CGEventSourceRef) {
    if !src.is_null() {
        // SAFETY: `src` is an owned `CGEventSourceRef`.
        unsafe { CFRelease(src.cast_const()) };
    }
}

/// macOS native `InputInjector` backed by `CoreGraphics` `CGEventPost` stamped with
/// `kCGEventSourceUserData`.
#[derive(Debug, Clone)]
pub struct MacOsInputInjector {
    tag: SyntheticEventTag,
    drag_position: Arc<Mutex<Option<(f32, f32)>>>,
    held_key: KeyLatch,
}

impl MacOsInputInjector {
    /// Creates a new macOS input injector carrying `tag` for `CGEventSourceUserData`.
    pub fn new(tag: SyntheticEventTag) -> Self {
        Self {
            tag,
            drag_position: Arc::default(),
            held_key: KeyLatch::default(),
        }
    }

    fn post_left_mouse(&self, kind: u32, (x, y): (f32, f32)) -> Result<(), PlatformError> {
        let src = create_event_source();
        let pt = CGPoint {
            x: f64::from(x),
            y: f64::from(y),
        };
        // SAFETY: The event owns its source after creation. stamp_and_post releases the event.
        let ev = unsafe { CGEventCreateMouseEvent(src, kind, pt, K_CG_MOUSE_BUTTON_LEFT) };
        release_source(src);
        stamp_and_post(ev, self.tag)
    }

    fn post_key(&self, vk: u16, down: bool, flags: u64) -> Result<(), PlatformError> {
        let src = create_event_source();
        // SAFETY: The event retains its source. stamp_and_post handles null and releases it.
        let ev = unsafe { CGEventCreateKeyboardEvent(src, vk, down) };
        release_source(src);
        if !ev.is_null() {
            // SAFETY: The event is valid and owned until it is posted.
            unsafe { CGEventSetFlags(ev, flags) };
        }
        stamp_and_post(ev, self.tag)
    }
}

impl InputInjector for MacOsInputInjector {
    fn event_tag(&self) -> SyntheticEventTag {
        self.tag
    }

    #[allow(clippy::cast_possible_truncation)]
    fn cursor_position(&self) -> Result<Option<(f32, f32)>, PlatformError> {
        let cursor = current_mouse_location()?;
        Ok(Some((cursor.x as f32, cursor.y as f32)))
    }

    fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError> {
        self.post_left_mouse(K_CG_EVENT_MOUSE_MOVED, (x, y))
    }

    fn drag_event(&self, event: DragEvent) -> Result<(), PlatformError> {
        let mut held = self
            .drag_position
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (kind, at) = match event {
            DragEvent::Press(x, y) => (K_CG_EVENT_LEFT_MOUSE_DOWN, (x, y)),
            DragEvent::Move(x, y) => (K_CG_EVENT_LEFT_MOUSE_DRAGGED, (x, y)),
            DragEvent::Release(Some(at)) => (K_CG_EVENT_LEFT_MOUSE_UP, at),
            DragEvent::Release(None) => (
                K_CG_EVENT_LEFT_MOUSE_UP,
                self.cursor_position()?.ok_or_else(|| {
                    PlatformError::InputInjection("Missing drag release position".into())
                })?,
            ),
        };
        self.post_left_mouse(kind, at)?;
        *held = (kind != K_CG_EVENT_LEFT_MOUSE_UP).then_some(at);
        Ok(())
    }

    fn click(&self, button: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
        let pt = match at {
            Some((x, y)) => CGPoint {
                x: f64::from(x),
                y: f64::from(y),
            },
            None => current_mouse_location()?,
        };
        let (down_type, up_type, cg_btn, clicks) = match button {
            MouseButton::Left => (
                K_CG_EVENT_LEFT_MOUSE_DOWN,
                K_CG_EVENT_LEFT_MOUSE_UP,
                K_CG_MOUSE_BUTTON_LEFT,
                1,
            ),
            MouseButton::Double => (
                K_CG_EVENT_LEFT_MOUSE_DOWN,
                K_CG_EVENT_LEFT_MOUSE_UP,
                K_CG_MOUSE_BUTTON_LEFT,
                2,
            ),
            MouseButton::Right => (
                K_CG_EVENT_RIGHT_MOUSE_DOWN,
                K_CG_EVENT_RIGHT_MOUSE_UP,
                K_CG_MOUSE_BUTTON_RIGHT,
                1,
            ),
            MouseButton::Middle => (
                K_CG_EVENT_OTHER_MOUSE_DOWN,
                K_CG_EVENT_OTHER_MOUSE_UP,
                K_CG_MOUSE_BUTTON_CENTER,
                1,
            ),
        };

        let src = create_event_source();
        for click_state in 1..=clicks {
            // SAFETY: Standard CoreGraphics mouse down + up event creation.
            let down = unsafe { CGEventCreateMouseEvent(src, down_type, pt, cg_btn) };
            let up = unsafe { CGEventCreateMouseEvent(src, up_type, pt, cg_btn) };
            if click_state > 1 {
                if !down.is_null() {
                    // SAFETY: Setting `kCGMouseEventClickState` on a valid mouse event.
                    unsafe {
                        CGEventSetIntegerValueField(
                            down,
                            K_CG_MOUSE_EVENT_CLICK_STATE,
                            click_state,
                        );
                    }
                }
                if !up.is_null() {
                    // SAFETY: Same for mouse-up.
                    unsafe {
                        CGEventSetIntegerValueField(up, K_CG_MOUSE_EVENT_CLICK_STATE, click_state);
                    }
                }
            }
            stamp_and_post(down, self.tag)?;
            stamp_and_post(up, self.tag)?;
        }
        release_source(src);
        Ok(())
    }

    fn scroll(&self, dy: i32, dx: i32) -> Result<(), PlatformError> {
        let src = create_event_source();
        // SAFETY: Variadic `CGEventCreateScrollWheelEvent` with `wheel_count = 2` takes `(wheel1, wheel2)`.
        let ev =
            unsafe { CGEventCreateScrollWheelEvent(src, K_CG_SCROLL_EVENT_UNIT_LINE, 2, dy, dx) };
        release_source(src);
        stamp_and_post(ev, self.tag)
    }

    fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError> {
        if text.is_empty() {
            return Ok(());
        }
        if crate::input_guards::is_os_secure_input_enabled() {
            return Err(PlatformError::InputInjection(
                "blocked text injection while macOS Secure Input is active".to_owned(),
            ));
        }
        let _period_guard = crate::input_guards::PeriodSubstitutionGuard::enter_for_text(text);
        let src = create_event_source();
        let mut buf = String::new();

        let use_ansi_vk = MacOsAccessibilityProvider::new()
            .frontmost_app_name()
            .is_some_and(|app| {
                let lower = app.to_ascii_lowercase();
                lower.contains("spotlight")
                    || lower.contains("siri")
                    || lower.contains("calculator")
            });

        let flush_unicode = |pending: &mut String| -> Result<(), PlatformError> {
            if pending.is_empty() {
                return Ok(());
            }
            for chunk in chunk_utf16_for_cgevent(pending) {
                // SAFETY: Key event with virtual keycode 0 carrying explicit UTF-16 Unicode payload
                // (bypasses active macOS CJK IMEs such as Sogou/Pinyin).
                let down = unsafe { CGEventCreateKeyboardEvent(src, 0, true) };
                let up = unsafe { CGEventCreateKeyboardEvent(src, 0, false) };
                if !down.is_null() {
                    // SAFETY: Clear any stale modifier flags and attach UTF-16 slice.
                    unsafe {
                        CGEventSetFlags(down, 0);
                        CGEventKeyboardSetUnicodeString(down, chunk.len(), chunk.as_ptr());
                    }
                }
                if !up.is_null() {
                    // SAFETY: Same for key-up.
                    unsafe {
                        CGEventSetFlags(up, 0);
                        CGEventKeyboardSetUnicodeString(up, chunk.len(), chunk.as_ptr());
                    }
                }
                stamp_and_post(down, self.tag)?;
                stamp_and_post(up, self.tag)?;
                // Pace HID delivery so macOS Terminal/Spotlight never drops or reorders long commands.
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            pending.clear();
            Ok(())
        };

        for ch in text.chars() {
            if use_ansi_vk && let Some((vk, needs_shift)) = ascii_char_to_macos_vk(ch) {
                flush_unicode(&mut buf)?;
                let mut u16_buf = [0u16; 1];
                let encoded = ch.encode_utf16(&mut u16_buf);
                let flags = if needs_shift {
                    K_CG_EVENT_FLAG_MASK_SHIFT
                } else {
                    0
                };
                // SAFETY: Valid ANSI virtual keycode with explicit flags and 1-char Unicode
                // payload for Spotlight and Calculator.
                let down = unsafe { CGEventCreateKeyboardEvent(src, vk, true) };
                let up = unsafe { CGEventCreateKeyboardEvent(src, vk, false) };
                if !down.is_null() {
                    // SAFETY: `down` is non-null and `encoded` is a valid 1-element UTF-16 slice.
                    unsafe {
                        CGEventSetFlags(down, flags);
                        CGEventKeyboardSetUnicodeString(down, encoded.len(), encoded.as_ptr());
                    }
                }
                if !up.is_null() {
                    // SAFETY: Same for key-up.
                    unsafe {
                        CGEventSetFlags(up, flags);
                        CGEventKeyboardSetUnicodeString(up, encoded.len(), encoded.as_ptr());
                    }
                }
                stamp_and_post(down, self.tag)?;
                stamp_and_post(up, self.tag)?;
                std::thread::sleep(std::time::Duration::from_millis(3));
            } else {
                buf.push(ch);
            }
        }
        flush_unicode(&mut buf)?;
        release_source(src);
        Ok(())
    }

    fn press_key(&self, key: &str) -> Result<(), PlatformError> {
        let vk = map_key_to_macos_vk(key).ok_or_else(|| {
            PlatformError::InputInjection(format!("unsupported macOS key `{key}`"))
        })?;
        self.post_key(vk, true, 0)?;
        self.post_key(vk, false, 0)
    }

    fn hold_key(&self, key: &str) -> Result<(), PlatformError> {
        if crate::input_guards::is_os_secure_input_enabled() {
            return Err(PlatformError::InputInjection(
                "blocked key hold while macOS Secure Input is active".into(),
            ));
        }
        let vk = map_key_to_macos_vk(key).ok_or_else(|| {
            PlatformError::InputInjection(format!("unsupported macOS key `{key}`"))
        })?;
        self.held_key.press(vk, || {
            // SAFETY: Read-only query; never take ownership of a physical press.
            if unsafe { CGEventSourceKeyState(K_CG_EVENT_SOURCE_STATE_HID, vk) } {
                return Err(PlatformError::InputInjection("key already down".into()));
            }
            self.post_key(vk, true, modifier_flag_for_key(key).unwrap_or(0))
        })
    }

    fn hotkey(&self, keys: &[String]) -> Result<(), PlatformError> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut flags: u64 = 0;
        let mut primary_vk: Option<u16> = None;

        for k in keys {
            if let Some(flag) = modifier_flag_for_key(k) {
                flags |= flag;
            } else if let Some(vk) = map_key_to_macos_vk(k) {
                primary_vk = Some(vk);
            } else {
                return Err(PlatformError::InputInjection(format!(
                    "unsupported macOS hotkey component `{k}`"
                )));
            }
        }

        let Some(vk) = primary_vk else {
            return Ok(());
        };

        let src = create_event_source();
        // SAFETY: Valid virtual keycode and modifier flags.
        let down = unsafe { CGEventCreateKeyboardEvent(src, vk, true) };
        let up = unsafe { CGEventCreateKeyboardEvent(src, vk, false) };
        release_source(src);

        if !down.is_null() {
            // SAFETY: `down` is non-null.
            unsafe { CGEventSetFlags(down, flags) };
        }
        if !up.is_null() {
            // SAFETY: `up` is non-null.
            unsafe { CGEventSetFlags(up, flags) };
        }
        stamp_and_post(down, self.tag)?;
        std::thread::sleep(std::time::Duration::from_millis(2));
        stamp_and_post(up, self.tag)?;
        // Allow Spotlight (Cmd+Space) to finish opening before subsequent `text` commands arrive.
        if flags == K_CG_EVENT_FLAG_MASK_COMMAND && vk == 0x31 {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        Ok(())
    }

    fn release_all(&self) -> Result<(), PlatformError> {
        let released = self.held_key.release(|vk| self.post_key(vk, false, 0))?;
        let mut held = self
            .drag_position
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(at) = *held {
            self.post_left_mouse(K_CG_EVENT_LEFT_MOUSE_UP, at)?;
            *held = None;
        }
        drop(held);
        if released {
            return Ok(());
        }
        let src = create_event_source();
        // Release Shift (56), Control (59), Option (58), Command (55).
        for vk in [56u16, 59, 58, 55] {
            // SAFETY: Posting key-up for standard modifier keys.
            let up = unsafe { CGEventCreateKeyboardEvent(src, vk, false) };
            let _ = stamp_and_post(up, self.tag);
        }
        release_source(src);
        Ok(())
    }
}

/// Maps printable ASCII characters to `(macos_ansi_virtual_keycode, needs_shift)` so Spotlight,
/// Calculator, Terminal, and all macOS AppKit/SwiftUI controls reliably accept synthetic typing.
#[allow(clippy::too_many_lines)]
pub const fn ascii_char_to_macos_vk(ch: char) -> Option<(u16, bool)> {
    match ch {
        'a' => Some((0x00, false)),
        'A' => Some((0x00, true)),
        's' => Some((0x01, false)),
        'S' => Some((0x01, true)),
        'd' => Some((0x02, false)),
        'D' => Some((0x02, true)),
        'f' => Some((0x03, false)),
        'F' => Some((0x03, true)),
        'h' => Some((0x04, false)),
        'H' => Some((0x04, true)),
        'g' => Some((0x05, false)),
        'G' => Some((0x05, true)),
        'z' => Some((0x06, false)),
        'Z' => Some((0x06, true)),
        'x' => Some((0x07, false)),
        'X' => Some((0x07, true)),
        'c' => Some((0x08, false)),
        'C' => Some((0x08, true)),
        'v' => Some((0x09, false)),
        'V' => Some((0x09, true)),
        'b' => Some((0x0B, false)),
        'B' => Some((0x0B, true)),
        'q' => Some((0x0C, false)),
        'Q' => Some((0x0C, true)),
        'w' => Some((0x0D, false)),
        'W' => Some((0x0D, true)),
        'e' => Some((0x0E, false)),
        'E' => Some((0x0E, true)),
        'r' => Some((0x0F, false)),
        'R' => Some((0x0F, true)),
        'y' => Some((0x10, false)),
        'Y' => Some((0x10, true)),
        't' => Some((0x11, false)),
        'T' => Some((0x11, true)),
        '1' => Some((0x12, false)),
        '!' => Some((0x12, true)),
        '2' => Some((0x13, false)),
        '@' => Some((0x13, true)),
        '3' => Some((0x14, false)),
        '#' => Some((0x14, true)),
        '4' => Some((0x15, false)),
        '$' => Some((0x15, true)),
        '6' => Some((0x16, false)),
        '^' => Some((0x16, true)),
        '5' => Some((0x17, false)),
        '%' => Some((0x17, true)),
        '=' => Some((0x18, false)),
        '+' => Some((0x18, true)),
        '9' => Some((0x19, false)),
        '(' => Some((0x19, true)),
        '7' => Some((0x1A, false)),
        '&' => Some((0x1A, true)),
        '-' => Some((0x1B, false)),
        '_' => Some((0x1B, true)),
        '8' => Some((0x1C, false)),
        '*' => Some((0x1C, true)),
        '0' => Some((0x1D, false)),
        ')' => Some((0x1D, true)),
        ']' => Some((0x1E, false)),
        '}' => Some((0x1E, true)),
        'o' => Some((0x1F, false)),
        'O' => Some((0x1F, true)),
        'u' => Some((0x20, false)),
        'U' => Some((0x20, true)),
        '[' => Some((0x21, false)),
        '{' => Some((0x21, true)),
        'i' => Some((0x22, false)),
        'I' => Some((0x22, true)),
        'p' => Some((0x23, false)),
        'P' => Some((0x23, true)),
        'l' => Some((0x25, false)),
        'L' => Some((0x25, true)),
        'j' => Some((0x26, false)),
        'J' => Some((0x26, true)),
        '\'' => Some((0x27, false)),
        '"' => Some((0x27, true)),
        'k' => Some((0x28, false)),
        'K' => Some((0x28, true)),
        ';' => Some((0x29, false)),
        ':' => Some((0x29, true)),
        '\\' => Some((0x2A, false)),
        '|' => Some((0x2A, true)),
        ',' => Some((0x2B, false)),
        '<' => Some((0x2B, true)),
        '/' => Some((0x2C, false)),
        '?' => Some((0x2C, true)),
        'n' => Some((0x2D, false)),
        'N' => Some((0x2D, true)),
        'm' => Some((0x2E, false)),
        'M' => Some((0x2E, true)),
        '.' => Some((0x2F, false)),
        '>' => Some((0x2F, true)),
        ' ' => Some((0x31, false)),
        '`' => Some((0x32, false)),
        '~' => Some((0x32, true)),
        _ => None,
    }
}

fn modifier_flag_for_key(key: &str) -> Option<u64> {
    match key.trim().to_ascii_lowercase().as_str() {
        "shift" => Some(K_CG_EVENT_FLAG_MASK_SHIFT),
        "ctrl" | "control" => Some(K_CG_EVENT_FLAG_MASK_CONTROL),
        "alt" | "opt" | "option" => Some(K_CG_EVENT_FLAG_MASK_ALTERNATE),
        "cmd" | "command" | "meta" | "super" | "win" => Some(K_CG_EVENT_FLAG_MASK_COMMAND),
        _ => None,
    }
}

/// Maps normalized DSL key names to macOS ANSI virtual keycodes (`HIToolbox/Events.h`).
pub fn map_key_to_macos_vk(key: &str) -> Option<u16> {
    let lower = key.trim().to_ascii_lowercase();
    match lower.as_str() {
        "a" => Some(0x00),
        "s" => Some(0x01),
        "d" => Some(0x02),
        "f" => Some(0x03),
        "h" => Some(0x04),
        "g" => Some(0x05),
        "z" => Some(0x06),
        "x" => Some(0x07),
        "c" => Some(0x08),
        "v" => Some(0x09),
        "b" => Some(0x0B),
        "q" => Some(0x0C),
        "w" => Some(0x0D),
        "e" => Some(0x0E),
        "r" => Some(0x0F),
        "y" => Some(0x10),
        "t" => Some(0x11),
        "1" => Some(0x12),
        "2" => Some(0x13),
        "3" => Some(0x14),
        "4" => Some(0x15),
        "6" => Some(0x16),
        "5" => Some(0x17),
        "=" | "equal" | "plus" => Some(0x18),
        "9" => Some(0x19),
        "7" => Some(0x1A),
        "-" | "minus" => Some(0x1B),
        "8" => Some(0x1C),
        "0" => Some(0x1D),
        "]" => Some(0x1E),
        "o" => Some(0x1F),
        "u" => Some(0x20),
        "[" => Some(0x21),
        "i" => Some(0x22),
        "p" => Some(0x23),
        "return" | "enter" => Some(0x24),
        "l" => Some(0x25),
        "j" => Some(0x26),
        "'" => Some(0x27),
        "k" => Some(0x28),
        ";" => Some(0x29),
        "\\" => Some(0x2A),
        "," | "comma" => Some(0x2B),
        "/" | "slash" => Some(0x2C),
        "n" => Some(0x2D),
        "m" => Some(0x2E),
        "." | "period" => Some(0x2F),
        "tab" => Some(0x30),
        "space" | " " => Some(0x31),
        "`" => Some(0x32),
        "backspace" | "delete" => Some(0x33),
        "escape" | "esc" => Some(0x35),
        "cmd" | "command" | "meta" | "super" | "win" => Some(0x37),
        "shift" => Some(0x38),
        "alt" | "opt" | "option" => Some(0x3A),
        "ctrl" | "control" => Some(0x3B),
        "f5" => Some(0x60),
        "f6" => Some(0x61),
        "f7" => Some(0x62),
        "f3" => Some(0x63),
        "f8" => Some(0x64),
        "f9" => Some(0x65),
        "f11" => Some(0x67),
        "f10" => Some(0x6D),
        "f12" => Some(0x6F),
        "home" => Some(0x73),
        "pageup" | "page_up" => Some(0x74),
        "forwarddelete" | "del" => Some(0x75),
        "f4" => Some(0x76),
        "end" => Some(0x77),
        "f2" => Some(0x78),
        "pagedown" | "page_down" => Some(0x79),
        "f1" => Some(0x7A),
        "left" | "arrowleft" => Some(0x7B),
        "right" | "arrowright" => Some(0x7C),
        "down" | "arrowdown" => Some(0x7D),
        "up" | "arrowup" => Some(0x7E),
        _ => None,
    }
}

/// Unified macOS platform backend handle delegating to `MacOsInputInjector`,
/// `MacOsAccessibilityProvider`, `MacOsDisplayTopology`, and `MacOsDesktopCapture`.
#[derive(Debug, Clone)]
pub struct MacOsPlatform {
    injector: MacOsInputInjector,
    accessibility: MacOsAccessibilityProvider,
    topology: MacOsDisplayTopology,
    capture: MacOsDesktopCapture,
}

impl MacOsPlatform {
    /// Creates a new macOS platform handle carrying `tag` for `CGEventSourceUserData`.
    pub fn new(tag: SyntheticEventTag) -> Self {
        Self {
            injector: MacOsInputInjector::new(tag),
            accessibility: MacOsAccessibilityProvider::new(),
            topology: MacOsDisplayTopology::new(),
            capture: MacOsDesktopCapture::new(),
        }
    }

    /// Returns the `CGEventSourceUserData` magic tag.
    pub const fn event_tag(&self) -> SyntheticEventTag {
        self.injector.tag
    }
}

impl InputInjector for MacOsPlatform {
    fn event_tag(&self) -> SyntheticEventTag {
        self.injector.event_tag()
    }

    fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError> {
        self.injector.move_cursor(x, y)
    }

    fn cursor_position(&self) -> Result<Option<(f32, f32)>, PlatformError> {
        self.injector.cursor_position()
    }

    fn click(&self, button: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
        self.injector.click(button, at)
    }

    fn drag_event(&self, event: DragEvent) -> Result<(), PlatformError> {
        self.injector.drag_event(event)
    }

    fn scroll(&self, dy: i32, dx: i32) -> Result<(), PlatformError> {
        self.injector.scroll(dy, dx)
    }

    fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError> {
        self.injector.inject_unicode_text(text)
    }

    fn press_key(&self, key: &str) -> Result<(), PlatformError> {
        self.injector.press_key(key)
    }

    fn hold_key(&self, key: &str) -> Result<(), PlatformError> {
        self.injector.hold_key(key)
    }

    fn hotkey(&self, keys: &[String]) -> Result<(), PlatformError> {
        self.injector.hotkey(keys)
    }

    fn release_all(&self) -> Result<(), PlatformError> {
        self.injector.release_all()
    }
}

impl AccessibilityProvider for MacOsPlatform {
    fn element_at_point(&self, x: f32, y: f32) -> Result<Option<InteractiveNode>, PlatformError> {
        self.accessibility.element_at_point(x, y)
    }

    fn inspect_frontmost(&self) -> Result<AccessibilitySnapshot, PlatformError> {
        self.accessibility.inspect_frontmost()
    }

    fn inspect_button_window(
        &self,
    ) -> Result<(AccessibilitySnapshot, AccessibilityId), PlatformError> {
        self.accessibility.inspect_button_window()
    }

    fn identify_button(
        &self,
        window: &AccessibilityId,
        point: (f32, f32),
        expected: &InteractiveNode,
    ) -> Result<AccessibilityId, PlatformError> {
        self.accessibility.identify_button(window, point, expected)
    }

    fn button_identity_retired(&self, original: &AccessibilityId) -> bool {
        self.accessibility.button_identity_retired(original)
    }

    fn button_window_busy(&self, window: &AccessibilityId) -> Result<Option<bool>, PlatformError> {
        self.accessibility.button_window_busy(window)
    }

    fn frontmost_app_name(&self) -> Option<String> {
        self.accessibility.frontmost_app_name()
    }

    fn is_focused_password(&self) -> bool {
        self.accessibility.is_focused_password()
    }
}

impl DisplayTopologyProvider for MacOsPlatform {
    fn displays(&self) -> Result<Vec<DisplayInfo>, PlatformError> {
        self.topology.displays()
    }
}

impl ScreenCaptureProvider for MacOsPlatform {
    fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        self.capture.capture_display(display_id)
    }
}
