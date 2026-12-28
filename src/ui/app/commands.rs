//! Commands from the command line, run in the app and answered.
//!
//! A second instance hands its command over with `WM_COPYDATA` and the handle
//! of a window to answer to. The command runs here as if chosen from the
//! menu, with the same confirmations and refusals, and the answer goes back
//! as a [`Reply`]: an exit code and the text to print. A refusal is then only
//! printed, not shown on screen as well; without anyone to answer, as for the
//! command the app was started with, it is shown as before.

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, SendMessageTimeoutW, SMTO_ABORTIFHUNG, WM_COPYDATA,
};

use super::App;
use crate::cli::{exit, Command};
use crate::config_keys::{self, START_WITH_WINDOWS};
use crate::lock::{Kind, Status};
use crate::orchestrator::UiEvent;
use crate::os::localtime::format_when;
use crate::timer::{Phase, State};

/// Why a command that changes a setting waits for the Settings window to
/// close: saving it would put back what it showed when it opened.
const SETTINGS_OPEN: &str =
    "The Settings window is open and would save over this change. Close it first.";

/// How a command went: an exit code from [`exit`] and the text to print.
pub struct Reply {
    pub code: i32,
    pub text: String,
}

impl Reply {
    fn ok(text: impl Into<String>) -> Self {
        Reply {
            code: exit::OK,
            text: text.into(),
        }
    }

    fn refused(text: impl Into<String>) -> Self {
        Reply {
            code: exit::REFUSED,
            text: text.into(),
        }
    }
}

/// Send `reply` to the window a command line is waiting on.
pub fn answer(to: HWND, reply: &Reply) {
    let text = reply.text.as_bytes();
    let cds = COPYDATASTRUCT {
        dwData: reply.code as usize,
        cbData: text.len() as u32,
        lpData: text.as_ptr() as *mut _,
    };
    unsafe {
        let _ = SendMessageTimeoutW(
            to,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&cds as *const _ as isize),
            SMTO_ABORTIFHUNG,
            5000,
            None,
        );
    }
}

/// Take the first refusal out of `events`, as the text to print.
fn take_refusal(events: &mut Vec<UiEvent>) -> Option<String> {
    let at = events
        .iter()
        .position(|e| matches!(e, UiEvent::Refused { .. }))?;
    match events.remove(at) {
        UiEvent::Refused { title, body } => Some(format!("{title}. {body}")),
        _ => None,
    }
}

impl App {
    /// Run a command from another instance, answering `reply_to` if it waits.
    pub(super) fn run_remote(&mut self, cmd: Command, reply_to: Option<HWND>) {
        let quiet = reply_to.is_some();
        let reply = self.run_command(&cmd, quiet);
        if let Some(to) = reply_to {
            answer(to, &reply);
        }
        if cmd == Command::Quit && reply.code == exit::OK {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }

    /// Carry out `cmd`. When `quiet`, a refusal is only in the reply.
    pub(super) fn run_command(&mut self, cmd: &Command, quiet: bool) -> Reply {
        if crate::ui::confirm::is_open() && !cmd.only_asks() {
            return Reply::refused("A confirmation is open on screen. Answer it first.");
        }
        match cmd {
            Command::StartFocus
            | Command::StartBreak
            | Command::Stop
            | Command::Pause
            | Command::Resume
            | Command::Toggle
            | Command::Skip
            | Command::Preset(_) => {
                if self.needs_confirmation(cmd) && !self.confirm(cmd) {
                    return Reply::refused("Kept going: the focus session continues.");
                }
                if !matches!(cmd, Command::Preset(_)) {
                    self.drop_alert();
                }
                let events = self.orch.dispatch(cmd);
                self.finish(events, quiet, |app| app.timer_line())
            }
            Command::PostponeLock(minutes) => {
                let events = self.orch.postpone_lock(None, *minutes);
                let reply = self.finish(events, quiet, |app| app.lock_line());
                self.lock_saved(reply)
            }
            Command::SkipLock => {
                let reply = self.skip_lock_from_cli(quiet);
                self.lock_saved(reply)
            }
            Command::LockIn {
                lead,
                locked,
                strict,
            } => {
                let events = self.orch.lock_once(*lead, *locked, *strict);
                let reply = self.finish(events, quiet, |app| app.lock_line());
                self.lock_saved(reply)
            }
            Command::EndLockedPeriod => {
                let reply = self.end_period_from_cli(quiet);
                self.lock_saved(reply)
            }
            Command::OpenSettings => {
                self.open_settings();
                Reply::ok("Settings window open")
            }
            Command::ShowTimer | Command::HideTimer if self.settings_hwnd.is_some() => {
                Reply::refused(SETTINGS_OPEN)
            }
            Command::ShowTimer => {
                if !self.orch.config.display.mini_window {
                    self.orch.config.display.mini_window = true;
                    let _ = self.orch.config.save();
                    self.sync_mini_window();
                    self.refresh();
                }
                Reply::ok("Timer window shown")
            }
            Command::HideTimer => {
                if self.mini_hwnd.is_some() {
                    if let Some(refusal) = self.orch.hide_refusal() {
                        return self.finish(vec![refusal], quiet, |_| String::new());
                    }
                }
                if self.orch.config.display.mini_window {
                    self.orch.config.display.mini_window = false;
                    let _ = self.orch.config.save();
                    self.sync_mini_window();
                    self.refresh();
                }
                Reply::ok("Timer window hidden")
            }
            Command::ResetTimer => {
                self.reset_mini_window();
                Reply::ok(match self.mini_hwnd {
                    Some(_) => "Timer window back to its default size and place",
                    None => "Timer window will open at its default size and place",
                })
            }
            Command::Status { json } => Reply::ok(match json {
                true => self.status_json(),
                false => self.status_text(),
            }),
            Command::ListSettings => Reply::ok(
                config_keys::list(&self.orch.config)
                    .into_iter()
                    .map(|(k, v)| format!("{k} = {v}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            Command::GetSetting(key) => match config_keys::get(&self.orch.config, key) {
                Ok(value) => Reply::ok(value),
                Err(e) => Reply {
                    code: exit::USAGE,
                    text: e.0,
                },
            },
            Command::SetSetting(key, value) => self.set_from_cli(key, value),
            Command::Quit => match self.orch.exit_refusal() {
                Some(refusal) => self.finish(vec![refusal], quiet, |_| String::new()),
                None => Reply::ok("Quitting"),
            },
            Command::Run | Command::Help | Command::Version | Command::Explain => {
                Reply::ok(String::new())
            }
        }
    }

    /// Apply `events` and answer with `done`, or with the refusal among them.
    fn finish(
        &mut self,
        mut events: Vec<UiEvent>,
        quiet: bool,
        done: impl FnOnce(&App) -> String,
    ) -> Reply {
        let refusal = match quiet {
            true => take_refusal(&mut events),
            false => events.iter().find_map(|e| match e {
                UiEvent::Refused { title, body } => Some(format!("{title}. {body}")),
                _ => None,
            }),
        };
        self.apply_events(events);
        match refusal {
            Some(why) => Reply::refused(why),
            None => Reply::ok(done(self)),
        }
    }

    /// `reply` to a PC lock command, turned into a failure when the lock state
    /// could not be saved, since the change would not survive a restart.
    fn lock_saved(&self, reply: Reply) -> Reply {
        if reply.code != exit::OK || !self.orch.lock_unsaved() {
            return reply;
        }
        Reply::refused(format!(
            "{}\nThe PC lock state could not be saved, so this is forgotten if the app restarts.",
            reply.text
        ))
    }

    fn skip_lock_from_cli(&mut self, quiet: bool) -> Reply {
        match self.orch.lock_status() {
            Status::Late { .. } => {
                let events = self.orch.skip_late_lock();
                return self.finish(events, quiet, |_| "PC lock skipped".into());
            }
            Status::Skipped { .. } => {
                return Reply::ok(format!("PC lock already skipped\n{}", self.lock_line()))
            }
            _ => {}
        }
        if !self.confirm_skip_lock() {
            return Reply::refused("Kept the lock.");
        }
        let events = self.orch.skip_lock(None);
        self.finish(events, quiet, |app| {
            format!("PC lock skipped\n{}", app.lock_line())
        })
    }

    fn end_period_from_cli(&mut self, quiet: bool) -> Reply {
        if !matches!(
            self.orch.lock_status(),
            Status::LockedUntil { can_end: true, .. }
        ) {
            let events = self.orch.end_locked_period();
            return self.finish(events, quiet, |_| "Locked period ended".into());
        }
        if !self.confirm_end_period() {
            return Reply::refused("Kept the locked period.");
        }
        let events = self.orch.end_locked_period();
        self.finish(events, quiet, |_| "Locked period ended".into())
    }

    fn set_from_cli(&mut self, key: &str, value: &str) -> Reply {
        if self.settings_hwnd.is_some() {
            return Reply::refused(SETTINGS_OPEN);
        }
        if key == START_WITH_WINDOWS {
            let Some(on) = config_keys::parse_bool(value) else {
                return Reply {
                    code: exit::USAGE,
                    text: format!(
                        "{key} takes true or false, not `{value}`\n  \
                         taskbar-focus.exe --set {key} true"
                    ),
                };
            };
            return match crate::os::autostart::set(on) {
                Ok(()) => Reply::ok(format!("{key} = {on}")),
                Err(e) => Reply::refused(format!("Start with Windows not changed. {e}")),
            };
        }
        let (changed, also) = match config_keys::set(&self.orch.config, key, value) {
            Ok(c) => c,
            Err(e) => {
                return Reply {
                    code: exit::USAGE,
                    text: e.0,
                }
            }
        };
        if config_keys::weakens_strict(&self.orch.config, &changed)
            && !self.confirm_strict_change(key, value)
        {
            return Reply::refused("Kept the strict setting.");
        }
        let deferred = match self.apply_config_quietly(changed) {
            Ok(deferred) => deferred,
            Err(e) => {
                return Reply::refused(format!(
                    "Settings not saved. The change applies until the app closes. {e}"
                ))
            }
        };
        let mut text = config_keys::describe(&self.orch.config, key, &also);
        if deferred {
            text.push_str(
                "\nThe coming lock is past its cutoff, so a change to it starts with the lock after it.",
            );
        }
        Reply::ok(text)
    }

    /// A command may not loosen strict mode without someone agreeing on screen,
    /// as stopping strict focus or skipping a strict lock would ask.
    fn confirm_strict_change(&mut self, key: &str, value: &str) -> bool {
        self.ask(&crate::ui::confirm::Question {
            eyebrow: "STRICT",
            title: "Change a strict setting?",
            body: &format!("A command asks to set {key} to {value}."),
            keep: "Keep it",
            action: "Change",
        })
    }

    /// One line on the timer, as `--status` starts.
    fn timer_line(&self) -> String {
        let state = self.orch.timer.state();
        let left = state
            .remaining()
            .map(crate::orchestrator::mmss)
            .unwrap_or_default();
        match state {
            State::Idle => "Timer: idle".into(),
            State::Running { phase, .. } => format!("Timer: {}, {left} left", phase.label()),
            State::Paused { phase, .. } => {
                format!("Timer: {} paused, {left} left", phase.label())
            }
        }
    }

    /// One line on the PC lock, as `--status` says it.
    fn lock_line(&self) -> String {
        let now = crate::os::lock::moment().wall;
        let when = |at: i64| format_when(at, now);
        let line = match self.orch.lock_status() {
            Status::Hidden => "none scheduled".into(),
            Status::Open {
                lock,
                cutoff,
                left,
                strict,
                what,
                ..
            } => format!(
                "{}locks at {}{}, cutoff {}, {left} postponement{} left{}",
                kind_prefix(&what),
                when(lock),
                for_minutes(&what),
                when(cutoff),
                if left == 1 { "" } else { "s" },
                if strict { ", strict" } else { "" }
            ),
            Status::CutoffPassed { lock, strict, what } => format!(
                "{}locks at {}{}, the cutoff has passed{}",
                kind_prefix(&what),
                when(lock),
                for_minutes(&what),
                if strict { ", strict" } else { "" }
            ),
            Status::Next { lock, what } => {
                format!("next: {}{}", when(lock), name_suffix(&what))
            }
            Status::Skipped {
                next: Some((next, what)),
            } => {
                format!("skipped today, next: {}{}", when(next), name_suffix(&what))
            }
            Status::Skipped { next: None } => "skipped today".into(),
            Status::Late { .. } => "the lock time has passed, locking soon".into(),
            Status::LockedUntil { end, .. } => format!("locked until {}", when(end)),
        };
        format!("PC lock: {line}")
    }

    fn status_text(&self) -> String {
        let session = match self.orch.timer.state().phase() {
            Some(Phase::Focus) => format!(
                ", focus session {} of {}",
                self.orch.timer.completed_focus()
                    % self.orch.config.plan().sessions_before_long_break
                    + 1,
                self.orch.config.plan().sessions_before_long_break
            ),
            _ => String::new(),
        };
        [
            self.timer_line(),
            format!("Preset: {}{session}", self.orch.config.preset().name),
            format!("Notifications: {}", self.orch.dnd_status()),
            format!(
                "Timer window: {}",
                if self.mini_hwnd.is_some() {
                    "shown"
                } else {
                    "hidden"
                }
            ),
            self.lock_line(),
        ]
        .join("\n")
    }

    fn status_json(&self) -> String {
        let state = self.orch.timer.state();
        let (name, phase) = match state {
            State::Idle => ("idle", None),
            State::Running { phase, .. } => ("running", Some(*phase)),
            State::Paused { phase, .. } => ("paused", Some(*phase)),
        };
        let phase = match phase {
            Some(Phase::Focus) => "\"focus\"",
            Some(Phase::ShortBreak) => "\"short_break\"",
            Some(Phase::LongBreak) => "\"long_break\"",
            None => "null",
        };
        let remaining = state
            .remaining()
            .map_or("null".into(), |d| d.as_secs().to_string());
        let now = crate::os::lock::moment().wall;
        let at = |ms: i64| format!("{{\"ms\":{ms},\"local\":{}}}", quote(&format_when(ms, now)));
        let lock = match self.orch.lock_status() {
            Status::Hidden => "null".into(),
            Status::Open {
                lock,
                cutoff,
                left,
                strict,
                what,
                ..
            } => format!(
                "{{\"status\":\"open\",\"at\":{},\"cutoff\":{},\"postponements_left\":{left},\"strict\":{strict},{}}}",
                at(lock),
                at(cutoff),
                json_kind(&what)
            ),
            Status::CutoffPassed { lock, strict, what } => format!(
                "{{\"status\":\"cutoff_passed\",\"at\":{},\"strict\":{strict},{}}}",
                at(lock),
                json_kind(&what)
            ),
            Status::Next { lock, what } => format!(
                "{{\"status\":\"next\",\"at\":{},{}}}",
                at(lock),
                json_kind(&what)
            ),
            Status::Skipped { next } => format!(
                "{{\"status\":\"skipped\",\"next\":{}}}",
                next.map_or("null".into(), |(lock, _)| at(lock))
            ),
            Status::Late { can_skip } => {
                format!("{{\"status\":\"late\",\"can_skip\":{can_skip}}}")
            }
            Status::LockedUntil { end, can_end, .. } => format!(
                "{{\"status\":\"locked\",\"until\":{},\"can_end\":{can_end}}}",
                at(end)
            ),
        };
        format!(
            "{{\"timer\":{{\"state\":\"{name}\",\"phase\":{phase},\"remaining_seconds\":{remaining}}},\
             \"preset\":{},\"completed_focus\":{},\"notifications_muted\":{},\
             \"timer_window\":{},\"lock\":{lock}}}",
            quote(&self.orch.config.preset().name),
            self.orch.timer.completed_focus(),
            self.orch.dnd_active(),
            self.mini_hwnd.is_some(),
        )
    }
}

/// `s` as a JSON string.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// ", for 15 min" after the time of a lock with a length of its own, nothing
/// for an end-of-day lock.
fn for_minutes(what: &Kind) -> String {
    what.locked()
        .map_or(String::new(), |ms| format!(", for {} min", ms / 60_000))
}

/// "one-off, " or "daily lock Lunch, " before a lock's time.
fn kind_prefix(what: &Kind) -> String {
    match what {
        Kind::EndOfDay => String::new(),
        Kind::OneOff { .. } => "one-off, ".into(),
        Kind::Daily { name, .. } => format!("daily lock {name}, "),
    }
}

/// " (Lunch)" after the time of a daily lock.
fn name_suffix(what: &Kind) -> String {
    match what {
        Kind::Daily { name, .. } => format!(" ({name})"),
        _ => String::new(),
    }
}

/// The kind of a lock as JSON fields. `one_off_minutes` is kept for scripts
/// written before daily locks.
fn json_kind(what: &Kind) -> String {
    let minutes = what
        .locked()
        .map_or("null".into(), |ms| (ms / 60_000).to_string());
    let one_off = if what.is_one_off() {
        minutes.as_str()
    } else {
        "null"
    };
    let (kind, name) = match what {
        Kind::EndOfDay => ("end_of_day", "null".into()),
        Kind::OneOff { .. } => ("one_off", "null".into()),
        Kind::Daily { name, .. } => ("daily", quote(name)),
    };
    format!(
        "\"kind\":\"{kind}\",\"name\":{name},\"minutes\":{minutes},\"one_off_minutes\":{one_off}"
    )
}
