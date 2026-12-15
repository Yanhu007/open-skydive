//! Windows multi-monitor DPI topology discovery and desktop screen capture.
//!
//! Windows DWM automatically excludes windows that called
//! `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` from desktop `BitBlt` captures.

#![allow(unsafe_code)]

use std::mem::size_of;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW,
    HDC, HMONITOR, MONITORINFO, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MONITORINFOF_PRIMARY, SM_CXSCREEN, SM_CYSCREEN,
};
use windows_sys::core::BOOL;

use crate::capture::{CapturedRgbaFrame, current_unix_ms};
use crate::coordinates::DisplayInfo;
use crate::traits::{DisplayTopologyProvider, PlatformError, ScreenCaptureProvider};

/// Live Windows multi-monitor topology provider backed by `EnumDisplayMonitors` + `GetDpiForMonitor`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32DisplayTopology;

impl Win32DisplayTopology {
    /// Creates a new Win32 display topology provider.
    pub const fn new() -> Self {
        Self
    }
}

impl DisplayTopologyProvider for Win32DisplayTopology {
    fn displays(&self) -> Result<Vec<DisplayInfo>, PlatformError> {
        let mut collected: Vec<DisplayInfo> = Vec::new();
        let lparam = (&raw mut collected) as LPARAM;
        // SAFETY: Callback writes exclusively to `collected` during the synchronous `EnumDisplayMonitors` call.
        let ok =
            unsafe { EnumDisplayMonitors(null_mut(), null_mut(), Some(monitor_enum_proc), lparam) };
        if ok == 0 || collected.is_empty() {
            // Fallback to primary display dimensions if enumeration returns empty (e.g. headless session).
            // SAFETY: Read-only Win32 system metrics queries.
            let (w, h) = unsafe {
                (
                    GetSystemMetrics(SM_CXSCREEN).max(1),
                    GetSystemMetrics(SM_CYSCREEN).max(1),
                )
            };
            collected.push(DisplayInfo {
                id: 0,
                origin_x: 0,
                origin_y: 0,
                logical_width: u32::try_from(w).unwrap_or(1920),
                logical_height: u32::try_from(h).unwrap_or(1080),
                scale_factor: 1.0,
                is_primary: true,
            });
        }
        Ok(collected)
    }
}

#[allow(clippy::cast_precision_loss)]
unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list_ptr = lparam as *mut Vec<DisplayInfo>;
    if list_ptr.is_null() {
        return 0;
    }
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        rcMonitor: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        rcWork: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        dwFlags: 0,
    };
    // SAFETY: `info.cbSize` is initialized and `hmonitor` is supplied by `EnumDisplayMonitors`.
    if unsafe { GetMonitorInfoW(hmonitor, &raw mut info) } == 0 {
        return 1;
    }

    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    // SAFETY: Standard Win32 per-monitor DPI query; defaults to 96 DPI on failure.
    let hr =
        unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y) };
    let scale_factor = if hr == 0 && dpi_x > 0 {
        dpi_x as f32 / 96.0
    } else {
        1.0
    };

    let width = u32::try_from(info.rcMonitor.right.saturating_sub(info.rcMonitor.left))
        .unwrap_or(1)
        .max(1);
    let height = u32::try_from(info.rcMonitor.bottom.saturating_sub(info.rcMonitor.top))
        .unwrap_or(1)
        .max(1);

    // SAFETY: `list_ptr` is uniquely borrowed for the duration of `EnumDisplayMonitors`.
    let list = unsafe { &mut *list_ptr };
    let id = u16::try_from(list.len()).unwrap_or(u16::MAX);
    list.push(DisplayInfo {
        id,
        origin_x: info.rcMonitor.left,
        origin_y: info.rcMonitor.top,
        logical_width: width,
        logical_height: height,
        scale_factor,
        is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
    });
    1
}

/// Windows desktop capture provider honoring `WDA_EXCLUDEFROMCAPTURE` self-exclusion.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32DesktopCapture {
    topology: Win32DisplayTopology,
}

impl Win32DesktopCapture {
    /// Creates a new Windows desktop capture provider.
    pub const fn new() -> Self {
        Self {
            topology: Win32DisplayTopology::new(),
        }
    }
}

impl ScreenCaptureProvider for Win32DesktopCapture {
    fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        let displays = self.topology.displays()?;
        let disp = displays
            .iter()
            .find(|d| d.id == display_id)
            .or_else(|| displays.iter().find(|d| d.is_primary))
            .or_else(|| displays.first())
            .ok_or_else(|| PlatformError::Capture("no active display found".to_owned()))?;

        let width = i32::try_from(disp.logical_width)
            .map_err(|_| PlatformError::Capture("display width overflow".to_owned()))?;
        let height = i32::try_from(disp.logical_height)
            .map_err(|_| PlatformError::Capture("display height overflow".to_owned()))?;

        // SAFETY: All GDI handles are checked for null and released before returning.
        unsafe {
            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                return Err(PlatformError::Capture("GetDC(NULL) failed".to_owned()));
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                ReleaseDC(null_mut(), screen_dc);
                return Err(PlatformError::Capture(
                    "CreateCompatibleDC failed".to_owned(),
                ));
            }
            let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
            if bitmap.is_null() {
                DeleteDC(mem_dc);
                ReleaseDC(null_mut(), screen_dc);
                return Err(PlatformError::Capture(
                    "CreateCompatibleBitmap failed".to_owned(),
                ));
            }

            let prev_obj = SelectObject(mem_dc, bitmap);
            let blt_ok = BitBlt(
                mem_dc,
                0,
                0,
                width,
                height,
                screen_dc,
                disp.origin_x,
                disp.origin_y,
                SRCCOPY,
            );

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(40),
                    biWidth: width,
                    // Negative height requests top-down pixel order.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed(); 1],
            };

            let byte_len = (disp.logical_width as usize)
                .saturating_mul(disp.logical_height as usize)
                .saturating_mul(4);
            let mut pixels = vec![0u8; byte_len];

            let lines = if blt_ok != 0 {
                GetDIBits(
                    mem_dc,
                    bitmap,
                    0,
                    disp.logical_height,
                    pixels.as_mut_ptr().cast(),
                    &raw mut bmi,
                    DIB_RGB_COLORS,
                )
            } else {
                0
            };

            SelectObject(mem_dc, prev_obj);
            DeleteObject(bitmap);
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);

            if blt_ok == 0 || lines == 0 {
                return Err(PlatformError::Capture(format!(
                    "desktop BitBlt/GetDIBits failed: {}",
                    std::io::Error::last_os_error()
                )));
            }

            // Convert Win32 BGRA -> RGBA8 with opaque alpha.
            for chunk in pixels.chunks_exact_mut(4) {
                chunk.swap(0, 2);
                chunk[3] = 255;
            }

            Ok(CapturedRgbaFrame {
                capture_ntp_ms: current_unix_ms(),
                display_id: disp.id,
                width: disp.logical_width,
                height: disp.logical_height,
                rgba: pixels,
            })
        }
    }
}
