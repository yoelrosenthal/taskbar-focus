//! The application window, tray icon and message pump.

use std::ffi::c_void;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::cli::Command;
use crate::config::Config;
use crate::lock::settings::MAX_DAILY_LOCKS;
use crate::lock::{Action, Card, Glance, Key, Kind, Status};
use crate::orchestrator::{Orchestrator, UiEvent};
use crate::os::dnd::worker::DndWorker;
use crate::os::localtime::format_when;
use crate::os::sound;
use crate::session;
use crate::timer::{Phase, Timer};
use crate::ui::hotkeys::{self, Hotkeys};
use crate::ui::icon::{self, OwnedIcon, Visual};
use crate::ui::lock_card::{self, Content, WM_LOCK_CARD};
use crate::ui::shortcuts;
use crate::ui::tray::Tray;
use crate::ui::wide;

mod commands;

/// A debug build uses its own names, so it can neither command an installed
/// copy nor be mistaken for it.
pub const CLASS_MAIN: &str = if cfg!(debug_assertions) {
    "TaskbarFocusDevMainWindow"
} else {
    "TaskbarFocusMainWindow"
};
pub const MUTEX_NAME: &str = if cfg!(debug_assertions) {
    "Local\\TaskbarFocusDevSingleInstance"
} else {
    "Local\\TaskbarFocusSingleInstance"
};

const WM_TRAY: u32 = WM_APP + 1;
const WM_DND_REPORT: u32 = WM_APP + 2;
/// A command forwarded by another instance is waiting in `App::forwarded`.
const WM_FORWARDED: u32 = WM_APP + 5;

/// Notification-area icon ids. The muted mark is a second icon rather than
/// part of the first so it can sit beside the clock on its own, which is where
/// Windows would have put its own indicator.
///
/// It is an indicator, not a control, so any click on it opens the menu rather
/// than starting or pausing a session the way the timer icon does.
const TRAY_ID: u32 = 1;
const MUTE_TRAY_ID: u32 = 2;

const TIMER_ID: usize = 1;
/// Twice a second: the countdown stays honest without burning power.
const TICK_MS: u32 = 500;

const HOTKEY_TOGGLE: i32 = 1;
const HOTKEY_SKIP: i32 = 2;

const ID_TOGGLE: usize = 1001;
const ID_START_FOCUS: usize = 1002;
const ID_START_BREAK: usize = 1003;
const ID_STOP: usize = 1004;
const ID_SKIP: usize = 1005;
const ID_SETTINGS: usize = 1006;
const ID_EXIT: usize = 1007;
const ID_HIDE_MINI: usize = 1008;
const ID_RESET_MINI: usize = 1009;
const ID_LOCK_POSTPONE: usize = 1010;
const ID_LOCK_SKIP: usize = 1011;
const ID_LOCK_SKIP_LATE: usize = 1012;
const ID_LOCK_END: usize = 1013;
const ID_LOCK_ONCE: usize = 1015;
/// Keep the daily lock in the editor of the Settings window.
pub const ID_DAILY_KEEP: usize = 1060;
/// The delete button on the row of a daily lock in Settings, plus its index.
pub const ID_DAILY_DELETE: usize = 1070;
/// The menu's first line, which names the app and its state. It is not
/// disabled, because Windows would then grey out the app icon beside it, and
/// choosing it does nothing.
const ID_HEADING: usize = 1014;
/// Postponing by a chosen number of minutes: this plus the minutes.
const ID_LOCK_POSTPONE_BY: usize = 1100;
const ID_PRESET_BASE: usize = 2000;

/// How long a due lock waits for a menu or dialog to close before it happens
/// anyway, in ms.
const LOCK_PATIENCE: u64 = 2_000;

/// The application icon, as embedded in the executable by `build.rs`.
///
/// Loaded once and never destroyed: it lives as long as the window classes do,
/// which is the life of the process. Falls back to a drawn ring if the resource
/// is missing, so the app never shows the generic Windows placeholder.
pub fn shared_icon() -> HICON {
    use std::sync::OnceLock;
    static ICON: OnceLock<isize> = OnceLock::new();
    let raw = *ICON.get_or_init(|| unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        if let Ok(h) = LoadIconW(Some(instance.into()), PCWSTR(1 as *const u16)) {
            if !h.is_invalid() {
                return h.0 as isize;
            }
        }
        let v = Visual {
            rgb: (0xE8, 0x56, 0x3F),
            progress: 1.0,
            paused: false,
            idle: false,
            alpha: 1.0,
        };
        match icon::render(v, 32) {
            Some(ic) => {
                let h = ic.handle().0 as isize;
                std::mem::forget(ic);
                h
            }
            None => 0,
        }
    });
    HICON(raw as *mut c_void)
}

pub struct App {
    hwnd: HWND,
    mini_hwnd: Option<HWND>,
    pub orch: Orchestrator,
    tray: Tray,
    /// Kept alive because the shell keeps using the handle we hand it.
    current_icon: Option<OwnedIcon>,
    last_visual: Option<Visual>,
    last_tooltip: String,
    hotkeys: Hotkeys,
    taskbar_created_msg: u32,
    settings_hwnd: Option<HWND>,
    /// The standalone muted mark beside the clock, shown only while muted.
    mute_tray: Tray,
    mute_icon: Option<OwnedIcon>,
    /// Centre alert card, if one is showing.
    alert_hwnd: Option<HWND>,
    /// Short-lived per-monitor flash windows, if any are showing.
    flash_hwnds: Vec<HWND>,
    /// True when the dismiss-wait overlay paused a running timer.
    alert_paused_timer: bool,
    /// Bumped each time an alert is shown or dropped, so a delayed close
    /// message from a destroyed HWND cannot resume a replacement card.
    alert_generation: u32,
    /// The lock the open tray menu offers to postpone or skip.
    menu_lock_key: Option<Key>,
    /// What the one-off lock panel opens with: the lengths it last set, never
    /// Strict, since Enter sets the lock as shown.
    lock_once_choice: crate::ui::lock_once::Choice,
    /// The tray menu is open. The compact timer then stops putting itself back
    /// on top every tick, which would otherwise cover part of the menu when
    /// the menu opens over it.
    menu_open: bool,
    /// While the tray menu is open: each menu, a key, and the position of the
    /// line that key chooses in that menu.
    menu_keys: Vec<(isize, char, u32)>,
    /// Commands from other instances, so that their sender is never kept waiting,
    /// each with the window to answer when the sender waits for the outcome.
    forwarded: std::collections::VecDeque<(Command, Option<HWND>)>,
    /// When a lock became due, until it is carried out.
    lock_due: Option<u64>,
    /// The PC lock card on screen, and what it stands for.
    lock_card: Option<(HWND, LockCard)>,
    /// Messages about PC locks not yet dismissed, oldest first.
    notices: std::collections::VecDeque<(String, String)>,
    /// The dark layers over each monitor just before a lock.
    lock_dim: Vec<HWND>,
    /// The card open over the timer window, and what its buttons do.
    lock_hover: Option<(HWND, Hover)>,
}

/// What the hover card's buttons act on.
#[derive(Clone, PartialEq)]
struct Hover {
    actions: Vec<HoverAction>,
    key: Option<Key>,
    /// The lock time the Postpone button moves, in Unix ms.
    lock: i64,
    longest_postponement: i64,
    /// The lines of today's locks, in the order shown.
    today: Vec<crate::lock::Line>,
}

/// A button on the hover card.
#[derive(Clone, Copy, PartialEq)]
enum HoverAction {
    Postpone,
    Skip,
    SkipLate,
    End,
}

/// What the PC lock card on screen stands for.
#[derive(Clone, PartialEq)]
enum LockCard {
    Lock(Card),
    Notice(String, String),
}

impl LockCard {
    /// Whether `other` only needs new text in the same window.
    fn same_window(&self, other: &LockCard) -> bool {
        match (self, other) {
            (LockCard::Lock(a), LockCard::Lock(b)) => {
                a.kind == b.kind && a.key == b.key && a.actions == b.actions
            }
            (a, b) => a == b,
        }
    }
}

/// Entry point for the UI. Blocks until the user exits.
///
/// `first_run` makes the initial launch visibly announce itself; see
/// [`crate::config::is_first_run`].
pub fn run(
    config: Config,
    config_lost: bool,
    timer: Timer,
    initial: Command,
    first_run: bool,
) -> windows::core::Result<()> {
    unsafe {
        let icc = windows::Win32::UI::Controls::INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<windows::Win32::UI::Controls::INITCOMMONCONTROLSEX>()
                as u32,
            dwICC: windows::Win32::UI::Controls::ICC_STANDARD_CLASSES
                | windows::Win32::UI::Controls::ICC_TAB_CLASSES,
        };
        let _ = windows::Win32::UI::Controls::InitCommonControlsEx(&icc);

        let instance = GetModuleHandleW(None)?;
        let class = wide(CLASS_MAIN);

        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class.as_pcwstr(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: shared_icon(),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title = wide(crate::APP_NAME);

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_pcwstr(),
            title.as_pcwstr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?;

        let hwnd_bits = hwnd.0 as isize;
        let dnd = DndWorker::spawn(move || {
            let _ = PostMessageW(
                Some(HWND(hwnd_bits as *mut c_void)),
                WM_DND_REPORT,
                WPARAM(0),
                LPARAM(0),
            );
        });

        let taskbar_created_msg = RegisterWindowMessageW(wide("TaskbarCreated").as_pcwstr());

        let registered = crate::os::lock::register(hwnd);
        if !registered {
            crate::audit::log("lock: Windows does not report locks yet; trying again");
        }

        let mut app = Box::new(App {
            hwnd,
            mini_hwnd: None,
            orch: Orchestrator::new(config, config_lost, timer, dnd),
            tray: Tray::new(hwnd, TRAY_ID, WM_TRAY),
            current_icon: None,
            last_visual: None,
            last_tooltip: String::new(),
            hotkeys: Hotkeys::new(hwnd),
            taskbar_created_msg,
            settings_hwnd: None,
            mute_tray: Tray::new(hwnd, MUTE_TRAY_ID, WM_TRAY),
            mute_icon: None,
            alert_hwnd: None,
            flash_hwnds: Vec::new(),
            alert_paused_timer: false,
            alert_generation: 0,
            menu_lock_key: None,
            lock_once_choice: Default::default(),
            menu_open: false,
            menu_keys: Vec::new(),
            forwarded: Default::default(),
            lock_due: None,
            lock_card: None,
            notices: Default::default(),
            lock_dim: Vec::new(),
            lock_hover: None,
        });

        app.orch.set_lock_reports(registered);
        app.register_hotkeys();
        let ptr = Box::into_raw(app);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);

        let app = &mut *ptr;

        app.sync_mini_window();
        app.refresh();

        if first_run {
            app.tray.notify(
                &format!("{} is running", crate::APP_NAME),
                "Look for the ring icon in the notification area - click the ^ arrow \
                 and drag it onto the taskbar to keep it visible. Left-click starts a \
                 focus session; right-click opens the menu.",
            );
            let _ = app.orch.config.save();
            app.open_settings();
        }

        if initial.is_remote_control() {
            app.run_command(&initial, false);
        }

        SetTimer(Some(hwnd), TIMER_ID, TICK_MS, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let settings = (*ptr).settings_hwnd;
            let handled = settings.is_some_and(|s| {
                let keys = matches!(msg.message, WM_KEYDOWN | WM_SYSKEYDOWN)
                    .then(|| (*ptr).orch.config.shortcuts.clone());
                crate::ui::settings::box_key(s, &msg)
                    || keys.is_some_and(|k| crate::ui::settings::shortcut(s, &msg, &k))
                    || IsDialogMessageW(s, &msg).as_bool()
            });
            if !handled {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            (*ptr).perform_due_lock();
        }

        drop(Box::from_raw(ptr));
        Ok(())
    }
}

impl App {
    fn register_hotkeys(&mut self) {
        self.hotkeys.unregister_all();
        if !self.orch.config.hotkeys.enabled {
            return;
        }
        let mut failed = Vec::new();
        if let Some(a) = hotkeys::parse(&self.orch.config.hotkeys.toggle) {
            if !self.hotkeys.register(HOTKEY_TOGGLE, a) {
                failed.push(self.orch.config.hotkeys.toggle.clone());
            }
        }
        if let Some(a) = hotkeys::parse(&self.orch.config.hotkeys.skip) {
            if !self.hotkeys.register(HOTKEY_SKIP, a) {
                failed.push(self.orch.config.hotkeys.skip.clone());
            }
        }
        if !failed.is_empty() {
            self.tray.notify(
                "Hotkey unavailable",
                &format!("Another application already uses {}.", failed.join(" and ")),
            );
        }
    }

    /// Create or destroy the compact timer window to match settings. While a
    /// strict lock is in force the window is shown whatever the setting says,
    /// and the setting itself is left alone.
    fn sync_mini_window(&mut self) {
        let want = self.orch.config.display.mini_window || self.orch.strict_in_force();
        let topmost = self.orch.config.display.always_on_top;
        match (want, self.mini_hwnd) {
            (true, None) => {
                let geo = self.orch.config.display.mini_geometry;
                self.mini_hwnd = crate::ui::mini::open(self as *mut App, geo, topmost);
            }
            (true, Some(h)) => crate::ui::mini::set_topmost(h, topmost),
            (false, Some(h)) => {
                unsafe {
                    let _ = DestroyWindow(h);
                }
                self.mini_hwnd = None;
            }
            (false, None) => {}
        }
    }

    /// Clicking the compact window body behaves like the tray icon.
    pub fn mini_clicked(&mut self) {
        self.handle_command(&Command::Toggle);
    }

    /// Forget the saved size and position, putting the window back to the
    /// default strip. Recreated rather than resized so it also returns to the
    /// default placement.
    fn reset_mini_window(&mut self) {
        self.orch.config.display.mini_geometry = None;
        let _ = self.orch.config.save();
        if let Some(h) = self.mini_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        self.sync_mini_window();
        self.refresh();
    }

    /// The user moved or resized it; remember where.
    pub fn mini_geometry_changed(&mut self) {
        if let Some(h) = self.mini_hwnd {
            if let Some(g) = crate::ui::mini::geometry(h) {
                self.orch.config.display.mini_geometry = Some(g);
                let _ = self.orch.config.save();
            }
        }
    }

    /// Closing it switches the setting off, rather than leaving a checkbox
    /// insisting the window is shown when it plainly is not. Refused while a
    /// strict lock is in force.
    pub fn mini_closed_by_user(&mut self) {
        if let Some(refusal) = self.orch.hide_refusal() {
            return self.apply_events(vec![refusal]);
        }
        self.mini_geometry_changed();
        self.orch.config.display.mini_window = false;
        let _ = self.orch.config.save();
        if let Some(h) = self.mini_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
    }

    /// Repaint the tray icon, tooltip and taskbar title if anything changed.
    ///
    /// Everything here is guarded on "did it actually change?". Pushing an
    /// unchanged icon or tooltip to the shell twice a second is what makes a
    /// tray icon shimmer.
    fn refresh(&mut self) {
        let muted = self.orch.dnd_active();
        let visual = Visual::from_state(self.orch.timer.state());
        let tooltip = format!("{}\n{}", crate::APP_NAME, self.orch.tooltip());
        let icon_changed = self.last_visual != Some(visual) || self.current_icon.is_none();
        let tip_changed = tooltip != self.last_tooltip;

        if icon_changed {
            if let Some(ic) = icon::render(visual, icon::tray_icon_size()) {
                self.tray.set(ic.handle(), &tooltip);

                self.current_icon = Some(ic);
                self.last_visual = Some(visual);
                self.last_tooltip = tooltip.clone();
            }
        } else if tip_changed {
            if let Some(ic) = &self.current_icon {
                self.tray.set(ic.handle(), &tooltip);
            }
            self.last_tooltip = tooltip;
        }

        self.sync_mute_tray(muted);

        if let Some(s) = self.settings_hwnd {
            crate::ui::settings::refresh_status(s);
        }
        if let Some(m) = self.mini_hwnd {
            let topmost = self.orch.config.display.always_on_top && !self.menu_open;
            crate::ui::mini::refresh(m, topmost);
        }
    }

    /// Add or remove the standalone muted mark in the notification area.
    ///
    /// It only exists while notifications are muted: an indicator that is
    /// always there says nothing. Windows 11 files new tray icons into the
    /// overflow, so the first time it appears the user may have to drag it out
    /// - which is also true of the timer icon itself.
    fn sync_mute_tray(&mut self, muted: bool) {
        let want = muted && self.orch.config.dnd.mute_tray_icon;
        if want == self.mute_icon.is_some() {
            return;
        }
        if !want {
            self.mute_tray.remove();
            self.mute_icon = None;
            return;
        }
        if let Some(icon) = icon::render_mute_icon(icon::tray_icon_size()) {
            self.mute_tray.set(
                icon.handle(),
                &format!("{}\nNotifications are muted", crate::APP_NAME),
            );
            self.mute_icon = Some(icon);
        }
    }

    fn apply_events(&mut self, events: Vec<UiEvent>) {
        let mut notification_sent = false;
        let mut visual_alerts = Vec::new();
        for event in events {
            match event {
                UiEvent::Notify { title, body } => {
                    notification_sent |= self.tray.notify(&title, &body);
                }
                UiEvent::Sound(_) => sound::play(),
                UiEvent::Alert { title, body, event } => visual_alerts.push((title, body, event)),
                UiEvent::Refresh => {}
                UiEvent::Warn(message) => {
                    notification_sent |= self.tray.notify(crate::APP_NAME, &message);
                }
                UiEvent::Notice { title, body } | UiEvent::Refused { title, body } => {
                    let notice = (title, body);
                    if !self.notices.contains(&notice) {
                        self.notices.push_back(notice);
                    }
                }
                UiEvent::CloseAlert => self.drop_alert(),
                UiEvent::LockDue => self.lock_is_due(),
            }
        }
        for (title, body, event) in visual_alerts {
            self.show_alert(&title, &body, event);
        }
        self.sync_lock_card();
        self.sync_lock_dim();
        self.sync_lock_hover();
        let wanted = self.orch.config.display.mini_window || self.orch.strict_in_force();
        if self.mini_hwnd.is_some() != wanted {
            self.sync_mini_window();
        }
        self.refresh();
        self.orch.ui_events_applied(notification_sent);
    }

    /// Clear anything modal out of the way of a lock, which then happens from
    /// the main loop.
    fn lock_is_due(&mut self) {
        self.lock_due = Some(unsafe { GetTickCount64() });
        crate::ui::confirm::cancel();
        crate::ui::postpone_list::cancel();
        crate::ui::lock_once::cancel();
        unsafe {
            let _ = EndMenu();
            if let Some(settings) = self.settings_hwnd {
                if let Ok(popup) = GetWindow(settings, GW_ENABLEDPOPUP) {
                    if popup != settings {
                        let _ = PostMessageW(Some(popup), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
                let _ = PostMessageW(Some(settings), WM_CANCELMODE, WPARAM(0), LPARAM(0));
            }
            if let Some(mini) = self.mini_hwnd {
                let _ = PostMessageW(Some(mini), WM_CANCELMODE, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn perform_due_lock(&mut self) {
        if self.lock_due.take().is_none() {
            return;
        }
        let events = self.orch.perform_lock();
        self.apply_events(events);
    }

    /// Lock from inside a nested loop that did not close when asked to.
    fn perform_overdue_lock(&mut self) {
        let now = unsafe { GetTickCount64() };
        if self.lock_due.is_some_and(|t| now - t >= LOCK_PATIENCE) {
            self.perform_due_lock();
        }
    }

    /// Show, update or close the PC lock card. A countdown comes before
    /// a message, and a message before any other card.
    fn sync_lock_card(&mut self) {
        let card = self.orch.lock_card();
        let notice = self.notices.front().cloned();
        let wanted = match (card, notice) {
            (Some(c), _) if c.seconds.is_some() => Some(LockCard::Lock(c)),
            (_, Some((title, body))) => Some(LockCard::Notice(title, body)),
            (Some(c), None) => Some(LockCard::Lock(c)),
            (None, None) => None,
        };
        let now = crate::os::lock::moment().wall;
        let content = wanted.as_ref().map(|w| match w {
            LockCard::Lock(card) => Content::of(card, now),
            LockCard::Notice(title, body) => Content::notice(title, body),
        });
        match (self.lock_card.take(), wanted, content) {
            (Some((hwnd, shown)), Some(wanted), Some(content)) if shown.same_window(&wanted) => {
                lock_card::update(hwnd, content);
                self.lock_card = Some((hwnd, wanted));
            }
            (old, wanted, content) => {
                if let Some((hwnd, _)) = old {
                    lock_card::close(hwnd);
                }
                let countdown = matches!(&wanted, Some(LockCard::Lock(c)) if c.seconds.is_some());
                if crate::ui::confirm::is_open() && !countdown {
                    return;
                }
                if let (Some(wanted), Some(content)) = (wanted, content) {
                    let shown = lock_card::show(self.hwnd, self.alert_anchor(), content);
                    self.lock_card = shown.map(|hwnd| (hwnd, wanted));
                }
            }
        }
    }

    /// Fade the screens out over the last seconds before a lock, keeping the
    /// card and the timer window above the layer.
    fn sync_lock_dim(&mut self) {
        match self.orch.lock_due_in() {
            Some(ms) if ms <= crate::ui::lock_dim::FADE_MS => {
                if crate::ui::lock_dim::show(self.hwnd, &mut self.lock_dim, ms) {
                    let above = self.lock_card.as_ref().map(|(h, _)| *h);
                    for hwnd in above.into_iter().chain(self.mini_hwnd) {
                        crate::ui::mini::set_topmost(hwnd, true);
                    }
                }
            }
            _ if self.lock_dim.is_empty() => {}
            _ => {
                crate::ui::lock_dim::hide(&mut self.lock_dim);
                if let Some(mini) = self.mini_hwnd {
                    crate::ui::mini::set_topmost(mini, self.orch.config.display.always_on_top);
                }
            }
        }
    }

    /// The pointer rested on the timer window: open the lock's card over it.
    pub fn mini_hovered(&mut self) {
        let (Some(mini), None) = (self.mini_hwnd, &self.lock_hover) else {
            return;
        };
        if self.orch.lock_glance().is_none() || crate::ui::confirm::is_open() {
            return;
        }
        if let Some((content, hover)) = self.hover_content() {
            if let Some(hwnd) = crate::ui::lock_hover::show(self.hwnd, mini, content) {
                self.lock_hover = Some((hwnd, hover));
            }
        }
    }

    /// Keep an open hover card up to date, and close it once there is no lock
    /// to show.
    fn sync_lock_hover(&mut self) {
        let Some((hwnd, _)) = self.lock_hover.take() else {
            return;
        };
        match self.hover_content() {
            Some((content, hover)) if self.orch.lock_glance().is_some() => {
                crate::ui::lock_hover::update(hwnd, content);
                self.lock_hover = Some((hwnd, hover));
            }
            _ => crate::ui::lock_hover::close(hwnd),
        }
    }

    /// What the hover card says about the lock, and what its buttons do.
    fn hover_content(&self) -> Option<(crate::ui::lock_hover::Content, Hover)> {
        use crate::os::localtime::format_bare;
        use crate::ui::lock_hover::{Content, Mark, Timeline, Tone};
        let now = crate::os::lock::moment().wall;
        let when = |at: i64| format_when(at, now);
        let schedule_locked = self.orch.config.lock.locked_minutes * 60_000;
        let glance = self.orch.lock_glance();
        let mark = |at: i64, word: &str, about: &str, starts: Tone| Mark {
            at,
            word: word.into(),
            time: format_bare(at),
            about: format!("{word} {} \u{b7} {about}", format_bare(at)),
            starts,
        };
        let ahead = |cutoff: Option<i64>, lock: i64, locked: i64| {
            let mut marks = vec![mark(lock, "Lock", "the PC locks", Tone::Locked)];
            marks.extend(
                cutoff.map(|c| mark(c, "Cutoff", "last moment to postpone or skip", Tone::Window)),
            );
            if locked > 0 {
                marks.push(mark(lock + locked, "Until", UNTIL_ABOUT, Tone::Free));
            }
            Timeline {
                start: lock - 2 * 60 * 60_000,
                end: lock + locked.max(5 * 60_000),
                now,
                now_time: format_bare(now),
                before: if cutoff.is_some() {
                    Tone::Free
                } else {
                    Tone::Window
                },
                marks,
            }
        };
        let mut hover = Hover {
            actions: Vec::new(),
            key: None,
            lock: 0,
            longest_postponement: 0,
            today: Vec::new(),
        };
        let mut buttons = Vec::new();
        let mut split = None;
        let mut icon = "";
        let (title, detail, timeline, urgent) = match self.orch.lock_status() {
            Status::Open {
                key,
                lock,
                cutoff,
                left,
                today,
                postpone_minutes,
                what,
                ..
            } => {
                hover.key = Some(key);
                hover.lock = lock;
                hover.longest_postponement = postpone_minutes;
                if left > 0 {
                    if crate::lock::settings::postpone_lengths(postpone_minutes).len() > 1 {
                        split = Some(buttons.len());
                    }
                    buttons.push(format!("Postpone {postpone_minutes} min"));
                    hover.actions.push(HoverAction::Postpone);
                }
                buttons.push(match (&what, today) {
                    (Kind::OneOff { .. }, _) => "Cancel lock".into(),
                    (_, true) => "Skip today".into(),
                    (_, false) => format!("Skip the {} lock", when(lock)),
                });
                hover.actions.push(HoverAction::Skip);
                let cutoff_soon = matches!(glance, Some(Glance::Cutoff { .. }));
                let cutoff_text = match cutoff_soon {
                    true => format!("cutoff in {}", span(cutoff - now)),
                    false => format!("cutoff {}", when(cutoff)),
                };
                let detail = match &what {
                    Kind::OneOff { locked } => vec![
                        format!(
                            "One-off lock in {}, locked for {}",
                            span(lock - now),
                            span(*locked)
                        ),
                        format!("Can be cancelled until {}", when(cutoff)),
                    ],
                    Kind::Daily { locked, .. } => vec![
                        format!("In {}, locked for {}", span(lock - now), span(*locked)),
                        format!("Can be skipped until {}", when(cutoff)),
                    ],
                    Kind::EndOfDay => vec![
                        format!("In {}, {cutoff_text}", span(lock - now)),
                        match left {
                            1 => "1 postponement left".into(),
                            left => format!("{left} postponements left"),
                        },
                    ],
                };
                let locked = what.locked().unwrap_or(schedule_locked);
                let title = locks_at(&what, lock);
                icon = what.glyph();
                let timeline = ahead(Some(cutoff), lock, locked);
                (title, detail, Some(timeline), cutoff_soon)
            }
            Status::CutoffPassed { lock, what, .. } => {
                let detail = match &what {
                    Kind::OneOff { locked } => format!(
                        "In {}, locked for {}. It can no longer be cancelled.",
                        span(lock - now),
                        span(*locked)
                    ),
                    Kind::Daily { locked, .. } => format!(
                        "In {}, locked for {}. It can no longer be skipped.",
                        span(lock - now),
                        span(*locked)
                    ),
                    Kind::EndOfDay => format!("In {}. The cutoff has passed.", span(lock - now)),
                };
                let locked = what.locked().unwrap_or(schedule_locked);
                icon = what.glyph();
                (
                    locks_at(&what, lock),
                    vec![detail],
                    Some(ahead(None, lock, locked)),
                    true,
                )
            }
            Status::Late { can_skip } => {
                if can_skip {
                    buttons.push("Skip today".into());
                    hover.actions.push(HoverAction::SkipLate);
                }
                let title = match glance {
                    Some(Glance::Countdown { ms }) => {
                        format!("PC locks in {} s", (ms + 999) / 1000)
                    }
                    _ => "PC locks soon".into(),
                };
                (title, vec!["The lock time has passed.".into()], None, true)
            }
            Status::LockedUntil {
                end,
                can_end,
                length,
            } => {
                if can_end {
                    buttons.push("End locked period".into());
                    hover.actions.push(HoverAction::End);
                }
                let detail = vec![match glance {
                    Some(Glance::Relock { ms, .. }) => {
                        format!("The PC locks again in {} s.", (ms + 999) / 1000)
                    }
                    _ => "Unlocking before then locks the PC again.".into(),
                }];
                let start = end - length;
                let timeline = Timeline {
                    start,
                    end,
                    now,
                    now_time: format_bare(now),
                    before: Tone::Locked,
                    marks: vec![
                        mark(end, "Until", UNTIL_ABOUT, Tone::Free),
                        mark(start, "Locked", "the PC locked", Tone::Locked),
                    ],
                };
                (
                    format!("Locked until {}", when(end)),
                    detail,
                    Some(timeline),
                    true,
                )
            }
            Status::Next { lock, what } => {
                icon = what.glyph();
                let title = match what.name() {
                    Some(name) => format!("Next PC lock {}, {name}", when(lock)),
                    None => format!("Next PC lock {}", when(lock)),
                };
                (title, Vec::new(), None, false)
            }
            Status::Skipped { .. } | Status::Hidden => return None,
        };
        let lines = self.orch.lock_today();
        let today = match lines.iter().any(|l| matches!(l.what, Kind::Daily { .. })) {
            true => lines
                .iter()
                .map(|l| today_row(l, &self.orch.config.lock))
                .collect(),
            false => Vec::new(),
        };
        if !today.is_empty() {
            hover.today = lines;
        }
        let content = Content {
            title,
            icon,
            detail,
            timeline,
            buttons,
            split,
            urgent,
            today,
        };
        Some((content, hover))
    }

    /// A button on the hover card was clicked.
    fn lock_hover_clicked(&mut self, index: usize, hwnd: HWND) {
        use crate::ui::lock_hover::{button_on_screen, ARROW, ROW_EDIT, ROW_SKIP};
        let Some((_, hover)) = self.lock_hover.clone().filter(|(h, _)| *h == hwnd) else {
            return;
        };
        if index & (ROW_EDIT | ROW_SKIP) != 0 {
            let Some(line) = hover.today.get(index & 0xFFFF).cloned() else {
                return;
            };
            if crate::ui::confirm::is_open() {
                return;
            }
            return match (index & ROW_EDIT != 0, line.key) {
                (true, Key::Daily { id, .. }) => self.edit_daily_lock(id),
                (false, key) => self.skip_today_line(&line, key),
                _ => {}
            };
        }
        if index & ARROW != 0 {
            let button = button_on_screen(hwnd, index & !ARROW);
            let lines = postpone_lines(hover.longest_postponement, hover.lock);
            return self.postpone_by_choice(hwnd, button, lines, hover.key);
        }
        let id = match hover.actions.get(index) {
            Some(HoverAction::Postpone) => ID_LOCK_POSTPONE,
            Some(HoverAction::Skip) => ID_LOCK_SKIP,
            Some(HoverAction::SkipLate) => ID_LOCK_SKIP_LATE,
            Some(HoverAction::End) => ID_LOCK_END,
            None => return,
        };
        if !crate::ui::confirm::is_open() {
            self.run_lock_action(id, hover.key);
        }
    }

    /// The hover card closed itself after the pointer left.
    fn lock_hover_closed(&mut self, hwnd: HWND) {
        if self.lock_hover.as_ref().is_some_and(|(h, _)| *h == hwnd) {
            self.lock_hover = None;
        }
    }

    /// A button on the PC lock card was clicked.
    fn lock_card_clicked(&mut self, index: usize, hwnd: HWND) {
        let Some((_, shown)) = self.lock_card.clone().filter(|(h, _)| *h == hwnd) else {
            return;
        };
        match shown {
            LockCard::Notice(..) => {
                self.notices.pop_front();
            }
            LockCard::Lock(card) => {
                let day = Some(card.key);
                if index & lock_card::ARROW != 0 {
                    let button = lock_card::button_on_screen(hwnd, index & !lock_card::ARROW);
                    let lines = postpone_lines(card.postpone_minutes, card.at);
                    return self.postpone_by_choice(hwnd, button, lines, day);
                }
                match card.actions.get(index) {
                    Some(Action::Dismiss) => self.orch.dismiss_lock_card(&card),
                    _ if crate::ui::confirm::is_open() => return,
                    Some(Action::Postpone) => return self.run_lock_action(ID_LOCK_POSTPONE, day),
                    Some(Action::SkipLate) => return self.run_lock_action(ID_LOCK_SKIP_LATE, day),
                    Some(Action::EndPeriod) => return self.run_lock_action(ID_LOCK_END, day),
                    None => {}
                }
            }
        }
        self.sync_lock_card();
    }

    /// Offer every postponement length in a list under `button`, a split
    /// button on `card`, and postpone by the one chosen.
    fn postpone_by_choice(
        &mut self,
        card: HWND,
        button: windows::Win32::Foundation::RECT,
        lines: Vec<crate::ui::postpone_list::Line>,
        key: Option<Key>,
    ) {
        if crate::ui::confirm::is_open() {
            return;
        }
        self.menu_open = true;
        let chosen = crate::ui::postpone_list::choose(card, button, lines);
        self.menu_open = false;
        if let Some(minutes) = chosen {
            let events = self.orch.postpone_lock(key, Some(minutes));
            self.apply_events(events);
        }
    }

    /// Carry out a PC lock action from the menu or a card, on the lock it showed.
    fn run_lock_action(&mut self, id: usize, key: Option<Key>) {
        let events = match id {
            ID_LOCK_ONCE => return self.open_lock_once(),
            ID_LOCK_POSTPONE => self.orch.postpone_lock(key, None),
            ID_LOCK_SKIP if !self.confirm_skip_lock() => return,
            ID_LOCK_SKIP => self.orch.skip_lock(key),
            ID_LOCK_SKIP_LATE => self.orch.skip_late_lock(),
            ID_LOCK_END if !self.confirm_end_period() => return,
            ID_LOCK_END => self.orch.end_locked_period(),
            _ => return,
        };
        self.apply_events(events);
    }

    /// Open the panel that sets a one-off lock, and set the lock it returns.
    fn open_lock_once(&mut self) {
        self.open_lock_panel(crate::ui::lock_once::Opening::Once);
    }

    /// Open the lock panel on the daily lock `id`, to change or delete it.
    fn edit_daily_lock(&mut self, id: u64) {
        if let Some(lock) = self.orch.config.lock.daily_lock(id).cloned() {
            self.open_lock_panel(crate::ui::lock_once::Opening::Edit(lock));
        }
    }

    /// Skip one of today's locks from its line on the hover card, asking
    /// first when it is strict.
    fn skip_today_line(&mut self, line: &crate::lock::Line, key: Key) {
        if line.strict {
            let at = format_when(line.at, crate::os::lock::moment().wall);
            let name = line.what.name().unwrap_or_else(|| "this lock".into());
            let asked = self.ask(&crate::ui::confirm::Question {
                eyebrow: "STRICT LOCK",
                title: &format!("Skip {name} today?"),
                body: &format!(
                    "The PC will not lock at {at}. It locks again on its next day, \
                     and today's other locks still happen."
                ),
                keep: "Keep the lock",
                action: "Skip today",
            });
            if !asked {
                return;
            }
        }
        let events = self.orch.skip_lock(Some(key));
        self.apply_events(events);
    }

    /// Open the lock panel on the side `opening` says, and set, add, change or
    /// delete the lock it returns.
    fn open_lock_panel(&mut self, opening: crate::ui::lock_once::Opening) {
        if crate::ui::confirm::is_open() || crate::ui::lock_once::is_open() {
            return;
        }
        self.set_interactive(false);
        let action = crate::ui::lock_once::ask(
            self.hwnd,
            self.lock_once_choice,
            opening,
            self.orch.config.lock.daily.len(),
        );
        self.set_interactive(true);
        match action {
            None => {}
            Some(crate::ui::lock_once::Action::Set(choice)) => {
                self.lock_once_choice = crate::ui::lock_once::Choice {
                    strict: false,
                    ..choice
                };
                let events = self
                    .orch
                    .lock_once(choice.lead, choice.locked, choice.strict);
                self.apply_events(events);
            }
            Some(crate::ui::lock_once::Action::Daily(lock)) => {
                self.keep_daily_lock(lock);
            }
            Some(crate::ui::lock_once::Action::DeleteDaily(id)) => self.delete_daily_lock(id),
        }
    }

    /// Keep the daily lock in the editor of the Settings window, which then
    /// closes its editor.
    fn keep_edited_daily_lock(&mut self) {
        if crate::ui::confirm::is_open() || crate::ui::lock_once::is_open() {
            return;
        }
        let Some(settings) = self.settings_hwnd else {
            return;
        };
        let Some(lock) = crate::ui::settings::edited_daily_lock(settings) else {
            return;
        };
        if self.keep_daily_lock(lock) {
            crate::ui::settings::daily_lock_kept(settings);
        }
    }

    /// Add `lock` to the schedule, or put it in place of the daily lock with
    /// its id. Returns whether the user agreed to it.
    fn keep_daily_lock(&mut self, mut lock: crate::lock::settings::DailyLock) -> bool {
        if !self.confirm_daily_change(&lock) {
            return false;
        }
        let mut config = self.orch.config.clone();
        let daily = &mut config.lock.daily;
        let verb = match daily.iter_mut().find(|d| lock.id != 0 && d.id == lock.id) {
            Some(slot) => {
                *slot = lock.clone();
                "changed"
            }
            None => {
                let seconds = crate::os::lock::moment().wall / 1000;
                lock.id = crate::lock::settings::next_daily_id(daily, seconds.max(1) as u64);
                daily.push(lock.clone());
                "added"
            }
        };
        crate::audit::log(&format!("lock: daily lock {verb}"));
        self.apply_daily_change(config, &lock.name);
        true
    }

    /// Changing when or how a strict daily lock locks is confirmed first, like
    /// skipping it. A new lock, or a new name or icon, needs no answer.
    fn confirm_daily_change(&mut self, lock: &crate::lock::settings::DailyLock) -> bool {
        let Some(was) = self.orch.config.lock.daily_lock(lock.id) else {
            return true;
        };
        let same_rules = crate::lock::settings::DailyLock {
            name: was.name.clone(),
            icon: was.icon.clone(),
            ..lock.clone()
        } == *was;
        if !was.strict || !was.days.any() || same_rules {
            return true;
        }
        let name = was.name.clone();
        self.ask(&crate::ui::confirm::Question {
            eyebrow: "STRICT LOCK",
            title: &format!("Change {name}?"),
            body: "It is strict. The change can make it lock later, for less time, or not \
                   at all.",
            keep: "Keep the lock",
            action: "Change it",
        })
    }

    /// Delete the daily lock `id`, once the user agrees.
    fn delete_daily_lock(&mut self, id: u64) {
        let Some(lock) = self.orch.config.lock.daily_lock(id).cloned() else {
            return;
        };
        let asked = self.ask(&crate::ui::confirm::Question {
            eyebrow: "DAILY LOCK",
            title: &format!("Delete {}?", lock.name),
            body: &format!(
                "It will no longer lock the PC at {} {}.",
                crate::os::localtime::format_time(lock.time),
                crate::ui::lock_once::days_in_words(lock.days)
            ),
            keep: "Keep it",
            action: "Delete",
        });
        if !asked {
            return;
        }
        let mut config = self.orch.config.clone();
        config.lock.daily.retain(|d| d.id != id);
        crate::audit::log("lock: daily lock deleted");
        self.apply_daily_change(config, &lock.name);
    }

    /// Save and apply a change to the daily locks, say when it starts later,
    /// and show it in an open Settings window.
    fn apply_daily_change(&mut self, mut config: Config, name: &str) {
        config.lock.clamp();
        match self.apply_config_quietly(config) {
            Ok(false) => {}
            Ok(true) => self.notices.push_back((
                "The change starts later".into(),
                format!(
                    "Today's {name} lock is past its cutoff or in force, so the change \
                     starts with its next lock."
                ),
            )),
            Err(e) => self.notices.push_back((
                "Settings not saved".into(),
                format!("Your changes apply until the app closes. {e}"),
            )),
        }
        if let Some(settings) = self.settings_hwnd {
            crate::ui::settings::show_daily_locks(settings, &self.orch.config.lock.daily);
        }
    }

    /// Skipping a strict lock is confirmed first.
    fn confirm_skip_lock(&mut self) -> bool {
        let Status::Open {
            lock,
            strict: true,
            what,
            ..
        } = self.orch.lock_status()
        else {
            return true;
        };
        let at = format_when(lock, crate::os::lock::moment().wall);
        let (title, action) = match what {
            Kind::OneOff { .. } => ("Cancel this lock?", "Cancel lock"),
            _ => ("Skip this lock?", "Skip"),
        };
        self.ask(&crate::ui::confirm::Question {
            eyebrow: "STRICT LOCK",
            title,
            body: &format!("The PC will not lock at {at}."),
            keep: "Keep the lock",
            action,
        })
    }

    fn confirm_end_period(&mut self) -> bool {
        if !self.orch.hold_lock_countdown() {
            return false;
        }
        self.sync_lock_card();
        let accepted = self.ask(&crate::ui::confirm::Question {
            eyebrow: "PC LOCK",
            title: "End the locked period?",
            body: "The PC will not be locked again for this lock.",
            keep: "Keep it",
            action: "End locked period",
        });
        self.orch.release_lock_countdown();
        self.sync_lock_card();
        accepted
    }

    /// Ask a question, keeping everything else out of reach meanwhile.
    fn ask(&mut self, question: &crate::ui::confirm::Question) -> bool {
        self.set_interactive(false);
        let accepted = crate::ui::confirm::ask(self.hwnd, question);
        self.set_interactive(true);
        accepted
    }

    /// Close the app, unless a strict lock refuses it.
    fn request_exit(&mut self) {
        match self.orch.exit_refusal() {
            Some(refusal) => self.apply_events(vec![refusal]),
            None => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
        }
    }

    fn run_forwarded(&mut self) {
        if let Some((cmd, reply_to)) = self.forwarded.pop_front() {
            self.run_remote(cmd, reply_to);
        }
    }

    /// The greyed line at the top of the menu saying where the PC lock
    /// stands, in the words the timer window uses.
    fn lock_info(&self) -> Option<String> {
        let now = crate::os::lock::moment().wall;
        let when = |at: i64| format_when(at, now);
        let minutes = |ms: i64| (ms.max(0) + 59_999) / 60_000;
        if let Some(Glance::Cutoff { cutoff, .. }) = self.orch.lock_glance() {
            let left = minutes(cutoff - now);
            return Some(format!("Cutoff in {left} min ({})", when(cutoff)));
        }
        Some(match self.orch.lock_status() {
            Status::Hidden => return None,
            Status::Open {
                lock, cutoff, what, ..
            } => match what.locked() {
                Some(locked) => format!(
                    "{}Lock at {} for {} min (cutoff {})",
                    name_first(&what),
                    when(lock),
                    minutes(locked),
                    when(cutoff)
                ),
                None => format!("Lock at {} (cutoff {})", when(lock), when(cutoff)),
            },
            Status::CutoffPassed { lock, what, .. } => match what.locked() {
                Some(locked) => format!(
                    "{}Locks in {} min for {} min ({})",
                    name_first(&what),
                    minutes(lock - now),
                    minutes(locked),
                    when(lock)
                ),
                None => format!("Locks in {} min ({})", minutes(lock - now), when(lock)),
            },
            Status::Next { lock, what } => match &what {
                Kind::Daily { name, .. } => format!("Next: {}, {}", plain(name), when(lock)),
                _ => format!("Next lock: {}", when(lock)),
            },
            Status::Skipped {
                next: Some((lock, what)),
            } => match &what {
                Kind::Daily { name, .. } => {
                    format!("Lock skipped. Next: {}, {}", plain(name), when(lock))
                }
                _ => format!("Lock skipped. Next lock: {}", when(lock)),
            },
            Status::Skipped { next: None } => "Lock skipped".into(),
            Status::Late { .. } => "Lock time passed, locking soon".into(),
            Status::LockedUntil { end, .. } => format!("Locked until {}", when(end)),
        })
    }

    /// The menu's PC lock actions, if any are available.
    unsafe fn append_lock_menu(&mut self, lines: &mut MenuLines) {
        self.menu_lock_key = None;
        let now = crate::os::lock::moment().wall;
        let when = |at: i64| format_when(at, now);
        let keys = &self.orch.config.shortcuts;
        let letter = |value: &String| shortcuts::menu_letter(keys, value);
        lines.separator();
        lines.line(
            MF_STRING,
            ID_LOCK_ONCE,
            "Lock in...",
            glyph::LOCK,
            letter(&keys.menu.lock_in),
        );
        match self.orch.lock_status() {
            Status::Open {
                key,
                lock,
                left,
                today,
                postpone_minutes,
                what,
                ..
            } => {
                self.menu_lock_key = Some(key);
                let label = format!("Postpone lock ({left} left)");
                let sub = match left {
                    0 => None,
                    _ => postpone_menu(postpone_minutes, lock).ok(),
                };
                match sub {
                    Some(sub) => lines.line(
                        MF_POPUP,
                        sub.0 as usize,
                        &label,
                        glyph::POSTPONE,
                        letter(&keys.menu.postpone_lock),
                    ),
                    _ => lines.line(
                        MF_STRING | MF_GRAYED,
                        ID_LOCK_POSTPONE,
                        &label,
                        glyph::POSTPONE,
                        None,
                    ),
                }
                let skip = match (&what, today) {
                    (Kind::OneOff { .. }, _) => "Cancel one-off lock".to_string(),
                    (Kind::Daily { name, .. }, true) => format!("Skip {} today", plain(name)),
                    (_, true) => "Skip today's lock".to_string(),
                    (_, false) => format!("Skip the {} lock", when(lock)),
                };
                lines.line(
                    MF_STRING,
                    ID_LOCK_SKIP,
                    &skip,
                    glyph::SKIP_LOCK,
                    letter(&keys.menu.skip_lock),
                );
            }
            Status::Late { can_skip: true } => {
                lines.line(
                    MF_STRING,
                    ID_LOCK_SKIP_LATE,
                    "Skip today's lock",
                    glyph::SKIP_LOCK,
                    letter(&keys.menu.skip_lock),
                );
            }
            Status::LockedUntil { can_end: true, .. } => {
                lines.line(
                    MF_STRING,
                    ID_LOCK_END,
                    "End locked period...",
                    glyph::UNLOCK,
                    letter(&keys.menu.end_lock),
                );
            }
            _ => {}
        }
    }

    /// Anchor visual alerts on the compact timer if shown, otherwise the
    /// foreground window's monitor, else the main window.
    fn alert_anchor(&self) -> HWND {
        if let Some(mini) = self.mini_hwnd {
            return mini;
        }
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_invalid() {
            self.hwnd
        } else {
            fg
        }
    }

    fn show_alert(&mut self, title: &str, body: &str, event: crate::orchestrator::Event) {
        let settings = self.orch.config.alerts.clone();
        let anchor = self.alert_anchor();
        self.alert_generation = self.alert_generation.wrapping_add(1);
        let generation = self.alert_generation;
        if settings.require_dismiss && settings.overlay {
            self.pause_for_alert();
        }
        if settings.flash {
            for old in self.flash_hwnds.drain(..) {
                crate::ui::alert::close(old);
            }
            self.flash_hwnds = crate::ui::alert::show_flash(
                self.hwnd,
                anchor,
                event,
                generation,
                settings.flash_length,
            );
        }
        if settings.overlay {
            if let Some(old) = self.alert_hwnd.take() {
                crate::ui::alert::close(old);
            }
            self.alert_hwnd = crate::ui::alert::show_overlay(
                self.hwnd, anchor, title, body, event, &settings, generation,
            );
            if settings.require_dismiss && self.alert_hwnd.is_none() {
                self.resume_after_alert();
            }
        }
    }

    fn pause_for_alert(&mut self) {
        if self.alert_paused_timer || !self.orch.timer.state().is_running() {
            return;
        }
        self.alert_paused_timer = true;
        let _ = self.orch.dispatch(&Command::Pause);
        self.refresh();
    }

    fn resume_after_alert(&mut self) {
        if !self.alert_paused_timer {
            return;
        }
        self.alert_paused_timer = false;
        let _ = self.orch.dispatch(&Command::Resume);
        self.refresh();
    }

    /// Close overlay/flash without resuming: a user command will set the timer.
    fn drop_alert(&mut self) {
        if self.alert_hwnd.is_none() && self.flash_hwnds.is_empty() {
            return;
        }
        self.alert_generation = self.alert_generation.wrapping_add(1);
        if let Some(h) = self.alert_hwnd.take() {
            crate::ui::alert::close(h);
        }
        for h in self.flash_hwnds.drain(..) {
            crate::ui::alert::close(h);
        }
        self.alert_paused_timer = false;
    }

    /// Forget an overlay or flash HWND after it destroys itself.
    pub fn alert_closed(&mut self, hwnd: HWND, generation: u32) {
        if generation != self.alert_generation {
            return;
        }
        if self.alert_hwnd == Some(hwnd) {
            self.alert_hwnd = None;
            self.resume_after_alert();
        }
        if let Some(i) = self.flash_hwnds.iter().position(|&h| h == hwnd) {
            self.flash_hwnds.remove(i);
        }
    }

    /// Run a command, applying the "strict focus" guard where it applies.
    fn handle_command(&mut self, cmd: &Command) {
        if crate::ui::confirm::is_open() {
            return;
        }
        if self.needs_confirmation(cmd) && !self.confirm(cmd) {
            return;
        }
        if matches!(
            cmd,
            Command::Stop
                | Command::Skip
                | Command::StartFocus
                | Command::StartBreak
                | Command::Toggle
        ) {
            self.drop_alert();
        }
        let events = self.orch.dispatch(cmd);
        self.apply_events(events);
    }

    /// In strict mode, abandoning a *running* focus session needs a deliberate
    /// answer - the whole point is to defeat an absent-minded click.
    fn needs_confirmation(&self, cmd: &Command) -> bool {
        if !self.orch.config.behavior.strict_focus {
            return false;
        }
        if !matches!(cmd, Command::Stop | Command::Skip) {
            return false;
        }
        self.orch.timer.state().is_running()
            && self.orch.timer.state().phase() == Some(Phase::Focus)
    }

    fn confirm(&mut self, cmd: &Command) -> bool {
        let (title, action) = if matches!(cmd, Command::Skip) {
            ("Skip this focus session?", "Skip")
        } else {
            ("Stop this focus session?", "Stop")
        };
        let body = match self
            .orch
            .timer
            .state()
            .remaining()
            .map(crate::orchestrator::human_duration)
        {
            Some(remaining) => {
                format!("You still have {remaining} on the clock. A stray click shouldn't end it.")
            }
            None => "A stray click shouldn't end a running focus session.".into(),
        };
        self.ask(&crate::ui::confirm::Question {
            eyebrow: "STRICT FOCUS",
            title,
            body: &body,
            keep: "Keep going",
            action,
        })
    }

    /// Disable the compact timer and settings so they cannot change the
    /// session while [`Self::confirm`] is waiting for an answer.
    fn set_interactive(&self, enabled: bool) {
        unsafe {
            if let Some(h) = self.mini_hwnd {
                let _ = EnableWindow(h, enabled);
            }
            if let Some(h) = self.settings_hwnd {
                let _ = EnableWindow(h, enabled);
            }
        }
    }

    /// Build and show the tray menu.
    ///
    /// Menus put anything after a tab in the column on the right, which is
    /// where a shortcut belongs. A global hotkey is shown only while hotkeys
    /// are on and it parses, so the menu never advertises one that does
    /// nothing. Each line's own key, set on the Hotkeys page, is shown there
    /// too and handled in [`Self::menu_key`].
    pub fn show_menu(&mut self) {
        if crate::ui::confirm::is_open() || crate::ui::lock_once::is_open() {
            return;
        }
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let mut lines = MenuLines::new(menu);
            let running = self.orch.timer.state().is_running();
            let active = self.orch.timer.state().phase().is_some();
            let keys = self.orch.config.shortcuts.clone();
            let letter = |value: &String| shortcuts::menu_letter(&keys, value);

            let heading = format!("{} - {}", crate::APP_NAME, self.orch.tooltip());
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                ID_HEADING,
                wide(&keyless(&plain(&heading))).as_pcwstr(),
            );
            let _ = SetMenuDefaultItem(menu, 0, 1);
            set_menu_bitmap(menu, 0, crate::ui::menu_icon());
            lines.separator();
            if let Some(text) = self.lock_info() {
                lines.line(MF_STRING | MF_DISABLED, 0, &text, glyph::LOCK, None);
                lines.separator();
            }

            let shortcut = |configured: &str| -> String {
                if self.orch.config.hotkeys.enabled && hotkeys::parse(configured).is_some() {
                    configured.trim().to_string()
                } else {
                    String::new()
                }
            };
            let toggle_hotkey = shortcut(&self.orch.config.hotkeys.toggle);
            let skip_hotkey = shortcut(&self.orch.config.hotkeys.skip);

            let (toggle_verb, toggle_glyph, toggle_key) = match (active, running) {
                (false, _) => ("Start focus", glyph::PLAY, &keys.menu.start_focus),
                (true, true) => ("Pause", glyph::PAUSE, &keys.menu.pause),
                (true, false) => ("Resume", glyph::PLAY, &keys.menu.pause),
            };
            let toggle_label = if toggle_hotkey.is_empty() {
                format!("{toggle_verb}\tClick")
            } else {
                format!("{toggle_verb}\tClick  \u{2022}  {toggle_hotkey}")
            };
            lines.line(
                MF_STRING,
                ID_TOGGLE,
                &toggle_label,
                toggle_glyph,
                letter(toggle_key),
            );
            if active {
                let skip_label = if skip_hotkey.is_empty() {
                    "Skip to next".to_string()
                } else {
                    format!("Skip to next\t{skip_hotkey}")
                };
                lines.line(
                    MF_STRING,
                    ID_SKIP,
                    &skip_label,
                    glyph::NEXT,
                    letter(&keys.menu.skip),
                );
                lines.line(
                    MF_STRING,
                    ID_STOP,
                    "Stop",
                    glyph::STOP,
                    letter(&keys.menu.stop),
                );
                lines.separator();
                lines.line(
                    MF_STRING,
                    ID_START_FOCUS,
                    "Start focus",
                    glyph::FOCUS,
                    letter(&keys.menu.start_focus),
                );
            }
            lines.line(
                MF_STRING,
                ID_START_BREAK,
                "Start break",
                glyph::BREAK,
                letter(&keys.menu.start_break),
            );

            lines.separator();
            let mut preset_lines = None;
            if let Ok(sub) = CreatePopupMenu() {
                let mut sub_lines = MenuLines::new(sub);
                let active_name = self.orch.config.preset().name;
                for (i, p) in self.orch.config.presets.iter().enumerate() {
                    let mut flags = MF_STRING;
                    if p.name == active_name {
                        flags |= MF_CHECKED;
                    }
                    let digit =
                        char::from_digit(i as u32 + 1, 10).filter(|_| keys.enabled && i < 9);
                    let label = match digit {
                        Some(d) => format!("{d}  {}", plain(&p.name)),
                        None => plain(&p.name),
                    };
                    let _ = AppendMenuW(
                        sub,
                        flags,
                        ID_PRESET_BASE + i,
                        wide(&keyless(&label)).as_pcwstr(),
                    );
                    if let Some(d) = digit {
                        sub_lines.keys.push((d, i as u32));
                    }
                }
                lines.line(
                    MF_POPUP,
                    sub.0 as usize,
                    &format!("Preset: {}", plain(&active_name)),
                    glyph::PRESET,
                    letter(&keys.menu.preset),
                );
                preset_lines = Some(sub_lines);
            }

            let status = match self.orch.dnd_note() {
                Some(note) => note.to_string(),
                None => {
                    let s = self.orch.dnd_status();
                    let mut c = s.chars();
                    match c.next() {
                        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                        None => s.to_string(),
                    }
                }
            };
            lines.line(
                MF_STRING | MF_DISABLED,
                0,
                &plain(&status),
                glyph::QUIET,
                None,
            );
            self.append_lock_menu(&mut lines);

            lines.separator();
            let mini_label = if self.mini_hwnd.is_some() {
                "Hide timer window"
            } else {
                "Show timer window"
            };
            lines.line(
                MF_STRING,
                ID_HIDE_MINI,
                mini_label,
                glyph::WINDOW,
                letter(&keys.menu.timer_window),
            );
            if self.mini_hwnd.is_some() {
                lines.line(
                    MF_STRING,
                    ID_RESET_MINI,
                    "Reset window size",
                    glyph::RESET,
                    letter(&keys.menu.reset_window),
                );
            }
            lines.line(
                MF_STRING,
                ID_SETTINGS,
                "Settings...",
                glyph::SETTINGS,
                letter(&keys.menu.settings),
            );
            lines.line(
                MF_STRING,
                ID_EXIT,
                "Exit",
                glyph::EXIT,
                letter(&keys.menu.exit),
            );

            self.menu_keys = lines.keys_of_menu();
            if let Some(sub_lines) = preset_lines {
                self.menu_keys.extend(sub_lines.keys_of_menu());
            }

            let mut pt = Default::default();
            let _ = GetCursorPos(&mut pt);

            let _ = SetForegroundWindow(self.hwnd);
            self.menu_open = true;
            let _ = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                None,
                self.hwnd,
                None,
            );
            self.menu_open = false;
            self.menu_keys.clear();
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }

    /// The tray menu line chosen by a key pressed while the menu is open, as
    /// the answer `WM_MENUCHAR` expects, or `None` if no line has that key.
    ///
    /// The menu's lines carry no `&` of their own: Windows would underline
    /// such a letter only when the menu was opened from the keyboard, and it
    /// would tie each line to a letter of its text.
    fn menu_key(&self, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let typed = char::from_u32((wparam.0 & 0xFFFF) as u32)?.to_ascii_uppercase();
        let (_, _, position) = self
            .menu_keys
            .iter()
            .find(|(menu, key, _)| *menu == lparam.0 && *key == typed)?;
        Some(LRESULT(((MNC_EXECUTE as isize) << 16) | *position as isize))
    }

    /// A key pressed in the compact timer window. Returns whether it was the
    /// window's start and pause shortcut.
    pub fn mini_key(&mut self, vk: u32) -> bool {
        let keys = &self.orch.config.shortcuts;
        if !shortcuts::pressed(keys, &keys.timer_window.start_pause, vk) {
            return false;
        }
        self.mini_clicked();
        true
    }

    fn on_menu(&mut self, id: usize) {
        if crate::ui::confirm::is_open() {
            return;
        }
        match id {
            ID_TOGGLE => self.handle_command(&Command::Toggle),
            ID_START_FOCUS => self.handle_command(&Command::StartFocus),
            ID_START_BREAK => self.handle_command(&Command::StartBreak),
            ID_STOP => self.handle_command(&Command::Stop),
            ID_SKIP => self.handle_command(&Command::Skip),
            ID_HIDE_MINI if self.mini_hwnd.is_some() && self.orch.strict_in_force() => {
                let refusal = self.orch.hide_refusal();
                self.apply_events(refusal.into_iter().collect());
            }
            ID_HIDE_MINI => {
                self.orch.config.display.mini_window = !self.orch.config.display.mini_window;
                let _ = self.orch.config.save();
                self.sync_mini_window();
            }
            ID_RESET_MINI => self.reset_mini_window(),
            ID_SETTINGS => self.open_settings(),
            ID_EXIT => self.request_exit(),
            ID_LOCK_POSTPONE | ID_LOCK_SKIP | ID_LOCK_SKIP_LATE | ID_LOCK_END | ID_LOCK_ONCE => {
                self.run_lock_action(id, self.menu_lock_key)
            }
            ID_DAILY_KEEP => self.keep_edited_daily_lock(),
            n if (ID_DAILY_DELETE..ID_DAILY_DELETE + MAX_DAILY_LOCKS).contains(&n) => {
                if let Some(id) = self
                    .orch
                    .config
                    .lock
                    .daily
                    .get(n - ID_DAILY_DELETE)
                    .map(|d| d.id)
                {
                    self.delete_daily_lock(id);
                }
            }
            n if n > ID_LOCK_POSTPONE_BY && n < ID_PRESET_BASE => {
                let minutes = (n - ID_LOCK_POSTPONE_BY) as i64;
                let events = self.orch.postpone_lock(self.menu_lock_key, Some(minutes));
                self.apply_events(events);
            }
            n if n >= ID_PRESET_BASE => {
                let i = n - ID_PRESET_BASE;
                if let Some(p) = self.orch.config.presets.get(i) {
                    let name = p.name.clone();
                    self.handle_command(&Command::Preset(name));
                }
            }
            _ => {}
        }
    }

    fn open_settings(&mut self) {
        if crate::ui::confirm::is_open() {
            return;
        }
        if let Some(h) = self.settings_hwnd {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
            return;
        }
        self.settings_hwnd = crate::ui::settings::open(self.hwnd, self as *mut App);
        self.refresh();
    }

    /// Called by the settings window when the user saves.
    pub fn apply_config(&mut self, new: Config) {
        match self.apply_config_quietly(new) {
            Ok(false) => {}
            Ok(true) => self.notices.push_back((
                "Some changes start later".into(),
                "The coming lock is past its cutoff, so some of your changes to it, \
                 such as a new time, start with the lock after it. Everything else \
                 applies now."
                    .into(),
            )),
            Err(e) => self.notices.push_back((
                "Settings not saved".into(),
                format!("Your changes apply until the app closes. {e}"),
            )),
        }
    }

    /// Save and apply new settings. True when a change to the coming lock
    /// starts only with the lock after it; an error when the file could not
    /// be written, though the settings still apply until the app closes.
    fn apply_config_quietly(&mut self, new: Config) -> std::io::Result<bool> {
        let deferred = self.orch.replace_config(new);
        let saved = self.orch.config.save();
        self.register_hotkeys();
        self.sync_mini_window();
        self.last_visual = None;
        self.refresh();
        saved.map(|()| deferred)
    }

    /// Run the menu command `id` once the current message is handled, as
    /// Settings does for its daily-lock buttons so that the lock panel does
    /// not open inside its window procedure.
    pub fn post_command(&self, id: usize) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_COMMAND, WPARAM(id), LPARAM(0));
        }
    }

    pub fn config(&self) -> &Config {
        &self.orch.config
    }

    pub fn on_settings_closed(&mut self) {
        self.settings_hwnd = None;
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let app = &mut *ptr;

    if msg == app.taskbar_created_msg {
        app.tray.forget();
        app.mute_tray.forget();
        app.mute_icon = None;
        app.last_visual = None;
        app.refresh();
        return LRESULT(0);
    }

    match msg {
        WM_TRAY => {
            let indicator = wparam.0 as u32 == MUTE_TRAY_ID;
            match lparam.0 as u32 {
                WM_LBUTTONUP if indicator => app.show_menu(),
                WM_LBUTTONUP => app.handle_command(&Command::Toggle),
                WM_RBUTTONUP | WM_CONTEXTMENU => app.show_menu(),
                WM_LBUTTONDBLCLK => app.open_settings(),
                _ => {}
            }
            LRESULT(0)
        }

        WM_COMMAND => {
            app.on_menu(wparam.0 & 0xFFFF);
            LRESULT(0)
        }

        WM_TIMER => {
            if wparam.0 == TIMER_ID {
                if !app.orch.has_lock_reports() {
                    app.orch.set_lock_reports(crate::os::lock::register(hwnd));
                }
                let events = app.orch.tick();
                app.apply_events(events);
                app.perform_overdue_lock();
            }
            LRESULT(0)
        }

        WM_MENUCHAR => match app.menu_key(wparam, lparam) {
            Some(chosen) => chosen,
            None => DefWindowProcW(hwnd, msg, wparam, lparam),
        },

        WM_HOTKEY
            if app
                .settings_hwnd
                .is_some_and(|s| crate::ui::settings::record_hotkey(s, lparam)) =>
        {
            LRESULT(0)
        }
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HOTKEY_TOGGLE => app.handle_command(&Command::Toggle),
                HOTKEY_SKIP => app.handle_command(&Command::Skip),
                _ => {}
            }
            LRESULT(0)
        }

        WM_DND_REPORT => {
            let events = app.orch.collect_dnd_reports();
            app.apply_events(events);
            LRESULT(0)
        }

        msg if msg == crate::ui::alert::WM_ALERT_CLOSED => {
            app.alert_closed(HWND(wparam.0 as *mut std::ffi::c_void), lparam.0 as u32);
            LRESULT(0)
        }

        WM_LOCK_CARD => {
            app.lock_card_clicked(wparam.0, HWND(lparam.0 as *mut c_void));
            LRESULT(0)
        }

        WM_FORWARDED => {
            app.run_forwarded();
            LRESULT(0)
        }

        crate::ui::lock_hover::WM_LOCK_HOVER => {
            app.lock_hover_clicked(wparam.0, HWND(lparam.0 as *mut c_void));
            LRESULT(0)
        }

        crate::ui::lock_hover::WM_LOCK_HOVER_CLOSED => {
            app.lock_hover_closed(HWND(lparam.0 as *mut c_void));
            LRESULT(0)
        }

        WM_WTSSESSION_CHANGE => {
            let events = app.orch.note_session(wparam.0 as u32, lparam.0 as u32);
            app.apply_events(events);
            LRESULT(0)
        }

        WM_TIMECHANGE => {
            app.orch.note_time_change();
            LRESULT(0)
        }

        WM_POWERBROADCAST => {
            let ev = wparam.0 as u32;
            if ev == PBT_APMRESUMEAUTOMATIC || ev == PBT_APMRESUMESUSPEND {
                app.orch.refresh_session();
                let events = app.orch.tick();
                app.apply_events(events);
            }
            LRESULT(1)
        }

        WM_COPYDATA => {
            let cds = lparam.0 as *const COPYDATASTRUCT;
            if !cds.is_null() && !(*cds).lpData.is_null() {
                let bytes =
                    std::slice::from_raw_parts((*cds).lpData as *const u8, (*cds).cbData as usize);
                if let Ok(text) = std::str::from_utf8(bytes) {
                    if let Some(cmd) = Command::decode(text) {
                        let reply_to =
                            ((*cds).dwData != 0).then(|| HWND((*cds).dwData as *mut c_void));
                        app.forwarded.push_back((cmd, reply_to));
                        let _ = PostMessageW(Some(hwnd), WM_FORWARDED, WPARAM(0), LPARAM(0));
                        if reply_to.is_some() {
                            return LRESULT(crate::cli::WILL_ANSWER);
                        }
                    }
                }
            }
            LRESULT(1)
        }

        WM_DESTROY => {
            crate::os::lock::unregister(hwnd);
            app.mini_geometry_changed();
            session::save(&app.orch.timer);
            app.orch.save_lock();
            crate::audit::log_stop();
            app.tray.remove();
            app.mute_tray.remove();
            PostQuitMessage(0);
            LRESULT(0)
        }

        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// The icon-font glyphs shown beside the tray menu's lines. They match the
/// icons of the settings window where the two show the same thing.
mod glyph {
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const NEXT: &str = "\u{E893}";
    pub const STOP: &str = "\u{E71A}";
    pub const FOCUS: &str = "\u{E916}";
    pub const BREAK: &str = "\u{EC32}";
    pub const PRESET: &str = "\u{E8FD}";
    pub const QUIET: &str = "\u{E708}";
    pub const LOCK: &str = "\u{E72E}";
    pub const UNLOCK: &str = "\u{E785}";
    pub const POSTPONE: &str = "\u{E823}";
    pub const SKIP_LOCK: &str = "\u{E711}";
    pub const WINDOW: &str = "\u{E7F4}";
    pub const RESET: &str = "\u{E72C}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const EXIT: &str = "\u{E7E8}";
}

/// Colour of the glyphs beside lines that cannot be chosen, matching the grey
/// Windows draws their text in.
const MENU_INFO: u32 = 0x6D6D6D;

/// A menu being filled, with the key that chooses each of its lines while it
/// is open.
struct MenuLines {
    menu: HMENU,
    /// A key and the position of the line it chooses.
    keys: Vec<(char, u32)>,
}

impl MenuLines {
    fn new(menu: HMENU) -> Self {
        MenuLines {
            menu,
            keys: Vec::new(),
        }
    }

    /// Add a line with `glyph` in the icon column. Lines that cannot be chosen
    /// get a grey glyph to go with their grey text, and no key. A line's key
    /// is shown first in the shortcut column, before anything already after a
    /// tab in `text`.
    unsafe fn line(
        &mut self,
        flags: MENU_ITEM_FLAGS,
        id: usize,
        text: &str,
        glyph: &str,
        key: Option<char>,
    ) {
        let inert = flags.0 & (MF_GRAYED.0 | MF_DISABLED.0) != 0;
        let key = key.filter(|_| !inert);
        let text = match key {
            Some(key) => match text.split_once('\t') {
                Some((label, shortcuts)) => format!("{label}\t{key}  \u{2022}  {shortcuts}"),
                None => format!("{text}\t{key}"),
            },
            None => text.to_string(),
        };
        let _ = AppendMenuW(self.menu, flags, id, wide(&keyless(&text)).as_pcwstr());
        let position = GetMenuItemCount(Some(self.menu)) - 1;
        if position < 0 {
            return;
        }
        if let Some(key) = key {
            self.keys.push((key, position as u32));
        }
        let colour = if inert {
            MENU_INFO
        } else {
            crate::ui::fluent::TEXT
        };
        set_menu_bitmap(
            self.menu,
            position as u32,
            crate::ui::fluent::glyph_bitmap(glyph, colour),
        );
    }

    unsafe fn separator(&self) {
        let _ = AppendMenuW(self.menu, MF_SEPARATOR, 0, PCWSTR::null());
    }

    /// The keys of this menu, labelled with the menu they belong to, the way
    /// `WM_MENUCHAR` names it.
    fn keys_of_menu(&self) -> Vec<(isize, char, u32)> {
        let menu = self.menu.0 as isize;
        self.keys.iter().map(|&(k, p)| (menu, k, p)).collect()
    }
}

/// Every length a lock at `lock` can be postponed by, with the lock time
/// each gives.
fn postpone_lines(longest: i64, lock: i64) -> Vec<crate::ui::postpone_list::Line> {
    crate::lock::settings::postpone_lengths(longest)
        .into_iter()
        .map(|minutes| crate::ui::postpone_list::Line {
            minutes,
            until: crate::os::localtime::format_bare(lock + minutes * 60_000),
            main: minutes == longest,
        })
        .collect()
}

/// A menu of every length a lock at `lock` can be postponed by, with the lock
/// time each gives and the longest in bold. Each line's id is
/// [`ID_LOCK_POSTPONE_BY`] plus its minutes.
unsafe fn postpone_menu(longest: i64, lock: i64) -> windows::core::Result<HMENU> {
    let menu = CreatePopupMenu()?;
    let lines = postpone_lines(longest, lock);
    for line in &lines {
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            ID_LOCK_POSTPONE_BY + line.minutes as usize,
            wide(&format!("{} min\t\u{2192} {}", line.minutes, line.until)).as_pcwstr(),
        );
    }
    let _ = SetMenuDefaultItem(menu, (lines.len() - 1) as u32, 1);
    Ok(menu)
}

/// What the end of the locked period means, on the hover card's timeline.
const UNTIL_ABOUT: &str = "unlocking before this locks it again";

/// A line of today's locks on the hover card. Only a daily lock still in the
/// schedule can be changed from it.
fn today_row(
    line: &crate::lock::Line,
    settings: &crate::lock::settings::LockSettings,
) -> crate::ui::lock_hover::TodayRow {
    use crate::lock::LineState;
    let daily = matches!(line.what, Kind::Daily { .. });
    let configured = match line.key {
        Key::Daily { id, .. } => settings.daily_lock(id).is_some(),
        _ => false,
    };
    let name = match &line.what {
        Kind::EndOfDay => "End of day".to_string(),
        Kind::OneOff { .. } => "One-off lock".to_string(),
        Kind::Daily { .. } => line.what.name().unwrap_or_default(),
    };
    let state = match line.state {
        LineState::Done => "Done",
        LineState::Skipped => "Skipped",
        LineState::Locked => "Locked now",
        LineState::Missed => "Missed",
        LineState::Next => "Next",
        LineState::Later => "",
    };
    let open = matches!(line.state, LineState::Next | LineState::Later);
    crate::ui::lock_hover::TodayRow {
        time: crate::os::localtime::format_instant(line.at),
        icon: line.what.glyph(),
        name,
        state: state.into(),
        now: matches!(line.state, LineState::Next | LineState::Locked),
        past: matches!(
            line.state,
            LineState::Done | LineState::Skipped | LineState::Missed
        ),
        edit: configured,
        skip: daily && open && line.can_skip,
    }
}

/// "Lunch: " before a menu line about a daily lock.
fn name_first(what: &Kind) -> String {
    match what {
        Kind::Daily { name, .. } => format!("{}: ", plain(name)),
        _ => String::new(),
    }
}

/// The title of the hover card for a lock not yet in force.
fn locks_at(what: &Kind, lock: i64) -> String {
    let at = format_when(lock, crate::os::lock::moment().wall);
    match what.name() {
        Some(name) => format!("{name} at {at}"),
        None => format!("PC locks at {at}"),
    }
}

fn span(ms: i64) -> String {
    let minutes = (ms.max(0) + 59_999) / 60_000;
    match minutes {
        0..=59 => format!("{minutes} min"),
        _ if minutes % 60 == 0 => format!("{} h", minutes / 60),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

/// `text` as a menu shows it, without an `&` turning the next letter into
/// the line's access key.
fn plain(text: &str) -> String {
    text.replace('&', "&&")
}

/// `text` with an invisible access key that no key can type.
///
/// A menu line without an access key is chosen by its first letter, which
/// would make removed or changed shortcuts still work. With this, every key
/// pressed in the menu reaches `WM_MENUCHAR`, where only the configured ones
/// are honoured.
fn keyless(text: &str) -> String {
    format!("&\u{200B}{text}")
}

/// Put `bitmap` in the icon column of the menu line at `position`.
unsafe fn set_menu_bitmap(
    menu: HMENU,
    position: u32,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
) {
    let info = MENUITEMINFOW {
        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_BITMAP,
        hbmpItem: bitmap,
        ..Default::default()
    };
    let _ = SetMenuItemInfoW(menu, position, true, &info);
}
