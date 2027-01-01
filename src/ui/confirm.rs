//! Modal Strict-focus confirmation, drawn like the session overlay.
//!
//! [`ask`] runs a nested message loop so the card can paint and accept
//! clicks. The caller must ignore other session commands until it returns,
//! otherwise a second Stop or Skip would open another card on top.

use std::sync::Once;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::ui::wide;

const CLASS: &str = "TaskbarFocusConfirm";
const W: i32 = 440;
/// Height of the card with a one-line title and up to two lines of body text.
/// More makes it taller.
const MIN_H: i32 = 228;
/// Space left and right of the card's text.
const TEXT_INSET: i32 = 24;
const TITLE_TOP: i32 = 60;
/// Least space from the top of the title to the top of the body.
const MIN_TITLE_H: i32 = 48;
/// Space from the end of the body text to the bottom edge, for the buttons.
const BELOW_BODY: i32 = 78;

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((b as u32) << 16 | (g as u32) << 8 | r as u32)
}

fn darken(c: COLORREF) -> COLORREF {
    let r = ((c.0 & 0xFF) as u8 as u16 * 3 / 4) as u8;
    let g = (((c.0 >> 8) & 0xFF) as u8 as u16 * 3 / 4) as u8;
    let b = (((c.0 >> 16) & 0xFF) as u8 as u16 * 3 / 4) as u8;
    rgb(r, g, b)
}

fn accent() -> COLORREF {
    rgb(0xE8, 0x56, 0x3F)
}

unsafe fn make_font(height: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    let mut lf = LOGFONTW {
        lfHeight: -height,
        lfWeight: weight,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    let name: Vec<u16> = face.as_pcwstr().as_wide().to_vec();
    for (i, c) in name.iter().take(31).enumerate() {
        lf.lfFaceName[i] = *c;
    }
    CreateFontIndirectW(&lf)
}

/// Where the parts that depend on the length of the text go.
#[derive(Clone, Copy)]
struct Layout {
    body_top: i32,
    height: i32,
}

impl Layout {
    /// Room for all of the title and the body, however many lines they take.
    fn measure(title: &str, font_title: HFONT, body: &str, font_body: HFONT) -> Self {
        let width = W - 2 * TEXT_INSET;
        let title_h = crate::ui::wrapped_height(title, font_title, width);
        let body_h = crate::ui::wrapped_height(body, font_body, width);
        let body_top = TITLE_TOP + (title_h + 10).max(MIN_TITLE_H);
        Layout {
            body_top,
            height: (body_top + body_h + BELOW_BODY).max(MIN_H),
        }
    }

    fn keep_rect(self) -> RECT {
        RECT {
            left: W - 168,
            top: self.height - 58,
            right: W - 24,
            bottom: self.height - 22,
        }
    }

    fn action_rect(self) -> RECT {
        RECT {
            left: 24,
            top: self.height - 58,
            right: 24 + 168,
            bottom: self.height - 22,
        }
    }
}

fn hit(rc: RECT, x: i32, y: i32) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Keep,
    Action,
}

struct State {
    layout: Layout,
    eyebrow: String,
    title: String,
    body: String,
    keep: String,
    action: String,
    font_eyebrow: HFONT,
    font_title: HFONT,
    font_body: HFONT,
    pressed: Option<Which>,
    accepted: *mut bool,
    finished: *mut bool,
}

fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else {
            return;
        };
        let class = wide(CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class.as_pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: crate::ui::app::shared_icon(),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

/// What is asked, and what the two buttons say.
pub struct Question<'a> {
    pub eyebrow: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    /// The button that changes nothing.
    pub keep: &'a str,
    pub action: &'a str,
}

thread_local! {
    /// The card currently waiting for an answer.
    static OPEN: std::cell::Cell<HWND> = std::cell::Cell::new(HWND::default());
}

/// Whether a card is waiting for an answer.
pub fn is_open() -> bool {
    !OPEN.get().is_invalid()
}

/// Close an open card as if it had been declined.
pub fn cancel() {
    let open = OPEN.get();
    if !open.is_invalid() {
        unsafe {
            let _ = DestroyWindow(open);
        }
    }
}

/// Ask before something that is hard to take back. `true` means the user chose
/// the action. Escape and Enter decline.
pub fn ask(owner: HWND, q: &Question) -> bool {
    register();
    unsafe {
        let Ok(instance) = GetModuleHandleW(None) else {
            return false;
        };
        let work = crate::ui::alert::monitor_work(owner);
        let x = work.left + ((work.right - work.left) - W) / 2;
        let font_eyebrow = make_font(13, FW_SEMIBOLD.0 as i32);
        let font_title = make_font(26, FW_SEMIBOLD.0 as i32);
        let font_body = make_font(16, FW_NORMAL.0 as i32);
        let layout = Layout::measure(q.title, font_title, q.body, font_body);
        let y = work.top + ((work.bottom - work.top) - layout.height) / 2;

        let mut accepted = false;
        let mut finished = false;

        let hwnd = match CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            wide(CLASS).as_pcwstr(),
            wide(q.title).as_pcwstr(),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            W,
            layout.height,
            Some(owner),
            None,
            Some(instance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(_) => {
                for font in [font_eyebrow, font_title, font_body] {
                    let _ = DeleteObject(font.into());
                }
                return false;
            }
        };

        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );

        let st = Box::new(State {
            layout,
            eyebrow: q.eyebrow.to_string(),
            title: q.title.to_string(),
            body: q.body.to_string(),
            keep: q.keep.to_string(),
            action: q.action.to_string(),
            font_eyebrow,
            font_title,
            font_body,
            pressed: None,
            accepted: &mut accepted,
            finished: &mut finished,
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        let _ = SetForegroundWindow(hwnd);
        OPEN.set(hwnd);

        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, None, 0, 0).0 {
                0 => {
                    PostQuitMessage(msg.wParam.0 as i32);
                    break;
                }
                -1 => break,
                _ => {}
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if finished || !IsWindow(Some(hwnd)).as_bool() {
                break;
            }
        }
        OPEN.set(HWND::default());
        accepted
    }
}

unsafe fn paint_pill(
    hdc: HDC,
    rc: RECT,
    fill: COLORREF,
    text: &str,
    text_color: COLORREF,
    font: HFONT,
) {
    crate::ui::fluent::round_rect(hdc, rc, rgb(0x22, 0x20, 0x1E), fill, fill, 10);

    SetBkMode(hdc, TRANSPARENT);
    SetTextColor(hdc, text_color);
    let old = SelectObject(hdc, font.into());
    let mut label: Vec<u16> = text.encode_utf16().collect();
    let mut text_rc = rc;
    DrawTextW(
        hdc,
        &mut label,
        &mut text_rc,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );
    SelectObject(hdc, old);
}

unsafe fn finish(hwnd: HWND, accepted: bool) {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if !ptr.is_null() {
        *(*ptr).accepted = accepted;
        *(*ptr).finished = true;
    }
    let _ = DestroyWindow(hwnd);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    match msg {
        WM_PAINT => {
            if ptr.is_null() {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            let st = &*ptr;
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let bg = CreateSolidBrush(rgb(0x22, 0x20, 0x1E));
            FillRect(hdc, &rc, bg);
            let _ = DeleteObject(bg.into());

            let stripe = RECT {
                left: 0,
                top: 0,
                right: rc.right,
                bottom: 5,
            };
            let stripe_brush = CreateSolidBrush(accent());
            FillRect(hdc, &stripe, stripe_brush);
            let _ = DeleteObject(stripe_brush.into());

            SetBkMode(hdc, TRANSPARENT);
            crate::ui::paint_header(
                hdc,
                RECT {
                    left: TEXT_INSET,
                    top: 26,
                    right: rc.right - TEXT_INSET,
                    bottom: 50,
                },
                st.font_eyebrow,
                rgb(0xD2, 0xCB, 0xC4),
                &st.eyebrow,
            );
            let old = SelectObject(hdc, st.font_eyebrow.into());

            SelectObject(hdc, st.font_title.into());
            SetTextColor(hdc, rgb(0xF7, 0xF5, 0xF2));
            let mut title: Vec<u16> = st.title.encode_utf16().collect();
            let mut title_rc = RECT {
                left: TEXT_INSET,
                top: TITLE_TOP,
                right: rc.right - TEXT_INSET,
                bottom: st.layout.body_top,
            };
            DrawTextW(
                hdc,
                &mut title,
                &mut title_rc,
                DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
            );

            SelectObject(hdc, st.font_body.into());
            SetTextColor(hdc, rgb(0xA8, 0xA2, 0x9C));
            let mut body: Vec<u16> = st.body.encode_utf16().collect();
            let mut body_rc = RECT {
                left: TEXT_INSET,
                top: st.layout.body_top,
                right: rc.right - TEXT_INSET,
                bottom: rc.bottom - 74,
            };
            DrawTextW(
                hdc,
                &mut body,
                &mut body_rc,
                DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
            );

            let keep_fill = if st.pressed == Some(Which::Keep) {
                rgb(0xE0, 0xDC, 0xD6)
            } else {
                rgb(0xF7, 0xF5, 0xF2)
            };
            paint_pill(
                hdc,
                st.layout.keep_rect(),
                keep_fill,
                &st.keep,
                rgb(0x1C, 0x1A, 0x18),
                st.font_body,
            );
            let action_fill = if st.pressed == Some(Which::Action) {
                darken(accent())
            } else {
                accent()
            };
            paint_pill(
                hdc,
                st.layout.action_rect(),
                action_fill,
                &st.action,
                rgb(0xFF, 0xFF, 0xFF),
                st.font_body,
            );
            SelectObject(hdc, old);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if ptr.is_null() {
                return LRESULT(0);
            }
            let x = (lparam.0 as i32) & 0xFFFF;
            let y = ((lparam.0 as i32) >> 16) & 0xFFFF;
            let which = if hit((*ptr).layout.keep_rect(), x, y) {
                Some(Which::Keep)
            } else if hit((*ptr).layout.action_rect(), x, y) {
                Some(Which::Action)
            } else {
                None
            };
            (*ptr).pressed = which;
            if which.is_some() {
                let _ = InvalidateRect(Some(hwnd), None, true);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if ptr.is_null() {
                return LRESULT(0);
            }
            let x = (lparam.0 as i32) & 0xFFFF;
            let y = ((lparam.0 as i32) >> 16) & 0xFFFF;
            let was = (*ptr).pressed;
            (*ptr).pressed = None;
            let _ = InvalidateRect(Some(hwnd), None, true);
            match was {
                Some(Which::Keep) if hit((*ptr).layout.keep_rect(), x, y) => finish(hwnd, false),
                Some(Which::Action) if hit((*ptr).layout.action_rect(), x, y) => finish(hwnd, true),
                _ => {}
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize || wparam.0 == VK_RETURN.0 as usize => {
            finish(hwnd, false);
            LRESULT(0)
        }
        WM_DESTROY => {
            if !ptr.is_null() {
                let st = Box::from_raw(ptr);
                *st.finished = true;
                let _ = DeleteObject(st.font_eyebrow.into());
                let _ = DeleteObject(st.font_title.into());
                let _ = DeleteObject(st.font_body.into());
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
