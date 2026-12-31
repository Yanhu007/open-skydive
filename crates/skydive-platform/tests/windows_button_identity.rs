//! Interactive, read-only UIA probe against two disposable Win32 windows.
#![cfg(target_os = "windows")]
#![allow(unsafe_code)]

use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};

use skydive_platform::windows::{capture_foreground_hwnd, enable_per_monitor_dpi_v2};
use skydive_platform::windows_accessibility::Win32AccessibilityProvider;
use skydive_platform::{AccessibilityId, AccessibilityProvider, PlatformError};
use skydive_proto::InteractiveNode;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, IsWindow, MSG, PM_REMOVE, PeekMessageW,
    SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, WS_CHILD, WS_OVERLAPPEDWINDOW,
};
use windows_sys::core::w;

struct Panel(HWND);

impl Panel {
    fn new() -> Self {
        // SAFETY: Built-in class and static UTF-16 strings, no user-supplied procedure or data.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                w!("Skydive identity test - click the test button"),
                WS_OVERLAPPEDWINDOW,
                80,
                80,
                460,
                220,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!hwnd.is_null(), "could not create the test window");
        Self(hwnd)
    }

    fn button(&self) -> HWND {
        // SAFETY: The child belongs to this test window and is destroyed with it.
        let button = unsafe {
            CreateWindowExW(
                0,
                w!("BUTTON"),
                w!("Identity marker"),
                WS_CHILD,
                36,
                52,
                220,
                48,
                self.0,
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!button.is_null(), "could not create the test button");
        button
    }

    fn pump_until(&self, ready: impl Fn() -> bool) {
        let start = Instant::now();
        while !ready() {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "test window or UIA timed out"
            );
            // SAFETY: Pump only this thread's messages while the UIA worker queries the controls.
            unsafe {
                assert!(IsWindow(self.0) != 0, "test window closed");
                let mut msg = MSG::default();
                while PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&raw const msg);
                    DispatchMessageW(&raw const msg);
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn show(&self, button: HWND) {
        println!("Click Identity marker in the test window if it is not already active.");
        // SAFETY: Only show this fixture's windows, without forcing foreground activation.
        unsafe {
            ShowWindow(button, SW_SHOWNOACTIVATE);
            ShowWindow(self.0, SW_SHOWNOACTIVATE);
        }
        self.pump_until(|| capture_foreground_hwnd() == self.0 as isize);
    }

    #[allow(clippy::cast_precision_loss)]
    fn inspect(
        &self,
        button: HWND,
        enabled: bool,
    ) -> (AccessibilityId, InteractiveNode, Option<AccessibilityId>) {
        let expected = self.0 as usize;
        let child = button as usize;
        let reader = thread::spawn(move || {
            assert!(
                usize::try_from(capture_foreground_hwnd()) == Ok(expected),
                "test lost focus"
            );
            let provider = Win32AccessibilityProvider::new();
            let (snapshot, window) = provider
                .inspect_button_window()
                .expect("inspect test window");
            assert_eq!(
                window,
                AccessibilityId::Window {
                    handle: expected,
                    process_id: std::process::id()
                }
            );
            assert_ne!(
                provider
                    .button_window_busy(&window)
                    .expect("query idle window"),
                Some(true)
            );
            let mut matches = snapshot
                .interactive_nodes
                .into_iter()
                .filter(|n| n.role == "Button" && n.name == "Identity marker");
            let node = matches.next().expect("missing test button");
            assert!(matches.next().is_none(), "ambiguous test button");
            assert_eq!(node.enabled, enabled);
            let b = node.bounds;
            let center = (
                b.x as f32 + b.width as f32 / 2.0,
                b.y as f32 + b.height as f32 / 2.0,
            );
            let target = InteractiveNode {
                enabled: true,
                ..node.clone()
            };
            let hit = provider.identify_button(&window, center, &target);
            let identity = if enabled {
                let id = hit.expect("missing UIA hit identity");
                assert!(
                    matches!(&id, AccessibilityId::Hosted { handle, runtime_id } if *handle == child && !runtime_id.is_empty())
                );
                Some(id)
            } else {
                assert!(matches!(
                    hit,
                    Err(PlatformError::StaleTarget | PlatformError::WindowChanged)
                ));
                None
            };
            (window, node, identity)
        });
        self.pump_until(|| reader.is_finished());
        assert!(
            capture_foreground_hwnd() == self.0 as isize,
            "test lost focus"
        );
        reader.join().expect("UIA worker failed")
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        // SAFETY: Only the creating thread owns or destroys this top-level window.
        unsafe {
            if IsWindow(self.0) != 0 {
                DestroyWindow(self.0);
            }
        }
    }
}

#[test]
#[ignore = "requires an interactive Windows desktop; activate each test window when prompted"]
fn distinguish_button_and_window_replacement() {
    let _ = enable_per_monitor_dpi_v2();
    let panel = Panel::new();
    let first = panel.button();
    panel.show(first);
    let bound = panel.inspect(first, true);
    // SAFETY: These controls belong to our foreground fixture, not a user application.
    unsafe { EnableWindow(first, 0) };
    panel.inspect(first, false);
    unsafe { EnableWindow(first, 1) };
    assert_eq!(
        panel.inspect(first, true),
        bound,
        "re-enabling changed identity"
    );

    let next = panel.button();
    // SAFETY: Create the replacement before releasing the old HWND, at the same location.
    unsafe {
        assert!(DestroyWindow(first) != 0);
        ShowWindow(next, SW_SHOWNOACTIVATE);
    }
    let replaced = panel.inspect(next, true);
    assert_eq!(bound.0, replaced.0);
    assert_eq!(bound.1, replaced.1);
    assert_ne!(
        bound.2, replaced.2,
        "replacement inherited the old identity"
    );

    let other = Panel::new();
    // SAFETY: Hide only the old test window; the user controls activation of the new one.
    unsafe { ShowWindow(panel.0, SW_HIDE) };
    let second = other.button();
    other.show(second);
    let switched = other.inspect(second, true);
    assert_eq!(replaced.1, switched.1);
    assert_ne!(replaced.0, switched.0, "window replacement went undetected");
    let reader = thread::spawn(move || {
        assert!(matches!(
            Win32AccessibilityProvider::new().button_window_busy(&replaced.0),
            Err(PlatformError::WindowChanged)
        ));
    });
    other.pump_until(|| reader.is_finished());
    reader.join().expect("old window accepted for activity");
}
