//! The compact timer window.
//!
//! A small, resizable, optionally always-on-top readout of the countdown. It is
//! the dependable alternative to the taskbar-title trick: a real window, so it
//! shows what it is told to show, and it can be shrunk to roughly the height of
//! a taskbar button if all you want is the number.
//!
//! Everything is drawn by hand into an off-screen bitmap and blitted in one go.
//! Painting directly to the window would flicker badly on a surface that
//! repaints twice a second.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::lock::settings::MINUTE;
use crate::lock::Glance;
use crate::orchestrator::Flash;
use crate::timer::{Phase, State};
use crate::ui::app::App;
use crate::ui::wide;

const CLASS: &str = "TaskbarFocusMini";

/// Small enough to sit beside taskbar buttons, large enough to stay readable.
/// There is no caption bar, so the whole height is usable.
const MIN_W: i32 = 96;
const MIN_H: i32 = 34;

/// Default size: a strip that sits comfortably alongside taskbar buttons.
///
/// Deliberately below [`LABEL_MIN_H`], so out of the box it uses the
/// side-by-side layout - phase on the left, clock on the right - which is what
/// reads best at this height. Whatever the user resizes it to is remembered.
const DEFAULT_W: i32 = 210;
const DEFAULT_H: i32 = 44;

/// Below this height the phase label is dropped so the countdown gets the
/// entire window.
const LABEL_MIN_H: i32 = 58;

/// How far the pointer may travel before a press counts as a drag rather than
/// a click.
const DRAG_SLOP: i32 = 4;

/// How long the pointer rests on the window before the lock's card opens.
const HOVER_MS: u32 = 500;

/// Width of the invisible band along each edge that resizes the window.
const RESIZE_MARGIN: i32 = 6;

const BG: u32 = 0x1C1A18;
const BG_IDLE: u32 = 0x24211F;
const TEXT: u32 = 0xF2F2F0;
const TEXT_DIM: u32 = 0x9A9490;
const TRACK: u32 = 0x38332F;
const BORDER: u32 = 0x4A4440;

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((b as u32) << 16 | (g as u32) << 8 | r as u32)
}

fn phase_accent(p: Phase) -> COLORREF {
    match p {
        Phase::Focus => rgb(0xE8, 0x56, 0x3F),
        Phase::ShortBreak | Phase::LongBreak => rgb(0x35, 0xC4, 0x6A),
    }
}

struct State_ {
    app: *mut App,
    /// Windows is watching for the pointer to rest on the window. It is armed
    /// once and only again after it fires or the pointer leaves, because the
    /// window's own moves every tick send mouse moves that would otherwise
    /// restart the wait before it ends.
    hover_armed: bool,
    fonts: Fonts,
}

/// Where the window sits the first time it opens: on the taskbar, at its left
/// end, vertically centred in the strip.
///
/// Measured from the live taskbar rather than guessed, so it lands correctly
/// whatever the taskbar's height, and wherever the taskbar is. `CW_USEDEFAULT`
/// is no use here - for a popup window it simply means the top-left corner of
/// the screen, which is where this used to end up.
unsafe fn default_placement(w: i32, h: i32) -> (i32, i32) {
    let tray_class = wide("Shell_TrayWnd");
    if let Ok(taskbar) = FindWindowW(tray_class.as_pcwstr(), PCWSTR::null()) {
        if !taskbar.is_invalid() {
            let mut tb = RECT::default();
            if GetWindowRect(taskbar, &mut tb).is_ok() && tb.right > tb.left {
                let x = (tb.left + 12).min(tb.right - w);
                let y = tb.top + ((tb.bottom - tb.top) - h) / 2;
                return (x, y);
            }
        }
    }

    let mut work = RECT::default();
    let _ = SystemParametersInfoW(
        SPI_GETWORKAREA,
        0,
        Some(&mut work as *mut _ as *mut _),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    );
    if work.right > work.left {
        (work.left + 12, (work.bottom - h - 16).max(0))
    } else {
        (100, 100)
    }
}

/// Create the compact window. Returns `None` if creation fails.
pub fn open(app: *mut App, geometry: Option<[i32; 4]>, topmost: bool) -> Option<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = wide(CLASS);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class.as_pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW).ok()?,
            hIcon: crate::ui::app::shared_icon(),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let (x, y, w, h) = match geometry {
            Some([x, y, w, h]) => (x, y, w.max(MIN_W), h.max(MIN_H)),
            None => {
                let (x, y) = default_placement(DEFAULT_W, DEFAULT_H);
                (x, y, DEFAULT_W, DEFAULT_H)
            }
        };

        // WS_EX_TOOLWINDOW keeps this floating readout out of the taskbar and
        // out of Alt+Tab; it is a widget, not a document window.
        let mut ex = WS_EX_TOOLWINDOW;
        if topmost {
            ex |= WS_EX_TOPMOST;
        }
        let title = wide("Focus");
        let hwnd = CreateWindowExW(
            ex,
            class.as_pcwstr(),
            title.as_pcwstr(),
            WS_POPUP | WS_THICKFRAME | WS_VISIBLE,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;

        let st = Box::new(State_ {
            app,
            hover_armed: false,
            fonts: Fonts::new(),
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);

        // Rounded corners to match Windows 11. Ignored on Windows 10, which
        // simply keeps square corners.
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            std::mem::size_of_val(&pref) as u32,
        );

        Some(hwnd)
    }
}

/// Apply the always-on-top setting to an existing window.
pub fn set_topmost(hwnd: HWND, topmost: bool) {
    unsafe {
        let after = if topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let _ = SetWindowPos(
            hwnd,
            Some(after),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Ask the window to repaint; called on every tick.
///
/// When `topmost` is set this also re-asserts the position in the z-order. The
/// Windows taskbar is itself a top-most window, so clicking it raises it above
/// anything else in that band and the compact window vanishes behind it.
/// Re-applying `HWND_TOPMOST` puts it back; `SWP_NOACTIVATE` means focus is
/// never stolen from whatever the user is actually working in.
pub fn refresh(hwnd: HWND, topmost: bool) {
    unsafe {
        if topmost {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Current position and size, for persisting to the config.
pub fn geometry(hwnd: HWND) -> Option<[i32; 4]> {
    unsafe {
        let mut r = RECT::default();
        GetWindowRect(hwnd, &mut r).ok()?;
        Some([r.left, r.top, r.right - r.left, r.bottom - r.top])
    }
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

/// The chip's semibold face, greyscale-antialiased because ClearType's
/// coloured fringes show on the amber fill.
unsafe fn make_chip_font(height: i32) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -height,
        lfWeight: 600,
        lfQuality: ANTIALIASED_QUALITY,
        ..Default::default()
    };
    for (i, c) in "Segoe UI".encode_utf16().take(31).enumerate() {
        lf.lfFaceName[i] = c;
    }
    CreateFontIndirectW(&lf)
}

/// Largest font that renders `text` within both `max_h` and `max_w`.
///
/// Sizing on height alone was the original bug: a tall narrow window produced a
/// number too wide for the window and the last digit was clipped. Text width
/// scales almost linearly with font height, so one measure-and-correct pass
/// lands within a pixel or two; a second pass covers rounding.
unsafe fn fit_font(dc: HDC, text: &str, max_h: i32, max_w: i32, weight: i32) -> HFONT {
    let wide_text: Vec<u16> = text.encode_utf16().collect();
    let mut size = max_h.clamp(8, 200);
    let mut font = make_font(size, weight);

    for _ in 0..2 {
        let old = SelectObject(dc, font.into());
        let mut ext = SIZE::default();
        let ok = GetTextExtentPoint32W(dc, &wide_text, &mut ext).as_bool();
        SelectObject(dc, old);
        if !ok || ext.cx <= max_w || ext.cx == 0 {
            break;
        }
        let scaled = (size as i64 * max_w as i64 / ext.cx as i64) as i32;
        let next = scaled.clamp(8, 200);
        if next >= size {
            break;
        }
        let _ = DeleteObject(font.into());
        size = next;
        font = make_font(size, weight);
    }
    font
}

/// Width of `text` in the currently selected font.
unsafe fn text_width(dc: HDC, font: HFONT, text: &str) -> i32 {
    let units: Vec<u16> = text.encode_utf16().collect();
    let old = SelectObject(dc, font.into());
    let mut ext = SIZE::default();
    let ok = GetTextExtentPoint32W(dc, &units, &mut ext).as_bool();
    SelectObject(dc, old);
    if ok {
        ext.cx
    } else {
        0
    }
}

/// Descriptions of the current phase, longest first.
///
/// The window can be narrower than the word, so the caller picks the longest
/// one that fits rather than letting it ellipsize into "Focus paus...". Being
/// paused is *not* said here: it is drawn as an icon beside the clock, which
/// survives at sizes where no text does.
fn label_variants(state: &State) -> Vec<String> {
    match state {
        State::Idle => vec!["Idle".into()],
        State::Running { phase, .. } | State::Paused { phase, .. } => match phase {
            Phase::Focus => vec!["Focus".into()],
            _ => vec![phase.label().to_string(), "Break".into()],
        },
    }
}

/// Two upright bars: the pause icon, drawn beside the clock.
unsafe fn pause_glyph(dc: HDC, x: i32, cy: i32, size: i32, colour: COLORREF) {
    let bar = (size as f32 * 0.30).round().max(2.0) as i32;
    let gap = (size as f32 * 0.26).round().max(2.0) as i32;
    let top = cy - size / 2;
    let brush = CreateSolidBrush(colour);
    for i in 0..2 {
        let left = x + i * (bar + gap);
        let r = RECT {
            left,
            top,
            right: left + bar,
            bottom: top + size,
        };
        FillRect(dc, &r, brush);
    }
    let _ = DeleteObject(brush.into());
}

/// Width the pause icon needs, including the gap before the clock.
fn glyph_advance(size: i32) -> i32 {
    let bar = (size as f32 * 0.30).round().max(2.0) as i32;
    let gap = (size as f32 * 0.26).round().max(2.0) as i32;
    bar * 2 + gap + (size as f32 * 0.45).round() as i32
}

/// Draw the shared antialiased muted mark beside the clock.
unsafe fn mute_glyph(dc: HDC, x: i32, cy: i32, size: i32, colour: COLORREF) {
    let rgb = (
        (colour.0 & 0xFF) as u8,
        ((colour.0 >> 8) & 0xFF) as u8,
        ((colour.0 >> 16) & 0xFF) as u8,
    );
    let pixels = crate::ui::icon::mute_mark_pixels(size, rgb);

    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
        return;
    };
    if bits.is_null() {
        let _ = DeleteObject(bmp.into());
        return;
    }

    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
    let src = CreateCompatibleDC(Some(dc));
    let old = SelectObject(src, bmp.into());
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = AlphaBlend(
        dc,
        x,
        cy - size / 2,
        size,
        size,
        src,
        0,
        0,
        size,
        size,
        blend,
    );
    SelectObject(src, old);
    let _ = DeleteDC(src);
    let _ = DeleteObject(bmp.into());
}

/// Width the muted mark needs, including the gap after it.
fn mute_advance(size: i32) -> i32 {
    size + (size as f32 * 0.38).round() as i32
}

/// The small marks that share the clock's line: muted, and paused.
#[derive(Clone, Copy)]
struct Marks {
    muted: bool,
    paused: bool,
}

impl Marks {
    /// Width both marks take before the clock starts.
    fn advance(self, glyph_size: i32) -> i32 {
        let muted = if self.muted {
            mute_advance(glyph_size)
        } else {
            0
        };
        let paused = if self.paused {
            glyph_advance(glyph_size)
        } else {
            0
        };
        muted + paused
    }
}

/// Draw the muted mark, the pause icon (when paused) and the clock as one
/// aligned group.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_clock_group(
    dc: HDC,
    font: HFONT,
    time: &str,
    marks: Marks,
    text_colour: COLORREF,
    accent: COLORREF,
    area: RECT,
    align: DRAW_TEXT_FORMAT,
) {
    let clock_w = text_width(dc, font, time);
    let cy = (area.top + area.bottom) / 2;
    let glyph_size = ((area.bottom - area.top) as f32 * 0.42).round() as i32;
    let glyph_size = glyph_size.clamp(6, 40);
    let advance = marks.advance(glyph_size);
    let total = advance + clock_w;

    let x = if align == DT_CENTER {
        area.left + ((area.right - area.left) - total) / 2
    } else if align == DT_RIGHT {
        area.right - total
    } else {
        area.left
    }
    .max(area.left);

    if marks.muted {
        mute_glyph(dc, x, cy, glyph_size, COLORREF(TEXT));
    }
    if marks.paused {
        let after_mark = if marks.muted {
            mute_advance(glyph_size)
        } else {
            0
        };
        pause_glyph(dc, x + after_mark, cy, glyph_size, accent);
    }

    let old = SelectObject(dc, font.into());
    SetTextColor(dc, text_colour);
    let mut tr = RECT {
        left: x + advance,
        top: area.top,
        right: area.right,
        bottom: area.bottom,
    };
    let tw = wide(time);
    DrawTextW(
        dc,
        &mut tw.as_pcwstr().as_wide().to_vec(),
        &mut tr,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    SelectObject(dc, old);
}

/// The size of the app icon for a window `w` wide whose content is `h` high,
/// or `None` when the window is too narrow to spare the room. When the label
/// is stacked above the clock the icon sits beside the label, at its size.
fn icon_size(w: i32, h: i32, stacked: bool) -> Option<i32> {
    let size = if stacked {
        ((h as f32 * 0.15) as i32).clamp(16, 24)
    } else {
        ((h as f32 * 0.5).round() as i32).clamp(16, 32)
    };
    (w >= 130).then_some(size)
}

/// The longest variant that fits `max_w`, or `None` if even the shortest does
/// not - in which case the coloured stripe carries the meaning on its own.
unsafe fn pick_label(dc: HDC, font: HFONT, state: &State, max_w: i32) -> Option<String> {
    if max_w < 16 {
        return None;
    }
    label_variants(state)
        .into_iter()
        .find(|c| text_width(dc, font, c) <= max_w)
}

unsafe fn paint(hwnd: HWND, st: &mut State_) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = BeginPaint(hwnd, &mut ps);

    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let (w, h) = (rc.right, rc.bottom);
    if w <= 0 || h <= 0 {
        let _ = EndPaint(hwnd, &ps);
        return;
    }

    let mem = CreateCompatibleDC(Some(hdc));
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old = SelectObject(mem, bmp.into());

    let app = &*st.app;
    let state = app.orch.timer.state();
    let now = crate::os::lock::moment().wall;
    let lock = lock_view(app.orch.lock_glance(), app.orch.lock_flash(), state, now);
    let view = View {
        state,
        muted: app.orch.dnd_active() && app.config().dnd.mute_window,
        lock: lock.as_ref(),
    };
    render(mem, w, h, &view, &mut st.fonts);

    let _ = BitBlt(hdc, 0, 0, w, h, Some(mem), 0, 0, SRCCOPY);
    SelectObject(mem, old);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteDC(mem);
    let _ = EndPaint(hwnd, &ps);
}

/// Everything the window draws, gathered first so drawing never reaches into
/// [`App`].
struct View<'a> {
    state: &'a State,
    muted: bool,
    /// The PC lock, when there is one to show.
    lock: Option<&'a LockView>,
}

/// What the fonts and layout were fitted to. Measuring on every tick would be
/// wasteful, so they are rebuilt only when one of these changes.
#[derive(Clone, Default, PartialEq)]
struct FitKey {
    w: i32,
    h: i32,
    stacked: bool,
    /// Characters in the clock and the label.
    chars: usize,
    marks: (bool, bool),
    /// The widest lock text that has to fit, if any.
    lock: Option<String>,
}

/// Fonts and layout cached per window shape.
struct Fonts {
    font: HFONT,
    font_small: HFONT,
    /// The semibold face drawn inside the lock chip.
    font_chip: HFONT,
    /// Pixel height of `font_chip`, which the lock chip is sized from.
    chip_px: i32,
    /// The app icon's size, or `None` when it is left out to make room.
    icon: Option<i32>,
    fitted_for: Option<FitKey>,
}

impl Fonts {
    fn new() -> Self {
        Fonts {
            font: HFONT::default(),
            font_small: HFONT::default(),
            font_chip: HFONT::default(),
            chip_px: 0,
            icon: None,
            fitted_for: None,
        }
    }

    unsafe fn release(&mut self) {
        for font in [self.font, self.font_small, self.font_chip] {
            if !font.is_invalid() {
                let _ = DeleteObject(font.into());
            }
        }
        self.font = HFONT::default();
        self.font_small = HFONT::default();
        self.font_chip = HFONT::default();
        self.fitted_for = None;
    }
}

/// The three looks of the lock chip, one per step towards the lock: quiet
/// before the cutoff warning, an amber outline from the warning, solid amber
/// once the lock can no longer change.
#[derive(Clone, Copy, PartialEq)]
enum ChipLook {
    Quiet,
    Amber,
    Solid,
}

/// What the compact window shows for the PC lock.
#[derive(Clone)]
struct LockView {
    /// Draw the chip at all. The last minute leaves it out: the amber window
    /// already says "lock", and the room goes to the timer instead.
    show_chip: bool,
    /// Chip text, longest first. The padlock alone is the implicit last resort.
    texts: Vec<String>,
    look: ChipLook,
    /// How far the day bar inside the chip has filled, if it has started.
    fill: Option<f32>,
    /// Strict days draw the padlock filled.
    strict: bool,
    /// Keep the phase name in front of the chip while both fit.
    keep_phase: bool,
    /// A one-off lock's length outranks the phase name: the chip drops the
    /// phase before it drops the length, the last and shortest text.
    length_first: bool,
    /// Text after the chip, such as the timer during the last minute, longest
    /// first.
    trailing: Vec<String>,
    /// Replaces the clock, for the lock's own countdown.
    clock: Option<String>,
    /// The last minute and the relock delay: warm background, amber stripe.
    urgent: bool,
    /// The widest chip text and trailing text this step can show. The layout
    /// makes room for these, so it does not shift as the numbers count down.
    fit: (Option<String>, Option<String>),
}

/// How long before a lock the chip starts filling like a day bar.
const DAY_BAR_MS: i64 = 2 * 60 * MINUTE;

fn plain_chip(look: ChipLook, texts: Vec<String>) -> LockView {
    let fit = texts.first().map(|t| widest(t));
    LockView {
        show_chip: true,
        texts,
        look,
        fill: None,
        strict: false,
        keep_phase: false,
        length_first: false,
        trailing: Vec::new(),
        clock: None,
        urgent: false,
        fit: (fit, None),
    }
}

/// `text` with every digit made `0`, the widest in Segoe UI, and an hour of
/// one digit given two, so a countdown fits however its numbers change.
fn widest(text: &str) -> String {
    let zeroed: String = text
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    let lone_hour = zeroed
        .split(|c: char| !c.is_ascii_digit())
        .any(|run| run.len() == 1);
    match lone_hour {
        true => zeroed.replacen('0', "00", 1),
        false => zeroed,
    }
}

/// Minutes until `ms` has passed, as the chip says them.
fn minutes_text(ms: i64) -> String {
    let minutes = (ms.max(0) + MINUTE - 1) / MINUTE;
    match minutes {
        0..=99 => format!("{minutes}m"),
        _ => format!("{}h {}m", minutes / 60, minutes % 60),
    }
}

/// A one-off lock as the chip says it, longest first: how long until it locks,
/// then how long it keeps the PC locked, as in "in 29m · 15m".
fn one_off_texts(left: i64, locked: i64, with_in: bool) -> Vec<String> {
    let (left, locked) = (minutes_text(left), minutes_text(locked));
    let both = format!("{left} \u{b7} {locked}");
    let mut texts = Vec::new();
    if with_in {
        texts.push(format!("in {both}"));
    }
    texts.extend([both, left]);
    texts
}

/// Seconds until `ms` has passed, as `m:ss`.
fn seconds_text(ms: i64) -> String {
    let seconds = (ms.max(0) + 999) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The timer beside the lock countdown, longest first.
fn timer_aside(state: &State) -> Vec<String> {
    match state {
        State::Idle => vec!["Locking".into()],
        State::Running {
            phase, remaining, ..
        }
        | State::Paused {
            phase, remaining, ..
        } => {
            let name = match phase {
                Phase::Focus => "Focus",
                _ => "Break",
            };
            let time = crate::orchestrator::mmss(*remaining);
            vec![format!("{name} {time}"), time]
        }
    }
}

/// A lock time as the chip says it, longest first. A 24-hour time alone reads
/// like a countdown, so it is said "at 17:45" while there is room.
fn time_texts(prefix: Option<&str>, wall: i64) -> Vec<String> {
    let time = crate::os::localtime::format_bare(wall);
    let twelve = crate::os::localtime::day_halves().is_some();
    match (prefix, twelve) {
        (Some(p), _) => vec![format!("{p} {time}"), time],
        (None, true) => vec![time],
        (None, false) => vec![format!("at {time}"), time],
    }
}

/// What the timer window shows about the PC lock, from the engine's summary
/// and any change just made by hand.
fn lock_view(
    glance: Option<Glance>,
    flash: Option<Flash>,
    state: &State,
    now: i64,
) -> Option<LockView> {
    let day_bar = |lock: i64| {
        let left = lock - now;
        (left <= DAY_BAR_MS).then(|| 1.0 - left.max(0) as f32 / DAY_BAR_MS as f32)
    };
    if flash == Some(Flash::Skipped) {
        return Some(plain_chip(ChipLook::Quiet, vec!["Skipped".into()]));
    }
    let mut v = match glance? {
        Glance::Ahead {
            lock,
            strict,
            one_off_for,
        } => {
            let texts = match one_off_for {
                Some(locked) => one_off_texts(lock - now, locked, true),
                None => time_texts(None, lock),
            };
            let mut v = plain_chip(ChipLook::Quiet, texts);
            v.fill = day_bar(lock);
            v.strict = strict;
            v.keep_phase = true;
            v.length_first = one_off_for.is_some();
            v
        }
        Glance::Cutoff {
            lock,
            cutoff,
            strict,
        } => {
            let left = minutes_text(cutoff - now);
            let mut v = plain_chip(ChipLook::Amber, vec![format!("Cutoff {left}"), left]);
            v.fill = day_bar(lock);
            v.strict = strict;
            v
        }
        Glance::Fixed {
            lock,
            strict,
            one_off_for,
        } => {
            let texts = match one_off_for {
                Some(locked) => one_off_texts(lock - now, locked, false),
                None => vec![minutes_text(lock - now)],
            };
            let mut v = plain_chip(ChipLook::Solid, texts);
            v.strict = strict;
            v
        }
        Glance::Countdown { ms } => {
            let mut v = plain_chip(ChipLook::Solid, Vec::new());
            v.show_chip = false;
            v.trailing = timer_aside(state);
            v.clock = Some(seconds_text(ms));
            v.urgent = true;
            v.fit = (None, v.trailing.first().map(|t| widest(t)));
            v
        }
        Glance::Relock { end, ms } => {
            let mut v = plain_chip(ChipLook::Solid, time_texts(Some("Until"), end));
            v.clock = Some(seconds_text(ms));
            v.urgent = true;
            v
        }
        Glance::Locked { end, strict } => {
            let mut v = plain_chip(ChipLook::Solid, time_texts(Some("Until"), end));
            v.strict = strict;
            v
        }
    };
    if let (Some(Flash::Postponed { lock } | Flash::Set { lock }), true) = (flash, v.show_chip) {
        v.texts = time_texts(Some("Lock"), lock);
        v.fit.0 = v.texts.first().map(|t| widest(t));
        v.keep_phase = false;
    }
    Some(v)
}

const AMBER: (u8, u8, u8) = (0xF4, 0xB2, 0x3E);
const AMBER_BG: (u8, u8, u8) = (0x2B, 0x23, 0x18);
const CHIP_FILL: (u8, u8, u8) = (0x4A, 0x3A, 0x1E);
const CHIP_EDGE: (u8, u8, u8) = (0x4E, 0x53, 0x5A);
const CHIP_INK_DIM: (u8, u8, u8) = (0x90, 0x94, 0x9A);
const CHIP_INK_SOLID: (u8, u8, u8) = (0x18, 0x1A, 0x1C);

fn cref(c: (u8, u8, u8)) -> COLORREF {
    rgb(c.0, c.1, c.2)
}

/// Sizes of the chip, all derived from the label font so it scales with the
/// window.
struct ChipMetrics {
    h: i32,
    pad: i32,
    gap: i32,
    lock_w: i32,
    lock_h: i32,
}

/// Where the clock starts in the stacked layout: below the label, and below
/// the lock chip, `chip_h` tall, when there is one.
fn stacked_clock_top(h: i32, chip_h: Option<i32>) -> i32 {
    let label_top = (h as f32 * 0.06) as i32;
    let below_chip = chip_h.map_or(0, |c| label_top + c + 2);
    ((h as f32 * 0.24) as i32).max(below_chip)
}

fn chip_metrics(chip_px: i32) -> ChipMetrics {
    let h = ((chip_px as f32) * 1.6).round().max(12.0) as i32;
    let lock_h = ((h as f32) * 0.56).round() as i32;
    let lock_w = ((lock_h as f32) * 0.84).round() as i32;
    ChipMetrics {
        h,
        pad: ((h as f32) * 0.3).round() as i32,
        gap: ((h as f32) * 0.16).round().max(2.0) as i32,
        lock_w,
        lock_h,
    }
}

unsafe fn chip_width(dc: HDC, fonts: &Fonts, m: &ChipMetrics, text: Option<&str>) -> i32 {
    match text {
        Some(t) => m.pad + m.lock_w + m.gap + text_width(dc, fonts.font_chip, t) + m.pad,
        None => m.h.max(m.lock_w + 2 * ((m.h - m.lock_w) / 2)),
    }
}

/// The width the lock needs beside the clock: its widest chip and trailing
/// text, without the phase name.
unsafe fn room_needed(dc: HDC, fonts: &Fonts, m: &ChipMetrics, lock: &LockView) -> i32 {
    let trailing = lock
        .fit
        .1
        .as_deref()
        .map_or(0, |t| CHIP_SPACE + text_width(dc, fonts.font_small, t));
    match lock.show_chip {
        true => chip_width(dc, fonts, m, lock.fit.0.as_deref()) + trailing,
        false => trailing,
    }
}

/// Space between the parts of the label slot.
const CHIP_SPACE: i32 = 6;

/// One way of filling the label slot: phase name, chip, trailing text.
struct ChipLine {
    phase: Option<String>,
    text: Option<String>,
    trailing: Option<String>,
    width: i32,
}

/// The richest line that fits `avail`, cut down in the same spirit as
/// [`pick_label`]: drop the phase name, then the trailing text, then shorten
/// the chip, then show the padlock alone.
unsafe fn choose_chip_line(
    dc: HDC,
    fonts: &Fonts,
    m: &ChipMetrics,
    state: &State,
    lock: &LockView,
    avail: i32,
) -> Option<ChipLine> {
    let phase_name = label_variants(state).into_iter().next();
    let mut options: Vec<(Option<String>, Option<String>, Option<String>)> = Vec::new();
    let first_trailing = lock.trailing.first().cloned();
    if lock.keep_phase {
        let with_phase = match lock.length_first {
            true => lock.texts.len().saturating_sub(1),
            false => lock.texts.len(),
        };
        for t in lock.texts.iter().take(with_phase) {
            options.push((phase_name.clone(), Some(t.clone()), first_trailing.clone()));
        }
    }
    for t in &lock.texts {
        options.push((None, Some(t.clone()), first_trailing.clone()));
    }
    for tr in &lock.trailing {
        options.push((None, None, Some(tr.clone())));
    }
    for t in &lock.texts {
        options.push((None, Some(t.clone()), None));
    }
    options.push((None, None, None));

    if !lock.show_chip {
        return lock
            .trailing
            .iter()
            .map(|t| (t, text_width(dc, fonts.font_small, t)))
            .find(|(_, w)| *w <= avail)
            .map(|(t, width)| ChipLine {
                phase: None,
                text: None,
                trailing: Some(t.clone()),
                width,
            });
    }
    for (phase, text, trailing) in options {
        let mut width = chip_width(dc, fonts, m, text.as_deref());
        if let Some(p) = &phase {
            width += text_width(dc, fonts.font_small, p) + CHIP_SPACE;
        }
        if let Some(t) = &trailing {
            width += CHIP_SPACE + text_width(dc, fonts.font_small, t);
        }
        if width <= avail {
            return Some(ChipLine {
                phase,
                text,
                trailing,
                width,
            });
        }
    }
    None
}

unsafe fn draw_small_text(
    dc: HDC,
    font: HFONT,
    colour: COLORREF,
    text: &str,
    x: i32,
    cy: i32,
) -> i32 {
    let w = text_width(dc, font, text);
    let old = SelectObject(dc, font.into());
    SetTextColor(dc, colour);
    let mut r = RECT {
        left: x,
        top: cy - 40,
        right: x + w + 2,
        bottom: cy + 40,
    };
    let units = wide(text);
    DrawTextW(
        dc,
        &mut units.as_pcwstr().as_wide().to_vec(),
        &mut r,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    SelectObject(dc, old);
    w
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_chip_line(
    dc: HDC,
    fonts: &Fonts,
    m: &ChipMetrics,
    line: &ChipLine,
    lock: &LockView,
    x: i32,
    cy: i32,
    label_colour: COLORREF,
) {
    let mut x = x;
    if let Some(p) = &line.phase {
        x += draw_small_text(dc, fonts.font_small, label_colour, p, x, cy) + CHIP_SPACE;
    }
    if !lock.show_chip {
        if let Some(t) = &line.trailing {
            draw_small_text(dc, fonts.font_small, label_colour, t, x, cy);
        }
        return;
    }
    x += draw_chip(dc, fonts, m, line.text.as_deref(), lock, x, cy);
    if let Some(t) = &line.trailing {
        draw_small_text(dc, fonts.font_small, label_colour, t, x + CHIP_SPACE, cy);
    }
}

/// Draw the chip with its left edge at `x`, centred on `cy`. Returns its width.
unsafe fn draw_chip(
    dc: HDC,
    fonts: &Fonts,
    m: &ChipMetrics,
    text: Option<&str>,
    lock: &LockView,
    x: i32,
    cy: i32,
) -> i32 {
    let w = chip_width(dc, fonts, m, text);
    let top = cy - m.h / 2;
    let (ink, edge, base) = match lock.look {
        ChipLook::Quiet => (CHIP_INK_DIM, Some(CHIP_EDGE), None),
        ChipLook::Amber => (AMBER, Some(AMBER), None),
        ChipLook::Solid => (CHIP_INK_SOLID, None, Some(AMBER)),
    };
    let lock_x = if text.is_some() {
        m.pad as f32
    } else {
        ((w - m.lock_w) as f32) / 2.0
    };
    let lock_y = ((m.h - m.lock_h) as f32) / 2.0;
    let pixels = chip_pixels(
        w,
        m.h,
        (m.h as f32) * 0.28,
        base,
        edge,
        if base.is_none() { lock.fill } else { None },
        (lock_x, lock_y, m.lock_w as f32, m.lock_h as f32),
        lock.strict || lock.look == ChipLook::Solid,
        ink,
    );
    blit_pixels(dc, x, top, w, m.h, &pixels);

    if let Some(t) = text {
        let old = SelectObject(dc, fonts.font_chip.into());
        SetTextColor(dc, cref(ink));
        let mut r = RECT {
            left: x + m.pad + m.lock_w + m.gap,
            top,
            right: x + w,
            bottom: top + m.h,
        };
        let units = wide(t);
        DrawTextW(
            dc,
            &mut units.as_pcwstr().as_wide().to_vec(),
            &mut r,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, old);
    }
    w
}

/// Signed distance to a rounded box centred on the origin; negative inside.
fn round_box(qx: f32, qy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let ax = qx.abs() - (hw - r);
    let ay = qy.abs() - (hh - r);
    let (ox, oy) = (ax.max(0.0), ay.max(0.0));
    (ox * ox + oy * oy).sqrt() + ax.max(ay).min(0.0) - r
}

/// Is this point on the padlock drawn in the box `(x, y, w, h)`?
fn padlock_covers(px: f32, py: f32, b: (f32, f32, f32, f32), filled: bool) -> bool {
    let (lx, ly, lw, lh) = b;
    let s = (lw * 0.17).max(1.15);
    let cx = lx + lw / 2.0;
    let body_top = ly + lh * 0.46;
    let body_h = ly + lh - body_top;
    let body = round_box(
        px - cx,
        py - (body_top + body_h / 2.0),
        lw / 2.0,
        body_h / 2.0,
        lw * 0.2,
    );
    let in_body = if filled {
        body <= 0.0
    } else {
        body <= 0.0 && body >= -s
    };
    if in_body {
        return true;
    }
    let outer = lw * 0.34;
    let r = outer - s / 2.0;
    let shackle_cy = ly + outer;
    if py <= shackle_cy {
        let d = ((px - cx).powi(2) + (py - shackle_cy).powi(2)).sqrt();
        (d - r).abs() <= s / 2.0
    } else if py <= body_top + 0.5 {
        ((px - cx).abs() - r).abs() <= s / 2.0
    } else {
        false
    }
}

/// Rasterise the chip and its padlock as premultiplied BGRA, top-down,
/// supersampled like the tray icon so the corners and the padlock stay smooth.
#[allow(clippy::too_many_arguments)]
fn chip_pixels(
    w: i32,
    h: i32,
    radius: f32,
    base: Option<(u8, u8, u8)>,
    edge: Option<(u8, u8, u8)>,
    fill: Option<f32>,
    lock: (f32, f32, f32, f32),
    lock_filled: bool,
    ink: (u8, u8, u8),
) -> Vec<u8> {
    const SS: i32 = 4;
    let mut out = vec![0u8; (w * h * 4) as usize];
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    let fill_x = fill.map(|f| f.clamp(0.0, 1.0) * w as f32);
    let samples = (SS * SS) as f32;
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let px = x as f32 + (sx as f32 + 0.5) / SS as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SS as f32;
                    let d = round_box(px - hw, py - hh, hw, hh, radius);
                    if d > 0.0 {
                        continue;
                    }
                    let mut colour = base;
                    if colour.is_none() && fill_x.is_some_and(|f| px <= f) {
                        colour = Some(CHIP_FILL);
                    }
                    if let Some(e) = edge {
                        if d > -1.0 {
                            colour = Some(e);
                        }
                    }
                    if padlock_covers(px, py, lock, lock_filled) {
                        colour = Some(ink);
                    }
                    if let Some(c) = colour {
                        acc[0] += c.2 as f32;
                        acc[1] += c.1 as f32;
                        acc[2] += c.0 as f32;
                        acc[3] += 1.0;
                    }
                }
            }
            let idx = ((y * w + x) * 4) as usize;
            out[idx] = (acc[0] / samples) as u8;
            out[idx + 1] = (acc[1] / samples) as u8;
            out[idx + 2] = (acc[2] / samples) as u8;
            out[idx + 3] = (acc[3] / samples * 255.0) as u8;
        }
    }
    out
}

/// Alpha-blend premultiplied BGRA pixels onto `dc` at `(x, y)`.
unsafe fn blit_pixels(dc: HDC, x: i32, y: i32, w: i32, h: i32, pixels: &[u8]) {
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let Ok(bmp) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
        return;
    };
    if bits.is_null() {
        let _ = DeleteObject(bmp.into());
        return;
    }
    std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
    let src = CreateCompatibleDC(Some(dc));
    let old = SelectObject(src, bmp.into());
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let _ = AlphaBlend(dc, x, y, w, h, src, 0, 0, w, h, blend);
    SelectObject(src, old);
    let _ = DeleteDC(src);
    let _ = DeleteObject(bmp.into());
}

/// The clock's share of the width beside it, and whether the app icon stays,
/// in the order they are tried when the lock needs room: the icon goes first,
/// then the clock shrinks as far as needed.
const ROOM_STEPS: [(bool, f32); 4] = [(true, 0.52), (false, 0.52), (false, 0.46), (false, 0.40)];

/// How small the clock may get, against its natural width, to keep the phase
/// name beside it in the side-by-side layout. Any smaller and the name is
/// dropped instead, so the countdown stays the largest thing in the window.
const PHASE_MIN_CLOCK: f32 = 0.75;

/// Width the phase name needs in the side-by-side layout, on top of what the
/// lock needs, or `None` when the line would not show it anyway.
unsafe fn phase_room(
    dc: HDC,
    fonts: &Fonts,
    state: &State,
    lock: Option<&LockView>,
) -> Option<i32> {
    let variants = label_variants(state);
    match lock {
        Some(l) if l.keep_phase && l.show_chip => variants
            .first()
            .map(|p| text_width(dc, fonts.font_small, p) + CHIP_SPACE),
        Some(_) => None,
        None => variants.last().map(|p| text_width(dc, fonts.font_small, p)),
    }
}

/// Draw the whole window into `mem`, which must hold a `w` by `h` bitmap.
unsafe fn render(mem: HDC, w: i32, h: i32, view: &View, fonts: &mut Fonts) {
    let rc = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    let state = view.state;
    let lock = view.lock;
    let urgent = lock.is_some_and(|l| l.urgent);
    let idle = matches!(state, State::Idle);
    let accent = state
        .phase()
        .map(phase_accent)
        .unwrap_or(rgb(0x7A, 0x74, 0x70));

    let bg_colour = if urgent {
        cref(AMBER_BG)
    } else {
        COLORREF(if idle { BG_IDLE } else { BG })
    };
    let bg = CreateSolidBrush(bg_colour);
    FillRect(mem, &rc, bg);
    let _ = DeleteObject(bg.into());

    let stacked = h >= LABEL_MIN_H;
    let pad_x = (w / 16).clamp(6, 14);
    let bar_h = (h / 10).clamp(3, 8);
    let paused = matches!(state, State::Paused { .. });
    let lock_clock = lock.and_then(|l| l.clock.clone());
    let marks = Marks {
        muted: view.muted,
        paused: paused && lock_clock.is_none(),
    };

    let time = match &lock_clock {
        Some(t) => t.clone(),
        None => match state.remaining() {
            Some(d) => crate::orchestrator::mmss(d),
            None => "--:--".into(),
        },
    };
    let clock_colour = if lock_clock.is_some() {
        cref(AMBER)
    } else {
        COLORREF(if idle { TEXT_DIM } else { TEXT })
    };
    let label = match state {
        State::Idle => "Idle".to_string(),
        State::Running { phase, .. } => phase.label().to_string(),
        State::Paused { phase, .. } => format!("{} paused", phase.label()),
    };

    let stripe_w = if stacked { 0 } else { (w / 40).clamp(3, 5) };
    let text_left = pad_x + stripe_w;
    let glyph_size = (((h - bar_h) as f32 * 0.42).round() as i32).clamp(6, 40);
    let beside_icon = |icon: Option<i32>| icon.map_or(0, |size| size + 6);

    let key = FitKey {
        w,
        h,
        stacked,
        chars: time.len() + label.len(),
        marks: (marks.muted, marks.paused),
        lock: lock.map(|l| format!("{:?}{:?}", l.fit, l.show_chip)),
    };
    if fonts.fitted_for.as_ref() != Some(&key) {
        fonts.release();
        let natural_icon = icon_size(w, h - bar_h, stacked);
        if stacked {
            let small_px = ((h as f32 * 0.15) as i32).clamp(10, 20);
            let chip_px = small_px.max(11);
            let top = stacked_clock_top(h, lock.map(|_| chip_metrics(chip_px).h));
            let avail_h = (h - bar_h - top + 2).max(8);
            fonts.font = fit_font(mem, &time, avail_h, (w - pad_x * 2).max(8), 600);
            fonts.font_small = make_font(small_px, 400);
            fonts.chip_px = chip_px;
            fonts.font_chip = make_chip_font(fonts.chip_px);
            let need = lock.map(|l| room_needed(mem, fonts, &chip_metrics(fonts.chip_px), l));
            fonts.icon =
                natural_icon.filter(|&size| need.map_or(true, |n| n <= w - (pad_x + size + 6) * 2));
        } else {
            let avail_h = (h - bar_h - 4).max(8);
            let small_px = (avail_h as f32 * 0.44) as i32;
            fonts.font_small = make_font(small_px, 500);
            fonts.chip_px = ((small_px as f32) * 0.8).round().max(11.0) as i32;
            fonts.font_chip = make_chip_font(fonts.chip_px);
            let need = lock.map(|l| room_needed(mem, fonts, &chip_metrics(fonts.chip_px), l));
            let clock_cap = |icon: Option<i32>, share: f32| {
                ((w - text_left - beside_icon(icon) - pad_x) as f32 * share) as i32
            };
            let label_left = |icon: Option<i32>| {
                text_left + beside_icon(icon) + if icon.is_some() { 0 } else { 4 }
            };
            let with_phase = phase_room(mem, fonts, state, lock).and_then(|phase| {
                let room = need.unwrap_or(0) + phase;
                let natural = fit_font(
                    mem,
                    &time,
                    avail_h,
                    clock_cap(natural_icon, ROOM_STEPS[0].1).max(8),
                    600,
                );
                let natural_w = text_width(mem, natural, &time);
                let _ = DeleteObject(natural.into());
                [natural_icon, None].into_iter().find_map(|icon| {
                    let beside =
                        w - pad_x - marks.advance(glyph_size) - 8 - room - label_left(icon);
                    let max_w = beside.min(clock_cap(icon, ROOM_STEPS[0].1));
                    (max_w as f32 >= natural_w as f32 * PHASE_MIN_CLOCK)
                        .then(|| (icon, fit_font(mem, &time, avail_h, max_w, 600)))
                })
            });
            let steps = match (&with_phase, need) {
                (Some(_), _) => &[][..],
                (None, Some(_)) => &ROOM_STEPS[..],
                (None, None) => &ROOM_STEPS[..1],
            };
            if let Some((icon, font)) = with_phase {
                fonts.font = font;
                fonts.icon = icon;
            }
            for (i, &(with_icon, share)) in steps.iter().enumerate() {
                let icon = natural_icon.filter(|_| with_icon);
                let font = fit_font(mem, &time, avail_h, clock_cap(icon, share).max(8), 600);
                let fits = need.map_or(true, |n| {
                    let group_w = text_width(mem, font, &time) + marks.advance(glyph_size);
                    let clock_left = (w - pad_x - group_w).max(text_left + beside_icon(icon));
                    n <= clock_left - 8 - label_left(icon)
                });
                if fits || i + 1 == steps.len() {
                    fonts.font = font;
                    fonts.icon = icon;
                    break;
                }
                let _ = DeleteObject(font.into());
            }
        }
        fonts.fitted_for = Some(key);
    }
    let icon = fonts.icon;
    let content_left = match icon {
        Some(size) if !stacked => text_left + size + 6,
        _ => text_left,
    };

    SetBkMode(mem, TRANSPARENT);
    let label_colour = if paused { accent } else { COLORREF(TEXT_DIM) };
    let chip_m = chip_metrics(fonts.chip_px);

    if let Some(size) = icon {
        let (x, y) = if stacked {
            (pad_x, (h as f32 * 0.06) as i32)
        } else {
            (text_left, (h - bar_h - size) / 2)
        };
        let _ = DrawIconEx(
            mem,
            x,
            y,
            crate::ui::app_icon(size),
            size,
            size,
            0,
            None,
            DI_NORMAL,
        );
    }

    if stacked {
        let label_top = (h as f32 * 0.06) as i32;
        let label_w = w - (pad_x + beside_icon(icon)) * 2;
        match lock {
            Some(l) => {
                if let Some(line) = choose_chip_line(mem, fonts, &chip_m, state, l, label_w) {
                    let x = (w - line.width) / 2;
                    let cy = label_top + chip_m.h / 2;
                    draw_chip_line(mem, fonts, &chip_m, &line, l, x, cy, label_colour);
                }
            }
            None => {
                if let Some(text) = pick_label(mem, fonts.font_small, state, label_w) {
                    let old_font = SelectObject(mem, fonts.font_small.into());
                    SetTextColor(mem, label_colour);
                    let mut lr = RECT {
                        left: pad_x,
                        top: label_top,
                        right: w - pad_x,
                        bottom: h,
                    };
                    let lw = wide(&text);
                    DrawTextW(
                        mem,
                        &mut lw.as_pcwstr().as_wide().to_vec(),
                        &mut lr,
                        DT_CENTER | DT_TOP | DT_SINGLELINE,
                    );
                    SelectObject(mem, old_font);
                }
            }
        }

        draw_clock_group(
            mem,
            fonts.font,
            &time,
            marks,
            clock_colour,
            accent,
            RECT {
                left: pad_x,
                top: stacked_clock_top(h, lock.map(|_| chip_m.h)),
                right: w - pad_x,
                bottom: h - bar_h,
            },
            DT_CENTER,
        );
    } else {
        let sr = RECT {
            left: 0,
            top: 0,
            right: stripe_w,
            bottom: h - bar_h,
        };
        let sb = CreateSolidBrush(if urgent { cref(AMBER) } else { accent });
        FillRect(mem, &sr, sb);
        let _ = DeleteObject(sb.into());

        let group_w = text_width(mem, fonts.font, &time) + marks.advance(glyph_size);
        let clock_left = (w - pad_x - group_w).max(content_left);
        let label_left = if icon.is_some() {
            content_left
        } else {
            text_left + 4
        };
        let avail = clock_left - 8 - label_left;

        let (chosen, chip_line) = match lock {
            Some(l) => (None, choose_chip_line(mem, fonts, &chip_m, state, l, avail)),
            None => (pick_label(mem, fonts.font_small, state, avail), None),
        };

        draw_clock_group(
            mem,
            fonts.font,
            &time,
            marks,
            clock_colour,
            accent,
            RECT {
                left: content_left,
                top: 0,
                right: w - pad_x,
                bottom: h - bar_h,
            },
            if chosen.is_some() || chip_line.is_some() {
                DT_RIGHT
            } else {
                DT_CENTER
            },
        );

        if let (Some(line), Some(l)) = (&chip_line, lock) {
            draw_chip_line(
                mem,
                fonts,
                &chip_m,
                line,
                l,
                label_left,
                (h - bar_h) / 2,
                label_colour,
            );
        }

        if let Some(text) = chosen {
            let old_font = SelectObject(mem, fonts.font_small.into());
            SetTextColor(mem, label_colour);
            let mut lr = RECT {
                left: label_left,
                top: 0,
                right: clock_left - 8,
                bottom: h - bar_h,
            };
            let lw = wide(&text);
            DrawTextW(
                mem,
                &mut lw.as_pcwstr().as_wide().to_vec(),
                &mut lr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(mem, old_font);
        }
    }

    let bar_top = h - bar_h;
    let track_rect = RECT {
        left: 0,
        top: bar_top,
        right: w,
        bottom: h,
    };
    let tb = CreateSolidBrush(COLORREF(TRACK));
    FillRect(mem, &track_rect, tb);
    let _ = DeleteObject(tb.into());

    if !idle {
        let filled = (w as f32 * state.progress()).round() as i32;
        if filled > 0 {
            let fr = RECT {
                left: 0,
                top: bar_top,
                right: filled.min(w),
                bottom: h,
            };
            let fb = CreateSolidBrush(accent);
            FillRect(mem, &fr, fb);
            let _ = DeleteObject(fb.into());
        }
    }

    let border = CreateSolidBrush(COLORREF(BORDER));
    FrameRect(mem, &rc, border);
    let _ = DeleteObject(border.into());
}

/// Window procedure for the compact window.
///
/// The window has no caption, which means Windows provides nothing to drag it
/// by and no usable sizing border, so the frame is handled here:
///
/// * `WM_NCCALCSIZE` claims the whole window as client area. `WS_THICKFRAME` is
///   still set, because Windows only allows resizing for windows that have it,
///   but its border would otherwise be drawn around our own painting.
/// * `WM_NCHITTEST` reports the outer few pixels as resize handles and
///   everything else as client. Without it neither resizing nor moving works.
/// * `WM_LBUTTONDOWN` hands the press to the system move loop with the real
///   cursor position, then decides after the fact whether it was a drag or a
///   click. Passing zero coordinates leaves Windows thinking the press happened
///   at the top-left corner, and the drag silently never starts.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State_;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),

        WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),

        WM_NCHITTEST => {
            let sx = (lparam.0 & 0xFFFF) as i16 as i32;
            let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);

            let left = sx < r.left + RESIZE_MARGIN;
            let right = sx >= r.right - RESIZE_MARGIN;
            let top = sy < r.top + RESIZE_MARGIN;
            let bottom = sy >= r.bottom - RESIZE_MARGIN;

            let ht = match (left, right, top, bottom) {
                (true, _, true, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, true, _, true) => HTBOTTOMRIGHT,
                (true, ..) => HTLEFT,
                (_, true, ..) => HTRIGHT,
                (_, _, true, _) => HTTOP,
                (_, _, _, true) => HTBOTTOM,
                _ => HTCLIENT,
            };
            LRESULT(ht as isize)
        }

        WM_PAINT => {
            paint(hwnd, st);
            LRESULT(0)
        }

        WM_GETMINMAXINFO => {
            let mmi = lparam.0 as *mut MINMAXINFO;
            if !mmi.is_null() {
                (*mmi).ptMinTrackSize = windows::Win32::Foundation::POINT { x: MIN_W, y: MIN_H };
            }
            LRESULT(0)
        }

        // With no caption there is nothing to drag by, so the whole body drags
        // the window. Handing the press straight to WM_NCLBUTTONDOWN starts
        // Windows' own move loop, which blocks until the button is released;
        // if the pointer never really moved, treat it as a click instead.
        WM_LBUTTONDOWN => {
            let mut before = windows::Win32::Foundation::POINT::default();
            let _ = GetCursorPos(&mut before);
            let packed = LPARAM(((before.y as isize) << 16) | (before.x as isize & 0xFFFF));
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            SendMessageW(
                hwnd,
                WM_NCLBUTTONDOWN,
                Some(WPARAM(HTCAPTION as usize)),
                Some(packed),
            );

            let mut after = windows::Win32::Foundation::POINT::default();
            let _ = GetCursorPos(&mut after);
            if (after.x - before.x).abs() <= DRAG_SLOP && (after.y - before.y).abs() <= DRAG_SLOP {
                (*st.app).mini_clicked();
            } else {
                (*st.app).mini_geometry_changed();
            }
            LRESULT(0)
        }

        WM_KEYDOWN | WM_SYSKEYDOWN if (*st.app).mini_key(wparam.0 as u32) => LRESULT(0),

        WM_MOUSEMOVE => {
            if !st.hover_armed {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_HOVER | TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: HOVER_MS,
                };
                st.hover_armed = TrackMouseEvent(&mut track).is_ok();
            }
            LRESULT(0)
        }

        WM_MOUSEHOVER => {
            st.hover_armed = false;
            (*st.app).mini_hovered();
            LRESULT(0)
        }

        WM_MOUSELEAVE => {
            st.hover_armed = false;
            LRESULT(0)
        }

        WM_RBUTTONUP | WM_CONTEXTMENU => {
            (*st.app).show_menu();
            LRESULT(0)
        }

        WM_EXITSIZEMOVE => {
            (*st.app).mini_geometry_changed();
            LRESULT(0)
        }

        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }

        WM_CLOSE => {
            (*st.app).mini_closed_by_user();
            LRESULT(0)
        }

        WM_DESTROY => {
            let mut st = Box::from_raw(ptr);
            st.fonts.release();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
