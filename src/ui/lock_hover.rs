//! The card that opens when the pointer rests on the timer window while a PC
//! lock is coming or in force.
//!
//! It shows the lock in more words than the chip has room for, a timeline,
//! the actions that apply right now and, once there are daily locks, all of
//! today's locks, each daily one with a button that changes it and one that
//! skips it today. It never takes focus, so it can be
//! used without disturbing the window being typed in, and it closes itself
//! once the pointer has left both it and the timer window.

use std::sync::Once;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::ui::wide;

const CLASS: &str = "TaskbarFocusLockHover";

/// Posted to the owner when a button is clicked: `wparam` is its index, with
/// [`ARROW`] added for a split button's arrow.
pub const WM_LOCK_HOVER: u32 = WM_APP + 6;

/// Posted to the owner when the card closes itself.
pub const WM_LOCK_HOVER_CLOSED: u32 = WM_APP + 7;

/// Added to a button's index when its drop-down arrow was clicked.
pub const ARROW: usize = 0x1_0000;

/// Added to the index of a line of today's locks when its change button was
/// clicked.
pub const ROW_EDIT: usize = 0x2_0000;

/// Added to the index of a line of today's locks when its skip button was
/// clicked.
pub const ROW_SKIP: usize = 0x4_0000;

/// Height of a line of today's locks, and of the caption above them.
const ROW_H: i32 = 26;
const ROW_CAPTION_H: i32 = 22;
const ROW_BUTTON: i32 = 22;

const W: i32 = 340;
/// Height of one line of detail.
const LINE_H: i32 = 20;
const PAD: i32 = 18;
const BUTTON_H: i32 = 32;
const ARROW_W: i32 = 30;
const GAP: i32 = 8;
/// The bar and the two lines of labels under it.
const TIMELINE_H: i32 = 52;
/// Space kept between two labels under the timeline.
const LABEL_GAP: i32 = 6;

/// How often the card checks where the pointer is, in ms.
const WATCH_MS: u32 = 150;
/// How long the pointer may be away before the card closes, in ms.
const GRACE_MS: u64 = 400;
const TIMER_WATCH: usize = 1;

/// What a stretch of the timeline is, which sets its colour.
#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    /// Nothing is due yet: grey.
    Free,
    /// The lock is close, or can no longer change: amber.
    Window,
    /// The PC is locked: red.
    Locked,
}

/// A point on the timeline, in Unix ms, where a new stretch starts. Marks are
/// labelled in the order given, and a label that would overlap one already
/// drawn is left out, so the most important mark comes first. Pointing at a
/// mark shows what it means in place of the labels.
#[derive(Clone, PartialEq)]
pub struct Mark {
    pub at: i64,
    /// What the moment is called, drawn above its time.
    pub word: String,
    pub time: String,
    /// The word, the time and what the moment means.
    pub about: String,
    /// The stretch that runs from here to the next mark.
    pub starts: Tone,
}

/// A stretch of time with the present and the moments that matter.
#[derive(Clone, PartialEq)]
pub struct Timeline {
    pub start: i64,
    pub end: i64,
    pub now: i64,
    /// The present as the clock shows it, labelled "Now" while there is room.
    pub now_time: String,
    /// The stretch before the first mark.
    pub before: Tone,
    pub marks: Vec<Mark>,
}

/// One of today's locks, as a line under the timeline.
#[derive(Clone, PartialEq)]
pub struct TodayRow {
    pub time: String,
    /// The icon-font character before the name, empty for none.
    pub icon: &'static str,
    pub name: String,
    /// Where it stands: "Done", "Next" and so on.
    pub state: String,
    /// The next lock, or the one in force: drawn bright.
    pub now: bool,
    /// Done, skipped or missed: drawn faded.
    pub past: bool,
    /// It has a button that changes it.
    pub edit: bool,
    /// It has a button that skips it today.
    pub skip: bool,
}

/// What the card says.
#[derive(Clone, PartialEq)]
pub struct Content {
    pub title: String,
    /// The icon-font character before the title, empty for none.
    pub icon: &'static str,
    /// Lines under the title.
    pub detail: Vec<String>,
    pub timeline: Option<Timeline>,
    pub buttons: Vec<String>,
    /// The button that also has a drop-down arrow.
    pub split: Option<usize>,
    /// The lock can no longer change: amber instead of the quiet grey.
    pub urgent: bool,
    /// Today's locks, shown when there is more than the end-of-day lock.
    pub today: Vec<TodayRow>,
}

struct State {
    content: Content,
    /// The timer window the card belongs to.
    anchor: HWND,
    font_title: HFONT,
    font_body: HFONT,
    font_small: HFONT,
    /// The times under the timeline.
    font_time: HFONT,
    pressed: Option<usize>,
    /// The mark the pointer is on.
    hot_mark: Option<usize>,
    /// The button the pointer is over, with [`ARROW`] added on a split
    /// button's arrow.
    hot_button: Option<usize>,
    /// Windows is reporting when the pointer leaves the card.
    tracking: bool,
    /// When the pointer was last over the card or the timer window.
    seen: u64,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((b as u32) << 16 | (g as u32) << 8 | r as u32)
}

const BG: (u8, u8, u8) = (0x22, 0x20, 0x1E);
const INK: (u8, u8, u8) = (0xF7, 0xF5, 0xF2);
const INK_DIM: (u8, u8, u8) = (0xA8, 0xA2, 0x9C);
const QUIET: (u8, u8, u8) = (0x90, 0x94, 0x9A);
const AMBER: (u8, u8, u8) = (0xF4, 0xB2, 0x3E);
const FREE: (u8, u8, u8) = (0x6B, 0x66, 0x5F);
const RED: (u8, u8, u8) = (0xE8, 0x56, 0x3F);
const BUTTON: (u8, u8, u8) = (0x3A, 0x36, 0x32);
const BUTTON_DOWN: (u8, u8, u8) = (0x2C, 0x29, 0x26);
const BUTTON_HOT: (u8, u8, u8) = (0x58, 0x52, 0x4B);

fn c(colour: (u8, u8, u8)) -> COLORREF {
    rgb(colour.0, colour.1, colour.2)
}

fn height(content: &Content) -> i32 {
    let timeline = if content.timeline.is_some() {
        TIMELINE_H
    } else {
        0
    };
    let buttons = if content.buttons.is_empty() {
        0
    } else {
        BUTTON_H + 14
    };
    timeline_top(content) + timeline + today_h(content) + buttons + PAD
}

/// Height of the list of today's locks, with its caption.
fn today_h(content: &Content) -> i32 {
    match content.today.len() {
        0 => 0,
        n => ROW_CAPTION_H + ROW_H * n as i32 + 6,
    }
}

/// Where the list of today's locks starts, under the timeline.
fn today_top(content: &Content) -> i32 {
    let timeline = if content.timeline.is_some() {
        TIMELINE_H
    } else {
        0
    };
    timeline_top(content) + timeline
}

/// The change and skip buttons of line `index` of today's locks.
fn row_buttons(content: &Content, index: usize) -> (RECT, RECT) {
    let top = today_top(content) + ROW_CAPTION_H + ROW_H * index as i32 + (ROW_H - ROW_BUTTON) / 2;
    let square = |right: i32| RECT {
        left: right - ROW_BUTTON,
        top,
        right,
        bottom: top + ROW_BUTTON,
    };
    (square(W - PAD - ROW_BUTTON - 4), square(W - PAD))
}

/// Where the timeline starts, below the title and the detail.
fn timeline_top(content: &Content) -> i32 {
    PAD + 28 + LINE_H * content.detail.len() as i32 + 6
}

fn button_rect(index: usize, count: usize, h: i32) -> RECT {
    let width = (W - PAD * 2 - GAP * (count as i32 - 1)) / count as i32;
    let left = PAD + index as i32 * (width + GAP);
    RECT {
        left,
        top: h - PAD - BUTTON_H,
        right: left + width,
        bottom: h - PAD,
    }
}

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

/// Where the card goes: above the timer window, or below it when there is no
/// room above, and always inside the monitor's work area.
fn placement(anchor: HWND, h: i32) -> (i32, i32) {
    let work = crate::ui::alert::monitor_work(anchor);
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(anchor, &mut r);
    }
    let x = ((r.left + r.right) / 2 - W / 2).clamp(work.left, (work.right - W).max(work.left));
    let above = r.top - GAP - h;
    let y = if above >= work.top {
        above
    } else {
        (r.bottom + GAP).min(work.bottom - h)
    };
    (x, y)
}

/// Open the card for the timer window `anchor`.
pub fn show(owner: HWND, anchor: HWND, content: Content) -> Option<HWND> {
    register_class();
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let h = height(&content);
        let (x, y) = placement(anchor, h);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            wide(CLASS).as_pcwstr(),
            wide(&content.title).as_pcwstr(),
            WS_POPUP,
            x,
            y,
            W,
            h,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );
        let st = Box::new(State {
            content,
            anchor,
            font_title: make_font(19, FW_SEMIBOLD.0 as i32),
            font_body: make_font(14, FW_NORMAL.0 as i32),
            font_small: make_font(12, FW_NORMAL.0 as i32),
            font_time: make_font(13, FW_SEMIBOLD.0 as i32),
            pressed: None,
            hot_mark: None,
            hot_button: None,
            tracking: false,
            seen: GetTickCount64(),
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        SetTimer(Some(hwnd), TIMER_WATCH, WATCH_MS, None);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Some(hwnd)
    }
}

/// Replace what an open card says, resizing it if its buttons changed.
pub fn update(hwnd: HWND, content: Content) {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        if ptr.is_null() || (*ptr).content == content {
            return;
        }
        let resized = height(&(*ptr).content) != height(&content);
        (*ptr).content = content;
        if resized {
            let h = height(&(*ptr).content);
            let (x, y) = placement((*ptr).anchor, h);
            let _ = SetWindowPos(hwnd, None, x, y, W, h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

pub fn close(hwnd: HWND) {
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

/// Where button `index` is on screen, for the list its arrow opens.
pub fn button_on_screen(hwnd: HWND, index: usize) -> RECT {
    unsafe {
        let st = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        let (count, h) = st.as_ref().map_or((1, 0), |st| {
            (st.content.buttons.len().max(1), height(&st.content))
        });
        let rc = button_rect(index.min(count - 1), count, h);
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
            let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, pt);
        }
        RECT {
            left: corners[0].x,
            top: corners[0].y,
            right: corners[1].x,
            bottom: corners[1].y,
        }
    }
}

/// Draw `s` in `rc`. An empty one is skipped, since Windows reads the text even
/// when told it has no characters.
unsafe fn text(
    hdc: HDC,
    font: HFONT,
    colour: COLORREF,
    s: &str,
    mut rc: RECT,
    how: DRAW_TEXT_FORMAT,
) {
    if s.is_empty() {
        return;
    }
    let old = SelectObject(hdc, font.into());
    SetTextColor(hdc, colour);
    let mut units: Vec<u16> = s.encode_utf16().collect();
    DrawTextW(hdc, &mut units, &mut rc, how | DT_NOPREFIX);
    SelectObject(hdc, old);
}

unsafe fn fill(hdc: HDC, rc: RECT, colour: COLORREF) {
    let brush = CreateSolidBrush(colour);
    FillRect(hdc, &rc, brush);
    let _ = DeleteObject(brush.into());
}

unsafe fn label_width(hdc: HDC, font: HFONT, s: &str) -> i32 {
    if s.is_empty() {
        return 0;
    }
    let old = SelectObject(hdc, font.into());
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut size = windows::Win32::Foundation::SIZE::default();
    let _ = GetTextExtentPoint32W(hdc, &units, &mut size);
    SelectObject(hdc, old);
    size.cx
}

fn tone_colour(tone: Tone) -> (u8, u8, u8) {
    match tone {
        Tone::Free => FREE,
        Tone::Window => AMBER,
        Tone::Locked => RED,
    }
}

/// `colour` faded most of the way into the card, for time already gone.
fn faded(colour: (u8, u8, u8)) -> (u8, u8, u8) {
    let mix = |a: u8, b: u8| ((a as u16 * 2 + b as u16 * 3) / 5) as u8;
    (
        mix(colour.0, BG.0),
        mix(colour.1, BG.1),
        mix(colour.2, BG.2),
    )
}

/// Horizontal position of the moment `at` on the timeline.
fn timeline_x(line: &Timeline, at: i64) -> i32 {
    let (left, right) = (PAD, W - PAD);
    let span = (line.end - line.start).max(1) as f32;
    let share = ((at - line.start) as f32 / span).clamp(0.0, 1.0);
    left + (share * (right - left) as f32).round() as i32
}

/// The stretches between the marks, coloured by what they are and faded where
/// the time has passed, with a dot at the present and the labels under them.
unsafe fn paint_timeline(hdc: HDC, st: &State, line: &Timeline, top: i32) {
    let mut starts: Vec<(i64, Tone)> = line.marks.iter().map(|m| (m.at, m.starts)).collect();
    starts.sort_by_key(|&(at, _)| at);
    starts.insert(0, (line.start, line.before));
    let now = timeline_x(line, line.now);
    for (i, &(from, tone)) in starts.iter().enumerate() {
        let to = starts.get(i + 1).map_or(line.end, |&(at, _)| at);
        let left = timeline_x(line, from) + if i > 0 { 1 } else { 0 };
        let right = timeline_x(line, to) - if to < line.end { 1 } else { 0 };
        if right <= left {
            continue;
        }
        let bar = RECT {
            left,
            top: top + 4,
            right,
            bottom: top + 12,
        };
        if now > left {
            fill(
                hdc,
                RECT {
                    right: right.min(now),
                    ..bar
                },
                c(faded(tone_colour(tone))),
            );
        }
        if now < right {
            fill(
                hdc,
                RECT {
                    left: left.max(now),
                    ..bar
                },
                c(tone_colour(tone)),
            );
        }
    }
    if let Some(mark) = st.hot_mark.and_then(|i| line.marks.get(i)) {
        let x = timeline_x(line, mark.at);
        fill(
            hdc,
            RECT {
                left: x - 1,
                top: top + 1,
                right: x + 1,
                bottom: top + 15,
            },
            c(INK),
        );
    }
    let dot = CreateSolidBrush(c(INK));
    let pen = CreatePen(PS_SOLID, 2, c(BG));
    let old_brush = SelectObject(hdc, dot.into());
    let old_pen = SelectObject(hdc, pen.into());
    let _ = Ellipse(hdc, now - 6, top + 2, now + 6, top + 14);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    let _ = DeleteObject(dot.into());
    let _ = DeleteObject(pen.into());

    match st.hot_mark.and_then(|i| line.marks.get(i)) {
        Some(mark) => paint_about(hdc, st, &mark.about, timeline_x(line, mark.at), top),
        None => {
            let now_label = ("Now", line.now_time.as_str(), INK_DIM, line.now);
            let labels = line
                .marks
                .iter()
                .map(|m| {
                    let colour = if m.starts == Tone::Window {
                        AMBER
                    } else {
                        INK_DIM
                    };
                    (m.word.as_str(), m.time.as_str(), colour, m.at)
                })
                .chain(std::iter::once(now_label));
            let mut placed: Vec<(i32, i32)> = Vec::new();
            for (word, time, colour, at) in labels {
                let width = label_width(hdc, st.font_small, word)
                    .max(label_width(hdc, st.font_time, time))
                    .min(W - 8);
                let l = timeline_x(line, at).clamp(4, W - 4 - width);
                let r = l + width;
                if placed
                    .iter()
                    .any(|&(pl, pr)| l < pr + LABEL_GAP && r + LABEL_GAP > pl)
                {
                    continue;
                }
                placed.push((l, r));
                let how = DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS;
                let row = |from: i32, to: i32| RECT {
                    left: l,
                    top: top + from,
                    right: r + 1,
                    bottom: top + to,
                };
                text(hdc, st.font_small, c(colour), word, row(16, 32), how);
                text(hdc, st.font_time, c(INK), time, row(32, 50), how);
            }
        }
    }
}

/// What a mark means, on one line under the timeline in place of the labels,
/// centred on `x` as far as the card allows.
unsafe fn paint_about(hdc: HDC, st: &State, s: &str, x: i32, top: i32) {
    let width = label_width(hdc, st.font_small, s).min(W - 8);
    let left = (x - width / 2).clamp(4, W - 4 - width);
    text(
        hdc,
        st.font_small,
        c(INK),
        s,
        RECT {
            left,
            top: top + 16,
            right: left + width + 1,
            bottom: top + 32,
        },
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
}

/// The mark the pointer is on, while it is on the timeline: the nearest within
/// a few pixels, or else the one that starts the stretch under the pointer.
fn mark_at(st: &State, lparam: LPARAM) -> Option<usize> {
    let line = st.content.timeline.as_ref()?;
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let top = timeline_top(&st.content);
    if y < top - 6 || y >= top + TIMELINE_H {
        return None;
    }
    let near = line
        .marks
        .iter()
        .enumerate()
        .map(|(i, mark)| (i, (timeline_x(line, mark.at) - x).abs()))
        .filter(|&(_, distance)| distance <= 8)
        .min_by_key(|&(_, distance)| distance)
        .map(|(i, _)| i);
    near.or_else(|| stretch_at(line, x))
}

/// The mark that starts the stretch under `x`, if a mark starts it.
fn stretch_at(line: &Timeline, x: i32) -> Option<usize> {
    if !(PAD..=W - PAD).contains(&x) {
        return None;
    }
    line.marks
        .iter()
        .enumerate()
        .filter(|(_, mark)| timeline_x(line, mark.at) <= x)
        .max_by_key(|(_, mark)| mark.at)
        .map(|(i, _)| i)
}

/// Fill a button's shape, or only the part of it inside `part`.
unsafe fn fill_button(hdc: HDC, rc: RECT, part: RECT, colour: COLORREF) {
    let saved = SaveDC(hdc);
    IntersectClipRect(hdc, part.left, part.top, part.right, part.bottom);
    crate::ui::fluent::round_rect(hdc, rc, c(BG), colour, colour, 8);
    let _ = RestoreDC(hdc, saved);
}

unsafe fn paint_arrow(hdc: HDC, rc: RECT) -> RECT {
    let left = rc.right - ARROW_W;
    fill(
        hdc,
        RECT {
            left,
            top: rc.top + 7,
            right: left + 1,
            bottom: rc.bottom - 7,
        },
        rgb(0x5A, 0x55, 0x50),
    );
    let (cx, cy) = (left + ARROW_W / 2, (rc.top + rc.bottom) / 2 + 2);
    let pen = CreatePen(PS_SOLID, 2, c(INK));
    let old = SelectObject(hdc, pen.into());
    let _ = MoveToEx(hdc, cx - 4, cy - 3, None);
    let _ = LineTo(hdc, cx, cy + 1);
    let _ = LineTo(hdc, cx + 4, cy - 3);
    SelectObject(hdc, old);
    let _ = DeleteObject(pen.into());
    RECT { right: left, ..rc }
}

unsafe fn paint(hdc: HDC, st: &State, h: i32) {
    let accent = c(if st.content.urgent { AMBER } else { QUIET });
    fill(
        hdc,
        RECT {
            left: 0,
            top: 0,
            right: W,
            bottom: h,
        },
        c(BG),
    );
    fill(
        hdc,
        RECT {
            left: 0,
            top: 0,
            right: W,
            bottom: 3,
        },
        accent,
    );
    SetBkMode(hdc, TRANSPARENT);
    let row = |top: i32, bottom: i32| RECT {
        left: PAD,
        top,
        right: W - PAD,
        bottom,
    };
    let how = DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS;
    let mut title = row(PAD, PAD + 24);
    if !st.content.icon.is_empty() {
        let icon = RECT {
            right: PAD + 20,
            ..title
        };
        crate::ui::fluent::paint_glyph(hdc, icon, st.content.icon, 20, c(INK));
        title.left += 28;
    }
    text(hdc, st.font_title, c(INK), &st.content.title, title, how);
    for (i, line) in st.content.detail.iter().enumerate() {
        let top = PAD + 28 + LINE_H * i as i32;
        text(
            hdc,
            st.font_body,
            c(INK_DIM),
            line,
            row(top, top + LINE_H),
            how,
        );
    }
    if let Some(line) = &st.content.timeline {
        paint_timeline(hdc, st, line, timeline_top(&st.content));
    }
    paint_today(hdc, st);
    let count = st.content.buttons.len();
    for (i, label) in st.content.buttons.iter().enumerate() {
        let rc = button_rect(i, count, h);
        let split = st.content.split == Some(i);
        let arrow = RECT {
            left: rc.right - ARROW_W,
            ..rc
        };
        let main = match split {
            true => RECT {
                right: arrow.left,
                ..rc
            },
            false => rc,
        };
        fill_button(hdc, rc, rc, c(BUTTON));
        for (part, which) in [(main, i), (arrow, i | ARROW)] {
            if part == arrow && !split {
                continue;
            }
            let colour = match () {
                _ if st.pressed == Some(which) => BUTTON_DOWN,
                _ if st.pressed.is_none() && st.hot_button == Some(which) => BUTTON_HOT,
                _ => continue,
            };
            fill_button(hdc, rc, part, c(colour));
        }
        let label_rc = match split {
            true => paint_arrow(hdc, rc),
            false => rc,
        };
        text(
            hdc,
            st.font_body,
            c(INK),
            label,
            label_rc,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
}

/// The list of today's locks, under a caption.
unsafe fn paint_today(hdc: HDC, st: &State) {
    let content = &st.content;
    if content.today.is_empty() {
        return;
    }
    let top = today_top(content);
    let how = DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
    let caption = RECT {
        left: PAD,
        top,
        right: W - PAD,
        bottom: top + ROW_CAPTION_H,
    };
    text(hdc, st.font_small, c(INK_DIM), "TODAY", caption, how);
    for (i, row) in content.today.iter().enumerate() {
        let row_top = top + ROW_CAPTION_H + ROW_H * i as i32;
        let line = |left: i32, right: i32| RECT {
            left,
            top: row_top,
            right,
            bottom: row_top + ROW_H,
        };
        let ink = match (row.now, row.past) {
            (true, _) => INK,
            (false, true) => FREE,
            (false, false) => INK_DIM,
        };
        let (edit, skip) = row_buttons(content, i);
        let state_right = edit.left - 6;
        text(
            hdc,
            st.font_time,
            c(ink),
            &row.time,
            line(PAD, PAD + 70),
            how,
        );
        let state_w = label_width(hdc, st.font_small, &row.state);
        let state_left = state_right - state_w;
        let state_ink = if row.now { AMBER } else { ink };
        text(
            hdc,
            st.font_small,
            c(state_ink),
            &row.state,
            line(state_left, state_right + 1),
            how,
        );
        let mut name_left = PAD + 74;
        if !row.icon.is_empty() {
            let icon = line(name_left, name_left + 16);
            crate::ui::fluent::paint_glyph(hdc, icon, row.icon, 16, c(ink));
            name_left += 22;
        }
        text(
            hdc,
            st.font_body,
            c(ink),
            &row.name,
            line(name_left, state_left - 8),
            how,
        );
        for (shown, rc, glyph, which) in [
            (row.edit, edit, "\u{270E}", i | ROW_EDIT),
            (row.skip, skip, "\u{2715}", i | ROW_SKIP),
        ] {
            if !shown {
                continue;
            }
            let colour = match () {
                _ if st.pressed == Some(which) => BUTTON_DOWN,
                _ if st.pressed.is_none() && st.hot_button == Some(which) => BUTTON_HOT,
                _ => BUTTON,
            };
            crate::ui::fluent::round_rect(hdc, rc, c(BG), c(colour), c(colour), 6);
            text(
                hdc,
                st.font_small,
                c(INK),
                glyph,
                rc,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
    }
}

/// The button under the pointer, with [`ARROW`] added on a split button's
/// arrow, or the change or skip button of a line of today's locks, with
/// [`ROW_EDIT`] or [`ROW_SKIP`] added.
fn button_at(st: &State, lparam: LPARAM) -> Option<usize> {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let inside = |rc: RECT| x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom;
    for (i, row) in st.content.today.iter().enumerate() {
        let (edit, skip) = row_buttons(&st.content, i);
        if row.edit && inside(edit) {
            return Some(i | ROW_EDIT);
        }
        if row.skip && inside(skip) {
            return Some(i | ROW_SKIP);
        }
    }
    let count = st.content.buttons.len();
    let h = height(&st.content);
    let i = (0..count).find(|&i| {
        let rc = button_rect(i, count, h);
        x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
    })?;
    let arrow = st.content.split == Some(i) && x >= button_rect(i, count, h).right - ARROW_W;
    Some(if arrow { i | ARROW } else { i })
}

/// Whether the pointer is over the card or its timer window.
unsafe fn pointer_near(hwnd: HWND, anchor: HWND) -> bool {
    let mut pt = POINT::default();
    if GetCursorPos(&mut pt).is_err() {
        return true;
    }
    [hwnd, anchor].iter().any(|&w| {
        let mut r = RECT::default();
        GetWindowRect(w, &mut r).is_ok()
            && pt.x >= r.left
            && pt.x < r.right
            && pt.y >= r.top
            && pt.y < r.bottom
    })
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            let h = height(&st.content);
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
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
        WM_TIMER if wparam.0 == TIMER_WATCH => {
            let now = GetTickCount64();
            if pointer_near(hwnd, st.anchor)
                || GetCapture() == hwnd
                || crate::ui::postpone_list::is_open()
            {
                st.seen = now;
            } else if now - st.seen >= GRACE_MS {
                if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                    let _ = PostMessageW(
                        Some(owner),
                        WM_LOCK_HOVER_CLOSED,
                        WPARAM(0),
                        LPARAM(hwnd.0 as isize),
                    );
                }
                let _ = DestroyWindow(hwnd);
            }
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
            let hot = (mark_at(st, lparam), button_at(st, lparam));
            if hot != (st.hot_mark, st.hot_button) {
                (st.hot_mark, st.hot_button) = hot;
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            st.tracking = false;
            if st.hot_mark.is_some() || st.hot_button.is_some() {
                st.hot_mark = None;
                st.hot_button = None;
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            st.pressed = button_at(st, lparam);
            let _ = SetCapture(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let was = st.pressed.take();
            let _ = InvalidateRect(Some(hwnd), None, false);
            if let (Some(i), Ok(owner)) = (was, GetWindow(hwnd, GW_OWNER)) {
                if button_at(st, lparam) == Some(i) {
                    let _ = PostMessageW(
                        Some(owner),
                        WM_LOCK_HOVER,
                        WPARAM(i),
                        LPARAM(hwnd.0 as isize),
                    );
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_WATCH);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let st = Box::from_raw(ptr);
            let _ = DeleteObject(st.font_title.into());
            let _ = DeleteObject(st.font_body.into());
            let _ = DeleteObject(st.font_small.into());
            let _ = DeleteObject(st.font_time.into());
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
