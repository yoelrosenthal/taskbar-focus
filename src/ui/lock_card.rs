//! The card for PC locks: warnings, countdowns and refusals.
//!
//! Like the alerts it is an ordinary top-most window, so Do Not Disturb cannot
//! hide it. It differs in that clicking outside never closes it. Countdown
//! cards do not dim the screen, because the dimmed area blocks every click and
//! a countdown is the only time left to use the PC.

use std::sync::Once;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::lock::settings::postpone_lengths;
use crate::lock::{Action, Card, CardKind, Kind};
use crate::os::localtime::format_when;
use crate::ui::alert::monitor_work;
use crate::ui::wide;

const CLASS: &str = "TaskbarFocusLockCard";
const DIM_CLASS: &str = "TaskbarFocusLockDim";

/// Posted to the owner when a button is clicked: `wparam` is its index,
/// with [`ARROW`] added when it was the button's drop-down arrow.
pub const WM_LOCK_CARD: u32 = WM_APP + 4;

/// Added to a button's index when its drop-down arrow was clicked.
pub const ARROW: usize = 0x1_0000;

/// Width of a split button's drop-down arrow.
const ARROW_W: i32 = 34;

const W: i32 = 460;
/// Height of a card with up to two lines of body text. More makes it taller.
const MIN_H: i32 = 248;
/// Space left and right of the card's text.
const TEXT_INSET: i32 = 28;
const BODY_TOP: i32 = 118;
/// Space from the end of the body text to the bottom edge, for the buttons.
const BELOW_BODY: i32 = 84;
const GAP: i32 = 12;

/// What a card says.
#[derive(Clone, PartialEq, Eq)]
pub struct Content {
    pub title: String,
    /// The icon-font character before the title, empty for none.
    pub icon: &'static str,
    pub body: String,
    pub buttons: Vec<String>,
    /// The button that also has a drop-down arrow.
    pub split: Option<usize>,
    /// Darken the screen behind the card.
    pub dim: bool,
}

impl Content {
    pub fn notice(title: &str, body: &str) -> Self {
        Content {
            title: title.into(),
            icon: "",
            body: body.into(),
            buttons: vec!["Dismiss".into()],
            split: None,
            dim: true,
        }
    }

    pub fn of(card: &Card, now: i64) -> Self {
        let at = format_when(card.at, now);
        let seconds = card.seconds.unwrap_or(0);
        let (title, body) = match card.kind {
            CardKind::Cutoff { passed: false } => (
                format!("PC locks at {at}"),
                format!(
                    "It can be postponed or skipped until {}.",
                    format_when(card.cutoff, now)
                ),
            ),
            CardKind::Cutoff { passed: true } => (
                format!("PC locks at {at}"),
                "The cutoff has passed, so it can no longer be postponed or skipped.".into(),
            ),
            CardKind::Upcoming => match &card.what {
                Kind::OneOff { locked } => (
                    format!("PC locks at {at}"),
                    format!(
                        "It stays locked for {} min, until {}. It can no longer be cancelled.",
                        locked / 60_000,
                        format_when(card.at + locked, now)
                    ),
                ),
                Kind::Daily { locked, .. } => (
                    format!("{} at {at}", card.what.name().unwrap_or_default()),
                    format!(
                        "The PC stays locked for {} min, until {}. It can no longer be skipped.",
                        locked / 60_000,
                        format_when(card.at + locked, now)
                    ),
                ),
                Kind::EndOfDay => ("PC locks soon".into(), format!("It locks at {at}.")),
            },
            CardKind::Late => (
                format!("PC locks in {seconds} s"),
                format!("The lock was due at {at}."),
            ),
            CardKind::Relock => (
                format!("Locked until {at}"),
                format!("The PC locks again in {seconds} s."),
            ),
            CardKind::Failed => (
                "The PC did not lock".into(),
                format!("Windows did not respond. Trying again until {at}."),
            ),
        };
        let lengths = postpone_lengths(card.postpone_minutes).len();
        Content {
            title,
            icon: match card.kind {
                CardKind::Upcoming => card.what.glyph(),
                _ => "",
            },
            body,
            buttons: card.actions.iter().map(|a| label(*a, card)).collect(),
            split: card
                .actions
                .iter()
                .position(|a| *a == Action::Postpone)
                .filter(|_| lengths > 1),
            dim: card.seconds.is_none(),
        }
    }
}

fn label(action: Action, card: &Card) -> String {
    match action {
        Action::Postpone => format!("Postpone {} min", card.postpone_minutes),
        Action::SkipLate => "Skip today".into(),
        Action::EndPeriod => "End locked period".into(),
        Action::Dismiss => "Dismiss".into(),
    }
}

struct State {
    content: Content,
    height: i32,
    font_eyebrow: HFONT,
    font_title: HFONT,
    font_body: HFONT,
    dim: Option<HWND>,
    pressed: Option<usize>,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((b as u32) << 16 | (g as u32) << 8 | r as u32)
}

/// How tall a card must be to show all of `body`.
fn card_height(body: &str, font: HFONT) -> i32 {
    let text = crate::ui::wrapped_height(body, font, W - 2 * TEXT_INSET);
    (BODY_TOP + text + BELOW_BODY).max(MIN_H)
}

/// A button's place in a card `height` tall. Buttons run from the right edge;
/// the last one is rightmost.
fn button_rect(index: usize, count: usize, height: i32) -> RECT {
    let width = 172;
    let from_right = (count - 1 - index) as i32;
    let right = W - 24 - from_right * (width + GAP);
    RECT {
        left: right - width,
        top: height - 58,
        right,
        bottom: height - 22,
    }
}

fn register_classes() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else {
            return;
        };
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let card = wide(CLASS);
        let dim = wide(DIM_CLASS);
        let base = WNDCLASSW {
            hInstance: instance.into(),
            hCursor: cursor,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            lpszClassName: card.as_pcwstr(),
            hIcon: crate::ui::app::shared_icon(),
            ..base
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(dim_wndproc),
            lpszClassName: dim.as_pcwstr(),
            ..base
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

/// Show a card in the middle of the anchor's monitor.
pub fn show(owner: HWND, anchor: HWND, content: Content) -> Option<HWND> {
    register_classes();
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let work = monitor_work(anchor);
        let dim = if content.dim {
            show_dim(owner, &work, instance.into())
        } else {
            None
        };
        let font_body = make_font(17, FW_NORMAL.0 as i32);
        let height = card_height(&content.body, font_body);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            wide(CLASS).as_pcwstr(),
            wide(&content.title).as_pcwstr(),
            WS_POPUP,
            work.left + ((work.right - work.left) - W) / 2,
            work.top + ((work.bottom - work.top) - height) / 2,
            W,
            height,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        );
        let Ok(hwnd) = hwnd else {
            if let Some(d) = dim {
                let _ = DestroyWindow(d);
            }
            let _ = DeleteObject(font_body.into());
            return None;
        };
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );
        let st = Box::new(State {
            content,
            height,
            font_eyebrow: make_font(13, FW_SEMIBOLD.0 as i32),
            font_title: make_font(30, FW_SEMIBOLD.0 as i32),
            font_body,
            dim,
            pressed: None,
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Some(hwnd)
    }
}

unsafe fn show_dim(
    owner: HWND,
    work: &RECT,
    instance: windows::Win32::Foundation::HINSTANCE,
) -> Option<HWND> {
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
        wide(DIM_CLASS).as_pcwstr(),
        PCWSTR::null(),
        WS_POPUP | WS_VISIBLE,
        work.left,
        work.top,
        work.right - work.left,
        work.bottom - work.top,
        Some(owner),
        None,
        Some(instance),
        None,
    )
    .ok()?;
    let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 120, LWA_ALPHA);
    Some(hwnd)
}

/// Replace what an open card says. The buttons keep their places, unless the
/// new text needs a taller card. It never shrinks, so a countdown cannot make
/// them jump back and forth.
pub fn update(hwnd: HWND, content: Content) {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if ptr.is_null() || (*ptr).content == content {
            return;
        }
        let st = &mut *ptr;
        let needed = card_height(&content.body, st.font_body);
        st.content = content;
        if needed > st.height {
            st.height = needed;
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                W,
                needed,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn close(hwnd: HWND) {
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

/// Draw `s` in `rc`. An empty one is skipped, since Windows reads the text even
/// when told it has no characters.
unsafe fn text(
    hdc: HDC,
    font: HFONT,
    color: COLORREF,
    s: &str,
    mut rc: RECT,
    how: DRAW_TEXT_FORMAT,
) {
    if s.is_empty() {
        return;
    }
    let old = SelectObject(hdc, font.into());
    SetTextColor(hdc, color);
    let mut units: Vec<u16> = s.encode_utf16().collect();
    DrawTextW(hdc, &mut units, &mut rc, how | DT_NOPREFIX);
    SelectObject(hdc, old);
}

unsafe fn fill(hdc: HDC, rc: RECT, color: COLORREF) {
    let brush = CreateSolidBrush(color);
    FillRect(hdc, &rc, brush);
    let _ = DeleteObject(brush.into());
}

unsafe fn paint(hdc: HDC, st: &State) {
    let height = st.height;
    let accent = rgb(0xE8, 0x56, 0x3F);
    let rect = |left, top, right, bottom| RECT {
        left,
        top,
        right,
        bottom,
    };
    fill(hdc, rect(0, 0, W, height), rgb(0x22, 0x20, 0x1E));
    fill(hdc, rect(0, 0, W, 5), accent);
    fill(
        hdc,
        rect(TEXT_INSET, height - 74, W - TEXT_INSET, height - 73),
        rgb(0x3A, 0x36, 0x32),
    );
    SetBkMode(hdc, TRANSPARENT);
    crate::ui::paint_header(
        hdc,
        rect(TEXT_INSET, 28, W - TEXT_INSET, 52),
        st.font_eyebrow,
        rgb(0xD2, 0xCB, 0xC4),
        "PC LOCK",
    );
    let ink = rgb(0xF7, 0xF5, 0xF2);
    let title_left = if st.content.icon.is_empty() { 28 } else { 68 };
    crate::ui::fluent::paint_glyph(hdc, rect(28, 68, 58, 104), st.content.icon, 28, ink);
    text(
        hdc,
        st.font_title,
        ink,
        &st.content.title,
        rect(title_left, 64, W - TEXT_INSET, 108),
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    text(
        hdc,
        st.font_body,
        rgb(0xA8, 0xA2, 0x9C),
        &st.content.body,
        rect(TEXT_INSET, BODY_TOP, W - TEXT_INSET, height - 78),
        DT_LEFT | DT_WORDBREAK,
    );
    let count = st.content.buttons.len();
    for (i, label) in st.content.buttons.iter().enumerate() {
        let main = i + 1 == count;
        let pressed = st.pressed.is_some_and(|p| p & !ARROW == i);
        let color = match (main, pressed) {
            (true, false) => accent,
            (true, true) => rgb(0xAE, 0x40, 0x2F),
            (false, false) => rgb(0x3A, 0x36, 0x32),
            (false, true) => rgb(0x2C, 0x29, 0x26),
        };
        let rc = button_rect(i, count, height);
        let split = st.content.split == Some(i);
        crate::ui::fluent::round_rect(hdc, rc, rgb(0x22, 0x20, 0x1E), color, color, 10);
        let label_rc = match split {
            true => paint_arrow(hdc, rc),
            false => rc,
        };
        text(
            hdc,
            st.font_body,
            rgb(0xFF, 0xFF, 0xFF),
            label,
            label_rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
}

/// Draw the divider and chevron of a split button. Returns what is left for
/// its label.
unsafe fn paint_arrow(hdc: HDC, rc: RECT) -> RECT {
    let left = rc.right - ARROW_W;
    fill(
        hdc,
        RECT {
            left,
            top: rc.top + 8,
            right: left + 1,
            bottom: rc.bottom - 8,
        },
        rgb(0x5A, 0x55, 0x50),
    );
    let cx = left + ARROW_W / 2;
    let cy = (rc.top + rc.bottom) / 2 + 2;
    let pen = CreatePen(PS_SOLID, 2, rgb(0xFF, 0xFF, 0xFF));
    let old = SelectObject(hdc, pen.into());
    let _ = MoveToEx(hdc, cx - 5, cy - 3, None);
    let _ = LineTo(hdc, cx, cy + 2);
    let _ = LineTo(hdc, cx + 5, cy - 3);
    SelectObject(hdc, old);
    let _ = DeleteObject(pen.into());
    RECT { right: left, ..rc }
}

/// Where button `index` is on screen, for the list its arrow opens.
pub fn button_on_screen(hwnd: HWND, index: usize) -> RECT {
    unsafe {
        let st = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        let count = st.as_ref().map_or(1, |st| st.content.buttons.len()).max(1);
        let height = st.as_ref().map_or(MIN_H, |st| st.height);
        let rc = button_rect(index.min(count - 1), count, height);
        to_screen(hwnd, rc)
    }
}

unsafe fn to_screen(hwnd: HWND, rc: RECT) -> RECT {
    let mut corners = [
        POINT {
            x: rc.left,
            y: rc.top,
        },
        POINT {
            x: rc.right,
            y: rc.bottom,
        },
    ];
    for pt in &mut corners {
        let _ = ClientToScreen(hwnd, pt);
    }
    RECT {
        left: corners[0].x,
        top: corners[0].y,
        right: corners[1].x,
        bottom: corners[1].y,
    }
}

/// The button under the pointer, with [`ARROW`] added on a split button's
/// arrow.
unsafe fn button_at(st: &State, lparam: LPARAM) -> Option<usize> {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let count = st.content.buttons.len();
    let i = (0..count).find(|&i| {
        let rc = button_rect(i, count, st.height);
        x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
    })?;
    let arrow =
        st.content.split == Some(i) && x >= button_rect(i, count, st.height).right - ARROW_W;
    Some(if arrow { i | ARROW } else { i })
}

unsafe extern "system" fn dim_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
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
            let buffer = CreateCompatibleDC(Some(hdc));
            let bitmap = CreateCompatibleBitmap(hdc, W, st.height);
            let old = SelectObject(buffer, bitmap.into());
            paint(buffer, st);
            let _ = BitBlt(hdc, 0, 0, W, st.height, Some(buffer), 0, 0, SRCCOPY);
            SelectObject(buffer, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(buffer);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            st.pressed = button_at(st, lparam);
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let was = st.pressed.take();
            let _ = InvalidateRect(Some(hwnd), None, false);
            if let (Some(i), Ok(owner)) = (was, GetWindow(hwnd, GW_OWNER)) {
                if button_at(st, lparam) == Some(i) {
                    let _ = PostMessageW(
                        Some(owner),
                        WM_LOCK_CARD,
                        WPARAM(i),
                        LPARAM(hwnd.0 as isize),
                    );
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => LRESULT(0),
        WM_DESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let st = Box::from_raw(ptr);
            if let Some(dim) = st.dim {
                let _ = DestroyWindow(dim);
            }
            let _ = DeleteObject(st.font_eyebrow.into());
            let _ = DeleteObject(st.font_title.into());
            let _ = DeleteObject(st.font_body.into());
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
