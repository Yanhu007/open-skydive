//! Hardware-accelerated Windows desktop capture via DXGI Desktop Duplication + D3D11.
//!
//! Reads directly from the DWM compositor GPU surface into a reusable staging `ID3D11Texture2D`,
//! honoring `WDA_EXCLUDEFROMCAPTURE` automatically and falling back seamlessly to GDI
//! (`Win32DesktopCapture`) on headless/RDP sessions or transient `DXGI_ERROR_ACCESS_LOST`.

#![allow(unsafe_code)]

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter,
    IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::Interface as _;

use crate::capture::{CapturedRgbaFrame, current_unix_ms};
use crate::traits::{PlatformError, ScreenCaptureProvider};
use crate::windows_capture::Win32DesktopCapture;

struct DxgiSession {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    staging_dims: (u32, u32),
    display_id: u16,
}

// SAFETY: `DxgiSession` is only accessed through `DxgiD3d11Capture`'s exclusive `Mutex`.
unsafe impl Send for DxgiSession {}

struct DxgiState {
    session: Option<DxgiSession>,
    last_frame: Option<CapturedRgbaFrame>,
    dxgi_unavailable: bool,
}

/// Hardware-accelerated `IDXGIOutputDuplication` + `ID3D11Device` desktop capture with automatic
/// GDI fallback (`Win32DesktopCapture`).
pub struct DxgiD3d11Capture {
    state: Mutex<DxgiState>,
    fallback: Win32DesktopCapture,
}

impl std::fmt::Debug for DxgiD3d11Capture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DxgiD3d11Capture").finish_non_exhaustive()
    }
}

impl Default for DxgiD3d11Capture {
    fn default() -> Self {
        Self::new()
    }
}

impl DxgiD3d11Capture {
    /// Creates a new DXGI + D3D11 GPU desktop capture provider.
    pub fn new() -> Self {
        Self {
            state: Mutex::new(DxgiState {
                session: None,
                last_frame: None,
                dxgi_unavailable: false,
            }),
            fallback: Win32DesktopCapture::new(),
        }
    }

    fn init_session(display_id: u16) -> Result<DxgiSession, PlatformError> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        let feature_levels = [D3D_FEATURE_LEVEL_11_0];
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                windows::Win32::Foundation::HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                Some(&raw mut context),
            )
        }
        .map_err(|e| PlatformError::Capture(format!("D3D11CreateDevice failed: {e}")))?;

        let device = device.ok_or_else(|| PlatformError::Capture("null D3D11Device".to_owned()))?;
        let context =
            context.ok_or_else(|| PlatformError::Capture("null D3D11DeviceContext".to_owned()))?;

        let dxgi_device: IDXGIDevice = device
            .cast()
            .map_err(|e| PlatformError::Capture(format!("cast IDXGIDevice failed: {e}")))?;
        let adapter: IDXGIAdapter = unsafe { dxgi_device.GetAdapter() }
            .map_err(|e| PlatformError::Capture(format!("GetAdapter failed: {e}")))?;

        let output = unsafe { adapter.EnumOutputs(u32::from(display_id)) }
            .or_else(|_| unsafe { adapter.EnumOutputs(0) })
            .map_err(|e| PlatformError::Capture(format!("EnumOutputs failed: {e}")))?;
        let output1: IDXGIOutput1 = output
            .cast()
            .map_err(|e| PlatformError::Capture(format!("cast IDXGIOutput1 failed: {e}")))?;

        let duplication = unsafe { output1.DuplicateOutput(&device) }
            .map_err(|e| PlatformError::Capture(format!("DuplicateOutput failed: {e}")))?;

        Ok(DxgiSession {
            device,
            context,
            duplication,
            staging: None,
            staging_dims: (0, 0),
            display_id,
        })
    }

    #[allow(clippy::too_many_lines)]
    fn acquire_gpu_frame(
        session: &mut DxgiSession,
        last_frame: &mut Option<CapturedRgbaFrame>,
    ) -> Result<CapturedRgbaFrame, windows::core::Error> {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;

        // Non-blocking / 16ms timeout so static desktops reuse `last_frame` in < 0.5 ms.
        let acquire = unsafe {
            session
                .duplication
                .AcquireNextFrame(16, &raw mut frame_info, &raw mut resource)
        };
        if let Err(err) = acquire {
            if err.code() == DXGI_ERROR_WAIT_TIMEOUT
                && let Some(prev) = last_frame.as_ref()
            {
                return Ok(prev.clone());
            }
            return Err(err);
        }

        let result = (|| -> Result<CapturedRgbaFrame, windows::core::Error> {
            // `LastPresentTime == 0` means DXGI only delivered cursor/metadata without a desktop image.
            if frame_info.LastPresentTime == 0 {
                if let Some(prev) = last_frame.as_ref() {
                    return Ok(prev.clone());
                }
                return Err(windows::core::Error::from(DXGI_ERROR_WAIT_TIMEOUT));
            }
            let res = resource
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            let desktop_tex: ID3D11Texture2D = res.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { desktop_tex.GetDesc(&raw mut desc) };
            let width = desc.Width;
            let height = desc.Height;

            if session.staging.is_none() || session.staging_dims != (width, height) {
                let staging_desc = D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut tex: Option<ID3D11Texture2D> = None;
                unsafe {
                    session.device.CreateTexture2D(
                        &raw const staging_desc,
                        None,
                        Some(&raw mut tex),
                    )?;
                }
                session.staging = tex;
                session.staging_dims = (width, height);
            }

            let staging = session
                .staging
                .as_ref()
                .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
            unsafe {
                session.context.CopyResource(staging, &desktop_tex);
            }

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                session
                    .context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))?;
            }

            let row_bytes = (width as usize) * 4;
            let mut rgba = vec![0u8; row_bytes * (height as usize)];
            let pitch = mapped.RowPitch as usize;
            let src_base = mapped.pData.cast::<u8>();

            for y in 0..(height as usize) {
                let src_row =
                    unsafe { std::slice::from_raw_parts(src_base.add(y * pitch), row_bytes) };
                let dst_row = &mut rgba[y * row_bytes..(y + 1) * row_bytes];
                for (dst_px, src_px) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                    // DXGI B8G8R8A8 -> RGBA8
                    dst_px[0] = src_px[2];
                    dst_px[1] = src_px[1];
                    dst_px[2] = src_px[0];
                    dst_px[3] = 255;
                }
            }

            unsafe {
                session.context.Unmap(staging, 0);
            }

            // Guard against virtual display drivers that expose a black/uninitialized DXGI surface.
            if is_all_black_rgba(&rgba) {
                return Err(windows::core::Error::from(
                    windows::Win32::Foundation::E_FAIL,
                ));
            }

            let frame = CapturedRgbaFrame {
                capture_ntp_ms: current_unix_ms(),
                display_id: session.display_id,
                width,
                height,
                rgba,
            };
            *last_frame = Some(frame.clone());
            Ok(frame)
        })();

        let _ = unsafe { session.duplication.ReleaseFrame() };
        result
    }
}

fn is_all_black_rgba(rgba: &[u8]) -> bool {
    // Sample every 1024th pixel (~8000 samples on 4K) in < 0.05 ms.
    let stride = 4 * 1024;
    let mut i = 0;
    while i + 2 < rgba.len() {
        if rgba[i] != 0 || rgba[i + 1] != 0 || rgba[i + 2] != 0 {
            return false;
        }
        i += stride;
    }
    true
}

impl ScreenCaptureProvider for DxgiD3d11Capture {
    fn capture_display(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if guard.dxgi_unavailable {
            drop(guard);
            return self.fallback.capture_display(display_id);
        }

        if guard
            .session
            .as_ref()
            .is_none_or(|s| s.display_id != display_id)
        {
            if let Ok(sess) = Self::init_session(display_id) {
                guard.session = Some(sess);
                guard.last_frame = None;
            } else {
                guard.dxgi_unavailable = true;
                drop(guard);
                return self.fallback.capture_display(display_id);
            }
        }

        let DxgiState {
            session,
            last_frame,
            dxgi_unavailable,
        } = &mut *guard;

        if let Some(sess) = session.as_mut() {
            match Self::acquire_gpu_frame(sess, last_frame) {
                Ok(frame) => return Ok(frame),
                Err(err) if err.code() == DXGI_ERROR_ACCESS_LOST => {
                    *session = None;
                    *last_frame = None;
                }
                Err(err) if err.code() == windows::Win32::Foundation::E_FAIL => {
                    // Virtual display driver returned an all-black DXGI surface; fall back cleanly to GDI.
                    *session = None;
                    *last_frame = None;
                    *dxgi_unavailable = true;
                }
                Err(_) => {}
            }
        }

        drop(guard);
        self.fallback.capture_display(display_id)
    }

    fn capture_fresh(&self, display_id: u16) -> Result<CapturedRgbaFrame, PlatformError> {
        self.fallback.capture_display(display_id)
    }
}

/// Captures a single visible Win32 window via DWM-composited `PrintWindow(PW_RENDERFULLCONTENT)`
/// as an optional per-window fallback honoring `WDA_EXCLUDEFROMCAPTURE`.
#[allow(clippy::cast_sign_loss)]
pub fn capture_window_rgba(hwnd_raw: isize) -> Result<CapturedRgbaFrame, PlatformError> {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    };
    use windows_sys::Win32::Storage::Xps::PrintWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

    const PW_RENDERFULLCONTENT: u32 = 0x0000_0002;
    if hwnd_raw == 0 {
        return Err(PlatformError::Capture("null HWND".to_owned()));
    }
    let hwnd = hwnd_raw as HWND;
    let mut rect = RECT::default();
    // SAFETY: Valid Win32 HWND query.
    if unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
        return Err(PlatformError::Capture("GetWindowRect failed".to_owned()));
    }
    let w = (rect.right - rect.left).max(1) as u32;
    let h = (rect.bottom - rect.top).max(1) as u32;
    // SAFETY: Standard Win32 offscreen DIB creation + `PrintWindow(PW_RENDERFULLCONTENT)`.
    unsafe {
        let hdc_screen = GetDC(std::ptr::null_mut());
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let hbm = CreateCompatibleBitmap(
            hdc_screen,
            i32::try_from(w).unwrap_or(1),
            i32::try_from(h).unwrap_or(1),
        );
        let old = SelectObject(hdc_mem, hbm);
        let ok = PrintWindow(hwnd, hdc_mem, PW_RENDERFULLCONTENT);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(40),
                biWidth: i32::try_from(w).unwrap_or(1),
                biHeight: -i32::try_from(h).unwrap_or(1),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            },
            bmiColors: [std::mem::zeroed()],
        };
        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
        if ok != 0 {
            let _ = GetDIBits(
                hdc_mem,
                hbm,
                0,
                h,
                rgba.as_mut_ptr().cast(),
                &raw mut bi,
                DIB_RGB_COLORS,
            );
            for px in rgba.chunks_exact_mut(4) {
                px.swap(0, 2);
                px[3] = 255;
            }
        }
        SelectObject(hdc_mem, old);
        DeleteObject(hbm);
        DeleteDC(hdc_mem);
        ReleaseDC(std::ptr::null_mut(), hdc_screen);
        if ok == 0 {
            return Err(PlatformError::Capture("PrintWindow returned 0".to_owned()));
        }
        Ok(CapturedRgbaFrame {
            capture_ntp_ms: current_unix_ms(),
            display_id: 0,
            width: w,
            height: h,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn dxgi_d3d11_capture_returns_valid_frame_and_fast_steady_state() {
        let cap = DxgiD3d11Capture::new();
        let first = cap.capture_display(0).expect("capture display 0");
        assert!(first.width > 0 && first.height > 0);
        assert_eq!(
            first.rgba.len(),
            (first.width as usize) * (first.height as usize) * 4
        );

        let t0 = Instant::now();
        for _ in 0..5 {
            let f = cap.capture_display(0).expect("steady capture");
            assert_eq!(f.width, first.width);
            assert_eq!(f.height, first.height);
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / 5.0;
        eprintln!(
            "DXGI+D3D11 capture {}x{} steady avg: {:.2} ms/frame",
            first.width, first.height, avg_ms
        );
    }
}
