//! Atomic Windows clipboard text injection fallback with instant prior-clipboard restoration.

#![allow(unsafe_code)]

use std::ptr::{copy_nonoverlapping, null_mut};

use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

use crate::traits::{InputInjector, PlatformError};

/// Win32 `CF_UNICODETEXT` clipboard format constant (`13`).
const CF_UNICODETEXT: u32 = 13;

/// Reads the current Unicode text from the Windows clipboard, if present.
pub fn read_clipboard_text() -> Option<String> {
    // SAFETY: Standard Win32 clipboard open/lock/unlock/close sequence.
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        let result = if handle.is_null() {
            None
        } else {
            let ptr = GlobalLock(handle).cast::<u16>();
            if ptr.is_null() {
                None
            } else {
                let mut len = 0usize;
                while *ptr.add(len) != 0 && len < 1_048_576 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let text = String::from_utf16_lossy(slice);
                GlobalUnlock(handle);
                Some(text)
            }
        };
        CloseClipboard();
        result
    }
}

/// Writes UTF-8 `text` as `CF_UNICODETEXT` to the Windows clipboard.
pub fn write_clipboard_text(text: &str) -> Result<(), PlatformError> {
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let byte_len = utf16.len() * size_of::<u16>();

    // SAFETY: Allocates `GMEM_MOVEABLE` memory, copies null-terminated UTF-16, and transfers ownership to OS.
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return Err(PlatformError::InputInjection(
                "OpenClipboard failed".to_owned(),
            ));
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return Err(PlatformError::InputInjection(
                "GlobalAlloc for clipboard failed".to_owned(),
            ));
        }
        let dst = GlobalLock(hmem).cast::<u16>();
        if dst.is_null() {
            CloseClipboard();
            return Err(PlatformError::InputInjection(
                "GlobalLock for clipboard failed".to_owned(),
            ));
        }
        copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
        GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            CloseClipboard();
            return Err(PlatformError::InputInjection(
                "SetClipboardData failed".to_owned(),
            ));
        }
        CloseClipboard();
    }
    Ok(())
}

/// Injects `text` via an atomic clipboard transaction (`save -> write -> Ctrl+V -> restore`).
pub fn inject_text_via_atomic_clipboard(
    text: &str,
    injector: &dyn InputInjector,
) -> Result<(), PlatformError> {
    let previous = read_clipboard_text();
    write_clipboard_text(text)?;
    let paste_res = injector.hotkey(&["ctrl".to_owned(), "v".to_owned()]);
    if let Some(prev) = previous {
        let _ = write_clipboard_text(&prev);
    }
    paste_res
}
