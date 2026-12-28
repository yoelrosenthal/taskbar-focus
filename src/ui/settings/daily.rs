//! The editor of a daily lock, a card on the PC lock page. "+ Add daily lock"
//! opens it in place of itself, and "Edit" in place of the lock's own row.
//!
//! Its own button keeps the lock at once, like a change made in the lock
//! panel. The window's Save keeps it too, before everything else on the pages.
//!
//! Enter in one of its boxes keeps the lock. In the icon search, the arrow keys
//! move within the grid, Enter takes an icon and Escape closes the grid.

use super::*;
use crate::lock::settings::{Days, DAILY_LOCKED, DAILY_LOCK_NAME_MAX};
use crate::ui::lock_once::{name_after, new_daily};
use crate::ui::paste;

const ID_NAME: usize = 480;
pub(super) const ID_ICON: usize = 481;
const ID_ICON_SEARCH: usize = 482;
const ID_GRID: usize = 483;
const ID_NO_ICON: usize = 484;
const ID_LENGTH: usize = 485;
const ID_STRICT: usize = 486;
pub(super) const ID_KEEP: usize = 487;
const ID_DISCARD: usize = 488;
/// The first of seven weekday buttons.
const ID_DAY: usize = 490;
/// The heading and the captions "Lock at" and "On", which have no one control
/// of their own.
const ID_HEADING: usize = 497;
const ID_AT: usize = 498;
const ID_ON: usize = 499;

/// Left edge of the controls beside the captions.
const CONTROL_X: i32 = 200;
const DAY_W: i32 = 42;
const ROW_GAP: i32 = 10;

/// The daily lock being added or changed.
pub(super) struct Editor {
    /// The lock as it was when the editor opened, with the icon chosen since.
    /// Everything else is read from the controls. A new lock has id 0.
    lock: DailyLock,
    /// The lock as it was when the editor opened.
    original: DailyLock,
    /// The place of the lock among the daily locks, or `None` for a new one.
    pub slot: Option<usize>,
    /// The icon grid is open.
    picking: bool,
    /// The footer button to press once the lock is kept, if it was pressed
    /// while the editor was open.
    then_press: Option<usize>,
}

impl Editor {
    /// What the icon button shows: the icon, or a plus while there is none.
    pub fn glyph(&self) -> &'static str {
        match crate::icons::glyph(&self.lock.icon) {
            "" => "\u{E710}",
            glyph => glyph,
        }
    }
}

/// Whether the control `id` is part of the editor.
pub(super) fn owns(id: usize) -> bool {
    (ID_NAME..=ID_ON).contains(&id)
}

/// The two letters on the weekday button `id`, if it is one.
pub(super) fn day_letters(id: usize) -> Option<&'static str> {
    let day = id.checked_sub(ID_DAY).filter(|day| *day < 7)?;
    Some(&DAY_NAMES[day][..2])
}

unsafe fn item(pane: HWND, id: usize) -> HWND {
    GetDlgItem(Some(pane), id as i32).unwrap_or_default()
}

unsafe fn set_text(pane: HWND, id: usize, text: &str) {
    let _ = SetWindowTextW(item(pane, id), wide(text).as_pcwstr());
}

/// Create the editor's controls, hidden, in the order Tab reaches them.
pub(super) unsafe fn build(r: &mut Rows, accent: u32) {
    let boxed = |id: usize, cue: &str| {
        let e = r.edit(id, "", FIELD_W);
        let cue = wide(cue);
        SendMessageW(
            e,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(cue.as_pcwstr().0 as isize)),
        );
        SendMessageW(e, EM_LIMITTEXT, Some(WPARAM(DAILY_LOCK_NAME_MAX)), None);
        paste::accept_lines(e);
    };

    let heading = r.caption("", ID_HEADING);
    let bold = WPARAM(r.bold.0 as usize);
    SendMessageW(heading, WM_SETFONT, Some(bold), None);
    let icon = r.button(ID_ICON, "Icon", 40);
    tip(r.tooltip, icon, "Choose an icon for this lock.");
    r.caption("Name", ID_NAME);
    boxed(ID_NAME, "e.g. Lunch");
    boxed(ID_ICON_SEARCH, "Search icons");
    r.button(ID_NO_ICON, "No icon", 100);
    icon_grid::create(r.pane, ID_GRID, r.font, accent);
    r.caption("Lock at", ID_AT);
    r.clock(EDITOR_CLOCK, new_daily().time);
    r.caption("On", ID_ON);
    for (day, name) in DAY_NAMES.iter().enumerate() {
        r.switch(ID_DAY + day, name, false, DAY_W);
    }
    r.caption("Keep locked for (minutes)", ID_LENGTH);
    let length = r.edit(ID_LENGTH, "", CLOCK_W);
    let (low, high) = DAILY_LOCKED;
    tip(r.tooltip, length, &format!("From {low} to {high}."));
    r.caption("Strict", ID_STRICT);
    r.description("Can't exit the app or end the lock early.", ID_STRICT);
    r.switch(ID_STRICT, "Strict", false, SWITCH_CTL_W);
    r.button(ID_DISCARD, "Cancel", 100);
    r.button(ID_KEEP, "", 140);
    r.push(Row {
        kind: Kind::DailyEditor,
        hwnd: heading,
        label: "daily lock",
        description: "name icon time days strict",
        ..Row::default()
    });
}

/// Every control of the editor.
unsafe fn controls(pane: HWND) -> Vec<HWND> {
    let own = [0, CAPTION_ID, DESC_ID]
        .into_iter()
        .flat_map(|kind| (ID_NAME..=ID_ON).map(move |id| kind + id))
        .map(|id| item(pane, id));
    own.chain(clock_controls(pane, EDITOR_CLOCK).all())
        .filter(|h| !h.is_invalid())
        .collect()
}

pub(super) unsafe fn hide(pane: HWND) {
    for h in controls(pane) {
        let _ = ShowWindow(h, SW_HIDE);
    }
}

/// Position the editor at `y`, like [`super::place`].
pub(super) unsafe fn place(
    pane: HWND,
    editor: &Editor,
    y: i32,
    fields: &mut Vec<Field>,
) -> (i32, Option<RECT>) {
    let left = CARD_X;
    let right = ITEM_W - 16;
    let caption = |id: usize, row: i32| {
        let top = row + (FIELD_H - EDIT_H) / 2;
        let width = CONTROL_X - left - 8;
        show_at(item(pane, id + CAPTION_ID), left, top, width, EDIT_H)
    };
    let mut row = y + CARD_Y;
    let heading = item(pane, ID_HEADING + CAPTION_ID);
    show_at(heading, left, row, right - left, EDIT_H);
    row += EDIT_H + ROW_GAP;

    caption(ID_NAME, row);
    show_at(item(pane, ID_ICON), CONTROL_X, row, 40, FIELD_H);
    let name_x = CONTROL_X + 48;
    let name = item(pane, ID_NAME);
    place_box(fields, name, false, name_x, row, right - name_x);
    row += FIELD_H + ROW_GAP;

    let [search, none, grid] = [ID_ICON_SEARCH, ID_NO_ICON, ID_GRID].map(|id| item(pane, id));
    if editor.picking {
        place_box(fields, search, false, left, row, right - left - 108);
        show_at(none, right - 100, row, 100, FIELD_H);
        row += FIELD_H + 6;
        show_at(grid, left, row, icon_grid::WIDTH, icon_grid::HEIGHT);
        row += icon_grid::HEIGHT + ROW_GAP;
    } else {
        for h in [search, none, grid] {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }

    caption(ID_AT, row);
    let clock = clock_controls(pane, EDITOR_CLOCK);
    place_clock(&clock, CONTROL_X, row, fields);
    row += FIELD_H + ROW_GAP;

    caption(ID_ON, row);
    for day in 0..7 {
        let x = CONTROL_X + day as i32 * (DAY_W + 4);
        show_at(item(pane, ID_DAY + day), x, row, DAY_W, FIELD_H);
    }
    row += FIELD_H + ROW_GAP;

    caption(ID_LENGTH, row);
    let length = item(pane, ID_LENGTH);
    place_box(fields, length, false, CONTROL_X, row, CLOCK_W);
    row += FIELD_H + ROW_GAP;

    caption(ID_STRICT, row);
    let switch_x = right - SWITCH_CTL_W;
    let desc = item(pane, ID_STRICT + DESC_ID);
    show_at(desc, CONTROL_X, row + 8, switch_x - CONTROL_X - 8, 16);
    show_at(item(pane, ID_STRICT), switch_x, row, SWITCH_CTL_W, FIELD_H);
    row += FIELD_H + ROW_GAP + 4;

    let keep_x = right - 140;
    show_at(item(pane, ID_KEEP), keep_x, row, 140, FIELD_H);
    show_at(item(pane, ID_DISCARD), keep_x - 108, row, 100, FIELD_H);
    let bottom = row + FIELD_H + CARD_Y;
    (bottom + GAP, Some(rect(0, y, right + 16, bottom)))
}

/// Open the editor on the daily lock in `slot`, or on a new one.
unsafe fn open(hwnd: HWND, st: &mut State, slot: Option<usize>) {
    let app = &*st.app;
    let lock = match slot {
        Some(slot) => match app.config().lock.daily.get(slot) {
            Some(lock) => lock.clone(),
            None => return,
        },
        None => new_daily(),
    };
    let pane = st.pane;
    let (heading, keep) = match slot {
        Some(_) => ("Change daily lock", "Save changes"),
        None => ("New daily lock", "Add to schedule"),
    };
    set_text(pane, ID_HEADING + CAPTION_ID, heading);
    set_text(pane, ID_KEEP, keep);
    set_text(pane, ID_NAME, &lock.name);
    set_text(pane, ID_LENGTH, &lock.locked_minutes.to_string());
    show_clock(pane, EDITOR_CLOCK, lock.time);
    for day in 0..7 {
        set_checked(pane, ID_DAY + day, lock.days.has(day));
    }
    set_checked(pane, ID_STRICT, lock.strict);
    st.editor = Some(Editor {
        original: lock.clone(),
        lock,
        slot,
        picking: false,
        then_press: None,
    });
    relayout_in_place(hwnd, st);
    reveal(st);
    focus(pane, ID_NAME);
}

/// Close the editor, dropping what is in it.
unsafe fn close(hwnd: HWND, st: &mut State) {
    let Some(editor) = st.editor.take() else {
        return;
    };
    let inside = controls(st.pane).contains(&GetFocus());
    relayout_in_place(hwnd, st);
    if inside {
        let back = editor
            .slot
            .map_or(ID_DAILY_ADD, |slot| ID_DAILY_EDIT + slot);
        focus(st.pane, back);
    }
}

/// Give the keyboard to the control `id`, with the text of a box selected.
unsafe fn focus(pane: HWND, id: usize) {
    let h = item(pane, id);
    if IsWindowVisible(h).as_bool() && IsWindowEnabled(h).as_bool() {
        let _ = SetFocus(Some(h));
        if id == ID_NAME || id == ID_ICON_SEARCH {
            SendMessageW(h, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }
}

/// Scroll the pane until the whole editor is in view.
unsafe fn reveal(st: &mut State) {
    let heading = item(st.pane, ID_HEADING + CAPTION_ID);
    let Some(card) = st.cards.iter().find(|c| c.control == heading) else {
        return;
    };
    let highest = card.rect.top - GAP;
    let lowest = card.rect.bottom + GAP - PANE_H;
    let target = st.scroll.max(lowest).min(highest);
    scroll_to(st, target);
}

/// Open or close the icon grid.
unsafe fn show_grid(hwnd: HWND, st: &mut State, on: bool) {
    let Some(editor) = st.editor.as_mut() else {
        return;
    };
    editor.picking = on;
    let icon = editor.lock.icon.clone();
    if on {
        set_text(st.pane, ID_ICON_SEARCH, "");
        icon_grid::find(item(st.pane, ID_GRID), "", &icon);
    }
    relayout_in_place(hwnd, st);
    reveal(st);
    focus(st.pane, if on { ID_ICON_SEARCH } else { ID_NAME });
}

unsafe fn set_icon(hwnd: HWND, st: &mut State, name: &str) {
    if let Some(editor) = st.editor.as_mut() {
        editor.lock.icon = name.to_string();
    }
    show_grid(hwnd, st, false);
}

unsafe fn take_icon(hwnd: HWND, st: &mut State) {
    if let Some(icon) = icon_grid::chosen(item(st.pane, ID_GRID)) {
        set_icon(hwnd, st, icon.name);
    }
}

/// The daily lock as the editor shows it, or what is wrong with it. One left
/// unnamed is called after its time.
unsafe fn read(st: &State, editor: &Editor) -> Result<DailyLock, String> {
    let pane = st.pane;
    let app = &*st.app;
    if editor.slot.is_none() && app.config().lock.daily.len() >= MAX_DAILY_LOCKS {
        return Err(format!(
            "The schedule is full: {MAX_DAILY_LOCKS} daily locks at most."
        ));
    }
    let time = read_clock(pane, EDITOR_CLOCK).map_err(|hours| {
        format!("The daily lock needs an hour from {hours} and minutes from 0 to 59.")
    })?;
    let mut days = Days(0);
    for day in 0..7 {
        days.set(day, checked(pane, ID_DAY + day));
    }
    if !days.any() {
        return Err("Pick at least one day for the daily lock.".into());
    }
    let (low, high) = DAILY_LOCKED;
    let locked_minutes = text_of(pane, ID_LENGTH)
        .trim()
        .parse()
        .ok()
        .filter(|m| (low..=high).contains(m))
        .ok_or_else(|| {
            format!("\"Keep locked for (minutes)\" needs a whole number from {low} to {high}.")
        })?;
    let typed = text_of(pane, ID_NAME);
    let name = match typed.trim() {
        "" => name_after(time),
        typed => typed.to_string(),
    };
    Ok(DailyLock {
        name,
        time,
        days,
        locked_minutes,
        strict: checked(pane, ID_STRICT),
        ..editor.lock.clone()
    })
}

/// Ask the app to keep the lock, and then press the footer button `then_press`.
/// Says what is wrong instead when the lock can't be kept.
pub(super) unsafe fn keep(hwnd: HWND, st: &mut State, then_press: Option<usize>) {
    let Some(editor) = st.editor.as_ref() else {
        return;
    };
    if let Err(problem) = read(st, editor) {
        warn(hwnd, &format!("{problem}\n\nNothing has been saved."));
        return;
    }
    if let Some(editor) = st.editor.as_mut() {
        editor.then_press = then_press;
    }
    (*st.app).post_command(app::ID_DAILY_KEEP);
}

/// The daily lock in the editor of the settings window `hwnd`, if it is open
/// and can be kept.
pub fn edited_daily_lock(hwnd: HWND) -> Option<DailyLock> {
    unsafe {
        let st = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State).as_ref()?;
        read(st, st.editor.as_ref()?).ok()
    }
}

/// Close the editor of the settings window `hwnd`, whose lock has been kept,
/// and press the footer button that was waiting for it.
pub fn daily_lock_kept(hwnd: HWND) {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        let Some(st) = ptr.as_mut() else {
            return;
        };
        let then_press = st.editor.as_ref().and_then(|e| e.then_press);
        close(hwnd, st);
        if let Some(id) = then_press {
            let _ = PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(id), LPARAM(0));
        }
    }
}

/// Follow a change to the daily locks. The lock being changed may have moved.
/// If it is gone, or was changed elsewhere, the editor closes, so that saving
/// it can't undo that change. A lock just kept from the editor itself matches
/// what the editor shows, and [`daily_lock_kept`] closes it.
pub(super) unsafe fn follow(st: &mut State, daily: &[DailyLock]) {
    let Some(mut editor) = st.editor.take() else {
        return;
    };
    if editor.slot.is_some() {
        editor.slot = daily.iter().position(|d| d.id == editor.lock.id);
        let Some(now) = editor.slot.map(|slot| &daily[slot]) else {
            return;
        };
        let kept_here = || read(st, &editor).is_ok_and(|shown| shown == *now);
        if *now != editor.original && !kept_here() {
            return;
        }
    }
    st.editor = Some(editor);
}

/// The other daily locks can't be changed while the editor is open, so that
/// nothing typed in it is lost.
pub(super) unsafe fn sync_buttons(st: &State) {
    let free = st.editor.is_none();
    let room = st.daily_icons.len() < MAX_DAILY_LOCKS;
    let _ = EnableWindow(item(st.pane, ID_DAILY_ADD), free && room);
    for slot in 0..MAX_DAILY_LOCKS {
        let _ = EnableWindow(item(st.pane, ID_DAILY_EDIT + slot), free);
        let _ = EnableWindow(item(st.pane, ID_DAILY_DELETE + slot), free);
    }
}

/// Carry out a command of the editor, or one that opens it.
pub(super) unsafe fn command(hwnd: HWND, st: &mut State, id: usize, code: u32) {
    match (id, code) {
        (ID_DAILY_ADD, BN_CLICKED) => open(hwnd, st, None),
        (n, BN_CLICKED) if (ID_DAILY_EDIT..ID_DAILY_EDIT + MAX_DAILY_LOCKS).contains(&n) => {
            open(hwnd, st, Some(n - ID_DAILY_EDIT))
        }
        (ID_ICON, BN_CLICKED) => {
            let picking = st.editor.as_ref().is_some_and(|e| e.picking);
            show_grid(hwnd, st, !picking)
        }
        (ID_ICON_SEARCH, EN_CHANGE) => {
            let current = st.editor.as_ref().map_or("", |e| e.lock.icon.as_str());
            let typed = text_of(st.pane, ID_ICON_SEARCH);
            icon_grid::find(item(st.pane, ID_GRID), &typed, current);
        }
        (ID_GRID, BN_CLICKED) => take_icon(hwnd, st),
        (ID_NO_ICON, BN_CLICKED) => set_icon(hwnd, st, ""),
        (ID_KEEP, BN_CLICKED) => keep(hwnd, st, None),
        (ID_DISCARD, BN_CLICKED) => close(hwnd, st),
        _ => {}
    }
}

/// The keys the editor handles itself. Returns whether `msg` was used up.
pub(super) unsafe fn key(hwnd: HWND, msg: &MSG) -> bool {
    if msg.message != WM_KEYDOWN {
        return false;
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
    let Some(st) = ptr.as_mut().filter(|st| st.editor.is_some()) else {
        return false;
    };
    let key = VIRTUAL_KEY(msg.wParam.0 as u16);
    let id = GetDlgCtrlID(msg.hwnd) as usize;
    let clock_box = [ID_LOCK_HOUR, ID_LOCK_MINUTE].contains(&id.wrapping_sub(EDITOR_CLOCK));
    match (id, key) {
        (ID_ICON_SEARCH, VK_RETURN) => take_icon(hwnd, st),
        (ID_ICON_SEARCH, VK_ESCAPE) => show_grid(hwnd, st, false),
        (ID_ICON_SEARCH, _) => return icon_grid::arrow(item(st.pane, ID_GRID), key),
        (ID_ICON | ID_NO_ICON | ID_DISCARD, VK_RETURN) => {
            SendMessageW(msg.hwnd, BM_CLICK, None, None);
        }
        (_, VK_RETURN) if owns(id) || clock_box => keep(hwnd, st, None),
        _ => return false,
    }
    true
}
