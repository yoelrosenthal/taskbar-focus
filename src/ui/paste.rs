//! Pasting into the one-line text boxes a name or a search is typed in.
//!
//! Windows' own one-line text box keeps only what comes before the first line
//! break of the clipboard. Text copied from a web page, a table or a terminal
//! often starts with one, and then nothing at all is pasted. It also gives up
//! at once while another program, such as a clipboard manager, has the
//! clipboard open. A box given to [`accept_lines`] joins the lines instead, and
//! tries for a moment longer.

use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Controls::EM_REPLACESEL;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_NCDESTROY, WM_PASTE};

use crate::ui::wide;

const SUBCLASS: usize = 1;
/// The clipboard format of UTF-16 text, `CF_UNICODETEXT`.
const UNICODE_TEXT: u32 = 13;
/// How often opening the clipboard is tried, and the pause between, in ms.
const TRIES: u32 = 10;
const PAUSE: u64 = 10;

/// Make the text box `edit` take every line of what is pasted, on one line.
///
/// # Safety
/// `edit` must be an edit control of this thread.
pub unsafe fn accept_lines(edit: HWND) {
    let _ = SetWindowSubclass(edit, Some(subclass), SUBCLASS, 0);
}

unsafe extern "system" fn subclass(
    edit: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match msg {
        WM_PASTE => {
            let Some(text) = clipboard_text(edit) else {
                return DefSubclassProc(edit, msg, wparam, lparam);
            };
            let text = wide(&on_one_line(&text));
            SendMessageW(
                edit,
                EM_REPLACESEL,
                Some(WPARAM(1)),
                Some(LPARAM(text.as_pcwstr().0 as isize)),
            );
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let _ = RemoveWindowSubclass(edit, Some(subclass), SUBCLASS);
            DefSubclassProc(edit, msg, wparam, lparam)
        }
        _ => DefSubclassProc(edit, msg, wparam, lparam),
    }
}

/// `text` with its line breaks and tabs, and any spaces around them, turned
/// into single spaces. Other spacing is left as it is.
fn on_one_line(text: &str) -> String {
    match text.contains(char::is_control) {
        true => text
            .split(char::is_control)
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        false => text.to_string(),
    }
}

/// The text on the clipboard, if it holds any.
unsafe fn clipboard_text(owner: HWND) -> Option<String> {
    let opened = (0..TRIES).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(PAUSE));
        }
        OpenClipboard(Some(owner)).is_ok()
    });
    if !opened {
        return None;
    }
    let text = GetClipboardData(UNICODE_TEXT)
        .ok()
        .and_then(|handle| global_text(HGLOBAL(handle.0)));
    let _ = CloseClipboard();
    text
}

/// The UTF-16 text in `memory`, up to its first NUL or the end of the memory.
unsafe fn global_text(memory: HGLOBAL) -> Option<String> {
    let start = GlobalLock(memory) as *const u16;
    if start.is_null() {
        return None;
    }
    let units = std::slice::from_raw_parts(start, GlobalSize(memory) / 2);
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    let text = String::from_utf16_lossy(&units[..end]);
    let _ = GlobalUnlock(memory);
    Some(text)
}
