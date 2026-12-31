//! macOS global physical input monitor (`CGEventTap`) enforcing `< 5 ms` human input
//! priority yield and unconditional double-`Esc` abort.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr::null;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::macos::K_CG_EVENT_LEFT_MOUSE_DRAGGED;
use crate::macos_capture::CGPoint;
use crate::magic_tag::{RawInputEvent, SyntheticEventTag, YieldAction, YieldDetector};
use crate::traits::PlatformError;

type CFMachPortRef = *mut c_void;
type CFRunLoopSourceRef = *mut c_void;
type CFRunLoopObserverRef = *mut c_void;
type CFRunLoopRef = *mut c_void;
type CGEventTapProxy = *mut c_void;
type CGEventRef = *mut c_void;
type CFStringRef = *const c_void;
type CFTypeRef = *const c_void;

const K_CF_RUN_LOOP_ENTRY: usize = 1;

#[repr(C)]
struct CFRunLoopObserverContext {
    version: isize,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<unsafe extern "C" fn(*const c_void)>,
    copy_description: Option<unsafe extern "C" fn(*const c_void) -> CFStringRef>,
}

/// `kCGSessionEventTap` (1).
const K_CG_SESSION_EVENT_TAP: u32 = 1;
/// `kCGHeadInsertEventTap` (0).
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
/// `kCGEventTapOptionListenOnly` (1) — passive observer, never blocks OS events.
const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;

const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
const K_CG_EVENT_KEY_DOWN: u32 = 10;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

/// `kCGEventSourceUserData` (42).
const K_CG_EVENT_SOURCE_USER_DATA: u32 = 42;
/// `kCGKeyboardEventKeycode` (9).
const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
/// macOS virtual keycode for `Escape` (`kVK_Escape = 0x35`).
const K_VK_ESCAPE: i64 = 53;

type CGEventTapCallBack = unsafe extern "C" fn(
    proxy: CGEventTapProxy,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: CGEventTapCallBack,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFStringRef;
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: CFMachPortRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
    fn CFMachPortInvalidate(port: CFMachPortRef);
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopObserverCreate(
        allocator: *const c_void,
        activities: usize,
        repeats: u8,
        order: isize,
        callback: unsafe extern "C" fn(CFRunLoopObserverRef, usize, *mut c_void),
        context: *mut CFRunLoopObserverContext,
    ) -> CFRunLoopObserverRef;
    fn CFRunLoopAddObserver(rl: CFRunLoopRef, observer: CFRunLoopObserverRef, mode: CFStringRef);
    fn CFRunLoopObserverInvalidate(observer: CFRunLoopObserverRef);
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
}

type YieldCallback = Arc<dyn Fn(YieldAction) + Send + Sync>;
type TapReady = std::sync::mpsc::Sender<Result<usize, String>>;

struct TapContext {
    tap_port: Mutex<usize>,
    detector: Mutex<YieldDetector>,
    last_physical_pt: Mutex<Option<(f64, f64)>>,
    on_action: YieldCallback,
}

/// Active macOS `CGEventTap` physical mouse & keyboard monitor running on a dedicated `CFRunLoop`
/// thread. Automatically stops its run loop and joins on drop.
pub struct MacOsPhysicalInputMonitor {
    run_loop_addr: usize,
    join_handle: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for MacOsPhysicalInputMonitor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MacOsPhysicalInputMonitor")
            .field("run_loop_addr", &self.run_loop_addr)
            .finish_non_exhaustive()
    }
}

impl MacOsPhysicalInputMonitor {
    /// Starts the passive `CGEventTap` monitor thread, invoking `on_action` whenever
    /// untagged physical input or double-`Esc` is observed.
    pub fn start<F>(tag: SyntheticEventTag, on_action: F) -> Result<Self, PlatformError>
    where
        F: Fn(YieldAction) + Send + Sync + 'static,
    {
        let ctx = Arc::new(TapContext {
            tap_port: Mutex::new(0),
            detector: Mutex::new(YieldDetector::new(tag)),
            last_physical_pt: Mutex::new(None),
            on_action: Arc::new(on_action),
        });

        let (tx, rx) = std::sync::mpsc::channel::<Result<usize, String>>();
        let join_handle = thread::Builder::new()
            .name("skydive-macos-event-tap".to_owned())
            .spawn(move || run_tap_loop(&ctx, &tx))
            .map_err(|e| {
                PlatformError::InputInjection(format!("failed to spawn event tap thread: {e}"))
            })?;

        let run_loop_addr = rx
            .recv()
            .map_err(|_| PlatformError::InputInjection("event tap thread exited early".to_owned()))?
            .map_err(PlatformError::InputInjection)?;

        Ok(Self {
            run_loop_addr,
            join_handle: Some(join_handle),
        })
    }
}

impl Drop for MacOsPhysicalInputMonitor {
    fn drop(&mut self) {
        if self.run_loop_addr != 0 {
            let rl = self.run_loop_addr as CFRunLoopRef;
            // SAFETY: Stop is thread-safe. The entry observer retained our reference.
            unsafe {
                CFRunLoopStop(rl);
                CFRelease(rl);
            }
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

unsafe extern "C" fn tap_ready(_: CFRunLoopObserverRef, _: usize, info: *mut c_void) {
    // SAFETY: The non-repeating observer runs on the thread borrowing `tx`
    // and is invalidated before that borrow ends.
    unsafe {
        let tx = &*info.cast::<TapReady>();
        let rl = CFRunLoopGetCurrent();
        CFRetain(rl);
        if tx.send(Ok(rl as usize)).is_err() {
            CFRunLoopStop(rl);
            CFRelease(rl);
        }
    }
}

fn run_tap_loop(ctx: &Arc<TapContext>, tx: &TapReady) {
    let mask = (1u64 << K_CG_EVENT_LEFT_MOUSE_DOWN)
        | (1u64 << K_CG_EVENT_RIGHT_MOUSE_DOWN)
        | (1u64 << K_CG_EVENT_MOUSE_MOVED)
        | (1u64 << K_CG_EVENT_LEFT_MOUSE_DRAGGED)
        | (1u64 << K_CG_EVENT_KEY_DOWN);

    let raw_ctx = Arc::into_raw(Arc::clone(ctx)).cast_mut().cast::<c_void>();
    // SAFETY: `raw_ctx` stays valid until after `CFRunLoopRun` returns and tap is invalidated.
    let tap = unsafe {
        CGEventTapCreate(
            K_CG_SESSION_EVENT_TAP,
            K_CG_HEAD_INSERT_EVENT_TAP,
            K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
            mask,
            event_tap_callback,
            raw_ctx,
        )
    };

    if tap.is_null() {
        // SAFETY: Reclaim `Arc` reference leaked above.
        unsafe { drop(Arc::from_raw(raw_ctx.cast::<TapContext>())) };
        let _ = tx.send(Err(
            "CGEventTapCreate failed (check macOS Accessibility / Input Monitoring permission)"
                .to_owned(),
        ));
        return;
    }

    *ctx.tap_port
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = tap as usize;

    // SAFETY: `tap` is non-null.
    let source = unsafe { CFMachPortCreateRunLoopSource(null(), tap, 0) };
    if source.is_null() {
        // SAFETY: Clean up `tap` and reclaimed `Arc`.
        unsafe {
            CFMachPortInvalidate(tap);
            CFRelease(tap);
            drop(Arc::from_raw(raw_ctx.cast::<TapContext>()));
        }
        let _ = tx.send(Err("CFMachPortCreateRunLoopSource returned null".to_owned()));
        return;
    }

    // SAFETY: Attach source to current thread's `CFRunLoop` and enable tap.
    let rl = unsafe {
        let rl = CFRunLoopGetCurrent();
        CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);
        rl
    };

    // A stop issued before CFRunLoopRun enters its first mode can be lost.
    // Publish readiness from inside that mode, not from the preceding line.
    let mut context = CFRunLoopObserverContext {
        version: 0,
        info: std::ptr::from_ref(tx).cast_mut().cast(),
        retain: None,
        release: None,
        copy_description: None,
    };
    // SAFETY: The observer borrows the sender only for this run. Invalidate
    // it on the same thread before releasing the source and tap context.
    unsafe {
        let observer = CFRunLoopObserverCreate(
            null(),
            K_CF_RUN_LOOP_ENTRY,
            0,
            0,
            tap_ready,
            &raw mut context,
        );
        if observer.is_null() {
            let _ = tx.send(Err("CFRunLoopObserverCreate returned null".to_owned()));
        } else {
            CFRunLoopAddObserver(rl, observer, kCFRunLoopCommonModes);
            CFRunLoopRun();
            CFRunLoopObserverInvalidate(observer);
            CFRelease(observer);
        }
        CFMachPortInvalidate(tap);
        CFRelease(source);
        CFRelease(tap);
        drop(Arc::from_raw(raw_ctx.cast::<TapContext>()));
    }
}

#[allow(clippy::cast_sign_loss)]
unsafe extern "C" fn event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef {
    if user_info.is_null() {
        return event;
    }
    // SAFETY: `user_info` points to a live `TapContext` owned by `run_tap_loop`.
    let ctx = unsafe { &*user_info.cast::<TapContext>() };

    if event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT
        || event_type == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    {
        let tap_addr = *ctx
            .tap_port
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if tap_addr != 0 {
            // SAFETY: Re-enable our own event tap if macOS temporarily disabled it.
            unsafe { CGEventTapEnable(tap_addr as CFMachPortRef, true) };
        }
        return event;
    }

    if event.is_null() {
        return event;
    }

    // SAFETY: `event` is a valid non-null `CGEventRef`.
    let source_tag =
        unsafe { CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA) } as u64;

    let raw_event = match event_type {
        K_CG_EVENT_MOUSE_MOVED => {
            // SAFETY: `event` is valid.
            let pt = unsafe { CGEventGetLocation(event) };
            let mut last = ctx
                .last_physical_pt
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if source_tag == 0 {
                if let Some((lx, ly)) = *last
                    && (pt.x - lx).abs() < 6.0
                    && (pt.y - ly).abs() < 6.0
                {
                    return event;
                }
                *last = Some((pt.x, pt.y));
            }
            RawInputEvent::Pointer { source_tag }
        }
        K_CG_EVENT_LEFT_MOUSE_DOWN
        | K_CG_EVENT_RIGHT_MOUSE_DOWN
        | K_CG_EVENT_LEFT_MOUSE_DRAGGED => RawInputEvent::Pointer { source_tag },
        K_CG_EVENT_KEY_DOWN => {
            // SAFETY: `event` is valid.
            let keycode =
                unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) };
            RawInputEvent::KeyDown {
                source_tag,
                is_escape: keycode == K_VK_ESCAPE,
            }
        }
        _ => return event,
    };

    let action = ctx
        .detector
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .observe(raw_event, Instant::now());

    if action != YieldAction::IgnoreSynthetic {
        (ctx.on_action)(action);
    }

    event
}
