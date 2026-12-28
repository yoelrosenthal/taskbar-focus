//! PC locks: the engine's effects, turned into actions on the timer, Do
//! Not Disturb and the PC.

use super::{Orchestrator, UiEvent};
use crate::config::Config;
use crate::lock::settings::postpone_lengths;
use crate::lock::store::Loaded;
use crate::lock::{
    Card, Effect, Engine, Glance, Key, Line, LockState, OneOffRefusal, Saved, Session, Status,
    ONE_OFF_LEAD, ONE_OFF_LOCKED,
};
use crate::os::localtime::{format_when, Local};
use crate::os::lock::moment;
use crate::timer::Cmd;

/// How often a running locked period is saved, in ms.
const CHECKPOINT_EVERY: i64 = 30_000;
/// How long to wait after a failed save, in ms.
const SAVE_RETRY: i64 = 5_000;
/// How long the timer window shows a change just made, in ms.
const FLASH_FOR: i64 = 4_000;

/// A lock change just made by hand, which the timer window shows for a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flash {
    /// Postponed to this instant, in Unix ms.
    Postponed {
        lock: i64,
    },
    /// A one-off lock was set for this instant, in Unix ms.
    Set {
        lock: i64,
    },
    Skipped,
}

/// The lock engine, with what it needs from Windows.
pub struct LockControl {
    engine: Engine,
    session: Session,
    saved_at: i64,
    /// When saving last failed, until it works again.
    save_failed: Option<i64>,
    /// The saved file could not be read, so it must not be replaced.
    read_only: bool,
    /// Windows reports locks to the window.
    registered: bool,
    /// Things to report once the window is up.
    waiting: Vec<UiEvent>,
    /// The last change made by hand, and the tick it was made at.
    flash: Option<(Flash, i64)>,
}

impl LockControl {
    /// Session notifications must already be registered.
    ///
    /// Settings that could not be read keep the schedule last accepted.
    pub fn new(config: &mut Config, config_lost: bool) -> (Self, bool) {
        let loaded = crate::lock::store::load();
        let read_only = matches!(loaded, Loaded::Inaccessible);
        let mut waiting = Vec::new();
        let mut saved = match loaded {
            Loaded::Ready(saved) => saved,
            Loaded::Damaged => {
                waiting.push(notice(
                    "PC lock",
                    "The saved lock state could not be read and was set aside. No lock is pending.",
                ));
                Saved::default()
            }
            Loaded::Inaccessible => {
                waiting.push(notice(
                    "PC lock",
                    "The saved lock state is in use by another program. Restart the app to use it.",
                ));
                Saved::default()
            }
        };
        let legacy_lock_pause = std::mem::take(&mut saved.dnd_suppressed);
        if config_lost {
            config.lock = saved.accepted().clone();
            config.lock.clamp();
            waiting.push(notice(
                "Settings could not be read",
                "Other settings are back to their defaults. The PC lock schedule was kept.",
            ));
        }
        let now = moment();
        let (engine, effects) = Engine::start(saved, &config.lock, now, &Local);
        for effect in effects {
            if let Effect::Log(line) = effect {
                crate::audit::log(&line);
            }
        }
        (
            LockControl {
                engine,
                session: crate::os::lock::query(),
                saved_at: now.tick,
                save_failed: None,
                read_only,
                registered: true,
                waiting,
                flash: None,
            },
            legacy_lock_pause,
        )
    }

    /// Save changed state, and a running period regularly.
    fn save(&mut self, out: &mut Vec<UiEvent>) {
        let tick = moment().tick;
        let checkpoint = self.engine.in_period() && tick - self.saved_at >= CHECKPOINT_EVERY;
        let too_soon = self.save_failed.is_some_and(|t| tick - t < SAVE_RETRY);
        if self.read_only || too_soon || (!self.engine.take_dirty() && !checkpoint) {
            return;
        }
        self.saved_at = tick;
        let result = crate::lock::store::save(self.engine.saved());
        if result.is_err() {
            self.engine.save_again();
        }
        let reported = self.save_failed.is_some();
        self.save_failed = result.is_err().then_some(tick);
        match result {
            Err(e) if !reported => {
                crate::audit::log(&format!("lock: lock.toml could not be saved: {e}"));
                out.push(notice(
                    "Lock state not saved",
                    &format!("A PC lock may be forgotten if the app restarts. {e}"),
                ));
            }
            _ => {}
        }
    }
}

/// An action turned down, with why.
fn refusal(title: &str, body: &str) -> UiEvent {
    UiEvent::Refused {
        title: title.into(),
        body: body.into(),
    }
}

fn notice(title: &str, body: &str) -> UiEvent {
    UiEvent::Notice {
        title: title.into(),
        body: body.into(),
    }
}

impl Orchestrator {
    /// Advance the lock engine. State is saved before a lock is requested.
    pub(super) fn lock_tick(&mut self) -> Vec<UiEvent> {
        let mut out = std::mem::take(&mut self.lock.waiting);
        let effects = self
            .lock
            .engine
            .advance(moment(), self.lock.session, &Local);
        let mut lock_due = false;
        for effect in effects {
            match effect {
                Effect::Lock => lock_due = true,
                Effect::AlreadyLocked => {
                    crate::audit::log("lock: due while the PC was already locked");
                    out.extend(self.quiet_for_lock());
                }
                Effect::Log(line) => crate::audit::log(&line),
            }
        }
        self.lock.save(&mut out);
        if lock_due {
            out.push(UiEvent::LockDue);
        }
        out
    }

    /// Lock the PC now, unless it has been locked meanwhile.
    pub fn perform_lock(&mut self) -> Vec<UiEvent> {
        let mut out = self.quiet_for_lock();
        self.lock.save(&mut out);
        if self.lock.session.lock != LockState::Locked {
            if let Err(e) = crate::os::lock::lock() {
                crate::audit::log(&format!("lock: LockWorkStation failed: {e}"));
            }
        }
        out
    }

    /// Reset the timer to idle and release Do Not Disturb.
    fn quiet_for_lock(&mut self) -> Vec<UiEvent> {
        let mut out = self.apply(Cmd::Reset);
        crate::session::clear();
        out.push(UiEvent::CloseAlert);
        self.dnd_engage_after = None;
        self.request_dnd_release();
        out
    }

    /// Windows reported a lock, an unlock or a connection change.
    pub fn note_session(&mut self, event: u32, session_id: u32) -> Vec<UiEvent> {
        crate::os::lock::note_change(&mut self.lock.session, event, session_id);
        self.lock_tick()
    }

    /// Whether Windows agreed to report locks. Until it does, the lock state is
    /// unknown.
    pub fn set_lock_reports(&mut self, on: bool) {
        if on && !self.lock.registered {
            self.refresh_session();
        }
        self.lock.registered = on;
        if !on {
            self.lock.session.lock = LockState::Unknown;
        }
    }

    pub fn has_lock_reports(&self) -> bool {
        self.lock.registered
    }

    /// Ask Windows again after a wake or reconnection, whose notifications may be
    /// missing or still queued.
    pub fn refresh_session(&mut self) {
        let seen = crate::os::lock::query();
        if seen.lock != LockState::Unknown {
            self.lock.session = seen;
        }
    }

    /// Returns true when a change does not apply to the coming lock.
    pub(super) fn apply_lock_settings(&mut self) -> bool {
        self.lock
            .engine
            .apply_settings(&self.config.lock, moment(), &Local)
    }

    /// Set a one-off lock `lead` minutes from now that keeps the PC locked for
    /// `locked` minutes.
    pub fn lock_once(&mut self, lead: i64, locked: i64, strict: bool) -> Vec<UiEvent> {
        let now = moment();
        let set = self
            .lock
            .engine
            .lock_once(lead, locked, strict, now, &Local);
        let why = match set {
            Ok(()) => None,
            Err(OneOffRefusal::OutOfRange) => Some(format!(
                "It can lock in {} to {} minutes, and stay locked for {} to {} minutes.",
                ONE_OFF_LEAD.0, ONE_OFF_LEAD.1, ONE_OFF_LOCKED.0, ONE_OFF_LOCKED.1
            )),
            Err(OneOffRefusal::AlreadySet) => Some(
                "A one-off lock is already past its cutoff or in force. Set another once it is over."
                    .into(),
            ),
        };
        if let Some(why) = why {
            return vec![refusal("Lock not set", &why)];
        }
        crate::audit::log(&format!(
            "lock: one-off lock set in {lead} min for {locked} min{}",
            if strict { ", strict" } else { "" }
        ));
        self.lock.flash = Some((
            Flash::Set {
                lock: now.wall + lead * 60_000,
            },
            now.tick,
        ));
        self.after_lock_change()
    }

    /// Postpone the coming lock, or only the one the user was shown, by
    /// `minutes` or by the longest postponement.
    pub fn postpone_lock(&mut self, key: Option<Key>, minutes: Option<i64>) -> Vec<UiEvent> {
        if !self.lock.engine.postpone(key, minutes, moment(), &Local) {
            let why = match (self.lock_status(), minutes) {
                (
                    Status::Open {
                        left,
                        postpone_minutes,
                        ..
                    },
                    Some(m),
                ) if left > 0 && !postpone_lengths(postpone_minutes).contains(&m) => {
                    format!(
                        "It can be postponed by {} min, not {m}.",
                        lengths_in_words(&postpone_lengths(postpone_minutes))
                    )
                }
                _ => self.why_not_adjustable(),
            };
            return vec![refusal("Lock not postponed", &why)];
        }
        crate::audit::log("lock: postponed");
        if let Status::Open { lock, .. } = self.lock_status() {
            self.lock.flash = Some((Flash::Postponed { lock }, moment().tick));
        }
        self.after_lock_change()
    }

    /// Skip the coming lock, or only the one the user was shown. A one-off
    /// lock is cancelled.
    pub fn skip_lock(&mut self, key: Option<Key>) -> Vec<UiEvent> {
        if !self.lock.engine.skip(key, moment(), &Local) {
            return vec![refusal("Lock not skipped", &self.why_not_adjustable())];
        }
        crate::audit::log("lock: skipped");
        self.lock.flash = Some((Flash::Skipped, moment().tick));
        self.after_lock_change()
    }

    pub fn skip_late_lock(&mut self) -> Vec<UiEvent> {
        if !self.lock.engine.skip_late(&Local) {
            return vec![refusal(
                "Lock not skipped",
                "The lock can no longer be skipped.",
            )];
        }
        crate::audit::log("lock: skipped on the late-return warning");
        self.lock.flash = Some((Flash::Skipped, moment().tick));
        self.after_lock_change()
    }

    pub fn end_locked_period(&mut self) -> Vec<UiEvent> {
        if !self.lock.engine.end_period() {
            return vec![refusal(
                "Locked period not ended",
                "It has already ended, or a strict lock is in force.",
            )];
        }
        crate::audit::log("lock: locked period ended by hand");
        self.after_lock_change()
    }

    /// Save the lock state before the app closes.
    pub fn save_lock(&mut self) {
        let mut unseen = Vec::new();
        self.lock.save(&mut unseen);
    }

    fn after_lock_change(&mut self) -> Vec<UiEvent> {
        let mut out = vec![UiEvent::Refresh];
        self.lock.save(&mut out);
        out
    }

    fn why_not_adjustable(&self) -> String {
        let now = moment();
        match self.lock_status() {
            Status::Open { left: 0, .. } => "No postponements are left for this lock.".into(),
            Status::CutoffPassed { lock, .. } => format!(
                "The cutoff has passed. The PC locks at {}.",
                format_when(lock, now.wall)
            ),
            Status::LockedUntil { end, .. } => format!(
                "The PC is in its locked period until {}.",
                format_when(end, now.wall)
            ),
            Status::Late { .. } => "The lock time has passed.".into(),
            _ => "No lock is due today.".into(),
        }
    }

    /// False when the locked period may not be ended.
    pub fn hold_lock_countdown(&mut self) -> bool {
        self.lock.engine.hold(moment())
    }

    pub fn release_lock_countdown(&mut self) {
        self.lock.engine.release(moment());
    }

    pub fn lock_card(&mut self) -> Option<Card> {
        let session = self.lock.session;
        self.lock.engine.card(moment(), session, &Local)
    }

    pub fn dismiss_lock_card(&mut self, card: &Card) {
        self.lock.engine.dismiss(card);
    }

    pub fn lock_status(&self) -> Status {
        self.lock.engine.status(moment(), &Local)
    }

    /// Today's locks, as the hover card lists them.
    pub fn lock_today(&self) -> Vec<Line> {
        self.lock.engine.today(moment(), &Local)
    }

    pub fn lock_glance(&self) -> Option<Glance> {
        self.lock.engine.glance(moment(), &Local)
    }

    /// Ms until the app locks the PC, while someone may be using it and a
    /// lock is being counted down.
    pub fn lock_due_in(&self) -> Option<i64> {
        if !self.lock.session.present() {
            return None;
        }
        match self.lock_glance()? {
            Glance::Countdown { ms } | Glance::Relock { ms, .. } => Some(ms),
            _ => None,
        }
    }

    /// The change made by hand in the last few seconds, if any.
    pub fn lock_flash(&self) -> Option<Flash> {
        let (flash, at) = self.lock.flash?;
        (moment().tick - at < FLASH_FOR).then_some(flash)
    }

    /// The last attempt to save the lock state failed, or the saved state
    /// could not be read and so is never replaced, so a change to it would be
    /// forgotten if the app restarted.
    pub fn lock_unsaved(&self) -> bool {
        self.lock.save_failed.is_some() || self.lock.read_only
    }

    /// A strict lock's cutoff has passed and its locked period has not ended,
    /// so the app may not be closed and the timer window may not be hidden.
    pub fn strict_in_force(&self) -> bool {
        self.lock.engine.exit_refused(moment(), &Local)
    }

    /// Why the timer window may not be hidden right now, if it may not.
    pub fn hide_refusal(&self) -> Option<UiEvent> {
        self.strict_in_force().then(|| {
            refusal(
                "The timer window stays",
                "A strict lock is in force. The window can be hidden again when its \
                 locked period ends.",
            )
        })
    }

    /// Why the app may not be closed right now, if it may not.
    pub fn exit_refusal(&self) -> Option<UiEvent> {
        if !self.strict_in_force() {
            return None;
        }
        Some(refusal(
            "Exit is not available",
            "A strict lock is in force. Exit returns when its locked period ends.",
        ))
    }
}

/// Postponement lengths as a notice says them: "5 or 7", "5, 10 or 15", and
/// "5, 10, ... or 240" once there are more than four.
fn lengths_in_words(lengths: &[i64]) -> String {
    let words: Vec<String> = lengths.iter().map(i64::to_string).collect();
    match words.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [first, second, .., last] if words.len() > 4 => format!("{first}, {second}, ... or {last}"),
        [head @ .., last] => format!("{} or {last}", head.join(", ")),
    }
}
