//! macOS native display topology discovery (`CGGetActiveDisplayList` + Retina scale factor)
//! and zero-self-occlusion screen capture (`CoreGraphics` with excluded `CGWindowID` filtering).

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr::null;

use crate::capture::{CapturedRgbaFrame, current_unix_ms};
use crate::coordinates::DisplayInfo;
use crate::macos::excluded_window_ids;
use crate::traits::{DisplayTopologyProvider, PlatformError, ScreenCaptureProvider};

pub(crate) type CGDirectDisplayID = u32;
pub(crate) type CGError = i32;
type CGImageRef = *mut c_void;
type CGDisplayModeRef = *mut c_void;
type CGColorSpaceRef = *mut c_void;
type CGContextRef = *mut c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CFNumberRef = *const c_void;
type CFTypeRef = *const c_void;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CGSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

/// `kCGImageAlphaPremultipliedLast` (1) | `kCGBitmapByteOrder32Big` (4 << 12) => RGBA8888.
const RGBA8_BITMAP_INFO: u32 = 1 | (4 << 12);
/// `kCGWindowListOptionOnScreenOnly` (1 << 0) | `kCGWindowListExcludeDesktopElements` (0).
const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1;
/// `kCGWindowImageDefault` (0).
const K_CG_WINDOW_IMAGE_DEFAULT: u32 = 0;
/// `kCFNumberSInt32Type` (3).
const K_CF_NUMBER_SINT32_TYPE: isize = 3;
/// `kCFStringEncodingUTF8`.
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> CGError;
    fn CGDisplayRegisterReconfigurationCallback(
        callback: unsafe extern "C" fn(CGDirectDisplayID, u32, *mut c_void),
        user_info: *mut c_void,
    ) -> CGError;
    fn CGDisplayRemoveReconfigurationCallback(
        callback: unsafe extern "C" fn(CGDirectDisplayID, u32, *mut c_void),
        user_info: *mut c_void,
    ) -> CGError;
    fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    fn CGDisplayIsMain(display: CGDirectDisplayID) -> bool;
    fn CGDisplayCopyDisplayMode(display: CGDirectDisplayID) -> CGDisplayModeRef;
    fn CGDisplayModeGetPixelWidth(mode: CGDisplayModeRef) -> usize;
    fn CGDisplayModeRelease(mode: CGDisplayModeRef);
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGDisplayCreateImage(display: CGDirectDisplayID) -> CGImageRef;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
    fn CGWindowListCreateImageFromArray(
        screen_bounds: CGRect,
        window_array: CFArrayRef,
        image_option: u32,
    ) -> CGImageRef;
    fn CGImageGetWidth(image: CGImageRef) -> usize;
    fn CGImageGetHeight(image: CGImageRef) -> usize;
    fn CGImageRelease(image: CGImageRef);
    fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    fn CGColorSpaceRelease(space: CGColorSpaceRef);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;
    fn CGContextDrawImage(c: CGContextRef, rect: CGRect, image: CGImageRef);
    fn CGContextRelease(c: CGContextRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: isize) -> *const c_void;
    fn CFArrayCreate(
        allocator: *const c_void,
        values: *const *const c_void,
        num_values: isize,
        callbacks: *const c_void,
    ) -> CFArrayRef;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFNumberGetValue(number: CFNumberRef, the_type: isize, value_ptr: *mut c_void) -> bool;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const std::ffi::c_char,
        encoding: u32,
    ) -> CFStringRef;
}

/// Returns active `CGDirectDisplayID`s ordered with the main display first.
pub(crate) fn active_display_ids() -> Result<Vec<CGDirectDisplayID>, PlatformError> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    // SAFETY: `ids` has capacity 16 and `count` is a valid out-pointer.
    let err = unsafe { CGGetActiveDisplayList(16, ids.as_mut_ptr(), &raw mut count) };
    if err != 0 || count == 0 {
        return Err(PlatformError::Capture(format!(
            "CGGetActiveDisplayList failed (err={err}, count={count})"
        )));
    }
    let mut result = ids[..count as usize].to_vec();
    result.sort_by_key(|&id| {
        // SAFETY: Read-only display query.
        let is_main = unsafe { CGDisplayIsMain(id) };
        !is_main
    });
    Ok(result)
}

/// Live macOS multi-monitor topology provider backed by `CoreGraphics`.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacOsDisplayTopology;

impl MacOsDisplayTopology {
    /// Creates a new macOS display topology provider.
    pub const fn new() -> Self {
        Self
    }
}

impl DisplayTopologyProvider for MacOsDisplayTopology {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn displays(&self) -> Result<Vec<DisplayInfo>, PlatformError> {
        let ids = active_display_ids()?;
        let mut out = Vec::with_capacity(ids.len());
        for (idx, cg_id) in ids.into_iter().enumerate() {
            // SAFETY: `cg_id` was returned by `CGGetActiveDisplayList`.
            let bounds = unsafe { CGDisplayBounds(cg_id) };
            // SAFETY: Read-only query.
            let is_primary = unsafe { CGDisplayIsMain(cg_id) };
            let logical_w = bounds.size.width.round().max(1.0) as u32;
            let logical_h = bounds.size.height.round().max(1.0) as u32;
            let scale_factor = query_display_scale(cg_id, bounds.size.width);

            out.push(DisplayInfo {
                id: u16::try_from(idx).unwrap_or(u16::MAX),
                origin_x: bounds.origin.x.round() as i32,
                origin_y: bounds.origin.y.round() as i32,
                logical_width: logical_w,
                logical_height: logical_h,
                scale_factor,
                is_primary,
            });
        }
        Ok(out)
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn query_display_scale(cg_id: CGDirectDisplayID, logical_width: f64) -> f32 {
    if logical_width <= 0.0 {
        return 1.0;
    }
    // SAFETY: `CGDisplayCopyDisplayMode` returns an owned `CGDisplayModeRef` or null.
    let mode = unsafe { CGDisplayCopyDisplayMode(cg_id) };
    if mode.is_null() {
        return 1.0;
    }
    // SAFETY: `mode` is non-null and released immediately below.
    let pixel_width = unsafe {
        let pw = CGDisplayModeGetPixelWidth(mode);
        CGDisplayModeRelease(mode);
        pw
    };
    if pixel_width == 0 {
        1.0
    } else {
        (pixel_width as f64 / logical_width).clamp(1.0, 4.0) as f32
    }
}

/// Returns `true` when Apple's `ScreenCaptureKit` (`SCStream`) runtime class is available on
/// this macOS version (macOS 12.3+).
pub fn is_screencapturekit_available() -> bool {
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const std::ffi::c_char) -> *mut c_void;
    }
    // SAFETY: Read-only Objective-C runtime class lookup.
    !unsafe { objc_getClass(c"SCStream".as_ptr()) }.is_null()
}

/// RAII listener bound to `CGDisplayRegisterReconfigurationCallback` that automatically refreshes
/// [`crate::LiveCoordinateMapper`] and increments [`crate::DisplayFrameFence`] whenever displays
/// attach, detach, or change Retina scaling.
pub struct MacOsDisplayReconfigurationMonitor {
    ctx_ptr: *mut std::sync::Arc<crate::LiveCoordinateMapper>,
}

impl std::fmt::Debug for MacOsDisplayReconfigurationMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacOsDisplayReconfigurationMonitor")
            .finish_non_exhaustive()
    }
}

// SAFETY: `ctx_ptr` owns a heap-allocated `Arc<LiveCoordinateMapper>` unregistered before freeing.
unsafe impl Send for MacOsDisplayReconfigurationMonitor {}

unsafe extern "C" fn display_reconfig_cb(
    _display: CGDirectDisplayID,
    flags: u32,
    user_info: *mut c_void,
) {
    // Bit 0 (`kCGDisplayBeginConfigurationFlag`) fires before reconfiguration completes; wait for commit.
    if (flags & 1) != 0 || user_info.is_null() {
        return;
    }
    // SAFETY: `user_info` was created via `Box::into_raw` and lives until `Drop`.
    let mapper = unsafe { &*(user_info.cast::<std::sync::Arc<crate::LiveCoordinateMapper>>()) };
    if let Ok(displays) = MacOsDisplayTopology::new().displays() {
        mapper.update_displays(displays);
    }
}

impl MacOsDisplayReconfigurationMonitor {
    /// Registers `CGDisplayRegisterReconfigurationCallback` targeting `live_mapper`.
    pub fn start(
        live_mapper: std::sync::Arc<crate::LiveCoordinateMapper>,
    ) -> Result<Self, PlatformError> {
        let ctx_ptr = Box::into_raw(Box::new(live_mapper));
        // SAFETY: `display_reconfig_cb` and `ctx_ptr` remain valid until `Drop` calls remove.
        let err = unsafe {
            CGDisplayRegisterReconfigurationCallback(display_reconfig_cb, ctx_ptr.cast())
        };
        if err != 0 {
            // SAFETY: Registration failed, reclaim boxed `Arc`.
            unsafe { drop(Box::from_raw(ctx_ptr)) };
            return Err(PlatformError::Capture(format!(
                "CGDisplayRegisterReconfigurationCallback failed (err={err})"
            )));
        }
        Ok(Self { ctx_ptr })
    }
}

impl Drop for MacOsDisplayReconfigurationMonitor {
    fn drop(&mut self) {
        if !self.ctx_ptr.is_null() {
            // SAFETY: Unregister callback before dropping the context allocation.
            unsafe {
                let _ = CGDisplayRemoveReconfigurationCallback(
                    display_reconfig_cb,
                    self.ctx_ptr.cast(),
                );
                drop(Box::from_raw(self.ctx_ptr));
            }
            self.ctx_ptr = std::ptr::null_mut();
        }
    }
}

/// macOS desktop screen capture provider excluding registered HUD/overlay `CGWindowID`s.
#[derive(Debug, Default, Clone, Copy)]
pub struct MacOsDesktopCapture;

impl MacOsDesktopCapture {
    /// Creates a new macOS desktop capture provider.
    pub const fn new() -> Self {
        Self
    }

    /// Returns `true` if macOS Screen Recording TCC permission is currently granted.
    pub fn has_screen_recording_permission() -> bool {
        // SAFETY: Read-only CoreGraphics TCC preflight check.
        unsafe { CGPreflightScreenCaptureAccess() }
    }
}

impl ScreenCaptureProvider for MacOsDesktopCapture {
    fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        if !Self::has_screen_recording_permission() {
            return Err(PlatformError::Capture(
                "macOS Screen Recording permission not granted (System Settings -> Privacy & Security -> Screen Recording)".to_owned(),
            ));
        }

        let ids = active_display_ids()?;
        let cg_id = *ids
            .get(usize::from(display_id))
            .or_else(|| ids.first())
            .ok_or_else(|| PlatformError::Capture("no active macOS displays found".to_owned()))?;

        // SAFETY: `cg_id` is a valid active display ID.
        let bounds = unsafe { CGDisplayBounds(cg_id) };
        let excluded = excluded_window_ids();

        let image = if excluded.is_empty() {
            // SAFETY: `cg_id` is a valid display ID.
            unsafe { CGDisplayCreateImage(cg_id) }
        } else {
            capture_excluding_windows(bounds, &excluded).unwrap_or_else(|| {
                // SAFETY: Fallback to direct display capture; own windows also carry `NSWindowSharingNone`.
                unsafe { CGDisplayCreateImage(cg_id) }
            })
        };

        if image.is_null() {
            return Err(PlatformError::Capture(format!(
                "CoreGraphics returned null image for display {display_id} (cg_id={cg_id})"
            )));
        }

        let rgba_result = cg_image_to_rgba(image, display_id);
        // SAFETY: `image` is non-null and owned by this function.
        unsafe { CGImageRelease(image) };
        rgba_result
    }
}

fn capture_excluding_windows(bounds: CGRect, excluded: &[u32]) -> Option<CGImageRef> {
    // SAFETY: Read-only query of on-screen windows.
    let info_array =
        unsafe { CGWindowListCopyWindowInfo(K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY, 0) };
    if info_array.is_null() {
        return None;
    }

    let key_cstr = c"kCGWindowNumber";
    // SAFETY: Valid NUL-terminated static C string.
    let key_cf =
        unsafe { CFStringCreateWithCString(null(), key_cstr.as_ptr(), K_CF_STRING_ENCODING_UTF8) };
    if key_cf.is_null() {
        // SAFETY: `info_array` is non-null.
        unsafe { CFRelease(info_array) };
        return None;
    }

    let mut kept_window_ids: Vec<*const c_void> = Vec::new();
    // SAFETY: `info_array` is a valid `CFArrayRef` of `CFDictionaryRef`.
    let count = unsafe { CFArrayGetCount(info_array) };
    for idx in 0..count {
        // SAFETY: `idx` is within `0..count`.
        let dict = unsafe { CFArrayGetValueAtIndex(info_array, idx) };
        if dict.is_null() {
            continue;
        }
        // SAFETY: `dict` is a valid `CFDictionaryRef` and `key_cf` is a valid `CFStringRef`.
        let num_ref = unsafe { CFDictionaryGetValue(dict, key_cf) };
        if num_ref.is_null() {
            continue;
        }
        let mut win_id: i32 = 0;
        // SAFETY: `num_ref` is a `CFNumberRef` from `kCGWindowNumber`.
        let ok = unsafe {
            CFNumberGetValue(
                num_ref,
                K_CF_NUMBER_SINT32_TYPE,
                (&raw mut win_id).cast::<c_void>(),
            )
        };
        if ok && win_id > 0 {
            let wid_u32 = u32::try_from(win_id).unwrap_or(0);
            if !excluded.contains(&wid_u32) {
                kept_window_ids.push(wid_u32 as usize as *const c_void);
            }
        }
    }

    // SAFETY: Release owned CF objects.
    unsafe {
        CFRelease(key_cf);
        CFRelease(info_array);
    }

    if kept_window_ids.is_empty() {
        return None;
    }

    // SAFETY: `CGWindowListCreateImageFromArray` expects a `CFArrayRef` whose elements are
    // raw `CGWindowID` values cast to `const void *` (null callbacks).
    let win_array = unsafe {
        CFArrayCreate(
            null(),
            kept_window_ids.as_ptr(),
            isize::try_from(kept_window_ids.len()).unwrap_or(0),
            null(),
        )
    };
    if win_array.is_null() {
        return None;
    }
    // SAFETY: `win_array` is non-null and released right after capture.
    let img = unsafe {
        let created =
            CGWindowListCreateImageFromArray(bounds, win_array, K_CG_WINDOW_IMAGE_DEFAULT);
        CFRelease(win_array);
        created
    };
    if img.is_null() { None } else { Some(img) }
}

#[allow(clippy::cast_precision_loss)]
fn cg_image_to_rgba(
    image: CGImageRef,
    display_id: u16,
) -> Result<CapturedRgbaFrame, PlatformError> {
    // SAFETY: Caller guarantees `image` is a valid non-null `CGImageRef`.
    let width = unsafe { CGImageGetWidth(image) };
    // SAFETY: Caller guarantees `image` is a valid non-null `CGImageRef`.
    let height = unsafe { CGImageGetHeight(image) };
    if width == 0 || height == 0 {
        return Err(PlatformError::Capture(
            "CoreGraphics returned empty 0x0 image".to_owned(),
        ));
    }

    let bytes_per_row = width
        .checked_mul(4)
        .ok_or_else(|| PlatformError::Capture("image row size overflow".to_owned()))?;
    let total_bytes = bytes_per_row
        .checked_mul(height)
        .ok_or_else(|| PlatformError::Capture("image buffer size overflow".to_owned()))?;
    let mut rgba = vec![0u8; total_bytes];

    // SAFETY: Standard CoreGraphics RGBA8 bitmap context backed by `rgba`.
    let color_space = unsafe { CGColorSpaceCreateDeviceRGB() };
    if color_space.is_null() {
        return Err(PlatformError::Capture(
            "CGColorSpaceCreateDeviceRGB returned null".to_owned(),
        ));
    }

    // SAFETY: `rgba` is alive for the entire lifetime of `ctx` and has `bytes_per_row * height` bytes.
    let ctx = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast::<c_void>(),
            width,
            height,
            8,
            bytes_per_row,
            color_space,
            RGBA8_BITMAP_INFO,
        )
    };
    // SAFETY: `color_space` is retained by `ctx` (if non-null) and can be released now.
    unsafe { CGColorSpaceRelease(color_space) };

    if ctx.is_null() {
        return Err(PlatformError::Capture(
            "CGBitmapContextCreate returned null".to_owned(),
        ));
    }

    let rect = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: width as f64,
            height: height as f64,
        },
    };
    // SAFETY: `ctx` and `image` are valid non-null CoreGraphics objects.
    unsafe {
        CGContextDrawImage(ctx, rect, image);
        CGContextRelease(ctx);
    }

    Ok(CapturedRgbaFrame {
        capture_ntp_ms: current_unix_ms(),
        display_id,
        width: u32::try_from(width).unwrap_or(u32::MAX),
        height: u32::try_from(height).unwrap_or(u32::MAX),
        rgba,
    })
}
