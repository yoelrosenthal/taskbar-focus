//! The drop-down list of postponement lengths, opened from the arrow of a
//! Postpone button on the lock card or the hover card.
//!
//! Each line gives a length and the lock time it would give. The longest,
//! which the button itself uses, is in bold. It is drawn in the cards' dark
//! colours rather than as a Windows menu so that it reads as part of the card.
//!
//! [`choose`] runs its own message loop, the way a menu does, and returns once
//! a line is chosen or the list is dismissed: by Escape, by a click anywhere
//! else, by another window taking the focus, by the card it came from
//! closing, or by a lock coming due ([`cancel`]).

use std::cell::Cell;
use std::sync::Once;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_LBUTTON,
    VK_MBUTTON, VK_RBUTTON, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::ui::wide;

const CLASS: &str = "TaskbarFocusPostponeList";

const W: i32 = 200;
const PAD: i32 = 6;
const ROW_H: i32 = 30;
/// Space between the button and the list.
const GAP: i32 = 6;
/// How often the list checks for a click outside it, in ms.
const WATCH_MS: u32 = 40;
const TIMER_WATCH: usize = 1;
/// Sent to the list when a click lands outside it.
const WM_DISMISS: u32 = WM_APP + 1;

/// One line of the list.
pub struct Line {
    pub minutes: i64,
    /// What the lock time would become, as the clock shows it.
    pub until: String,
    /// The length the button itself postpones by.
    pub main: bool,
}

thread_local! {
    /// The list that is open, as a raw window handle.
    static OPEN: Cell<Option<isize>> = const { Cell::new(None) };
}

/// A list is open, so a card it came from must stay open too.
pub fn is_open() -> bool {
    OPEN.with(Cell::get).is_some()
}

/// Close the open list without a choice, as when a lock is due.
pub fn cancel() {
    if let Some(raw) = OPEN.with(Cell::get) {
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_DISMISS, WPARAM(0), LPARAM(0));
        }
    }
}

struct State {
    lines: Vec<Line>,
    hot: Option<usize>,
    pressed: Option<usize>,
    tracking: bool,
    done: bool,
    chosen: Option<i64>,
    font: HFONT,
    font_main: HFONT,
    font_until: HFONT,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((b as u32) << 16 | (g as u32) << 8 | r as u32)
}

fn height(count: usize) -> i32 {
    PAD * 2 + ROW_H * count as i32
}

fn row_rect(index: usize) -> RECT {
    let top = PAD + ROW_H * index as i32;
    RECT {
        left: PAD,
        top,
        right: W - PAD,
        bottom: top + ROW_H,
    }
}

fn row_at(st: &State, x: i32, y: i32) -> Option<usize> {
    (0..st.lines.len()).find(|&i| {
        let rc = row_rect(i);
        x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
    })
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else {
            return;
        };
        let class = wide(CLASS);
        RegisterClassW(&WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class.as_pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
    });
}

unsafe fn make_font(height: i32, weight: i32) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -height,
        lfWeight: weight,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    for (slot, unit) in lf.lfFaceName.iter_mut().zip("Segoe UI".encode_utf16()) {
        *slot = unit;
    }
    CreateFontIndirectW(&lf)
}

/// Where the list goes: below the button and lined up with its left edge, or
/// above it when there is no room below, always inside the work area.
fn placement(owner: HWND, button: RECT, h: i32) -> (i32, i32) {
    let work = crate::ui::alert::monitor_work(owner);
    let x = button.left.min(work.right - W).max(work.left);
    let below = button.bottom + GAP;
    let y = match below + h <= work.bottom {
        true => below,
        false => (button.top - GAP - h).max(work.top),
    };
    (x, y)
}

/// Show the list under `button`, in screen coordinates, and wait for a
/// choice. Returns the minutes chosen, or `None` when it was dismissed. The
/// list closes with `owner`.
pub fn choose(owner: HWND, button: RECT, lines: Vec<Line>) -> Option<i64> {
    if lines.is_empty() || is_open() {
        return None;
    }
    register_class();
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let h = height(lines.len());
        let (x, y) = placement(owner, button, h);
        let st = Box::into_raw(Box::new(State {
            lines,
            hot: None,
            pressed: None,
            tracking: false,
            done: false,
            chosen: None,
            font: make_font(15, FW_NORMAL.0 as i32),
            font_main: make_font(15, FW_BOLD.0 as i32),
            font_until: make_font(15, FW_NORMAL.0 as i32),
        }));
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            wide(CLASS).as_pcwstr(),
            wide("Postpone by").as_pcwstr(),
            WS_POPUP,
            x,
            y,
            W,
            h,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        );
        let Ok(hwnd) = hwnd else {
            free(st);
            return None;
        };
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, st as isize);
        let corners = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corners as *const _ as *const _,
            std::mem::size_of_val(&corners) as u32,
        );
        let border = rgb(0x48, 0x44, 0x40);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const _ as *const _,
            std::mem::size_of_val(&border) as u32,
        );
        OPEN.with(|o| o.set(Some(hwnd.0 as isize)));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        SetTimer(Some(hwnd), TIMER_WATCH, WATCH_MS, None);
        let mut msg = MSG::default();
        loop {
            if (*st).done {
                break;
            }
            match GetMessageW(&mut msg, None, 0, 0).0 {
                0 => {
                    PostQuitMessage(msg.wParam.0 as i32);
                    break;
                }
                -1 => break,
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
        }
        OPEN.with(|o| o.set(None));
        let chosen = (*st).chosen;
        free(st);
        chosen
    }
}

unsafe fn free(st: *mut State) {
    let st = Box::from_raw(st);
    let _ = DeleteObject(st.font.into());
    let _ = DeleteObject(st.font_main.into());
    let _ = DeleteObject(st.font_until.into());
}

unsafe fn text(
    hdc: HDC,
    font: HFONT,
    colour: COLORREF,
    s: &str,
    mut rc: RECT,
    how: DRAW_TEXT_FORMAT,
) {
    let old = SelectObject(hdc, font.into());
    SetTextColor(hdc, colour);
    let mut units: Vec<u16> = s.encode_utf16().collect();
    DrawTextW(
        hdc,
        &mut units,
        &mut rc,
        how | DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER,
    );
    SelectObject(hdc, old);
}

unsafe fn round_fill(hdc: HDC, rc: RECT, colour: COLORREF, radius: i32) {
    let brush = CreateSolidBrush(colour);
    let pen = CreatePen(PS_SOLID, 1, colour);
    let old_brush = SelectObject(hdc, brush.into());
    let old_pen = SelectObject(hdc, pen.into());
    let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius, radius);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    let _ = DeleteObject(brush.into());
    let _ = DeleteObject(pen.into());
}

unsafe fn paint(hdc: HDC, st: &State, h: i32) {
    let back = CreateSolidBrush(rgb(0x2C, 0x2A, 0x28));
    FillRect(
        hdc,
        &RECT {
            left: 0,
            top: 0,
            right: W,
            bottom: h,
        },
        back,
    );
    let _ = DeleteObject(back.into());
    SetBkMode(hdc, TRANSPARENT);
    for (i, line) in st.lines.iter().enumerate() {
        let rc = row_rect(i);
        if st.hot == Some(i) {
            let shade = match st.pressed == Some(i) {
                true => rgb(0x44, 0x40, 0x3C),
                false => rgb(0x3A, 0x37, 0x34),
            };
            round_fill(hdc, rc, shade, 8);
        }
        let inner = RECT {
            left: rc.left + 12,
            right: rc.right - 12,
            ..rc
        };
        let font = match line.main {
            true => st.font_main,
            false => st.font,
        };
        text(
            hdc,
            font,
            rgb(0xF2, 0xEF, 0xEC),
            &format!("{} min", line.minutes),
            inner,
            DT_LEFT,
        );
        text(
            hdc,
            st.font_until,
            rgb(0x9C, 0x96, 0x90),
            &format!("\u{2192} {}", line.until),
            inner,
            DT_RIGHT,
        );
    }
}

fn point(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

/// A mouse button is down somewhere other than over the list.
unsafe fn clicked_elsewhere(hwnd: HWND) -> bool {
    let down = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .iter()
        .any(|k| GetAsyncKeyState(k.0 as i32) as u16 & 0x8000 != 0);
    if !down {
        return false;
    }
    let mut pt = POINT::default();
    let mut rc = RECT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = GetWindowRect(hwnd, &mut rc);
    !(pt.x >= rc.left && pt.x < rc.right && pt.y >= rc.top && pt.y < rc.bottom)
}

unsafe fn set_hot(hwnd: HWND, st: &mut State, hot: Option<usize>) {
    if st.hot != hot {
        st.hot = hot;
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// End the list with `chosen`, unless it has already ended.
fn finish(st: &mut State, chosen: Option<i64>) {
    if !st.done {
        st.chosen = chosen;
        st.done = true;
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let h = height(st.lines.len());
            let buffer = CreateCompatibleDC(Some(hdc));
            let bitmap = CreateCompatibleBitmap(hdc, W, h);
            let old = SelectObject(buffer, bitmap.into());
            paint(buffer, st, h);
            let _ = BitBlt(hdc, 0, 0, W, h, Some(buffer), 0, 0, SRCCOPY);
            SelectObject(buffer, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(buffer);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !st.tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                st.tracking = TrackMouseEvent(&mut tme).is_ok();
            }
            let (x, y) = point(lparam);
            set_hot(hwnd, st, row_at(st, x, y));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking = false;
            st.pressed = None;
            set_hot(hwnd, st, None);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point(lparam);
            st.pressed = row_at(st, x, y);
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lparam);
            let at = row_at(st, x, y);
            let pressed = st.pressed.take();
            let _ = InvalidateRect(Some(hwnd), None, false);
            if at.is_some() && at == pressed {
                let minutes = at.map(|i| st.lines[i].minutes);
                finish(st, minutes);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let count = st.lines.len();
            let key = wparam.0 as u16;
            if key == VK_ESCAPE.0 {
                finish(st, None);
            } else if key == VK_RETURN.0 {
                if let Some(i) = st.hot {
                    let minutes = st.lines[i].minutes;
                    finish(st, Some(minutes));
                }
            } else if key == VK_DOWN.0 {
                let next = st.hot.map_or(0, |i| (i + 1) % count);
                set_hot(hwnd, st, Some(next));
            } else if key == VK_UP.0 {
                let next = st.hot.map_or(count - 1, |i| (i + count - 1) % count);
                set_hot(hwnd, st, Some(next));
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_WATCH => {
            if clicked_elsewhere(hwnd) {
                let _ = PostMessageW(Some(hwnd), WM_DISMISS, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_DISMISS => {
            finish(st, None);
            LRESULT(0)
        }
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            finish(st, None);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_ACTIVATE as isize),
        WM_CLOSE => {
            finish(st, None);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_WATCH);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            finish(st, None);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
