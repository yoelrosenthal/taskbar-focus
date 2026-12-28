//! The grid of icons in the daily lock editor, a child window of the settings
//! pane. The search box above it keeps the keyboard, and the editor passes on
//! the keys that move within the grid. Clicking an icon tells the pane with
//! `BN_CLICKED`, after which [`chosen`] is that icon.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    DrawTextW, EndPaint, InvalidateRect, SelectObject, SetBkMode, SetTextColor, DT_CENTER,
    DT_SINGLELINE, DT_VCENTER, HDC, HFONT, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::icons::Icon;
use crate::ui::fluent::{self, rect, rgb, Shape};
use crate::ui::icon_picker::Picker;
use crate::ui::wide;

const CLASS: &str = "TaskbarFocusIconGrid";
const COLUMNS: usize = 14;
const ROWS: usize = 3;
/// Side of an icon's square.
const CELL: i32 = 40;
/// Width of the grid with the scroll mark at its right, and its height.
pub const WIDTH: i32 = COLUMNS as i32 * CELL + 10;
pub const HEIGHT: i32 = ROWS as i32 * CELL;

struct State {
    picker: Picker,
    /// The name of the icon the lock has now.
    current: String,
    /// The icon the mouse button went down on.
    pressed: Option<usize>,
    font: HFONT,
    accent: u32,
}

/// Create the grid, hidden, as a child of `parent`. It writes in `font`.
pub unsafe fn create(parent: HWND, id: usize, font: HFONT, accent: u32) {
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
    let Ok(hwnd) = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        class.as_pcwstr(),
        wide("Icons").as_pcwstr(),
        WS_CHILD,
        0,
        0,
        WIDTH,
        HEIGHT,
        Some(parent),
        Some(HMENU(id as *mut _)),
        Some(instance.into()),
        None,
    ) else {
        return;
    };
    let state = Box::new(State {
        picker: Picker::new("", "", COLUMNS, ROWS),
        current: String::new(),
        pressed: None,
        font,
        accent,
    });
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
}

unsafe fn state<'a>(hwnd: HWND) -> Option<&'a mut State> {
    (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State).as_mut()
}

/// Show the icons `typed` finds, marking the one called `current`.
pub unsafe fn find(hwnd: HWND, typed: &str, current: &str) {
    if let Some(st) = state(hwnd) {
        st.picker = Picker::new(typed, current, COLUMNS, ROWS);
        st.current = current.to_string();
        st.pressed = None;
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Move within the grid with an arrow key. Returns whether `key` was one.
pub unsafe fn arrow(hwnd: HWND, key: VIRTUAL_KEY) -> bool {
    let moved = state(hwnd).is_some_and(|st| st.picker.arrow(key));
    if moved {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    moved
}

/// The icon a click or Enter takes, unless nothing was found.
pub unsafe fn chosen(hwnd: HWND) -> Option<&'static Icon> {
    let st = state(hwnd)?;
    st.picker.found.get(st.picker.at).copied()
}

/// The square at `place` in the part of the grid in view.
fn cell(place: usize) -> RECT {
    let left = (place % COLUMNS) as i32 * CELL;
    let top = (place / COLUMNS) as i32 * CELL;
    rect(left, top, left + CELL, top + CELL)
}

fn icon_at(st: &State, lparam: LPARAM) -> Option<usize> {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    st.picker
        .in_view()
        .find(|(_, _, place)| {
            let r = cell(*place);
            x >= r.left && x < r.right && y >= r.top && y < r.bottom
        })
        .map(|(i, _, _)| i)
}

unsafe fn paint(st: &State, hdc: HDC) {
    let all = rect(0, 0, WIDTH, HEIGHT);
    fluent::smooth(hdc, all, fluent::CARD, &[]);
    for (i, icon, place) in st.picker.in_view() {
        let r = cell(place);
        let current = icon.name == st.current;
        let fill = match (current, i == st.picker.at) {
            (true, _) => st.accent,
            (false, true) => fluent::SELECTED,
            (false, false) => fluent::CARD,
        };
        let back = Shape::Rounded {
            rect: rect(r.left + 2, r.top + 2, r.right - 2, r.bottom - 2),
            radius: 4,
            fill,
            edge: (i == st.picker.at).then_some(fluent::TEXT_SECONDARY),
        };
        fluent::smooth(hdc, r, fluent::CARD, &[back]);
        let ink = if current { 0xFFFFFF } else { fluent::TEXT };
        fluent::paint_glyph(hdc, r, icon.glyph, 20, rgb(ink));
    }
    let rows = st.picker.rows() as i32;
    let in_view = ROWS as i32;
    if rows > in_view {
        let top = HEIGHT * st.picker.top_row as i32 / rows;
        let mark = rect(WIDTH - 5, top, WIDTH - 1, top + HEIGHT * in_view / rows);
        let shape = Shape::Rounded {
            rect: mark,
            radius: 2,
            fill: fluent::FIELD_UNDERLINE,
            edge: None,
        };
        fluent::smooth(hdc, mark, fluent::CARD, &[shape]);
    }
    if st.picker.found.is_empty() {
        let old = SelectObject(hdc, st.font.into());
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, rgb(fluent::TEXT_SECONDARY));
        let mut text: Vec<u16> = "No icon found".encode_utf16().collect();
        let mut r = all;
        let centred = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        DrawTextW(hdc, &mut text, &mut r, centred);
        SelectObject(hdc, old);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let Some(st) = state(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let screen = BeginPaint(hwnd, &mut ps);
            let hdc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, WIDTH, HEIGHT);
            let old = SelectObject(hdc, bitmap.into());
            paint(st, hdc);
            let _ = BitBlt(screen, 0, 0, WIDTH, HEIGHT, Some(hdc), 0, 0, SRCCOPY);
            SelectObject(hdc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(hdc);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(i) = icon_at(st, lparam).filter(|i| *i != st.picker.at) {
                st.picker.at = i;
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            st.pressed = icon_at(st, lparam);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let pressed = st.pressed.take();
            if let Some(i) = icon_at(st, lparam).filter(|i| pressed == Some(*i)) {
                st.picker.at = i;
                let id = GetDlgCtrlID(hwnd) as usize;
                if let Ok(parent) = GetParent(hwnd) {
                    let clicked = WPARAM(id | ((BN_CLICKED as usize) << 16));
                    let from = LPARAM(hwnd.0 as isize);
                    let _ = PostMessageW(Some(parent), WM_COMMAND, clicked, from);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL if st.picker.rows() > ROWS => {
            let up = ((wparam.0 >> 16) & 0xFFFF) as i16 > 0;
            st.picker.scroll(if up { -1 } else { 1 });
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(st as *mut State));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
