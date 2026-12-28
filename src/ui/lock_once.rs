//! The panel that sets a one-off lock: when the PC locks, how long it stays
//! locked, and whether the lock is strict.
//!
//! Drawn like the other cards and run like [`crate::ui::confirm`]: [`ask`]
//! keeps a nested message loop until the panel is answered, so the caller must
//! ignore other lock commands until it returns.
//!
//! Saved locks sit in a row of buttons above the lengths, or two rows of two
//! once there are three buttons, the panel growing to fit. Pressing one sets
//! that lock, "+ Save" keeps what the panel shows under a typed name, and a
//! right-click renames, updates or deletes one. While a name is typed, the
//! box beside it picks an emoji from a short list, and an emoji typed in the
//! name, such as from Windows' emoji panel, goes there instead. The caller
//! gets the saved locks back however the panel closes, to store them.
//!
//! Keys: Tab moves between the two lengths and Strict, the arrow keys change a
//! length by one minute (five with Shift), Space switches Strict, Enter sets
//! the lock and Escape closes the panel. While a name is typed, Enter keeps it
//! and Escape drops it.

use std::sync::Once;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_SELECTED, ODT_MENU};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB,
    VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{
    is_emoji_part, is_keycap_key, SavedLock, MAX_SAVED_LOCKS, SAVED_LOCK_EMOJI_MAX,
    SAVED_LOCK_NAME_MAX,
};
use crate::lock::{ONE_OFF_CUTOFF, ONE_OFF_LEAD, ONE_OFF_LOCKED};
use crate::os::localtime::format_when;
use crate::ui::fluent::{self, hex, Shape};
use crate::ui::wide;

const CLASS: &str = "TaskbarFocusLockOnce";
const W: i32 = 440;
const H: i32 = 498;
const PAD: i32 = 24;
/// How often the times in the summary are brought up to date, in ms.
const REFRESH_MS: u32 = 5_000;
const TIMER_REFRESH: usize = 1;

/// The quick choices under each length, in minutes.
const PICKS: [i64; 5] = [1, 5, 15, 30, 60];

/// What the panel sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Minutes until the PC locks.
    pub lead: i64,
    /// Minutes the PC stays locked.
    pub locked: i64,
    pub strict: bool,
}

impl Default for Choice {
    fn default() -> Self {
        Choice {
            lead: 30,
            locked: 15,
            strict: false,
        }
    }
}

/// What the panel was closed with.
pub enum Action {
    /// Set lock, with the lock as the panel shows it.
    Set(Choice),
    /// A saved lock's button, which sets that lock.
    Saved(SavedLock),
}

/// How the panel was answered, and the saved locks as it leaves them.
pub struct Outcome {
    pub action: Option<Action>,
    pub saved: Vec<SavedLock>,
}

/// A name being typed: for a new saved lock made from the panel, or the new
/// name of the saved lock at `index`.
struct Naming {
    text: String,
    emoji: String,
    index: Option<usize>,
    /// The first half of a character typed in two halves, as an emoji is.
    high: Option<u16>,
    /// Whether the last character typed went into the emoji, so the next
    /// part of the same emoji joins it rather than replacing it.
    in_emoji: bool,
}

impl Naming {
    fn new(text: &str, emoji: &str, index: Option<usize>) -> Self {
        Naming {
            text: text.to_string(),
            emoji: emoji.to_string(),
            index,
            high: None,
            in_emoji: false,
        }
    }

    /// Take one typed UTF-16 unit, returning whether anything changed.
    /// Backspace in an empty name clears the emoji.
    fn type_unit(&mut self, unit: u32) -> bool {
        let code = match (self.high.take(), unit) {
            (_, 0xD800..=0xDBFF) => {
                self.high = Some(unit as u16);
                return false;
            }
            (Some(high), 0xDC00..=0xDFFF) => {
                0x10000 + ((u32::from(high) - 0xD800) << 10) + (unit - 0xDC00)
            }
            (_, code) => code,
        };
        match char::from_u32(code) {
            Some('\u{8}') => {
                self.in_emoji = false;
                if self.text.pop().is_none() {
                    self.emoji.clear();
                }
            }
            Some(ch) if is_emoji_part(ch) => {
                if !self.in_emoji {
                    self.emoji.clear();
                    let keycap =
                        matches!(ch, '\u{FE0F}' | '\u{20E3}') && self.text.ends_with(is_keycap_key);
                    if keycap {
                        self.emoji.extend(self.text.pop());
                    }
                }
                if self.emoji.chars().count() < SAVED_LOCK_EMOJI_MAX {
                    self.emoji.push(ch);
                }
                self.in_emoji = true;
            }
            Some(ch) if !ch.is_control() && self.text.chars().count() < SAVED_LOCK_NAME_MAX => {
                self.text.push(ch);
                self.in_emoji = false;
            }
            _ => return false,
        }
        true
    }
}

/// The part of the panel the keyboard acts on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Lead,
    Locked,
    Strict,
}

/// Something on the panel that can be clicked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Less(Field),
    More(Field),
    Pick(Field, i64),
    Strict,
    Cancel,
    Set,
    /// The saved lock at this index.
    Tile(usize),
    /// "+ Save", which starts naming a new saved lock.
    Add,
    /// The emoji box beside the name being typed.
    Emoji,
    NameSave,
    NameCancel,
}

struct State {
    choice: Choice,
    focus: Field,
    pressed: Option<Target>,
    saved: Vec<SavedLock>,
    naming: Option<Naming>,
    font_eyebrow: HFONT,
    font_title: HFONT,
    font_body: HFONT,
    font_small: HFONT,
    font_tile: HFONT,
    font_picker: HFONT,
    /// Whether the panel holds the thread's caret, which it keeps, unseen, at
    /// the name being typed so that Windows' emoji panel opens beside it.
    caret: bool,
    /// One of the panel's menus is open, per [`track_menu`].
    in_menu: bool,
    /// A lock came due while a menu was open, so the panel closes once it
    /// has.
    cancel_pending: bool,
    answer: *mut Option<Action>,
    saved_out: *mut Vec<SavedLock>,
    finished: *mut bool,
}

impl State {
    /// Keep the name being typed. A new saved lock with no name is called
    /// after its lengths; an empty new name leaves the old one.
    fn commit_name(&mut self) {
        let Some(naming) = self.naming.take() else {
            return;
        };
        let typed = naming.text.trim();
        match naming.index {
            Some(index) => {
                if let Some(lock) = self.saved.get_mut(index) {
                    if !typed.is_empty() {
                        lock.name = typed.to_string();
                    }
                    lock.emoji = naming.emoji.clone();
                }
            }
            None if self.saved.len() < MAX_SAVED_LOCKS => {
                let name = match typed.is_empty() {
                    true => format!("{} \u{b7} {} min", self.choice.lead, self.choice.locked),
                    false => typed.to_string(),
                };
                self.saved.push(SavedLock {
                    name,
                    lead_minutes: self.choice.lead,
                    locked_minutes: self.choice.locked,
                    strict: self.choice.strict,
                    emoji: naming.emoji.clone(),
                });
            }
            None => {}
        }
    }

    fn change(&mut self, field: Field, by: i64) {
        let (value, (low, high)) = match field {
            Field::Lead => (&mut self.choice.lead, ONE_OFF_LEAD),
            Field::Locked => (&mut self.choice.locked, ONE_OFF_LOCKED),
            Field::Strict => return,
        };
        *value = (*value + by).clamp(low, high);
    }

    fn set(&mut self, field: Field, minutes: i64) {
        let (value, (low, high)) = match field {
            Field::Lead => (&mut self.choice.lead, ONE_OFF_LEAD),
            Field::Locked => (&mut self.choice.locked, ONE_OFF_LOCKED),
            Field::Strict => return,
        };
        *value = minutes.clamp(low, high);
    }

    fn value(&self, field: Field) -> i64 {
        match field {
            Field::Lead => self.choice.lead,
            Field::Locked => self.choice.locked,
            Field::Strict => 0,
        }
    }
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((b as u32) << 16 | (g as u32) << 8 | r as u32)
}

const BG: (u8, u8, u8) = (0x22, 0x20, 0x1E);
const RAISED: (u8, u8, u8) = (0x38, 0x34, 0x31);
const SUNKEN: (u8, u8, u8) = (0x16, 0x14, 0x13);
const EDGE: (u8, u8, u8) = (0x4A, 0x45, 0x41);
const INK: (u8, u8, u8) = (0xF7, 0xF5, 0xF2);
const DIM: (u8, u8, u8) = (0xA8, 0xA2, 0x9C);
const FAINT: (u8, u8, u8) = (0x66, 0x5F, 0x59);
const ACCENT: (u8, u8, u8) = (0xE8, 0x56, 0x3F);
const FOCUS: (u8, u8, u8) = (0x8A, 0xB4, 0xFF);

fn c(v: (u8, u8, u8)) -> COLORREF {
    rgb(v.0, v.1, v.2)
}

/// Top of the row holding a field's label and its stepper or switch.
fn row_top(field: Field) -> i32 {
    match field {
        Field::Lead => 144 + SHIFT.get(),
        Field::Locked => 228 + SHIFT.get(),
        Field::Strict => 312 + SHIFT.get(),
    }
}

/// Top of the row of saved locks, under the title.
const TILES_TOP: i32 = 80;
const TILE_H: i32 = 50;
const TILE_GAP: i32 = 8;

/// How many buttons the saved-lock row holds: one per saved lock, and
/// "+ Save" while there is room for another.
fn tile_count(saved: usize) -> usize {
    saved + usize::from(saved < MAX_SAVED_LOCKS)
}

/// The buttons go in two rows of two once there are this many, so that each
/// keeps room for its emoji, name and lengths.
const TWO_ROWS_FROM: usize = 3;

fn tile_rect(index: usize, count: usize) -> RECT {
    let (columns, row, column) = match count >= TWO_ROWS_FROM {
        true => (2, index / 2, index % 2),
        false => (count.max(1), 0, index),
    };
    let n = columns as i32;
    let width = (W - 2 * PAD - TILE_GAP * (n - 1)) / n;
    let left = PAD + column as i32 * (width + TILE_GAP);
    let right = match column as i32 == n - 1 {
        true => W - PAD,
        false => left + width,
    };
    let top = TILES_TOP + row as i32 * (TILE_H + TILE_GAP);
    rect(left, top, right, top + TILE_H)
}

thread_local! {
    /// How far everything under the saved-lock buttons sits below where it
    /// would with a single row of them: one more row when there are two.
    static SHIFT: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
}

/// The shift that `saved` locks need, per [`SHIFT`].
fn shift_for(saved: usize) -> i32 {
    match tile_count(saved) >= TWO_ROWS_FROM {
        true => TILE_H + TILE_GAP,
        false => 0,
    }
}

/// The panel's height with its current rows of buttons.
fn height() -> i32 {
    H + SHIFT.get()
}

/// Grow or shrink the panel when the buttons change between one row and two.
unsafe fn relayout(hwnd: HWND, st: &State) {
    let shift = shift_for(st.saved.len());
    if shift == SHIFT.get() {
        return;
    }
    SHIFT.set(shift);
    let _ = SetWindowPos(
        hwnd,
        None,
        0,
        0,
        W,
        height(),
        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
}

/// Top of the row where a name is typed: in the middle of the buttons' space,
/// whether they take one row or two.
fn naming_top() -> i32 {
    TILES_TOP + SHIFT.get() / 2
}

/// The box that picks the emoji, first in the row where a name is typed.
fn emoji_rect() -> RECT {
    rect(PAD, naming_top() + 9, PAD + 40, naming_top() + 41)
}

/// The box a name is typed into, in place of the saved-lock row.
fn name_box_rect() -> RECT {
    rect(PAD + 48, naming_top() + 9, W - PAD - 112, naming_top() + 41)
}

fn name_save_rect() -> RECT {
    rect(
        W - PAD - 104,
        naming_top() + 9,
        W - PAD - 40,
        naming_top() + 41,
    )
}

fn name_cancel_rect() -> RECT {
    rect(W - PAD - 32, naming_top() + 9, W - PAD, naming_top() + 41)
}

const ROW_H: i32 = 32;
const STEP_W: i32 = 34;
const VALUE_W: i32 = 96;

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

fn stepper_left() -> i32 {
    W - PAD - 2 * STEP_W - VALUE_W
}

fn less_rect(field: Field) -> RECT {
    let (l, t) = (stepper_left(), row_top(field));
    rect(l, t, l + STEP_W, t + ROW_H)
}

fn value_rect(field: Field) -> RECT {
    let (l, t) = (stepper_left() + STEP_W, row_top(field));
    rect(l, t, l + VALUE_W, t + ROW_H)
}

fn more_rect(field: Field) -> RECT {
    let (l, t) = (stepper_left() + STEP_W + VALUE_W, row_top(field));
    rect(l, t, l + STEP_W, t + ROW_H)
}

fn pick_rect(field: Field, index: usize) -> RECT {
    let gap = 6;
    let count = PICKS.len() as i32;
    let width = (W - 2 * PAD - gap * (count - 1)) / count;
    let left = PAD + index as i32 * (width + gap);
    let right = match index as i32 == count - 1 {
        true => W - PAD,
        false => left + width,
    };
    let top = row_top(field) + ROW_H + 8;
    rect(left, top, right, top + 26)
}

fn switch_rect() -> RECT {
    let t = row_top(Field::Strict) + 5;
    rect(W - PAD - 44, t, W - PAD, t + 22)
}

fn cancel_rect() -> RECT {
    rect(PAD, height() - 58, W / 2 - 5, height() - 22)
}

fn set_rect() -> RECT {
    rect(W / 2 + 5, height() - 58, W - PAD, height() - 22)
}

fn hit(rc: RECT, x: i32, y: i32) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

fn target_at(st: &State, x: i32, y: i32) -> Option<Target> {
    if st.naming.is_some() {
        if hit(emoji_rect(), x, y) {
            return Some(Target::Emoji);
        }
        if hit(name_save_rect(), x, y) {
            return Some(Target::NameSave);
        }
        if hit(name_cancel_rect(), x, y) {
            return Some(Target::NameCancel);
        }
    } else {
        let count = tile_count(st.saved.len());
        for i in 0..count {
            if hit(tile_rect(i, count), x, y) {
                return Some(match i < st.saved.len() {
                    true => Target::Tile(i),
                    false => Target::Add,
                });
            }
        }
    }
    for field in [Field::Lead, Field::Locked] {
        if hit(less_rect(field), x, y) {
            return Some(Target::Less(field));
        }
        if hit(more_rect(field), x, y) {
            return Some(Target::More(field));
        }
        for (i, minutes) in PICKS.iter().enumerate() {
            if hit(pick_rect(field, i), x, y) {
                return Some(Target::Pick(field, *minutes));
            }
        }
    }
    let strict_row = rect(
        PAD,
        row_top(Field::Strict),
        W - PAD,
        row_top(Field::Strict) + ROW_H,
    );
    if hit(strict_row, x, y) {
        return Some(Target::Strict);
    }
    if hit(cancel_rect(), x, y) {
        return Some(Target::Cancel);
    }
    if hit(set_rect(), x, y) {
        return Some(Target::Set);
    }
    None
}

/// The field a point belongs to, for the mouse wheel.
fn field_at(y: i32) -> Option<Field> {
    [Field::Lead, Field::Locked]
        .into_iter()
        .find(|&f| y >= row_top(f) && y < row_top(f) + ROW_H + 34)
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

thread_local! {
    /// The panel currently open.
    static OPEN: std::cell::Cell<HWND> = std::cell::Cell::new(HWND::default());
}

/// Close the panel without setting a lock, as a lock that is due does.
///
/// While one of the panel's menus is open, the panel closes once the menu
/// has, in [`track_menu`], since the menu's code still holds its state.
pub fn cancel() {
    let open = OPEN.get();
    if open.is_invalid() {
        return;
    }
    unsafe {
        let ptr = GetWindowLongPtrW(open, GWLP_USERDATA) as *mut State;
        if !ptr.is_null() && (*ptr).in_menu {
            (*ptr).cancel_pending = true;
            let _ = EndMenu();
            return;
        }
        let _ = DestroyWindow(open);
    }
}

/// Whether the panel is open.
pub fn is_open() -> bool {
    !OPEN.get().is_invalid()
}

/// Ask for a one-off lock, starting from `start` and offering the `saved`
/// locks. The outcome's action is `None` when the panel was closed without
/// setting one.
pub fn ask(owner: HWND, start: Choice, saved: Vec<SavedLock>) -> Outcome {
    register();
    let mut out = Outcome {
        action: None,
        saved,
    };
    unsafe {
        run(owner, start, &mut out);
    }
    out
}

/// Show the panel and wait for it to close, leaving its answer in `out`.
unsafe fn run(owner: HWND, start: Choice, out: &mut Outcome) -> Option<()> {
    {
        let instance = GetModuleHandleW(None).ok()?;
        let work = crate::ui::alert::monitor_work(owner);
        let x = work.left + ((work.right - work.left) - W) / 2;
        SHIFT.set(shift_for(out.saved.len()));
        let y = work.top + ((work.bottom - work.top) - height()) / 2;
        let mut finished = false;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            wide(CLASS).as_pcwstr(),
            wide("Lock the PC").as_pcwstr(),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            W,
            height(),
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
            choice: Choice {
                lead: start.lead.clamp(ONE_OFF_LEAD.0, ONE_OFF_LEAD.1),
                locked: start.locked.clamp(ONE_OFF_LOCKED.0, ONE_OFF_LOCKED.1),
                strict: start.strict,
            },
            focus: Field::Lead,
            pressed: None,
            saved: std::mem::take(&mut out.saved),
            naming: None,
            font_eyebrow: make_font(13, FW_SEMIBOLD.0 as i32),
            font_title: make_font(24, FW_SEMIBOLD.0 as i32),
            font_body: make_font(15, FW_NORMAL.0 as i32),
            font_small: make_font(13, FW_NORMAL.0 as i32),
            font_tile: make_font(14, FW_SEMIBOLD.0 as i32),
            font_picker: make_font(PICKER_EMOJI, FW_NORMAL.0 as i32),
            caret: false,
            in_menu: false,
            cancel_pending: false,
            answer: &mut out.action,
            saved_out: &mut out.saved,
            finished: &mut finished,
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
        SetTimer(Some(hwnd), TIMER_REFRESH, REFRESH_MS, None);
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
        Some(())
    }
}

/// The two lines under the choices: when the PC locks and unlocks, and until
/// when the lock can be cancelled.
fn summary(choice: Choice, now: i64) -> (String, String) {
    let lock = now + choice.lead * 60_000;
    let until = lock + choice.locked * 60_000;
    let first = format!(
        "Locks at {} for {} min, until {}.",
        format_when(lock, now),
        choice.locked,
        format_when(until, now)
    );
    let cutoff = lock - ONE_OFF_CUTOFF;
    let cancel = match cutoff > now {
        true => format!("Can be cancelled until {}.", format_when(cutoff, now)),
        false => "Can't be cancelled once set.".into(),
    };
    let second = match choice.strict {
        true => format!("{cancel} Strict: can't exit."),
        false => cancel,
    };
    (first, second)
}

/// A rounded rectangle on the panel's background, with smooth corners and a
/// one-pixel edge when `edge` differs from `fill`. `round` is the width of
/// the corner's curve, as for `RoundRect`.
unsafe fn fill_round(hdc: HDC, rc: RECT, fill: COLORREF, edge: COLORREF, round: i32) {
    fill_round_on(hdc, rc, c(BG), fill, edge, round);
}

/// [`fill_round`] on a `behind` other than the panel's background.
unsafe fn fill_round_on(
    hdc: HDC,
    rc: RECT,
    behind: COLORREF,
    fill: COLORREF,
    edge: COLORREF,
    round: i32,
) {
    fluent::round_rect(hdc, rc, behind, fill, edge, round);
}

unsafe fn text(
    hdc: HDC,
    s: &str,
    mut rc: RECT,
    font: HFONT,
    color: COLORREF,
    flags: DRAW_TEXT_FORMAT,
) {
    let old = SelectObject(hdc, font.into());
    SetTextColor(hdc, color);
    let mut wide: Vec<u16> = s.encode_utf16().collect();
    DrawTextW(hdc, &mut wide, &mut rc, flags | DT_NOPREFIX);
    SelectObject(hdc, old);
}

const ONE_LINE: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_SINGLELINE.0 | DT_VCENTER.0);
const CENTRED: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_SINGLELINE.0 | DT_VCENTER.0 | DT_CENTER.0);

unsafe fn paint_stepper(hdc: HDC, st: &State, field: Field, label: &str) {
    let top = row_top(field);
    text(
        hdc,
        label,
        rect(PAD, top, stepper_left() - 8, top + ROW_H),
        st.font_body,
        c(INK),
        ONE_LINE,
    );
    let (low, high) = match field {
        Field::Lead => ONE_OFF_LEAD,
        _ => ONE_OFF_LOCKED,
    };
    let value = st.value(field);
    let whole = rect(
        less_rect(field).left,
        top,
        more_rect(field).right,
        top + ROW_H,
    );
    let edge = if st.focus == field { c(FOCUS) } else { c(EDGE) };
    fill_round(hdc, whole, c(SUNKEN), edge, 8);
    for (rc, glyph, enabled, target) in [
        (
            less_rect(field),
            "\u{2212}",
            value > low,
            Target::Less(field),
        ),
        (more_rect(field), "+", value < high, Target::More(field)),
    ] {
        if st.pressed == Some(target) && enabled {
            let inner = rect(rc.left + 1, rc.top + 1, rc.right - 1, rc.bottom - 1);
            fill_round_on(hdc, inner, c(SUNKEN), c(RAISED), c(RAISED), 6);
        }
        let ink = if enabled { c(INK) } else { c(FAINT) };
        text(hdc, glyph, rc, st.font_body, ink, CENTRED);
    }
    let v = value_rect(field);
    let line = CreatePen(PS_SOLID, 1, c(EDGE));
    let old = SelectObject(hdc, line.into());
    for x in [v.left, v.right] {
        let _ = MoveToEx(hdc, x, v.top + 1, None);
        let _ = LineTo(hdc, x, v.bottom - 1);
    }
    SelectObject(hdc, old);
    let _ = DeleteObject(line.into());
    text(
        hdc,
        &format!("{value} min"),
        v,
        st.font_body,
        c(INK),
        CENTRED,
    );
    for (i, minutes) in PICKS.iter().enumerate() {
        let rc = pick_rect(field, i);
        let chosen = value == *minutes;
        let (fill, ink) = if chosen {
            (c(INK), c(BG))
        } else {
            (c(RAISED), c(DIM))
        };
        fill_round(hdc, rc, fill, fill, 6);
        text(hdc, &minutes.to_string(), rc, st.font_small, ink, CENTRED);
    }
}

/// The row of saved locks, or the box their name is typed into.
unsafe fn paint_tiles(hdc: HDC, st: &State) {
    let clipped = DRAW_TEXT_FORMAT(ONE_LINE.0 | DT_END_ELLIPSIS.0);
    if let Some(naming) = &st.naming {
        let emoji_fill = match st.pressed == Some(Target::Emoji) {
            true => c(EDGE),
            false => c(RAISED),
        };
        fill_round(hdc, emoji_rect(), emoji_fill, emoji_fill, 8);
        match naming.emoji.is_empty() {
            true => text(
                hdc,
                "\u{263A}+",
                emoji_rect(),
                st.font_body,
                c(FAINT),
                CENTRED,
            ),
            false => text(
                hdc,
                &naming.emoji,
                emoji_rect(),
                st.font_title,
                c(INK),
                CENTRED,
            ),
        }
        let field = name_box_rect();
        fill_round(hdc, field, c(SUNKEN), c(FOCUS), 8);
        let inner = rect(field.left + 10, field.top, field.right - 8, field.bottom);
        match naming.text.is_empty() {
            true => {
                text(hdc, "|", inner, st.font_body, c(INK), ONE_LINE);
                let hint = rect(inner.left + 6, inner.top, inner.right, inner.bottom);
                text(hdc, "e.g. Stretch", hint, st.font_body, c(FAINT), clipped);
            }
            false => {
                let typed = format!("{}|", naming.text);
                let flags = DRAW_TEXT_FORMAT(ONE_LINE.0 | DT_PATH_ELLIPSIS.0);
                text(hdc, &typed, inner, st.font_body, c(INK), flags);
            }
        }
        let save_fill = match st.pressed == Some(Target::NameSave) {
            true => rgb(0xC4, 0x46, 0x32),
            false => c(ACCENT),
        };
        fill_round(hdc, name_save_rect(), save_fill, save_fill, 8);
        let save = rgb(0xFF, 0xFF, 0xFF);
        text(hdc, "Save", name_save_rect(), st.font_body, save, CENTRED);
        let close_fill = match st.pressed == Some(Target::NameCancel) {
            true => c(EDGE),
            false => c(RAISED),
        };
        fill_round(hdc, name_cancel_rect(), close_fill, close_fill, 8);
        text(
            hdc,
            "\u{2715}",
            name_cancel_rect(),
            st.font_small,
            c(INK),
            CENTRED,
        );
        return;
    }
    let count = tile_count(st.saved.len());
    for i in 0..count {
        let rc = tile_rect(i, count);
        match st.saved.get(i) {
            Some(lock) => {
                let fill = match st.pressed == Some(Target::Tile(i)) {
                    true => c(EDGE),
                    false => c(RAISED),
                };
                fill_round(hdc, rc, fill, fill, 10);
                let name = rect(rc.left + 8, rc.top + 6, rc.right - 6, rc.top + 26);
                let label = match lock.emoji.is_empty() {
                    true => lock.name.clone(),
                    false => format!("{} {}", lock.emoji, lock.name),
                };
                text(hdc, &label, name, st.font_tile, c(INK), clipped);
                let lengths = format!(
                    "in {} \u{b7} {}",
                    short_minutes(lock.lead_minutes),
                    short_minutes(lock.locked_minutes)
                );
                let ink = if lock.strict { c(ACCENT) } else { c(DIM) };
                let line = rect(rc.left + 8, rc.top + 26, rc.right - 6, rc.bottom - 6);
                text(hdc, &lengths, line, st.font_small, ink, clipped);
            }
            None => {
                let fill = match st.pressed == Some(Target::Add) {
                    true => c(RAISED),
                    false => c(BG),
                };
                fill_round(hdc, rc, fill, c(EDGE), 10);
                let label = match st.saved.is_empty() {
                    true => "+ Save these as a button",
                    false => "+ Save",
                };
                text(hdc, label, rc, st.font_body, c(DIM), CENTRED);
            }
        }
    }
}

/// Minutes as saved locks are labelled: "45m", "12h", "1h30m".
pub fn short_minutes(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h{m}m"),
    }
}

/// The emoji offered for a saved lock, for rest, meals, movement and sleep.
const EMOJI_CHOICES: [&str; 10] = [
    "\u{2615}",
    "\u{1F37D}",
    "\u{1F440}",
    "\u{1F9D8}",
    "\u{1F6B6}",
    "\u{1F3C3}",
    "\u{1F4A7}",
    "\u{1F4DA}",
    "\u{1F634}",
    "\u{1F319}",
];

/// Side of a square in the emoji picker, and the size its emoji are drawn at.
const PICKER_CELL: u32 = 40;
const PICKER_EMOJI: i32 = 22;

/// The emoji picker under the emoji box: the short list as a grid of two
/// rows, drawn large by [`draw_picker_item`], then "No emoji" and a reminder
/// that Windows' emoji panel types any other. Returns whether the panel is
/// still open, per [`track_menu`].
unsafe fn emoji_menu(hwnd: HWND, st: &mut State) -> bool {
    const NONE: usize = 100;
    const PER_COLUMN: usize = 2;
    let Ok(menu) = CreatePopupMenu() else {
        return true;
    };
    for i in 0..EMOJI_CHOICES.len() {
        let flags = match i > 0 && i % PER_COLUMN == 0 {
            true => MF_OWNERDRAW | MF_MENUBARBREAK,
            false => MF_OWNERDRAW,
        };
        let _ = AppendMenuW(menu, flags, i + 1, PCWSTR(i as *const u16));
    }
    let words = [
        ("No emoji", MF_STRING | MF_MENUBARBREAK),
        ("Any other: Win + .", MF_GRAYED),
    ];
    for (i, (label, flags)) in words.into_iter().enumerate() {
        let _ = AppendMenuW(menu, flags, NONE + i, wide(label).as_pcwstr());
    }
    let slot = emoji_rect();
    let mut pt = POINT {
        x: slot.left,
        y: slot.bottom + 4,
    };
    let _ = ClientToScreen(hwnd, &mut pt);
    let Some(chosen) = track_menu(hwnd, st, menu, TPM_RETURNCMD, pt) else {
        return false;
    };
    let Some(naming) = st.naming.as_mut() else {
        return true;
    };
    match chosen {
        n if (1..=EMOJI_CHOICES.len()).contains(&n) => {
            naming.emoji = EMOJI_CHOICES[n - 1].to_string()
        }
        NONE => naming.emoji.clear(),
        _ => return true,
    }
    naming.in_emoji = false;
    true
}

/// Draw one square of the emoji picker, as Windows asks for each.
unsafe fn draw_picker_item(st: &State, item: &DRAWITEMSTRUCT) {
    let Some(emoji) = EMOJI_CHOICES.get(item.itemData) else {
        return;
    };
    let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
    let (back, ink) = match selected {
        true => (COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT),
        false => (COLOR_MENU, COLOR_MENUTEXT),
    };
    FillRect(item.hDC, &item.rcItem, GetSysColorBrush(back));
    SetBkMode(item.hDC, TRANSPARENT);
    let ink = COLORREF(GetSysColor(ink));
    text(item.hDC, emoji, item.rcItem, st.font_picker, ink, CENTRED);
}

/// The menu of a saved lock's button: rename, update to what the panel shows,
/// or delete it. Returns whether the panel is still open, per [`track_menu`].
unsafe fn tile_menu(hwnd: HWND, st: &mut State, index: usize, x: i32, y: i32) -> bool {
    const RENAME: usize = 1;
    const UPDATE: usize = 2;
    const DELETE: usize = 3;
    let Ok(menu) = CreatePopupMenu() else {
        return true;
    };
    let _ = AppendMenuW(menu, MF_STRING, RENAME, wide("Rename...").as_pcwstr());
    let _ = AppendMenuW(
        menu,
        MF_STRING,
        UPDATE,
        wide("Update to what's shown").as_pcwstr(),
    );
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, DELETE, wide("Delete").as_pcwstr());
    let mut pt = POINT { x, y };
    let _ = ClientToScreen(hwnd, &mut pt);
    let Some(chosen) = track_menu(hwnd, st, menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt) else {
        return false;
    };
    match chosen {
        RENAME => {
            let lock = &st.saved[index];
            st.naming = Some(Naming::new(&lock.name, &lock.emoji, Some(index)))
        }
        UPDATE => {
            let lock = &mut st.saved[index];
            lock.lead_minutes = st.choice.lead;
            lock.locked_minutes = st.choice.locked;
            lock.strict = st.choice.strict;
        }
        DELETE => {
            st.saved.remove(index);
        }
        _ => {}
    }
    let _ = InvalidateRect(Some(hwnd), None, false);
    true
}

/// Show `menu` at `pt` until a line is chosen or it is dismissed, then
/// destroy it, returning the chosen line's id, 0 for none.
///
/// A menu runs its own message loop, in which a lock coming due may close the
/// panel through [`cancel`]. That waits for the menu to close, and the panel
/// then closes here: `None` means it has, and its state is gone, so the
/// caller must return without touching `st`.
unsafe fn track_menu(
    hwnd: HWND,
    st: &mut State,
    menu: HMENU,
    flags: TRACK_POPUP_MENU_FLAGS,
    pt: POINT,
) -> Option<usize> {
    st.in_menu = true;
    let chosen = TrackPopupMenu(menu, flags, pt.x, pt.y, None, hwnd, None).0 as usize;
    st.in_menu = false;
    let _ = DestroyMenu(menu);
    if st.cancel_pending {
        let _ = DestroyWindow(hwnd);
        return None;
    }
    Some(chosen)
}

/// Keep the unseen caret at the name being typed, and give it up when no name
/// is.
unsafe fn sync_caret(hwnd: HWND, st: &mut State) {
    match st.naming.is_some() {
        true => {
            if !st.caret {
                st.caret = CreateCaret(hwnd, None, 1, 20).is_ok();
            }
            let field = name_box_rect();
            let _ = SetCaretPos(field.left + 10, field.top + 6);
        }
        false if st.caret => {
            let _ = DestroyCaret();
            st.caret = false;
        }
        false => {}
    }
}

unsafe fn paint(hwnd: HWND, st: &State) {
    let mut ps = PAINTSTRUCT::default();
    let screen = BeginPaint(hwnd, &mut ps);
    let hdc = CreateCompatibleDC(Some(screen));
    let bitmap = CreateCompatibleBitmap(screen, W, height());
    let old_bitmap = SelectObject(hdc, bitmap.into());
    let all = rect(0, 0, W, height());
    let bg = CreateSolidBrush(c(BG));
    FillRect(hdc, &all, bg);
    let _ = DeleteObject(bg.into());
    let stripe = CreateSolidBrush(c(ACCENT));
    FillRect(hdc, &rect(0, 0, W, 5), stripe);
    let _ = DeleteObject(stripe.into());
    SetBkMode(hdc, TRANSPARENT);

    crate::ui::paint_header(
        hdc,
        rect(PAD, 20, W - PAD, 40),
        st.font_eyebrow,
        rgb(0xD2, 0xCB, 0xC4),
        "PC LOCK",
    );
    text(
        hdc,
        "Lock the PC",
        rect(PAD, 40, W - PAD, 70),
        st.font_title,
        c(INK),
        ONE_LINE,
    );

    paint_tiles(hdc, st);
    paint_stepper(hdc, st, Field::Lead, "Lock in");
    paint_stepper(hdc, st, Field::Locked, "Keep locked for");

    let top = row_top(Field::Strict);
    text(
        hdc,
        "Strict",
        rect(PAD, top, PAD + 60, top + ROW_H),
        st.font_body,
        c(INK),
        ONE_LINE,
    );
    text(
        hdc,
        "Can't exit the app or end the lock early",
        rect(PAD + 52, top, W - PAD - 52, top + ROW_H),
        st.font_small,
        c(DIM),
        DRAW_TEXT_FORMAT(ONE_LINE.0 | DT_END_ELLIPSIS.0),
    );
    let sw = switch_rect();
    let (fill, knob) = if st.choice.strict {
        (c(ACCENT), c(BG))
    } else {
        (c(BG), c(DIM))
    };
    let edge = if st.focus == Field::Strict {
        c(FOCUS)
    } else if st.choice.strict {
        c(ACCENT)
    } else {
        c(DIM)
    };
    let kx = if st.choice.strict {
        sw.right - 18
    } else {
        sw.left + 5
    };
    let shapes = [
        Shape::Rounded {
            rect: sw,
            radius: (sw.bottom - sw.top) / 2,
            fill: hex(fill),
            edge: Some(hex(edge)),
        },
        Shape::Circle {
            x: kx,
            y: sw.top + 5,
            diameter: 12,
            fill: hex(knob),
        },
    ];
    fluent::smooth(hdc, sw, hex(c(BG)), &shapes);

    let divider = CreateSolidBrush(rgb(0x3D, 0x39, 0x36));
    FillRect(
        hdc,
        &rect(PAD, top + ROW_H + 14, W - PAD, top + ROW_H + 15),
        divider,
    );
    let _ = DeleteObject(divider.into());
    let now = crate::os::lock::moment().wall;
    let (first, second) = summary(st.choice, now);
    let lines_top = top + ROW_H + 24;
    text(
        hdc,
        &first,
        rect(PAD, lines_top, W - PAD, lines_top + 22),
        st.font_body,
        c(INK),
        DRAW_TEXT_FORMAT(ONE_LINE.0 | DT_END_ELLIPSIS.0),
    );
    text(
        hdc,
        &second,
        rect(PAD, lines_top + 22, W - PAD, lines_top + 44),
        st.font_small,
        c(DIM),
        DRAW_TEXT_FORMAT(ONE_LINE.0 | DT_END_ELLIPSIS.0),
    );

    let cancel_fill = if st.pressed == Some(Target::Cancel) {
        c(EDGE)
    } else {
        c(RAISED)
    };
    fill_round(hdc, cancel_rect(), cancel_fill, cancel_fill, 10);
    text(hdc, "Cancel", cancel_rect(), st.font_body, c(INK), CENTRED);
    let set_fill = if st.pressed == Some(Target::Set) {
        rgb(0xC4, 0x46, 0x32)
    } else {
        c(ACCENT)
    };
    fill_round(hdc, set_rect(), set_fill, set_fill, 10);
    text(
        hdc,
        "Set lock",
        set_rect(),
        st.font_body,
        rgb(0xFF, 0xFF, 0xFF),
        CENTRED,
    );

    let _ = BitBlt(screen, 0, 0, W, height(), Some(hdc), 0, 0, SRCCOPY);
    SelectObject(hdc, old_bitmap);
    let _ = DeleteObject(bitmap.into());
    let _ = DeleteDC(hdc);
    let _ = EndPaint(hwnd, &ps);
}

unsafe fn finish(hwnd: HWND, answer: Option<Action>) {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if !ptr.is_null() {
        *(*ptr).answer = answer;
        *(*ptr).finished = true;
    }
    let _ = DestroyWindow(hwnd);
}

fn point(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

unsafe fn press(hwnd: HWND, st: &mut State, target: Target) {
    match target {
        Target::Less(f) => {
            st.focus = f;
            st.change(f, -1);
        }
        Target::More(f) => {
            st.focus = f;
            st.change(f, 1);
        }
        Target::Pick(f, minutes) => {
            st.focus = f;
            st.set(f, minutes);
        }
        Target::Strict => {
            st.focus = Field::Strict;
            st.choice.strict = !st.choice.strict;
        }
        Target::Cancel => return finish(hwnd, None),
        Target::Set => return finish(hwnd, Some(Action::Set(st.choice))),
        Target::Tile(index) => {
            let lock = st.saved[index].clone();
            return finish(hwnd, Some(Action::Saved(lock)));
        }
        Target::Add => st.naming = Some(Naming::new("", "", None)),
        Target::Emoji => {
            if !emoji_menu(hwnd, st) {
                return;
            }
        }
        Target::NameSave => st.commit_name(),
        Target::NameCancel => st.naming = None,
    }
    relayout(hwnd, st);
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;
    match msg {
        WM_PAINT => {
            paint(hwnd, st);
            sync_caret(hwnd, st);
            LRESULT(0)
        }
        WM_MEASUREITEM => {
            let item = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
            if item.CtlType != ODT_MENU {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            item.itemWidth = PICKER_CELL;
            item.itemHeight = PICKER_CELL;
            LRESULT(1)
        }
        WM_DRAWITEM => {
            let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
            if item.CtlType != ODT_MENU {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            draw_picker_item(st, item);
            LRESULT(1)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = point(lparam);
            st.pressed = target_at(st, x, y);
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (x, y) = point(lparam);
            let was = st.pressed.take();
            match was {
                Some(t) if target_at(st, x, y) == Some(t) => press(hwnd, st, t),
                _ => {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (x, y) = point(lparam);
            if let Some(Target::Tile(index)) = target_at(st, x, y) {
                if tile_menu(hwnd, st, index, x, y) {
                    relayout(hwnd, st);
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let Some(naming) = st.naming.as_mut() else {
                return LRESULT(0);
            };
            if !naming.type_unit(wparam.0 as u32) {
                return LRESULT(0);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let mut p = POINT {
                x: (lparam.0 & 0xFFFF) as u16 as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32,
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
            if let Some(field) = field_at(p.y) {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                st.focus = field;
                st.change(field, if delta > 0 { 1 } else { -1 });
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let step = if shift { 5 } else { 1 };
            if st.naming.is_some() {
                match key {
                    k if k == VK_RETURN.0 => st.commit_name(),
                    k if k == VK_ESCAPE.0 => st.naming = None,
                    _ => return LRESULT(0),
                }
                relayout(hwnd, st);
                let _ = InvalidateRect(Some(hwnd), None, false);
                return LRESULT(0);
            }
            match key {
                k if k == VK_ESCAPE.0 => {
                    finish(hwnd, None);
                    return LRESULT(0);
                }
                k if k == VK_RETURN.0 => {
                    let choice = st.choice;
                    finish(hwnd, Some(Action::Set(choice)));
                    return LRESULT(0);
                }
                k if k == VK_TAB.0 => {
                    let order = [Field::Lead, Field::Locked, Field::Strict];
                    let at = order.iter().position(|f| *f == st.focus).unwrap_or(0);
                    let next = if shift { at + order.len() - 1 } else { at + 1 };
                    st.focus = order[next % order.len()];
                }
                k if k == VK_UP.0 || k == VK_RIGHT.0 => st.change(st.focus, step),
                k if k == VK_DOWN.0 || k == VK_LEFT.0 => st.change(st.focus, -step),
                k if k == VK_SPACE.0 && st.focus == Field::Strict => {
                    st.choice.strict = !st.choice.strict
                }
                _ => return LRESULT(0),
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_REFRESH);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let mut st = Box::from_raw(ptr);
            *st.saved_out = std::mem::take(&mut st.saved);
            *st.finished = true;
            for font in [
                st.font_eyebrow,
                st.font_title,
                st.font_body,
                st.font_small,
                st.font_tile,
                st.font_picker,
            ] {
                let _ = DeleteObject(font.into());
            }
            if st.caret {
                let _ = DestroyCaret();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
