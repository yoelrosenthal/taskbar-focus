//! Printing from a program that has no console of its own.
//!
//! A release build is a GUI subsystem binary, so `println!` would go nowhere.
//! When the output is redirected to a file or a pipe, it is written there, so
//! `taskbar-focus.exe --status > status.txt` and `$x = taskbar-focus.exe
//! --status` work. Otherwise it goes to the console of the shell that started
//! the program, and with no shell at all, as from a shortcut, only things the
//! user asked to see are shown, in a message box.

use windows::Win32::Foundation::{
    CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT, HWND,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileType, FILE_GENERIC_WRITE, FILE_SHARE_WRITE, FILE_TYPE_DISK, FILE_TYPE_PIPE,
    OPEN_EXISTING,
};
use windows::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleWindow, GetStdHandle, WriteConsoleW,
    ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_OK};

/// Where text printed by this process ends up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sink {
    /// Redirected to a file or a pipe.
    Redirected,
    /// The console of the shell that started the program.
    Console,
    /// Nowhere to print: only a message box can show it.
    Nowhere,
}

/// Find out where output goes, attaching to the parent's console if that is
/// where. Called once, before anything is printed.
pub fn sink() -> Sink {
    unsafe {
        if redirected(STD_OUTPUT_HANDLE).is_some() {
            return Sink::Redirected;
        }
        if !GetConsoleWindow().is_invalid() || AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
            return Sink::Console;
        }
    }
    Sink::Nowhere
}

/// Let go of the parent's console before running as the app, so closing that
/// window or pressing Ctrl+C there does not end the app with it.
pub fn release(sink: Sink) {
    if sink == Sink::Console {
        unsafe {
            let _ = FreeConsole();
        }
    }
}

/// Keep our standard handles out of any process we start, so a caller reading
/// our output through a pipe sees it close when we exit.
pub fn stop_inheriting() {
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe {
            if let Ok(handle) = GetStdHandle(which) {
                if !handle.is_invalid() && !handle.0.is_null() {
                    let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
                }
            }
        }
    }
}

/// The standard handle `which`, when it is a file or a pipe.
unsafe fn redirected(which: STD_HANDLE) -> Option<HANDLE> {
    let handle = GetStdHandle(which).ok()?;
    if handle.is_invalid() || handle.0.is_null() {
        return None;
    }
    let kind = GetFileType(handle);
    (kind == FILE_TYPE_DISK || kind == FILE_TYPE_PIPE).then_some(handle)
}

/// Print `text` as output. With nowhere to print, show it in a message box
/// only when `or_box`.
pub fn out(sink: Sink, text: &str, or_box: bool) {
    write(sink, STD_OUTPUT_HANDLE, text, or_box);
}

/// Print `text` as an error, falling back like [`out`].
pub fn err(sink: Sink, text: &str, or_box: bool) {
    write(sink, STD_ERROR_HANDLE, text, or_box);
}

/// Whether standard output or standard error goes to a file or a pipe, which
/// the caller reads until every process holding it has closed it.
pub fn any_redirected() -> bool {
    unsafe { redirected(STD_OUTPUT_HANDLE).is_some() || redirected(STD_ERROR_HANDLE).is_some() }
}

/// Each stream goes where it was sent: a redirected stream to its file or
/// pipe, an error to standard output when only that is redirected, and
/// anything else to the console. A failed write to a file or pipe is dropped,
/// as a message box there would hold up the script reading it.
fn write(sink: Sink, which: STD_HANDLE, text: &str, or_box: bool) {
    use std::io::Write;
    if text.is_empty() {
        return;
    }
    let line = format!("{text}\r\n");
    let target = unsafe {
        match redirected(which) {
            Some(_) => Some(which),
            None if redirected(STD_OUTPUT_HANDLE).is_some() => Some(STD_OUTPUT_HANDLE),
            None => None,
        }
    };
    match target {
        Some(STD_ERROR_HANDLE) => {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
        Some(_) => {
            let _ = std::io::stdout().write_all(line.as_bytes());
        }
        None => {
            let shown = sink == Sink::Console && unsafe { to_console(text) };
            if !shown && or_box {
                message_box(text);
            }
        }
    }
}

unsafe fn to_console(text: &str) -> bool {
    let name = crate::ui::wide("CONOUT$");
    let Ok(handle) = CreateFileW(
        name.as_pcwstr(),
        FILE_GENERIC_WRITE.0,
        FILE_SHARE_WRITE,
        None,
        OPEN_EXISTING,
        Default::default(),
        None,
    ) else {
        return false;
    };
    if handle.is_invalid() {
        return false;
    }
    let lines = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let wide: Vec<u16> = format!("{lines}\r\n").encode_utf16().collect();
    let ok = WriteConsoleW(handle, &wide, None, None).is_ok();
    let _ = CloseHandle(handle);
    ok
}

fn message_box(text: &str) {
    let body = crate::ui::wide(text);
    let title = crate::ui::wide(crate::APP_NAME);
    unsafe {
        MessageBoxW(
            Some(HWND::default()),
            body.as_pcwstr(),
            title.as_pcwstr(),
            MB_OK,
        );
    }
}
