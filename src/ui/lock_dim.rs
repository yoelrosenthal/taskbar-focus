//! The dark layer that fades in over every monitor in the last seconds before
//! the PC locks.
//!
//! Each monitor gets one top-most, layered window that clicks pass through, so
//! the PC stays usable until the lock and the lock never waits for the layer.

use std::sync::Once;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::ui::wide;

const CLASS: &str = "TaskbarFocusLockDimLayer";

/// How long before the lock the layer starts fading in, in ms.
pub const FADE_MS: i64 = 10_000;

/// How dark the layer is when the lock is due, out of 255.
const DARKEST: f32 = 170.0;

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else {
            return;
        };
        let class = wide(CLASS);
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class.as_pcwstr(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        });
    });
}

/// How dark the layer should be with `ms` left before the lock.
fn alpha(ms: i64) -> u8 {
    let done = 1.0 - ms.clamp(0, FADE_MS) as f32 / FADE_MS as f32;
    (done * DARKEST).round() as u8
}

/// Whether `layers` still cover exactly the monitors in `monitors`.
unsafe fn covers(layers: &[HWND], monitors: &[RECT]) -> bool {
    layers.len() == monitors.len()
        && layers.iter().zip(monitors).all(|(&hwnd, bounds)| {
            let mut r = RECT::default();
            GetWindowRect(hwnd, &mut r).is_ok() && r == *bounds
        })
}

/// Darken every monitor for `ms` left before the lock, creating the layers if
/// they are not up yet or the monitors have changed since. Returns whether it
/// created them, so whatever must stay above them can be raised again. A
/// failure to create them is logged once and the lock goes ahead without them.
pub fn show(owner: HWND, layers: &mut Vec<HWND>, ms: i64) -> bool {
    unsafe {
        let monitors = crate::ui::alert::monitor_bounds(owner);
        let created = !covers(layers, &monitors);
        if created {
            hide(layers);
            register_class();
            let Ok(instance) = GetModuleHandleW(None) else {
                return false;
            };
            for bounds in monitors {
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_NOACTIVATE,
                    wide(CLASS).as_pcwstr(),
                    PCWSTR::null(),
                    WS_POPUP,
                    bounds.left,
                    bounds.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    Some(owner),
                    None,
                    Some(instance.into()),
                    None,
                );
                match hwnd {
                    Ok(hwnd) => layers.push(hwnd),
                    Err(e) => {
                        static LOGGED: Once = Once::new();
                        LOGGED.call_once(|| {
                            crate::audit::log(&format!("lock: dim layer not shown: {e}"))
                        });
                    }
                }
            }
        }
        for &hwnd in layers.iter() {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha(ms), LWA_ALPHA);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        created
    }
}

/// Lift the layer from every monitor.
pub fn hide(layers: &mut Vec<HWND>) {
    for hwnd in layers.drain(..) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
