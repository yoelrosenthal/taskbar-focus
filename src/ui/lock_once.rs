//! The panel that sets a one-off lock: when the PC locks, how long it stays
//! locked, and whether the lock is strict. Its "Every day" side adds a daily
//! lock to the schedule instead, or changes or deletes one: its name and
//! emoji, the time it locks, the weekdays it locks on, how long it keeps the PC
//! locked and whether it is strict.
//!
//! Drawn like the other cards and run like [`crate::ui::confirm`]: [`ask`]
//! keeps a nested message loop until the panel is answered, so the caller must
//! ignore other lock commands until it returns.
//!
//! A daily lock's emoji is picked from a short list by the box beside its
//! name, and an emoji typed in the name, such as from Windows' emoji panel,
//! goes there instead.
//!
//! Keys: Tab moves between the two lengths and Strict, the arrow keys change a
//! length by one minute (five with Shift), Space switches Strict, Enter sets
//! the lock and Escape closes the panel. On the "Every day" side Tab also
//! reaches the name, typed straight into its box, and the time, which the
//! arrow keys, the mouse wheel and its buttons move by five minutes, or an
//! hour with Shift.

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

use crate::config::{is_emoji_part, is_keycap_key, EMOJI_MAX};
use crate::lock::settings::{
    ClockTime, DailyLock, Days, DAILY_LOCKED, DAILY_LOCK_NAME_MAX, MAX_DAILY_LOCKS,
};
use crate::lock::{ONE_OFF_CUTOFF, ONE_OFF_LEAD, ONE_OFF_LOCKED};
use crate::os::localtime::{format_time, format_time_bare, format_when};
use crate::ui::fluent::{self, hex, Shape};
use crate::ui::wide;

const CLASS: &str = "TaskbarFocusLockOnce";
const W: i32 = 440;
const H: i32 = 424;
/// The panel's height on its "Every day" side.
const H_DAILY: i32 = 514;
const PAD: i32 = 24;
/// How often the times in the summary are brought up to date, in ms.
const REFRESH_MS: u32 = 5_000;
const TIMER_REFRESH: usize = 1;

/// The quick choices under each length, in minutes.
const PICKS: [i64; 5] = [1, 5, 15, 30, 60];

/// The quick choices under a daily lock's time, in minutes after midnight.
const TIME_PICKS: [i64; 4] = [12 * 60, 12 * 60 + 30, 15 * 60, 17 * 60];

/// How the weekdays are labelled on the "Every day" side, Monday first.
const DAY_LETTERS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

/// Which side the panel opens on.
pub enum Opening {
    /// "Just once", setting a one-off lock.
    Once,
    /// "Every day", adding a daily lock.
    NewDaily,
    /// Changing this daily lock, which can also be deleted from there.
    Edit(DailyLock),
}

/// A new daily lock as the panel first shows it: weekdays at half past
/// twelve, for half an hour.
fn new_daily() -> DailyLock {
    DailyLock {
        id: 0,
        name: String::new(),
        emoji: String::new(),
        time: ClockTime(12 * 60 + 30),
        days: Days(0x1F),
        locked_minutes: 30,
        strict: false,
    }
}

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
    /// "Add to schedule" or "Save changes", with the daily lock as the panel
    /// shows it. A new one has id 0.
    Daily(DailyLock),
    /// "Delete", on the daily lock with this id.
    DeleteDaily(u64),
}

/// A daily lock's name and emoji as they are typed.
struct Naming {
    text: String,
    emoji: String,
    /// The first half of a character typed in two halves, as an emoji is.
    high: Option<u16>,
    /// Whether the last character typed went into the emoji, so the next
    /// part of the same emoji joins it rather than replacing it.
    in_emoji: bool,
}

impl Naming {
    fn new(text: &str, emoji: &str) -> Self {
        Naming {
            text: text.to_string(),
            emoji: emoji.to_string(),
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
                if self.emoji.chars().count() < EMOJI_MAX {
                    self.emoji.push(ch);
                }
                self.in_emoji = true;
            }
            Some(ch) if !ch.is_control() && self.text.chars().count() < DAILY_LOCK_NAME_MAX => {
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
    /// A daily lock's name.
    Name,
    /// A daily lock's time.
    Time,
    /// A daily lock's weekdays: the arrow keys move between them and Space
    /// turns the one at `day_cursor` on or off.
    Days,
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
    /// The emoji box beside a daily lock's name.
    Emoji,
    /// "Just once" when false, "Every day" when true.
    Side(bool),
    /// The weekday, Monday as 0, on the "Every day" side.
    Day(usize),
    /// A daily lock's name box.
    NameBox,
    Delete,
}

struct State {
    choice: Choice,
    focus: Field,
    pressed: Option<Target>,
    /// The "Every day" side is shown.
    every_day: bool,
    /// The daily lock that side shows. Its name and emoji are in
    /// `daily_name` while the panel is open.
    daily: DailyLock,
    daily_name: Naming,
    /// As many daily locks as allowed exist, so no other can be added.
    daily_full: bool,
    /// The weekday the keyboard is on while the weekdays have focus, Monday 0.
    day_cursor: usize,
    font_eyebrow: HFONT,
    font_title: HFONT,
    font_body: HFONT,
    font_small: HFONT,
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
    finished: *mut bool,
}

impl State {
    fn change(&mut self, field: Field, by: i64) {
        let value = self.value(field);
        self.set(field, value + by);
    }

    /// Set a length, kept within its range, or the time of day, which wraps
    /// around midnight.
    fn set(&mut self, field: Field, minutes: i64) {
        let (value, (low, high)) = match field {
            Field::Lead => (&mut self.choice.lead, ONE_OFF_LEAD),
            Field::Locked if self.every_day => (&mut self.daily.locked_minutes, DAILY_LOCKED),
            Field::Locked => (&mut self.choice.locked, ONE_OFF_LOCKED),
            Field::Time => {
                self.daily.time = ClockTime(minutes.rem_euclid(24 * 60) as u16);
                return;
            }
            Field::Days => {
                self.day_cursor = minutes.rem_euclid(7) as usize;
                return;
            }
            Field::Strict | Field::Name => return,
        };
        *value = minutes.clamp(low, high);
    }

    fn value(&self, field: Field) -> i64 {
        match field {
            Field::Lead => self.choice.lead,
            Field::Locked if self.every_day => self.daily.locked_minutes,
            Field::Locked => self.choice.locked,
            Field::Time => i64::from(self.daily.time.0),
            Field::Days => self.day_cursor as i64,
            Field::Strict | Field::Name => 0,
        }
    }

    fn strict(&self) -> bool {
        match self.every_day {
            true => self.daily.strict,
            false => self.choice.strict,
        }
    }

    /// Turn the weekday at `day_cursor` on or off.
    fn switch_day(&mut self) {
        let on = self.daily.days.has(self.day_cursor);
        self.daily.days.set(self.day_cursor, !on);
    }

    fn switch_strict(&mut self) {
        match self.every_day {
            true => self.daily.strict = !self.daily.strict,
            false => self.choice.strict = !self.choice.strict,
        }
    }

    /// Whether the daily lock is being changed rather than added.
    fn editing(&self) -> bool {
        self.daily.id != 0
    }

    /// Whether "Add to schedule" or "Save changes" can be pressed.
    fn can_keep_daily(&self) -> bool {
        self.daily.days.any() && (self.editing() || !self.daily_full)
    }

    /// The daily lock as the panel shows it. One left unnamed is called after
    /// its time.
    fn daily_lock(&self) -> DailyLock {
        let typed = self.daily_name.text.trim();
        let name = match typed.is_empty() {
            true => format!("{} lock", format_time(self.daily.time)),
            false => typed.to_string(),
        };
        DailyLock {
            name,
            emoji: self.daily_name.emoji.clone(),
            ..self.daily.clone()
        }
    }

    /// The fields Tab moves between.
    fn tab_order(&self) -> &'static [Field] {
        match self.every_day {
            true => &[
                Field::Name,
                Field::Time,
                Field::Days,
                Field::Locked,
                Field::Strict,
            ],
            false => &[Field::Lead, Field::Locked, Field::Strict],
        }
    }

    /// The fields with a stepper and quick choices.
    fn steppers(&self) -> [Field; 2] {
        match self.every_day {
            true => [Field::Time, Field::Locked],
            false => [Field::Lead, Field::Locked],
        }
    }
}

/// How far one press moves `field`: five minutes for a time, an hour with
/// Shift; one minute for a length, five with Shift; always one weekday.
fn step(field: Field, shift: bool) -> i64 {
    match (field, shift) {
        (Field::Time, false) => 5,
        (Field::Time, true) => 60,
        (Field::Days, _) => 1,
        (_, false) => 1,
        (_, true) => 5,
    }
}

/// The quick choices under `field`, with their labels.
fn picks(field: Field) -> Vec<(i64, String)> {
    match field {
        Field::Time => TIME_PICKS
            .iter()
            .map(|&m| (m, format_time_bare(ClockTime(m as u16))))
            .collect(),
        _ => PICKS.iter().map(|&m| (m, m.to_string())).collect(),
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
    match (EVERY_DAY.get(), field) {
        (true, Field::Name) => NAME_TOP,
        (true, Field::Time) => 132,
        (true, Field::Locked) => 262,
        (true, _) => 346,
        (false, Field::Locked) => 172,
        (false, Field::Strict) => 256,
        (false, _) => 88,
    }
}

/// Top of the weekdays' row on the "Every day" side.
const DAYS_TOP: i32 = 214;
/// Top of a daily lock's name row.
const NAME_TOP: i32 = 84;
const DAY_W: i32 = 34;
const DAY_GAP: i32 = 4;

fn day_rect(weekday: usize) -> RECT {
    let first = W - PAD - 7 * DAY_W - 6 * DAY_GAP;
    let left = first + weekday as i32 * (DAY_W + DAY_GAP);
    rect(left, DAYS_TOP, left + DAY_W, DAYS_TOP + ROW_H)
}

/// The "Just once" and "Every day" halves of the switch beside the title.
fn side_rect(every_day: bool) -> RECT {
    let left = W - PAD - 2 * SIDE_W + i32::from(every_day) * SIDE_W;
    rect(left, 44, left + SIDE_W, 70)
}

const SIDE_W: i32 = 88;

thread_local! {
    /// The panel shows its "Every day" side.
    static EVERY_DAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The panel changes a daily lock, so it has a Delete button and no
    /// switch between its sides.
    static EDITING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The panel's height on its current side.
fn height() -> i32 {
    match EVERY_DAY.get() {
        true => H_DAILY,
        false => H,
    }
}

/// Grow or shrink the panel when it turns to its other side.
unsafe fn relayout(hwnd: HWND, st: &State) {
    if st.every_day == EVERY_DAY.get() {
        return;
    }
    EVERY_DAY.set(st.every_day);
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

/// The box that picks a daily lock's emoji, before its name.
fn emoji_rect() -> RECT {
    rect(PAD, NAME_TOP, PAD + 40, NAME_TOP + ROW_H)
}

/// The box a daily lock's name is typed into.
fn name_box_rect() -> RECT {
    rect(PAD + 48, NAME_TOP, W - PAD, NAME_TOP + ROW_H)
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

fn pick_rect(field: Field, index: usize, count: usize) -> RECT {
    let gap = 6;
    let count = count as i32;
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
    let left = if EDITING.get() { PAD + 104 } else { PAD };
    rect(left, height() - 58, W / 2 - 5, height() - 22)
}

fn delete_rect() -> RECT {
    rect(PAD, height() - 58, PAD + 96, height() - 22)
}

fn set_rect() -> RECT {
    rect(W / 2 + 5, height() - 58, W - PAD, height() - 22)
}

fn hit(rc: RECT, x: i32, y: i32) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

fn target_at(st: &State, x: i32, y: i32) -> Option<Target> {
    if !EDITING.get() {
        for side in [false, true] {
            if hit(side_rect(side), x, y) {
                return Some(Target::Side(side));
            }
        }
    }
    if st.every_day {
        if hit(emoji_rect(), x, y) {
            return Some(Target::Emoji);
        }
        if hit(name_box_rect(), x, y) {
            return Some(Target::NameBox);
        }
        if let Some(day) = (0..7).find(|&d| hit(day_rect(d), x, y)) {
            return Some(Target::Day(day));
        }
        if EDITING.get() && hit(delete_rect(), x, y) {
            return Some(Target::Delete);
        }
    }
    for field in st.steppers() {
        if hit(less_rect(field), x, y) {
            return Some(Target::Less(field));
        }
        if hit(more_rect(field), x, y) {
            return Some(Target::More(field));
        }
        let choices = picks(field);
        for (i, (minutes, _)) in choices.iter().enumerate() {
            if hit(pick_rect(field, i, choices.len()), x, y) {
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
fn field_at(st: &State, y: i32) -> Option<Field> {
    st.steppers()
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

/// Ask for a one-off lock, starting from `start`, or for a daily lock, as
/// `opening` says. `daily_count` is how many
/// daily locks there are. The outcome's action is `None` when the panel was
/// closed without setting or changing one.
pub fn ask(owner: HWND, start: Choice, opening: Opening, daily_count: usize) -> Option<Action> {
    register();
    let mut out = None;
    unsafe {
        run(owner, start, opening, daily_count, &mut out);
    }
    out
}

/// Show the panel and wait for it to close, leaving its answer in `out`.
unsafe fn run(
    owner: HWND,
    start: Choice,
    opening: Opening,
    daily_count: usize,
    out: &mut Option<Action>,
) -> Option<()> {
    {
        let instance = GetModuleHandleW(None).ok()?;
        let work = crate::ui::alert::monitor_work(owner);
        let x = work.left + ((work.right - work.left) - W) / 2;
        let (every_day, daily) = match opening {
            Opening::Once => (false, new_daily()),
            Opening::NewDaily => (true, new_daily()),
            Opening::Edit(lock) => (true, lock),
        };
        EVERY_DAY.set(every_day);
        EDITING.set(daily.id != 0);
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
            focus: if every_day { Field::Name } else { Field::Lead },
            pressed: None,
            every_day,
            daily_name: Naming::new(&daily.name, &daily.emoji),
            daily,
            daily_full: daily_count >= MAX_DAILY_LOCKS,
            day_cursor: 0,
            font_eyebrow: make_font(13, FW_SEMIBOLD.0 as i32),
            font_title: make_font(24, FW_SEMIBOLD.0 as i32),
            font_body: make_font(15, FW_NORMAL.0 as i32),
            font_small: make_font(13, FW_NORMAL.0 as i32),
            font_picker: make_font(PICKER_EMOJI, FW_NORMAL.0 as i32),
            caret: false,
            in_menu: false,
            cancel_pending: false,
            answer: out,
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

/// The two lines under a daily lock's choices: when it locks and unlocks, and
/// until when on the day it can be skipped, or why it can't be kept.
fn daily_summary(st: &State) -> (String, String) {
    let d = &st.daily;
    let until = ClockTime(((d.time.0 as i64 + d.locked_minutes) % (24 * 60)) as u16);
    let first = format!(
        "Locks at {} {} for {} min, until {}.",
        format_time(d.time),
        days_in_words(d.days),
        d.locked_minutes,
        format_time(until)
    );
    let cutoff = ClockTime(((d.time.0 as i64 + 24 * 60 - 5) % (24 * 60)) as u16);
    let day = match d.time.0 < 5 {
        true => "the day before",
        false => "on the day",
    };
    let second = match () {
        _ if !d.days.any() => "Pick at least one day.".to_string(),
        _ if !st.editing() && st.daily_full => {
            format!("The schedule is full: {MAX_DAILY_LOCKS} daily locks at most.")
        }
        _ if d.strict => format!(
            "Can be skipped until {} {day}. Strict: can't exit.",
            format_time(cutoff)
        ),
        _ => format!("Can be skipped until {} {day}.", format_time(cutoff)),
    };
    (first, second)
}

/// The weekdays of a daily lock as a sentence says them: "every day",
/// "on weekdays", "at weekends" or "on Mon, Wed".
pub fn days_in_words(days: Days) -> String {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    match days.0 & 0x7F {
        0x7F => "every day".into(),
        0x1F => "on weekdays".into(),
        0x60 => "at weekends".into(),
        _ => {
            let on: Vec<&str> = (0..7).filter(|&d| days.has(d)).map(|d| NAMES[d]).collect();
            format!("on {}", on.join(", "))
        }
    }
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
        Field::Time => (i64::MIN, i64::MAX),
        _ if st.every_day => DAILY_LOCKED,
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
    let shown = match field {
        Field::Time => format_time(st.daily.time),
        _ => format!("{value} min"),
    };
    text(hdc, &shown, v, st.font_body, c(INK), CENTRED);
    let choices = picks(field);
    for (i, (minutes, label)) in choices.iter().enumerate() {
        let rc = pick_rect(field, i, choices.len());
        let chosen = value == *minutes;
        let (fill, ink) = if chosen {
            (c(INK), c(BG))
        } else {
            (c(RAISED), c(DIM))
        };
        fill_round(hdc, rc, fill, fill, 6);
        text(hdc, label, rc, st.font_small, ink, CENTRED);
    }
}

/// The switch beside the title between "Just once" and "Every day".
unsafe fn paint_sides(hdc: HDC, st: &State) {
    let whole = rect(side_rect(false).left, 44, side_rect(true).right, 70);
    fill_round(hdc, whole, c(SUNKEN), c(EDGE), 8);
    for (every_day, label) in [(false, "Just once"), (true, "Every day")] {
        let rc = side_rect(every_day);
        let ink = match st.every_day == every_day {
            true => {
                let inner = rect(rc.left + 2, rc.top + 2, rc.right - 2, rc.bottom - 2);
                fill_round_on(hdc, inner, c(SUNKEN), c(RAISED), c(RAISED), 6);
                c(INK)
            }
            false => c(DIM),
        };
        text(hdc, label, rc, st.font_small, ink, CENTRED);
    }
}

/// The name, time and weekdays of the "Every day" side.
unsafe fn paint_daily(hdc: HDC, st: &State) {
    let naming = &st.daily_name;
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
    let focused = st.focus == Field::Name;
    let edge = if focused { c(FOCUS) } else { c(EDGE) };
    fill_round(hdc, field, c(SUNKEN), edge, 8);
    let inner = rect(field.left + 10, field.top, field.right - 8, field.bottom);
    let caret = if focused { "|" } else { "" };
    match naming.text.is_empty() {
        true => {
            text(hdc, caret, inner, st.font_body, c(INK), ONE_LINE);
            let hint = rect(inner.left + 6, inner.top, inner.right, inner.bottom);
            let flags = DRAW_TEXT_FORMAT(ONE_LINE.0 | DT_END_ELLIPSIS.0);
            text(hdc, "Name, e.g. Lunch", hint, st.font_body, c(FAINT), flags);
        }
        false => {
            let typed = format!("{}{caret}", naming.text);
            let flags = DRAW_TEXT_FORMAT(ONE_LINE.0 | DT_PATH_ELLIPSIS.0);
            text(hdc, &typed, inner, st.font_body, c(INK), flags);
        }
    }
    paint_stepper(hdc, st, Field::Time, "Lock at");
    text(
        hdc,
        "On",
        rect(PAD, DAYS_TOP, day_rect(0).left - 8, DAYS_TOP + ROW_H),
        st.font_body,
        c(INK),
        ONE_LINE,
    );
    for (day, letters) in DAY_LETTERS.iter().enumerate() {
        let rc = day_rect(day);
        let (fill, edge, ink) = match st.daily.days.has(day) {
            true => (c(INK), c(INK), c(BG)),
            false => (c(BG), c(EDGE), c(DIM)),
        };
        let edge = match st.focus == Field::Days && st.day_cursor == day {
            true => c(FOCUS),
            false => edge,
        };
        fill_round(hdc, rc, fill, edge, 8);
        text(hdc, letters, rc, st.font_small, ink, CENTRED);
    }
}

/// The emoji offered for a daily lock, for rest, meals, movement and sleep.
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
    let naming = &mut st.daily_name;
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
    match st.every_day && st.focus == Field::Name {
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
    let title = match EDITING.get() {
        true => "Change daily lock",
        false => "Lock the PC",
    };
    text(
        hdc,
        title,
        rect(PAD, 36, W - PAD, 74),
        st.font_title,
        c(INK),
        ONE_LINE,
    );
    if !EDITING.get() {
        paint_sides(hdc, st);
    }

    match st.every_day {
        true => paint_daily(hdc, st),
        false => paint_stepper(hdc, st, Field::Lead, "Lock in"),
    }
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
    let strict = st.strict();
    let (fill, knob) = if strict {
        (c(ACCENT), c(BG))
    } else {
        (c(BG), c(DIM))
    };
    let edge = if st.focus == Field::Strict {
        c(FOCUS)
    } else if strict {
        c(ACCENT)
    } else {
        c(DIM)
    };
    let kx = if strict { sw.right - 18 } else { sw.left + 5 };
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
    let (first, second) = match st.every_day {
        true => daily_summary(st),
        false => summary(st.choice, now),
    };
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
    if EDITING.get() {
        let delete_fill = match st.pressed == Some(Target::Delete) {
            true => c(EDGE),
            false => c(BG),
        };
        fill_round(hdc, delete_rect(), delete_fill, c(EDGE), 10);
        text(
            hdc,
            "Delete",
            delete_rect(),
            st.font_body,
            c(ACCENT),
            CENTRED,
        );
    }
    let enabled = !st.every_day || st.can_keep_daily();
    let set_fill = match (enabled, st.pressed == Some(Target::Set)) {
        (false, _) => c(RAISED),
        (true, true) => rgb(0xC4, 0x46, 0x32),
        (true, false) => c(ACCENT),
    };
    fill_round(hdc, set_rect(), set_fill, set_fill, 10);
    let set_label = match (st.every_day, EDITING.get()) {
        (false, _) => "Set lock",
        (true, false) => "Add to schedule",
        (true, true) => "Save changes",
    };
    let set_ink = if enabled {
        rgb(0xFF, 0xFF, 0xFF)
    } else {
        c(FAINT)
    };
    text(hdc, set_label, set_rect(), st.font_body, set_ink, CENTRED);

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

/// The answer Enter or the main button gives, if it can be given now.
fn main_answer(st: &State) -> Option<Action> {
    match st.every_day {
        false => Some(Action::Set(st.choice)),
        true if st.can_keep_daily() => Some(Action::Daily(st.daily_lock())),
        true => None,
    }
}

unsafe fn press(hwnd: HWND, st: &mut State, target: Target) {
    let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
    match target {
        Target::Less(f) => {
            st.focus = f;
            st.change(f, -step(f, shift));
        }
        Target::More(f) => {
            st.focus = f;
            st.change(f, step(f, shift));
        }
        Target::Pick(f, minutes) => {
            st.focus = f;
            st.set(f, minutes);
        }
        Target::Strict => {
            st.focus = Field::Strict;
            st.switch_strict();
        }
        Target::Cancel => return finish(hwnd, None),
        Target::Set => {
            if let Some(answer) = main_answer(st) {
                return finish(hwnd, Some(answer));
            }
        }
        Target::Delete => return finish(hwnd, Some(Action::DeleteDaily(st.daily.id))),
        Target::Side(every_day) => {
            st.every_day = every_day;
            st.focus = if every_day { Field::Name } else { Field::Lead };
        }
        Target::Day(day) => {
            st.focus = Field::Days;
            st.day_cursor = day;
            st.switch_day();
        }
        Target::NameBox => st.focus = Field::Name,
        Target::Emoji => {
            if !emoji_menu(hwnd, st) {
                return;
            }
        }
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
        WM_CHAR => {
            if !st.every_day || st.focus != Field::Name {
                return LRESULT(0);
            }
            if !st.daily_name.type_unit(wparam.0 as u32) {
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
            if let Some(field) = field_at(st, p.y) {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                let by = step(field, GetKeyState(VK_SHIFT.0 as i32) < 0);
                st.focus = field;
                st.change(field, if delta > 0 { by } else { -by });
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let by = step(st.focus, shift);
            match key {
                k if k == VK_ESCAPE.0 => {
                    finish(hwnd, None);
                    return LRESULT(0);
                }
                k if k == VK_RETURN.0 => {
                    if let Some(answer) = main_answer(st) {
                        finish(hwnd, Some(answer));
                    }
                    return LRESULT(0);
                }
                k if k == VK_TAB.0 => {
                    let order = st.tab_order();
                    let at = order.iter().position(|f| *f == st.focus).unwrap_or(0);
                    let next = if shift { at + order.len() - 1 } else { at + 1 };
                    st.focus = order[next % order.len()];
                }
                k if k == VK_UP.0 || k == VK_RIGHT.0 => st.change(st.focus, by),
                k if k == VK_DOWN.0 || k == VK_LEFT.0 => st.change(st.focus, -by),
                k if k == VK_SPACE.0 && st.focus == Field::Strict => st.switch_strict(),
                k if k == VK_SPACE.0 && st.focus == Field::Days => st.switch_day(),
                _ => return LRESULT(0),
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_REFRESH);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let st = Box::from_raw(ptr);
            *st.finished = true;
            for font in [
                st.font_eyebrow,
                st.font_title,
                st.font_body,
                st.font_small,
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
