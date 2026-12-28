//! The panel that sets a one-off lock: when the PC locks, how long it stays
//! locked, and whether the lock is strict. Its "Every day" side adds a daily
//! lock to the schedule instead, or changes or deletes one: its name and
//! icon, the time it locks, the weekdays it locks on, how long it keeps the PC
//! locked and whether it is strict.
//!
//! Drawn like the other cards and run like [`crate::ui::confirm`]: [`ask`]
//! keeps a nested message loop until the panel is answered, so the caller must
//! ignore other lock commands until it returns.
//!
//! A daily lock's icon is picked in a searchable grid that opens over the panel
//! from the box beside its name. The name and the search are ordinary Windows
//! text boxes, so pasting, selecting and undoing work in them as everywhere.
//!
//! Keys: Tab moves between the two lengths and Strict, the arrow keys change a
//! length by one minute (five with Shift), Space switches Strict, Enter sets
//! the lock and Escape closes the panel. On the "Every day" side Tab also
//! reaches the icon, whose picker Space or Down opens, the name, and the time,
//! which the arrow keys, the mouse wheel and its buttons move by five minutes,
//! or an hour with Shift. In the picker, typing searches, the arrow keys move
//! between the icons, Enter takes one and Escape closes the picker alone.

use std::sync::Once;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::{EM_SETCUEBANNER, EM_SETLIMITTEXT, EM_SETSEL, WC_EDITW};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, SetFocus, VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::icons::{self, Icon};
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
        icon: String::new(),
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

/// The icon picker, open under the icon box.
struct Picker {
    /// The icons the search finds.
    found: Vec<&'static Icon>,
    /// The one among them that Enter takes.
    at: usize,
    /// The first row of the grid in view.
    top_row: usize,
}

impl Picker {
    /// The icons `typed` finds, at the one called `current` when it is there.
    fn new(typed: &str, current: &str) -> Self {
        let found = icons::search(typed);
        let at = found.iter().position(|i| i.name == current).unwrap_or(0);
        let mut picker = Picker {
            found,
            at,
            top_row: 0,
        };
        picker.reveal();
        picker
    }

    fn rows(&self) -> usize {
        self.found.len().div_ceil(GRID_COLUMNS)
    }

    /// Move by `by` icons, staying put rather than leaving the grid.
    fn step(&mut self, by: isize) {
        let to = self.at as isize + by;
        if (0..self.found.len() as isize).contains(&to) {
            self.at = to as usize;
            self.reveal();
        }
    }

    /// Scroll by `rows`, as far as the grid goes.
    fn scroll(&mut self, rows: isize) {
        let last = self.rows().saturating_sub(GRID_ROWS);
        self.top_row = self.top_row.saturating_add_signed(rows).min(last);
    }

    /// Scroll until the icon at `at` is in view.
    fn reveal(&mut self) {
        let row = self.at / GRID_COLUMNS;
        self.top_row = self.top_row.clamp((row + 1).saturating_sub(GRID_ROWS), row);
    }

    /// The icons in view, each with its place among those found and its square.
    fn in_view(&self) -> impl Iterator<Item = (usize, &'static Icon, RECT)> + '_ {
        let first = self.top_row * GRID_COLUMNS;
        self.found
            .iter()
            .enumerate()
            .skip(first)
            .take(GRID_COLUMNS * GRID_ROWS)
            .map(move |(i, icon)| (i, *icon, cell_rect(i - first)))
    }
}

/// The part of the panel the keyboard acts on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Lead,
    Locked,
    Strict,
    /// A daily lock's icon.
    Icon,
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
    /// The icon box beside a daily lock's name.
    Icon,
    /// The edge of a daily lock's name box, around the text box itself.
    Name,
    /// The icon in the picker with this place among those found.
    Cell(usize),
    /// "Remove icon" in the picker.
    RemoveIcon,
    /// The rest of the picker, where a click does nothing.
    PickerBack,
    /// Anywhere outside the open picker, where a click closes it.
    PickerAway,
    /// "Just once" when false, "Every day" when true.
    Side(bool),
    /// The weekday, Monday as 0, on the "Every day" side.
    Day(usize),
    Delete,
}

struct State {
    choice: Choice,
    focus: Field,
    pressed: Option<Target>,
    /// The "Every day" side is shown.
    every_day: bool,
    /// The daily lock that side shows. Its name is in
    /// `name_box` while the panel is open.
    daily: DailyLock,
    name_box: HWND,
    search_box: HWND,
    /// What the text boxes are filled with.
    box_brush: HBRUSH,
    picker: Option<Picker>,
    /// As many daily locks as allowed exist, so no other can be added.
    daily_full: bool,
    /// The weekday the keyboard is on while the weekdays have focus, Monday 0.
    day_cursor: usize,
    font_eyebrow: HFONT,
    font_title: HFONT,
    font_body: HFONT,
    font_small: HFONT,
    /// A lock came due while a text box's menu was open, so the panel closes
    /// once it has.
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
            Field::Strict | Field::Name | Field::Icon => return,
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
            Field::Strict | Field::Name | Field::Icon => 0,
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
        let typed = unsafe { text_of(self.name_box) };
        let typed = typed.trim();
        let name = match typed.is_empty() {
            true => format!("{} lock", format_time(self.daily.time)),
            false => typed.to_string(),
        };
        DailyLock {
            name,
            ..self.daily.clone()
        }
    }

    /// The fields Tab moves between.
    fn tab_order(&self) -> &'static [Field] {
        match self.every_day {
            true => &[
                Field::Icon,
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
/// The icon picker, a little above the panel.
const LIFTED: (u8, u8, u8) = (0x2C, 0x29, 0x27);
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

/// The box that shows a daily lock's icon and opens the picker, before its
/// name.
fn icon_rect() -> RECT {
    rect(PAD, NAME_TOP, PAD + 40, NAME_TOP + ROW_H)
}

/// The box a daily lock's name is typed into.
fn name_box_rect() -> RECT {
    rect(PAD + 48, NAME_TOP, W - PAD, NAME_TOP + ROW_H)
}

/// Icons across the picker's grid, and rows of them in view.
const GRID_COLUMNS: usize = 8;
const GRID_ROWS: usize = 5;
/// Side of an icon's square in the picker.
const CELL: i32 = 44;
const GRID_LEFT: i32 = PAD + 12;
const GRID_TOP: i32 = PICKER_TOP + 54;
const PICKER_TOP: i32 = NAME_TOP + ROW_H + 6;

fn picker_rect() -> RECT {
    rect(PAD, PICKER_TOP, W - PAD, remove_rect().bottom + 12)
}

fn search_rect() -> RECT {
    rect(
        PAD + 12,
        PICKER_TOP + 12,
        W - PAD - 12,
        PICKER_TOP + 12 + ROW_H,
    )
}

/// The square at `place` in the part of the grid in view.
fn cell_rect(place: usize) -> RECT {
    let left = GRID_LEFT + (place % GRID_COLUMNS) as i32 * CELL;
    let top = GRID_TOP + (place / GRID_COLUMNS) as i32 * CELL;
    rect(left, top, left + CELL, top + CELL)
}

fn remove_rect() -> RECT {
    let top = GRID_TOP + GRID_ROWS as i32 * CELL + 10;
    rect(W - PAD - 12 - 104, top, W - PAD - 12, top + 28)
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
    if let Some(picker) = &st.picker {
        let cell = picker.in_view().find(|(_, _, rc)| hit(*rc, x, y));
        return Some(match cell {
            Some((i, _, _)) => Target::Cell(i),
            None if !st.daily.icon.is_empty() && hit(remove_rect(), x, y) => Target::RemoveIcon,
            None if hit(picker_rect(), x, y) => Target::PickerBack,
            None => Target::PickerAway,
        });
    }
    if !EDITING.get() {
        for side in [false, true] {
            if hit(side_rect(side), x, y) {
                return Some(Target::Side(side));
            }
        }
    }
    if st.every_day {
        if hit(icon_rect(), x, y) {
            return Some(Target::Icon);
        }
        if hit(name_box_rect(), x, y) {
            return Some(Target::Name);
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
/// While a text box's right-click menu is open, the panel closes once the menu
/// has, in [`run`], since the menu's code still uses the box.
pub fn cancel() {
    let open = OPEN.get();
    if open.is_invalid() {
        return;
    }
    unsafe {
        let ptr = GetWindowLongPtrW(open, GWLP_USERDATA) as *mut State;
        if !ptr.is_null() && menu_open() {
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

/// Show the panel and wait for it to close, leaving its answer in `out`. The
/// window never outlives this call, since its state points into it.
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
            WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN,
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
        let font_body = make_font(15, FW_NORMAL.0 as i32);
        let inside = |rc: RECT, left: i32| rect(rc.left + left, rc.top, rc.right - 8, rc.bottom);
        let name_box = text_box(
            hwnd,
            inside(name_box_rect(), 10),
            font_body,
            "Name, e.g. Lunch",
        );
        let search_box = text_box(hwnd, inside(search_rect(), 34), font_body, "Search icons");
        let _ = SetWindowTextW(name_box, wide(&daily.name).as_pcwstr());
        SendMessageW(name_box, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let st = Box::new(State {
            choice: Choice {
                lead: start.lead.clamp(ONE_OFF_LEAD.0, ONE_OFF_LEAD.1),
                locked: start.locked.clamp(ONE_OFF_LOCKED.0, ONE_OFF_LOCKED.1),
                strict: start.strict,
            },
            focus: if every_day { Field::Name } else { Field::Lead },
            pressed: None,
            every_day,
            name_box,
            search_box,
            box_brush: CreateSolidBrush(c(SUNKEN)),
            picker: None,
            daily,
            daily_full: daily_count >= MAX_DAILY_LOCKS,
            day_cursor: 0,
            font_eyebrow: make_font(13, FW_SEMIBOLD.0 as i32),
            font_title: make_font(24, FW_SEMIBOLD.0 as i32),
            font_body,
            font_small: make_font(13, FW_NORMAL.0 as i32),
            cancel_pending: false,
            answer: out,
            finished: &mut finished,
        });
        let st = Box::into_raw(st);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, st as isize);
        SetTimer(Some(hwnd), TIMER_REFRESH, REFRESH_MS, None);
        let _ = SetForegroundWindow(hwnd);
        if !finished {
            sync_boxes(hwnd, &*st);
        }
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
            redirect_key(hwnd, name_box, search_box, &mut msg);
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if finished || !IsWindow(Some(hwnd)).as_bool() {
                break;
            }
            if (*st).cancel_pending {
                break;
            }
        }
        if IsWindow(Some(hwnd)).as_bool() {
            let _ = DestroyWindow(hwnd);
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

/// Draw `s` in `rc`. An empty one is skipped, since Windows reads the text even
/// when told it has no characters.
unsafe fn text(
    hdc: HDC,
    s: &str,
    mut rc: RECT,
    font: HFONT,
    color: COLORREF,
    flags: DRAW_TEXT_FORMAT,
) {
    if s.is_empty() {
        return;
    }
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
    let icon_fill = match st.pressed == Some(Target::Icon) {
        true => c(EDGE),
        false => c(RAISED),
    };
    let icon_edge = match st.focus == Field::Icon {
        true => c(FOCUS),
        false => icon_fill,
    };
    fill_round(hdc, icon_rect(), icon_fill, icon_edge, 8);
    match icons::glyph(&st.daily.icon) {
        "" => fluent::paint_glyph(hdc, icon_rect(), "\u{E710}", 14, c(DIM)),
        glyph => fluent::paint_glyph(hdc, icon_rect(), glyph, 22, c(INK)),
    }
    let edge = match st.focus == Field::Name {
        true => c(FOCUS),
        false => c(EDGE),
    };
    fill_round(hdc, name_box_rect(), c(SUNKEN), edge, 8);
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

/// The icon picker, over the panel below the icon box: a search box, the grid
/// of icons, then the name of the one Enter takes and "Remove icon".
unsafe fn paint_picker(hdc: HDC, st: &State, picker: &Picker) {
    fill_round(hdc, picker_rect(), c(LIFTED), c(EDGE), 12);
    let search = search_rect();
    fill_round_on(hdc, search, c(LIFTED), c(SUNKEN), c(FOCUS), 8);
    let lens = rect(search.left + 8, search.top, search.left + 28, search.bottom);
    fluent::paint_glyph(hdc, lens, "\u{E721}", 14, c(DIM));
    for (i, icon, cell) in picker.in_view() {
        let chosen = icon.name == st.daily.icon;
        let back = match (chosen, i == picker.at) {
            (true, _) => c(INK),
            (false, true) => c(EDGE),
            (false, false) => c(LIFTED),
        };
        let ring = if i == picker.at { c(FOCUS) } else { back };
        let inner = rect(cell.left + 2, cell.top + 2, cell.right - 2, cell.bottom - 2);
        fill_round_on(hdc, inner, c(LIFTED), back, ring, 8);
        let ink = if chosen { c(BG) } else { c(INK) };
        fluent::paint_glyph(hdc, cell, icon.glyph, 22, ink);
    }
    if picker.rows() > GRID_ROWS {
        let track = GRID_ROWS as i32 * CELL - 8;
        let rows = picker.rows() as i32;
        let top = GRID_TOP + 4 + track * picker.top_row as i32 / rows;
        let bar = rect(
            W - PAD - 14,
            top,
            W - PAD - 10,
            top + track * GRID_ROWS as i32 / rows,
        );
        fill_round_on(hdc, bar, c(LIFTED), c(FAINT), c(FAINT), 4);
    }
    let foot = remove_rect();
    let shown = picker.found.get(picker.at).map_or("", |i| i.name);
    let label = rect(GRID_LEFT + 4, foot.top, foot.left - 8, foot.bottom);
    text(
        hdc,
        &capitalised(shown),
        label,
        st.font_small,
        c(DIM),
        ONE_LINE,
    );
    if picker.found.is_empty() {
        let grid = rect(PAD, GRID_TOP, W - PAD, GRID_TOP + 2 * CELL);
        text(hdc, "No icon found", grid, st.font_body, c(DIM), CENTRED);
    }
    if !st.daily.icon.is_empty() {
        let fill = match st.pressed == Some(Target::RemoveIcon) {
            true => c(EDGE),
            false => c(RAISED),
        };
        fill_round_on(hdc, foot, c(LIFTED), fill, fill, 8);
        text(hdc, "Remove icon", foot, st.font_small, c(INK), CENTRED);
    }
}

/// `name` with a capital first letter.
fn capitalised(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// A text box on the panel, with no frame of its own since the panel draws it.
/// `hint` shows while it is empty.
unsafe fn text_box(hwnd: HWND, rc: RECT, font: HFONT, hint: &str) -> HWND {
    let edit = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        WC_EDITW,
        PCWSTR::null(),
        WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
        rc.left,
        rc.top + 6,
        rc.right - rc.left,
        20,
        Some(hwnd),
        None,
        None,
        None,
    )
    .unwrap_or_default();
    let send = |msg: u32, w: usize, l: isize| {
        SendMessageW(edit, msg, Some(WPARAM(w)), Some(LPARAM(l)));
    };
    send(WM_SETFONT, font.0 as usize, 0);
    send(EM_SETLIMITTEXT, DAILY_LOCK_NAME_MAX, 0);
    send(EM_SETCUEBANNER, 1, wide(hint).as_pcwstr().0 as isize);
    edit
}

unsafe fn text_of(edit: HWND) -> String {
    let mut units = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
    let n = GetWindowTextW(edit, &mut units) as usize;
    String::from_utf16_lossy(&units[..n])
}

/// Show the text boxes the panel's state calls for, and give the keyboard to
/// the one being typed in, or to the panel.
unsafe fn sync_boxes(hwnd: HWND, st: &State) {
    let shown = [
        (st.name_box, st.every_day),
        (st.search_box, st.picker.is_some()),
    ];
    for (edit, _) in shown.iter().filter(|(_, on)| *on) {
        let _ = ShowWindow(*edit, SW_SHOWNA);
    }
    let wanted = match st.focus {
        _ if st.picker.is_some() => st.search_box,
        Field::Name if st.every_day => st.name_box,
        _ => hwnd,
    };
    if GetFocus() != wanted {
        let _ = SetFocus(Some(wanted));
    }
    for (edit, _) in shown.iter().filter(|(_, on)| !*on) {
        let _ = ShowWindow(*edit, SW_HIDE);
    }
}

/// Bring the window in line with the panel's state after it changed.
unsafe fn refresh(hwnd: HWND, st: &State) {
    relayout(hwnd, st);
    sync_boxes(hwnd, st);
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn open_picker(st: &mut State) {
    st.focus = Field::Icon;
    let _ = SetWindowTextW(st.search_box, PCWSTR::null());
    st.picker = Some(Picker::new("", &st.daily.icon));
}

/// Take the icon at `index` among those found, close the picker and go on to
/// the name.
fn pick_icon(st: &mut State, index: usize) {
    let found = st.picker.as_ref().and_then(|p| p.found.get(index));
    if let Some(icon) = found {
        st.daily.icon = icon.name.to_string();
        st.picker = None;
        st.focus = Field::Name;
    }
}

/// Send the keys that work the panel or the icon grid to the panel, rather
/// than to the text box being typed in.
fn redirect_key(hwnd: HWND, name_box: HWND, search_box: HWND, msg: &mut MSG) {
    if msg.message != WM_KEYDOWN {
        return;
    }
    let key = VIRTUAL_KEY(msg.wParam.0 as u16);
    let panel = matches!(key, VK_TAB | VK_RETURN | VK_ESCAPE);
    let grid = matches!(key, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT);
    let ours = match msg.hwnd {
        h if h == name_box => panel,
        h if h == search_box => panel || grid,
        _ => false,
    };
    if ours {
        msg.hwnd = hwnd;
    }
}

/// A key pressed while the icon picker is open.
unsafe fn picker_key(st: &mut State, key: VIRTUAL_KEY) {
    let Some(picker) = st.picker.as_mut() else {
        return;
    };
    match key {
        VK_LEFT => picker.step(-1),
        VK_RIGHT => picker.step(1),
        VK_UP => picker.step(-(GRID_COLUMNS as isize)),
        VK_DOWN => picker.step(GRID_COLUMNS as isize),
        VK_RETURN => {
            let at = picker.at;
            pick_icon(st, at);
        }
        VK_ESCAPE => st.picker = None,
        VK_TAB => {
            st.picker = None;
            st.focus = Field::Name;
        }
        _ => {}
    }
}

/// Whether a menu is open on this thread, such as a text box's right-click
/// menu.
unsafe fn menu_open() -> bool {
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    GetGUIThreadInfo(GetCurrentThreadId(), &mut info).is_ok()
        && info.flags.0 & GUI_INMENUMODE.0 != 0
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

    if let Some(picker) = &st.picker {
        paint_picker(hdc, st, picker);
    }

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
        Target::Icon => open_picker(st),
        Target::Name => st.focus = Field::Name,
        Target::Cell(i) => pick_icon(st, i),
        Target::RemoveIcon => {
            st.daily.icon.clear();
            st.picker = None;
        }
        Target::PickerAway => st.picker = None,
        Target::PickerBack => {}
    }
    refresh(hwnd, st);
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
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut _);
            SetTextColor(hdc, c(INK));
            SetBkColor(hdc, c(SUNKEN));
            LRESULT(st.box_brush.0 as isize)
        }
        WM_SETFOCUS => {
            sync_boxes(hwnd, st);
            LRESULT(0)
        }
        WM_COMMAND => {
            let edit = HWND(lparam.0 as *mut _);
            match ((wparam.0 >> 16) & 0xFFFF) as u32 {
                EN_SETFOCUS if edit == st.name_box && st.focus != Field::Name => {
                    st.focus = Field::Name;
                    st.picker = None;
                    refresh(hwnd, st);
                }
                EN_CHANGE if edit == st.search_box && st.picker.is_some() => {
                    st.picker = Some(Picker::new(&text_of(edit), ""));
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let (x, y) = point(lparam);
            if let (Some(Target::Cell(i)), Some(p)) = (target_at(st, x, y), st.picker.as_mut()) {
                if p.at != i {
                    p.at = i;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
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
        WM_MOUSEWHEEL => {
            let mut p = POINT {
                x: (lparam.0 & 0xFFFF) as u16 as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32,
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
            let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
            if let Some(picker) = st.picker.as_mut() {
                picker.scroll(if delta > 0 { -2 } else { 2 });
                let _ = InvalidateRect(Some(hwnd), None, false);
            } else if let Some(field) = field_at(st, p.y) {
                let by = step(field, GetKeyState(VK_SHIFT.0 as i32) < 0);
                st.focus = field;
                st.change(field, if delta > 0 { by } else { -by });
                refresh(hwnd, st);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let key = wparam.0 as u16;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            let by = step(st.focus, shift);
            if st.picker.is_some() {
                picker_key(st, VIRTUAL_KEY(key));
                refresh(hwnd, st);
                return LRESULT(0);
            }
            match key {
                k if st.focus == Field::Icon && (k == VK_SPACE.0 || k == VK_DOWN.0) => {
                    open_picker(st)
                }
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
            refresh(hwnd, st);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_REFRESH);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let st = Box::from_raw(ptr);
            *st.finished = true;
            for font in [st.font_eyebrow, st.font_title, st.font_body, st.font_small] {
                let _ = DeleteObject(font.into());
            }
            let _ = DeleteObject(st.box_brush.into());
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
