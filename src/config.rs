//! Human-readable configuration, persisted as TOML.
//!
//! Location: `%APPDATA%\taskbar-focus\config.toml` (resolved via
//! `SHGetKnownFolderPath(FOLDERID_RoamingAppData)`, never hardcoded), so the
//! file is easy to back up, diff or sync.
//!
//! Every field carries a `#[serde(default)]`, which means a hand-edited file
//! that is missing keys - or was written by an older version - still loads.
//! Unknown keys are preserved-by-ignoring rather than being an error, so a
//! newer config does not break an older binary.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

use crate::lock::settings::LockSettings;
use crate::timer::{Phase, Plan};

/// A debug build keeps its own files, so development never touches the
/// settings of an installed copy.
pub const APP_DIR: &str = if cfg!(debug_assertions) {
    "taskbar-focus-dev"
} else {
    "taskbar-focus"
};
pub const CONFIG_FILE: &str = "config.toml";

/// A named set of durations the user can switch between.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Preset {
    pub name: String,
    pub focus_minutes: f64,
    pub short_break_minutes: f64,
    pub long_break_minutes: f64,
    #[serde(default = "default_sessions")]
    pub sessions_before_long_break: u32,
}

fn default_sessions() -> u32 {
    4
}

/// A one-off lock kept under a name, set again with one press from the lock
/// panel or the tray menu.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedLock {
    pub name: String,
    /// Minutes until the PC locks.
    pub lead_minutes: i64,
    /// Minutes the PC stays locked.
    pub locked_minutes: i64,
    #[serde(default)]
    pub strict: bool,
    /// An emoji shown before the name and as its tray menu icon; empty for
    /// none.
    #[serde(default)]
    pub emoji: String,
}

/// The most saved locks there can be: as many as fit across the lock panel.
pub const MAX_SAVED_LOCKS: usize = 4;
/// The longest name a saved lock can have, in characters.
pub const SAVED_LOCK_NAME_MAX: usize = 20;
/// The most characters a saved lock's emoji can hold. One emoji can take
/// several, joined into one picture or given a skin tone.
pub const SAVED_LOCK_EMOJI_MAX: usize = 8;

/// Whether `ch` can be part of an emoji: a pictograph, symbol or enclosed
/// character Windows' emoji panel offers, a regional indicator or skin tone,
/// or the joiners, selectors and keycap mark that combine them.
pub fn is_emoji_part(ch: char) -> bool {
    matches!(ch as u32,
        0x1F000..=0x1FAFF
            | 0x2190..=0x21FF
            | 0x2300..=0x23FF
            | 0x2460..=0x27BF
            | 0x2934..=0x2935
            | 0x2B00..=0x2BFF
            | 0x00A9
            | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x200D
            | 0x20E3
            | 0xFE0F
            | 0xE0020..=0xE007F)
}

/// Whether `ch` is the key of a keycap emoji such as 1️⃣, which is that key
/// followed by a selector and the keycap mark.
pub fn is_keycap_key(ch: char) -> bool {
    matches!(ch, '0'..='9' | '#' | '*')
}

/// The emoji of `typed`, or `None` when it holds anything else or more than
/// [`SAVED_LOCK_EMOJI_MAX`] characters.
pub fn clean_emoji(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let chars: Vec<char> = typed.chars().collect();
    let keycap = |i: usize| {
        is_keycap_key(chars[i]) && matches!(chars.get(i + 1), Some('\u{FE0F}' | '\u{20E3}'))
    };
    let emoji = (0..chars.len()).all(|i| is_emoji_part(chars[i]) || keycap(i));
    (emoji && chars.len() <= SAVED_LOCK_EMOJI_MAX).then(|| typed.to_string())
}

impl SavedLock {
    /// Whether setting it needs a second thought: it either can't be
    /// cancelled once set, being due within the cutoff, or it is strict.
    pub fn needs_confirming(&self) -> bool {
        self.strict || self.lead_minutes * 60_000 <= crate::lock::ONE_OFF_CUTOFF
    }
}

fn default_saved_locks() -> Vec<SavedLock> {
    vec![
        SavedLock {
            name: "Rest eyes".into(),
            lead_minutes: 1,
            locked_minutes: 2,
            strict: false,
            emoji: "\u{1F440}".into(),
        },
        SavedLock {
            name: "Lunch".into(),
            lead_minutes: 10,
            locked_minutes: 30,
            strict: false,
            emoji: "\u{1F37D}".into(),
        },
    ]
}

/// Saved locks as the app can use them: named, within the one-off ranges and
/// no more than [`MAX_SAVED_LOCKS`], whatever a hand-edited file says.
pub fn clean_saved_locks(locks: &mut Vec<SavedLock>) {
    let (lead, locked) = (crate::lock::ONE_OFF_LEAD, crate::lock::ONE_OFF_LOCKED);
    locks.retain_mut(|l| {
        l.name = l.name.trim().chars().take(SAVED_LOCK_NAME_MAX).collect();
        l.lead_minutes = l.lead_minutes.clamp(lead.0, lead.1);
        l.locked_minutes = l.locked_minutes.clamp(locked.0, locked.1);
        l.emoji = clean_emoji(&l.emoji).unwrap_or_default();
        !l.name.is_empty()
    });
    locks.truncate(MAX_SAVED_LOCKS);
}

impl Preset {
    pub fn duration_of(&self, phase: Phase) -> Duration {
        let mins = match phase {
            Phase::Focus => self.focus_minutes,
            Phase::ShortBreak => self.short_break_minutes,
            Phase::LongBreak => self.long_break_minutes,
        };

        Duration::from_secs_f64(if mins.is_finite() && mins > 0.0 {
            mins * 60.0
        } else {
            60.0
        })
    }
}

fn default_presets() -> Vec<Preset> {
    vec![
        Preset {
            name: "Pomodoro 25/5".into(),
            focus_minutes: 25.0,
            short_break_minutes: 5.0,
            long_break_minutes: 15.0,
            sessions_before_long_break: 4,
        },
        Preset {
            name: "Deep Work 90/15".into(),
            focus_minutes: 90.0,
            short_break_minutes: 15.0,
            long_break_minutes: 30.0,
            sessions_before_long_break: 2,
        },
        Preset {
            name: "Short 15/3".into(),
            focus_minutes: 15.0,
            short_break_minutes: 3.0,
            long_break_minutes: 10.0,
            sessions_before_long_break: 4,
        },
    ]
}

/// What to do with a running timer when the machine wakes from sleep.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum WakePolicy {
    /// Subtract the time spent asleep - a 25 minute session started before a
    /// 2 hour nap is simply over.
    #[default]
    CountSleep,
    /// Pretend the machine never slept and keep the remaining time.
    IgnoreSleep,
    /// Pause and let the user decide.
    Pause,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Behavior {
    pub sequence_enabled: bool,
    pub auto_start_break: bool,
    pub auto_start_focus: bool,
    /// After a long break ends, start a new focus session (another cycle).
    pub repeat_cycles: bool,
    /// Require confirmation before stopping or skipping a *focus* session.
    pub strict_focus: bool,
    /// Re-arm an interrupted session when the app restarts.
    pub restore_session_on_restart: bool,
    pub wake_policy: WakePolicy,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            sequence_enabled: true,
            auto_start_break: true,
            auto_start_focus: true,
            repeat_cycles: true,
            strict_focus: false,
            restore_session_on_restart: false,
            wake_policy: WakePolicy::IgnoreSleep,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DndSettings {
    /// Turn Do Not Disturb on for focus and off again for breaks.
    ///
    /// "On" means the `PriorityOnly` quiet-hours profile - exactly what the
    /// Windows UI calls "Do not disturb" - so the user's own priority apps and
    /// contacts still get through. There is deliberately no profile choice
    /// here; see `os::dnd::profile` for why.
    /// Restoring the previous state afterwards, and restarting the notification
    /// service so Windows notices the change, are not choices: the first is
    /// simply correct, and the second is what makes the feature work at all.
    /// Offering them as switches invited people to turn the feature off without
    /// realising it.
    pub enabled: bool,

    /// Leave Do Not Disturb on through short breaks; only a long break releases
    /// it. Off by default, so any break unmutes.
    pub keep_on_short_break: bool,

    /// Show the mark as a separate notification-area icon while muted, as
    /// close to Windows' own indicator as an ordinary program can get: its own
    /// icon beside the clock, present only while muted.
    ///
    /// The timer tray icon remains dedicated to progress because it cannot show
    /// both clearly at sixteen pixels; see `ui::icon`.
    pub mute_tray_icon: bool,

    /// Draw the mark beside the countdown in the compact timer window.
    pub mute_window: bool,
}

impl Default for DndSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            keep_on_short_break: false,
            mute_tray_icon: true,
            mute_window: true,
        }
    }
}

impl DndSettings {
    /// Whether any muted-state indicator is enabled.
    pub fn wants_indicator(&self) -> bool {
        self.mute_tray_icon || self.mute_window
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Display {
    /// Show the compact timer window: a small, resizable, always-visible
    /// readout of the countdown. More reliable than the taskbar title trick,
    /// and it can be shrunk to roughly the height of a taskbar button.
    pub mini_window: bool,

    /// Keep the compact window above other windows.
    pub always_on_top: bool,

    /// Saved position and size of the compact window: `[x, y, width, height]`.
    /// Absent until the user has moved or resized it.
    pub mini_geometry: Option<[i32; 4]>,
}

impl Default for Display {
    fn default() -> Self {
        Self {
            mini_window: true,
            // On by default. The Windows taskbar is itself a top-most window,
            // so without this the compact window sinks behind it and cannot be
            // parked over the taskbar at all.
            always_on_top: true,
            mini_geometry: None,
        }
    }
}

/// Per-event toggles shared by notifications and sounds.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EventToggles {
    pub focus_start: bool,
    pub focus_end: bool,
    pub break_start: bool,
    pub break_end: bool,
}

impl Default for EventToggles {
    fn default() -> Self {
        Self {
            focus_start: true,
            focus_end: true,
            break_start: true,
            break_end: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Notifications {
    pub enabled: bool,
    pub events: EventToggles,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            enabled: true,
            events: EventToggles::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Sounds {
    /// Global mute, independent of the per-event switches.
    pub muted: bool,
    pub events: EventToggles,
}

/// Duration presets for the screen flash.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LengthPreset {
    Short,
    #[default]
    Normal,
    Long,
    ExtraLong,
}

impl LengthPreset {
    pub fn flash_pulses(self) -> u32 {
        self.flash_timing().0
    }

    pub fn flash_ms(self) -> u32 {
        self.flash_timing().1
    }

    fn flash_timing(self) -> (u32, u32) {
        match self {
            Self::Short => (2, 110),
            Self::Normal => (3, 160),
            Self::Long => (5, 240),
            Self::ExtraLong => (8, 320),
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Short => 0,
            Self::Normal => 1,
            Self::Long => 2,
            Self::ExtraLong => 3,
        }
    }

    pub fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Short,
            2 => Self::Long,
            3 => Self::ExtraLong,
            _ => Self::Normal,
        }
    }
}

/// How to draw attention when a focus or break interval completes.
///
/// Each channel is independent, so toast, overlay and flash can be combined.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Alerts {
    /// Show an Action Centre tray toast.
    pub toast: bool,
    /// Show a large centred card on the active monitor.
    pub overlay: bool,
    /// Pulse a brief colour flash across every monitor.
    pub flash: bool,
    /// Keep the overlay until the user clicks Dismiss, and pause the timer
    /// while it is open.
    pub require_dismiss: bool,
    /// Seconds before the overlay closes itself when `require_dismiss` is off.
    pub auto_dismiss_secs: u32,
    /// How many pulses, and how long each one lasts.
    pub flash_length: LengthPreset,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            toast: true,
            overlay: false,
            flash: false,
            require_dismiss: false,
            auto_dismiss_secs: 8,
            flash_length: LengthPreset::default(),
        }
    }
}

impl Alerts {
    pub fn wants_visual(&self) -> bool {
        self.overlay || self.flash
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub enabled: bool,
    /// Accelerator strings like "Ctrl+Alt+F"; empty disables that binding.
    pub toggle: String,
    pub skip: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            enabled: true,
            toggle: "Ctrl+Alt+F".into(),
            skip: "Ctrl+Alt+B".into(),
        }
    }
}

/// Keys that work only inside the app's own menu and windows, unlike the
/// global [`Hotkeys`]. An empty value removes that one shortcut.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcuts {
    pub enabled: bool,
    pub menu: MenuKeys,
    pub timer_window: TimerWindowKeys,
    pub settings: SettingsKeys,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            enabled: true,
            menu: MenuKeys::default(),
            timer_window: TimerWindowKeys::default(),
            settings: SettingsKeys::default(),
        }
    }
}

/// One letter or digit for each line of the tray menu, chosen by pressing it
/// while the menu is open.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuKeys {
    pub start_focus: String,
    pub pause: String,
    pub skip: String,
    pub stop: String,
    pub start_break: String,
    pub preset: String,
    pub lock_in: String,
    pub postpone_lock: String,
    pub skip_lock: String,
    pub end_lock: String,
    pub timer_window: String,
    pub reset_window: String,
    pub settings: String,
    pub exit: String,
}

impl MenuKeys {
    /// Clear the "Lock in..." key when another line already has it, as it can
    /// in a file written before that line existed, where it takes its default.
    fn free_lock_in(&mut self) {
        let others = [
            &self.start_focus,
            &self.pause,
            &self.skip,
            &self.stop,
            &self.start_break,
            &self.preset,
            &self.postpone_lock,
            &self.skip_lock,
            &self.end_lock,
            &self.timer_window,
            &self.reset_window,
            &self.settings,
            &self.exit,
        ];
        let taken = |k: &&String| k.trim().eq_ignore_ascii_case(self.lock_in.trim());
        if !self.lock_in.trim().is_empty() && others.iter().any(taken) {
            self.lock_in.clear();
        }
    }
}

impl Default for MenuKeys {
    fn default() -> Self {
        Self {
            start_focus: "F".into(),
            pause: "P".into(),
            skip: "N".into(),
            stop: "T".into(),
            start_break: "B".into(),
            preset: "E".into(),
            lock_in: "K".into(),
            postpone_lock: "O".into(),
            skip_lock: "L".into(),
            end_lock: "D".into(),
            timer_window: "W".into(),
            reset_window: "Z".into(),
            settings: "S".into(),
            exit: "X".into(),
        }
    }
}

/// Keys of the compact timer window, like "Space".
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TimerWindowKeys {
    pub start_pause: String,
}

impl Default for TimerWindowKeys {
    fn default() -> Self {
        Self {
            start_pause: "Space".into(),
        }
    }
}

/// Keys of the settings window, like "Ctrl+K".
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsKeys {
    pub search: String,
    pub save: String,
    pub close: String,
    pub next_page: String,
    pub previous_page: String,
}

impl Default for SettingsKeys {
    fn default() -> Self {
        Self {
            search: "Ctrl+K".into(),
            save: "Ctrl+S".into(),
            close: "Esc".into(),
            next_page: "Ctrl+Tab".into(),
            previous_page: "Ctrl+Shift+Tab".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub active_preset: String,
    pub presets: Vec<Preset>,
    pub behavior: Behavior,
    pub dnd: DndSettings,
    pub display: Display,
    pub notifications: Notifications,
    pub alerts: Alerts,
    pub sounds: Sounds,
    pub hotkeys: Hotkeys,
    pub shortcuts: Shortcuts,
    pub lock: LockSettings,
    pub saved_locks: Vec<SavedLock>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            active_preset: "Pomodoro 25/5".into(),
            presets: default_presets(),
            behavior: Behavior::default(),
            dnd: DndSettings::default(),
            display: Display::default(),
            notifications: Notifications::default(),
            alerts: Alerts::default(),
            sounds: Sounds::default(),
            hotkeys: Hotkeys::default(),
            shortcuts: Shortcuts::default(),
            lock: LockSettings::default(),
            saved_locks: default_saved_locks(),
        }
    }
}

impl Config {
    /// The preset named by `active_preset`, falling back to the first one and
    /// finally to a built-in, so a bad name in the file can never panic.
    pub fn preset(&self) -> Preset {
        self.presets
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&self.active_preset))
            .or_else(|| self.presets.first())
            .cloned()
            .unwrap_or_else(|| default_presets().remove(0))
    }

    /// Project the config into the pure timer's view of the world.
    pub fn plan(&self) -> Plan {
        let p = self.preset();
        Plan {
            focus: p.duration_of(Phase::Focus),
            short_break: p.duration_of(Phase::ShortBreak),
            long_break: p.duration_of(Phase::LongBreak),
            sessions_before_long_break: p.sessions_before_long_break.max(1),
            sequence_enabled: self.behavior.sequence_enabled,
            auto_start_break: self.behavior.auto_start_break,
            auto_start_focus: self.behavior.auto_start_focus,
            repeat_cycles: self.behavior.repeat_cycles,
        }
    }

    pub fn select_preset(&mut self, name: &str) -> bool {
        if let Some(p) = self
            .presets
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
        {
            self.active_preset = p.name.clone();
            true
        } else {
            false
        }
    }

    /// Load from disk, falling back to defaults when the file is absent or
    /// unparseable. A corrupt file is renamed rather than deleted so the user
    /// can recover whatever was in it.
    pub fn load() -> Self {
        Self::load_checked().0
    }

    /// [`Self::load`], and whether a file was there but could not be used. PC
    /// locks must not be turned off by that.
    pub fn load_checked() -> (Self, bool) {
        let path = match config_path() {
            Some(p) => p,
            None => return (Config::default(), false),
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                let there = e.kind() != std::io::ErrorKind::NotFound;
                return (Config::default(), there);
            }
        };
        match toml::from_str::<Config>(&text) {
            Ok(mut c) => {
                if c.presets.is_empty() {
                    c.presets = default_presets();
                }
                c.lock.clamp();
                clean_saved_locks(&mut c.saved_locks);
                c.shortcuts.menu.free_lock_in();
                (c, false)
            }
            Err(e) => {
                eprintln!(
                    "{}: {} is invalid ({e}); using defaults",
                    crate::APP_NAME,
                    path.display()
                );
                let _ = std::fs::rename(&path, path.with_extension("toml.bad"));
                (Config::default(), true)
            }
        }
    }

    /// The settings as the file has them, or defaults when there is no file.
    /// Unlike [`Self::load_checked`], a file that cannot be used is reported
    /// and left where it is, for a command line to say so.
    pub fn read() -> Result<Self, String> {
        let path = config_path().ok_or("The settings folder could not be found.")?;
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(format!("{} could not be read: {e}", path.display())),
        };
        let mut c = toml::from_str::<Config>(&text)
            .map_err(|e| format!("{} is not valid: {}", path.display(), e.message()))?;
        if c.presets.is_empty() {
            c.presets = default_presets();
        }
        c.lock.clamp();
        Ok(c)
    }

    /// Save atomically: write a sibling temp file then rename over the target,
    /// so a crash mid-write cannot leave a truncated config behind.
    pub fn save(&self) -> std::io::Result<()> {
        let path = config_path().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no config directory")
        })?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let text = format!(
            "# Taskbar Focus configuration.\n\
             # Edit freely - unknown or missing keys fall back to defaults.\n\
             # Durations are in minutes and may be fractional.\n\n{body}"
        );
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }
}

/// `%APPDATA%\taskbar-focus`, via the documented known-folder API.
pub fn app_dir() -> Option<PathBuf> {
    roaming_appdata().map(|d| d.join(APP_DIR))
}

pub fn config_path() -> Option<PathBuf> {
    app_dir().map(|d| d.join(CONFIG_FILE))
}

/// Has this user ever run the app before?
///
/// Used to make the first launch visible: a tray-only app that opens no window
/// is indistinguishable from one that failed to start, especially on Windows 11
/// where new tray icons are hidden in the overflow by default.
pub fn is_first_run() -> bool {
    !config_path().is_some_and(|p| p.exists())
}

#[cfg(windows)]
fn roaming_appdata() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
    };
    unsafe {
        let pw = SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None).ok()?;
        let s = pw.to_string().ok()?;
        CoTaskMemFree(Some(pw.0 as *const _));
        Some(PathBuf::from(s))
    }
}

#[cfg(not(windows))]
fn roaming_appdata() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_file_fills_in_defaults() {
        let text = r#"
            active_preset = "Deep Work 90/15"
            [behavior]
            strict_focus = true
        "#;
        let c: Config = toml::from_str(text).unwrap();
        assert!(c.behavior.strict_focus);
        assert!(
            c.behavior.sequence_enabled,
            "unspecified keys keep defaults"
        );
        assert!(c.dnd.enabled);

        assert_eq!(c.presets, default_presets());
        assert_eq!(c.plan().focus, Duration::from_secs(90 * 60));
    }

    #[test]
    fn nonsense_durations_are_clamped() {
        let p = Preset {
            name: "bad".into(),
            focus_minutes: -5.0,
            short_break_minutes: f64::NAN,
            long_break_minutes: 0.0,
            sessions_before_long_break: 0,
        };
        for ph in [Phase::Focus, Phase::ShortBreak, Phase::LongBreak] {
            assert_eq!(p.duration_of(ph), Duration::from_secs(60));
        }
    }
}
