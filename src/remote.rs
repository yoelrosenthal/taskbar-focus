//! Handing a command to the running instance, and waiting for its answer.
//!
//! The command goes over `WM_COPYDATA` with the handle of a message-only
//! window of ours in `dwData`. The running instance returns
//! [`WILL_ANSWER`] when it will reply, then sends the outcome back the same
//! way, with the exit code in `dwData`. Waiting has no time limit, because a
//! command may be waiting for someone to answer a confirmation on screen; it
//! ends if the running instance closes without answering.

use std::cell::RefCell;
use std::sync::Once;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, IsWindow,
    MsgWaitForMultipleObjects, PeekMessageW, RegisterClassW, SendMessageW, TranslateMessage,
    HWND_MESSAGE, MSG, PM_REMOVE, QS_ALLINPUT, WINDOW_EX_STYLE, WM_COPYDATA, WNDCLASSW,
    WS_OVERLAPPED,
};

use crate::cli::{exit, Command, WILL_ANSWER};

const REPLY_CLASS: &str = "TaskbarFocusCommandReply";

thread_local! {
    static ANSWER: RefCell<Option<(i32, String)>> = const { RefCell::new(None) };
}

/// What became of a command handed over.
pub enum Sent {
    /// The running instance carried it out: an exit code and text to print.
    Answered(i32, String),
    /// Handed over without waiting, or to a version that does not answer.
    Delivered,
    /// No running instance to take it.
    NotRunning,
}

/// Hand `command` to the running instance, waiting for the outcome when
/// `wait`.
pub fn send(command: &Command, wait: bool) -> Sent {
    let class = crate::ui::wide(crate::ui::app::CLASS_MAIN);
    let target = match unsafe { FindWindowW(class.as_pcwstr(), PCWSTR::null()) } {
        Ok(h) if !h.is_invalid() => h,
        _ => return Sent::NotRunning,
    };
    let reply = if wait { reply_window() } else { None };
    let payload = command.encode();
    let cds = COPYDATASTRUCT {
        dwData: reply.map_or(0, |h| h.0 as usize),
        cbData: payload.len() as u32,
        lpData: payload.as_ptr() as *mut _,
    };
    let accepted = unsafe {
        SendMessageW(
            target,
            WM_COPYDATA,
            Some(WPARAM(0)),
            Some(LPARAM(&cds as *const _ as isize)),
        )
    };
    let Some(reply) = reply else {
        return Sent::Delivered;
    };
    let outcome = if accepted.0 == WILL_ANSWER {
        wait_for_answer(target)
    } else {
        Sent::Delivered
    };
    unsafe {
        let _ = DestroyWindow(reply);
    }
    outcome
}

/// Wait up to `limit` for a running instance to open its window.
pub fn wait_until_running(limit: std::time::Duration) -> bool {
    let class = crate::ui::wide(crate::ui::app::CLASS_MAIN);
    let start = std::time::Instant::now();
    while start.elapsed() < limit {
        if let Ok(h) = unsafe { FindWindowW(class.as_pcwstr(), PCWSTR::null()) } {
            if !h.is_invalid() {
                return true;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

fn wait_for_answer(target: HWND) -> Sent {
    loop {
        if let Some((code, text)) = ANSWER.with(|a| a.borrow_mut().take()) {
            return Sent::Answered(code, text);
        }
        if !unsafe { IsWindow(Some(target)) }.as_bool() {
            return Sent::Answered(
                exit::REFUSED,
                format!("{} closed before answering.", crate::APP_NAME),
            );
        }
        unsafe {
            MsgWaitForMultipleObjects(None, false, 250, QS_ALLINPUT);
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// A message-only window for the answer to arrive at.
fn reply_window() -> Option<HWND> {
    static REGISTER: Once = Once::new();
    let class = crate::ui::wide(REPLY_CLASS);
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        REGISTER.call_once(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(reply_proc),
                hInstance: instance.into(),
                lpszClassName: class.as_pcwstr(),
                ..Default::default()
            });
        });
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.as_pcwstr(),
            PCWSTR::null(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
        .ok()
    }
}

unsafe extern "system" fn reply_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg != WM_COPYDATA {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let cds = lparam.0 as *const COPYDATASTRUCT;
    if cds.is_null() {
        return LRESULT(0);
    }
    let text = match (*cds).lpData.is_null() {
        true => String::new(),
        false => {
            let bytes =
                std::slice::from_raw_parts((*cds).lpData as *const u8, (*cds).cbData as usize);
            String::from_utf8_lossy(bytes).into_owned()
        }
    };
    let code = (*cds).dwData as i32;
    ANSWER.with(|a| *a.borrow_mut() = Some((code, text)));
    LRESULT(1)
}
