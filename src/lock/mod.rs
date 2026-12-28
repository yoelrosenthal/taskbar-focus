//! The PC lock engine.
//!
//! Pure, like `timer`: it is given the current time, the state of the Windows
//! session and the schedule, and returns what should happen. It never calls
//! Windows, which is what makes the rules testable without locking a PC.
//!
//! One lock is an [`Occurrence`]: a day's end-of-day lock, one of its daily
//! locks, or a one-off lock set by hand. It is pending until its first lock attempt, then has a locked
//! period, and is then done. Vocabulary is defined in `GLOSSARY.md`.

mod occurrence;
pub mod settings;
pub mod store;
mod view;

#[cfg(test)]
mod tests;

pub use occurrence::{Key, Kind, Moment, Zone, ONE_OFF_CUTOFF, ONE_OFF_LEAD, ONE_OFF_LOCKED};
pub use view::{Action, Card, CardKind, Glance, Line, LineState, Status};

use occurrence::{AwakeCountdown, Countdown, Fixed, Occurrence, Period, Rules};
use serde::{Deserialize, Serialize};
use settings::{postpone_lengths, weekday, ClockTime, Day, LockSettings, MINUTE};

/// Length of the warning after a late return.
const RETURN_WARNING: i64 = MINUTE;
/// How long Windows may take to confirm a lock.
const CONFIRM_WITHIN: i64 = 5_000;
const RETRY_EVERY: i64 = 30_000;
/// How long to keep trying when there is no locked period.
const ZERO_PERIOD_RETRIES: i64 = MINUTE;
/// A longer silence between two calls means the PC slept or the app stalled.
const CONTINUOUS_WITHIN: i64 = 5_000;
/// How many occurrences are remembered. They are dropped by number and not by
/// age, so that moving the clock can neither lose one nor bring one back.
/// It holds several far clock jumps' worth of days with every daily lock.
const KEEP: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockState {
    Unknown,
    Locked,
    Unlocked,
}

/// What is known about the Windows session. Connection and lock are separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Session {
    pub lock: LockState,
    pub connected: bool,
}

impl Session {
    fn locked(self) -> bool {
        self.lock == LockState::Locked
    }

    /// Someone may be using the PC. An unknown lock state counts as unlocked.
    pub fn present(self) -> bool {
        self.connected && !self.locked()
    }
}

/// Why a one-off lock was not set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OneOffRefusal {
    /// The wait or the locked period is outside its range.
    OutOfRange,
    /// The one-off lock already set is past its cutoff, about to lock or in its
    /// locked period, so it cannot be replaced.
    AlreadySet,
}

/// Something the caller must do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Reset the timer to idle, release Do Not Disturb and lock the PC.
    Lock,
    /// A lock took effect on a PC that was already locked.
    AlreadyLocked,
    /// A line for the activity log.
    Log(String),
}

/// Everything that survives a restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// Legacy v0.9 marker; read once on startup to migrate lock-paused sessions to idle.
    #[serde(default, skip_serializing)]
    pub dnd_suppressed: bool,
    /// The schedule as last accepted, so days whose cutoff passed while the app
    /// was closed are judged by the settings they had.
    accepted: LockSettings,
    occurrences: Vec<Occurrence>,
}

impl Saved {
    pub fn accepted(&self) -> &LockSettings {
        &self.accepted
    }
}

/// How a locked period is being enforced right now. Never saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enforcer {
    Idle,
    /// Waiting for Windows to confirm a lock begun at this awake time.
    Attempting {
        since: i64,
        known_unlocked: bool,
    },
    Retry {
        at: i64,
    },
    Relock {
        until: i64,
    },
}

/// The time since the previous call to [`Engine::advance`].
#[derive(Clone, Copy)]
struct Step {
    now: Moment,
    session: Session,
    /// The PC was awake and the app running throughout.
    continuous: bool,
    /// Continuous, with someone present at both ends.
    stayed: bool,
}

impl Step {
    /// Something `late_by` ms ago was witnessed as it happened.
    fn witnessed(&self, late_by: i64) -> bool {
        self.continuous && late_by <= CONTINUOUS_WITHIN
    }
}

pub struct Engine {
    saved: Saved,
    enforcer: Enforcer,
    last: Option<(Moment, bool)>,
    /// Awake time at which a confirmation began holding the countdown.
    held: Option<i64>,
    countdown_dismissed: bool,
    /// The failure was reported since the last confirmed lock.
    failure_reported: bool,
    failure_dismissed: bool,
    dirty: bool,
}

impl Engine {
    /// Restore the engine. Occurrences are brought up to date under the last
    /// accepted schedule before `settings` apply.
    pub fn start(
        saved: Saved,
        settings: &LockSettings,
        now: Moment,
        zone: &dyn Zone,
    ) -> (Engine, Vec<Effect>) {
        let mut engine = Engine {
            saved,
            enforcer: Enforcer::Idle,
            last: None,
            held: None,
            countdown_dismissed: false,
            failure_reported: false,
            failure_dismissed: false,
            dirty: true,
        };
        let mut out = Vec::new();
        engine.saved.accepted.clamp();
        for o in engine.saved.occurrences.iter_mut() {
            o.sanitize(now);
        }
        engine.finish_zero_periods(&mut out);
        engine.prepare(now, zone);
        engine.update_periods(now);
        engine.apply_settings(settings, now, zone);
        (engine, out)
    }

    /// With no locked period, a restart cannot tell whether a lock begun before
    /// it happened, so it is never repeated.
    fn finish_zero_periods(&mut self, out: &mut Vec<Effect>) {
        for o in self.saved.occurrences.iter_mut() {
            if o.active() && o.rules.locked == 0 {
                o.done = true;
                out.push(Effect::Log(
                    "lock: the outcome of a lock begun before this start is unknown".into(),
                ));
            }
        }
    }

    /// Mark the state as unsaved after a failed write.
    pub fn save_again(&mut self) {
        self.dirty = true;
    }

    pub fn saved(&self) -> &Saved {
        &self.saved
    }

    /// Whether the state needs saving. Asking clears the flag.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// A locked period is being counted down.
    pub fn in_period(&self) -> bool {
        self.saved.occurrences.iter().any(Occurrence::active)
    }

    /// The end-of-day lock of `day`.
    fn find(&self, day: Day) -> Option<&Occurrence> {
        self.saved
            .occurrences
            .iter()
            .find(|o| o.day == day && o.end_of_day())
    }

    /// The daily lock `id` on `day`.
    fn find_daily(&self, id: u64, day: Day) -> Option<&Occurrence> {
        let key = Key::Daily { id, day };
        self.saved.occurrences.iter().find(|o| o.key() == key)
    }

    /// Create the occurrences of `settings` near today that do not exist yet,
    /// returning where the new ones start.
    fn create_near(&mut self, settings: &LockSettings, now: Moment, zone: &dyn Zone) -> usize {
        let first = self.saved.occurrences.len();
        let today = zone.day_of(now.wall);
        for day in today - 2..=today + 1 {
            if settings.day(weekday(day)).enabled && self.find(day).is_none() {
                self.saved.occurrences.push(Occurrence::new(day, settings));
            }
            for d in settings.daily.iter().filter(|d| d.days.has(weekday(day))) {
                if self.find_daily(d.id, day).is_none() {
                    let o = Occurrence::daily(day, d, settings);
                    self.saved.occurrences.push(o);
                }
            }
        }
        self.dirty |= self.saved.occurrences.len() > first;
        first
    }

    /// Set a one-off lock `lead` minutes from now that keeps the PC locked for
    /// `locked` minutes. A one-off lock already set is replaced while it can
    /// still be cancelled. One set inside its cutoff is past it from the start,
    /// and its warning is not shown: the user has just decided.
    pub fn lock_once(
        &mut self,
        lead: i64,
        locked: i64,
        strict: bool,
        now: Moment,
        zone: &dyn Zone,
    ) -> Result<(), OneOffRefusal> {
        let in_range = |v: i64, (low, high): (i64, i64)| (low..=high).contains(&v);
        if !in_range(lead, ONE_OFF_LEAD) || !in_range(locked, ONE_OFF_LOCKED) {
            return Err(OneOffRefusal::OutOfRange);
        }
        self.prepare(now, zone);
        let replaceable = |o: &Occurrence| {
            let open = o.fixed.is_none() && !o.warning_of_late_return();
            o.pending() && (open || o.missed(now, zone))
        };
        let current = |o: &Occurrence| o.one_off.is_some() && (o.pending() || o.active());
        let all = &mut self.saved.occurrences;
        if all.iter().any(|o| current(o) && !replaceable(o)) {
            return Err(OneOffRefusal::AlreadySet);
        }
        all.iter_mut()
            .filter(|o| current(o))
            .for_each(|o| o.cancelled = true);
        let mut o = Occurrence::one_off(
            now.wall,
            lead * MINUTE,
            locked * MINUTE,
            strict,
            &self.saved.accepted,
            zone,
        );
        o.lock_dismissed = lead * MINUTE <= o.rules.warn_before_lock;
        self.saved.occurrences.push(o);
        self.dirty = true;
        self.prepare(now, zone);
        Ok(())
    }

    /// Create the occurrences near today, and fix those whose cutoff passed.
    fn prepare(&mut self, now: Moment, zone: &dyn Zone) {
        let accepted = std::mem::take(&mut self.saved.accepted);
        self.create_near(&accepted, now, zone);
        self.saved.accepted = accepted;
        self.prune(now, zone);

        for o in self.saved.occurrences.iter_mut() {
            let passed = o.cutoff_instant(zone) <= now.wall;
            if o.pending() && o.fixed.is_none() && passed && !o.missed(now, zone) {
                o.fixed = Some(Fixed::new(o.lock_instant(zone), now));
                self.dirty = true;
            }
        }
    }

    /// Forget one-off locks that are over, and then the oldest occurrences
    /// beyond [`KEEP`]. Nothing brings a one-off lock back, so it is kept only
    /// while it may still lock, and never takes the place of a day's record.
    fn prune(&mut self, now: Moment, zone: &dyn Zone) {
        let all = &mut self.saved.occurrences;
        let before = all.len();
        all.retain(|o| o.one_off.is_none() || o.active() || (o.pending() && !o.missed(now, zone)));
        self.dirty |= all.len() != before;
        if all.len() <= KEEP {
            return;
        }
        all.sort_by_key(|o| o.day);
        let excess = all.len() - KEEP;
        let mut index = 0;
        all.retain(|o| {
            index += 1;
            index > excess || o.active()
        });
        self.dirty = true;
    }

    /// Accept new settings. Returns true when a change does not apply to the
    /// coming lock, which the user must be told.
    pub fn apply_settings(&mut self, new: &LockSettings, now: Moment, zone: &dyn Zone) -> bool {
        self.prepare(now, zone);
        let old = std::mem::replace(&mut self.saved.accepted, new.clone());
        if old == *new {
            return false;
        }
        self.dirty = true;
        let mut deferred = false;
        let today = zone.day_of(now.wall);
        let first = self.create_near(new, now, zone);
        for o in &mut self.saved.occurrences[first..] {
            o.cancelled = o.cutoff_instant(zone) <= now.wall;
            deferred |= o.cancelled && o.day >= today;
        }
        for o in &mut self.saved.occurrences[..first] {
            deferred |= revise(o, &old, new, now, zone);
        }
        self.prepare(now, zone);
        deferred
    }

    /// Move everything forward to `now`.
    pub fn advance(&mut self, now: Moment, session: Session, zone: &dyn Zone) -> Vec<Effect> {
        let mut out = Vec::new();
        self.prepare(now, zone);
        self.update_periods(now);

        let (continuous, was_present) = match self.last {
            Some((before, present)) => (
                before.sign_in == now.sign_in
                    && (0..=CONTINUOUS_WITHIN).contains(&(now.tick - before.tick)),
                present,
            ),
            None => (false, false),
        };
        let step = Step {
            now,
            session,
            continuous,
            stayed: continuous && was_present && session.present(),
        };
        for i in 0..self.saved.occurrences.len() {
            if self.saved.occurrences[i].pending() {
                self.advance_pending(i, step, zone, &mut out);
            }
        }
        self.enforce(step, &mut out);
        self.last = Some((now, session.present()));
        out
    }

    fn update_periods(&mut self, now: Moment) {
        for o in self.saved.occurrences.iter_mut().filter(|o| o.active()) {
            let Some(p) = o.period.as_mut() else { continue };
            p.left.update(now);
            if !p.left.running() || (o.rules.locked == 0 && p.confirmed) {
                o.done = true;
                self.dirty = true;
            }
        }
    }

    fn advance_pending(&mut self, i: usize, step: Step, zone: &dyn Zone, out: &mut Vec<Effect>) {
        let Step { now, session, .. } = step;
        let o = &mut self.saved.occurrences[i];
        if let Some(d) = o.late.as_mut() {
            d.update(now);
        }
        if let Some(d) = o.late_short.as_mut() {
            d.update(now);
        }
        if !session.present() && o.late_short.take().is_some() {
            self.dirty = true;
        }
        let late_by = -o.remaining(now, zone);
        if late_by < 0 {
            return;
        }
        if let Some(short) = o.late_short {
            if !short.running() {
                self.attempt(i, step, out);
            }
            return;
        }
        let over = late_by > o.rules.return_window || !session.present();
        match o.late {
            None if step.witnessed(late_by) && session.locked() => {
                self.already_locked(i, late_by, now, out)
            }
            None if step.witnessed(late_by) && session.connected => self.attempt(i, step, out),
            None if over => {}
            None => {
                o.late = Some(Countdown::new(RETURN_WARNING, now));
                self.countdown_dismissed = false;
                self.dirty = true;
            }
            Some(d) if d.running() => {}
            Some(d) if step.witnessed(-d.remaining) && session.locked() => {
                self.already_locked(i, -d.remaining, now, out)
            }
            Some(d) if step.witnessed(-d.remaining) && step.stayed => self.attempt(i, step, out),
            Some(_) if over => {}
            Some(_) => {
                o.late_short = Some(AwakeCountdown::new(o.rules.relock_delay, now));
                self.countdown_dismissed = false;
                self.dirty = true;
            }
        }
    }

    /// Begin an occurrence's locked period with a lock attempt.
    fn attempt(&mut self, i: usize, step: Step, out: &mut Vec<Effect>) {
        let o = &mut self.saved.occurrences[i];
        let length = match o.rules.locked {
            0 => ZERO_PERIOD_RETRIES,
            locked => locked,
        };
        o.period = Some(Period {
            confirmed: false,
            left: Countdown::new(length, step.now),
        });
        o.late_short = None;
        self.failure_reported = false;
        self.lock_now(step, out);
    }

    /// Begin a locked period on a PC seen locked when the lock was due.
    fn already_locked(&mut self, i: usize, late_by: i64, now: Moment, out: &mut Vec<Effect>) {
        let o = &mut self.saved.occurrences[i];
        o.period = Some(Period {
            confirmed: true,
            left: Countdown::new(o.rules.locked - late_by, now),
        });
        self.dirty = true;
        out.push(Effect::AlreadyLocked);
        self.update_periods(now);
    }

    fn lock_now(&mut self, step: Step, out: &mut Vec<Effect>) {
        self.enforcer = Enforcer::Attempting {
            since: step.now.awake,
            known_unlocked: step.session.lock == LockState::Unlocked,
        };
        self.held = None;
        self.dirty = true;
        if !out.contains(&Effect::Lock) {
            out.push(Effect::Lock);
        }
    }

    /// Keep the PC locked while any locked period lasts.
    fn enforce(&mut self, step: Step, out: &mut Vec<Effect>) {
        if !self.in_period() {
            self.enforcer = Enforcer::Idle;
            self.held = None;
            return;
        }
        if step.session.locked() {
            self.confirm_lock(step.now);
            return;
        }
        if !step.session.connected {
            self.enforcer = Enforcer::Idle;
            return;
        }
        if self.held.is_some() {
            return;
        }
        let awake = step.now.awake;
        match self.enforcer {
            Enforcer::Idle => self.begin_relock(awake),
            Enforcer::Attempting {
                since,
                known_unlocked,
            } if awake - since >= CONFIRM_WITHIN => {
                if known_unlocked && !self.failure_reported {
                    self.failure_reported = true;
                    self.failure_dismissed = false;
                    out.push(Effect::Log(
                        "lock: Windows did not lock; retrying every 30 seconds".into(),
                    ));
                }
                self.enforcer = Enforcer::Retry {
                    at: since + RETRY_EVERY,
                };
            }
            Enforcer::Retry { at } if awake >= at => self.lock_now(step, out),
            Enforcer::Relock { until } if awake >= until => self.lock_now(step, out),
            Enforcer::Attempting { .. } | Enforcer::Retry { .. } | Enforcer::Relock { .. } => {}
        }
    }

    fn confirm_lock(&mut self, now: Moment) {
        for o in self.saved.occurrences.iter_mut().filter(|o| o.active()) {
            if let Some(p) = o.period.as_mut() {
                self.dirty |= !p.confirmed;
                p.confirmed = true;
            }
        }
        self.enforcer = Enforcer::Idle;
        self.held = None;
        self.failure_reported = false;
        self.update_periods(now);
    }

    fn begin_relock(&mut self, awake: i64) {
        let delay = self
            .saved
            .occurrences
            .iter()
            .filter(|o| o.active())
            .map(|o| o.rules.relock_delay)
            .min()
            .unwrap_or(0);
        self.enforcer = Enforcer::Relock {
            until: awake + delay,
        };
        self.countdown_dismissed = false;
    }

    /// Hold the countdown while the user is asked to confirm ending the period,
    /// if it may be ended.
    pub fn hold(&mut self, now: Moment) -> bool {
        if self.can_end() {
            self.held = Some(now.awake);
        }
        self.held.is_some()
    }

    /// Continue the countdown after a declined confirmation.
    pub fn release(&mut self, now: Moment) {
        let Some(since) = self.held.take() else {
            return;
        };
        let by = now.awake - since;
        match &mut self.enforcer {
            Enforcer::Relock { until } => *until += by,
            Enforcer::Retry { at } => *at += by,
            _ => {}
        }
    }

    /// A strict lock's cutoff has passed and its locked period has not ended.
    pub fn exit_refused(&self, now: Moment, zone: &dyn Zone) -> bool {
        self.saved.occurrences.iter().any(|o| {
            let waiting = o.pending() && o.fixed.is_some() && !o.missed(now, zone);
            o.rules.day.strict && (o.active() || waiting)
        })
    }

    /// The lock that Postpone and Skip act on: the earliest whose original date
    /// or cutoff is today, or whose cutoff warning has begun, and whose cutoff
    /// has not passed.
    fn adjustable(&self, now: Moment, zone: &dyn Zone) -> Option<usize> {
        self.adjustables(now, zone)
            .min_by_key(|&i| self.saved.occurrences[i].lock_instant(zone))
    }

    /// Every lock that can still be postponed or skipped, by the rule of
    /// [`Self::adjustable`].
    fn adjustables<'a>(
        &'a self,
        now: Moment,
        zone: &'a dyn Zone,
    ) -> impl Iterator<Item = usize> + 'a {
        let today = zone.day_of(now.wall);
        (0..self.saved.occurrences.len()).filter(move |&i| {
            let o = &self.saved.occurrences[i];
            let cutoff = o.cutoff_instant(zone);
            o.pending()
                && o.fixed.is_none()
                && cutoff > now.wall
                && (o.one_off.is_some()
                    || o.day <= today
                    || zone.day_of(cutoff) == today
                    || cutoff - now.wall <= o.rules.warn_before_cutoff)
        })
    }

    /// The lock `key` names, if it can still be postponed or skipped, or the
    /// coming one when no lock is named.
    fn adjustable_on(&self, key: Option<Key>, now: Moment, zone: &dyn Zone) -> Option<usize> {
        match key {
            None => self.adjustable(now, zone),
            Some(key) => self
                .adjustables(now, zone)
                .find(|&i| self.saved.occurrences[i].key() == key),
        }
    }

    /// Postpone the coming lock, or only the one `key` names, by `minutes`, or by the
    /// longest postponement when `None`. False when it is too late, no
    /// postponement is left, or `minutes` is not one of [`postpone_lengths`].
    ///
    /// A postponement that leaves the new cutoff inside its warning does not
    /// bring that warning back at once: the user has just decided.
    pub fn postpone(
        &mut self,
        key: Option<Key>,
        minutes: Option<i64>,
        now: Moment,
        zone: &dyn Zone,
    ) -> bool {
        let Some(i) = self.adjustable_on(key, now, zone) else {
            return false;
        };
        let o = &mut self.saved.occurrences[i];
        let longest = o.rules.postpone / MINUTE;
        let minutes = minutes.unwrap_or(longest);
        if o.postponements_left() == 0 || !postpone_lengths(longest).contains(&minutes) {
            return false;
        }
        o.postponed += minutes * MINUTE;
        o.postponements += 1;
        o.lock_dismissed = false;
        let cutoff = o.cutoff_instant(zone);
        if cutoff - now.wall <= o.rules.warn_before_cutoff {
            o.cutoff_dismissed = Some(cutoff);
        }
        self.dirty = true;
        true
    }

    /// Skip the lock `key` names, or the coming one, before its cutoff. For a
    /// one-off lock this cancels it.
    pub fn skip(&mut self, key: Option<Key>, now: Moment, zone: &dyn Zone) -> bool {
        let Some(i) = self.adjustable_on(key, now, zone) else {
            return false;
        };
        self.saved.occurrences[i].skipped = true;
        self.dirty = true;
        true
    }

    /// Skip the lock whose late-return warning is shown, unless it is strict.
    pub fn skip_late(&mut self, zone: &dyn Zone) -> bool {
        let Some(o) = self
            .saved
            .occurrences
            .iter_mut()
            .filter(|o| o.warning_of_late_return())
            .min_by_key(|o| o.lock_instant(zone))
        else {
            return false;
        };
        if o.rules.day.strict {
            return false;
        }
        o.skipped = true;
        self.dirty = true;
        true
    }

    /// Whether the locked period may be ended by hand.
    pub fn can_end(&self) -> bool {
        let strict = |o: &Occurrence| o.active() && o.rules.day.strict;
        self.in_period() && !self.saved.occurrences.iter().any(strict)
    }

    pub fn end_period(&mut self) -> bool {
        if !self.can_end() {
            return false;
        }
        for o in self.saved.occurrences.iter_mut().filter(|o| o.active()) {
            o.done = true;
        }
        self.enforcer = Enforcer::Idle;
        self.held = None;
        self.dirty = true;
        true
    }
}

/// Whether a lock is on for a date in some settings, and at what time.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Plan {
    enabled: bool,
    time: ClockTime,
}

/// What `settings` say about the lock `o` is: whether it is on for its date
/// and at what time, and the rules it would have.
fn plan(o: &Occurrence, settings: &LockSettings) -> (Plan, Option<Rules>) {
    match &o.daily {
        None => {
            let d = settings.day(weekday(o.day));
            let plan = Plan {
                enabled: d.enabled,
                time: d.time,
            };
            (plan, Some(Rules::from(settings, o.day)))
        }
        Some(daily) => match settings.daily_on(daily.id, o.day) {
            Some(d) => {
                let plan = Plan {
                    enabled: true,
                    time: d.time,
                };
                (plan, Some(Rules::daily(settings, d)))
            }
            None => {
                let plan = Plan {
                    enabled: false,
                    time: o.rules.day.time,
                };
                (plan, None)
            }
        },
    }
}

/// Apply changed settings to one occurrence. Returns true when a change does
/// not apply to it. A one-off lock keeps the rules it was set with. A daily
/// lock that was deleted, or taken off its weekday, counts as turned off.
fn revise(
    o: &mut Occurrence,
    old: &LockSettings,
    new: &LockSettings,
    now: Moment,
    zone: &dyn Zone,
) -> bool {
    if o.one_off.is_some() {
        return false;
    }
    if let Some(daily) = o.daily.as_mut() {
        if let Some(d) = new.daily_lock(daily.id) {
            daily.name = d.name.clone();
            daily.emoji = d.emoji.clone();
        }
    }
    let ((was, _), (is, wanted)) = (plan(o, old), plan(o, new));
    let today = zone.day_of(now.wall);
    let moved = is.enabled && (!was.enabled || was.time != is.time);
    if o.done {
        return moved && o.day >= today;
    }
    if o.missed(now, zone) {
        o.cancelled |= !is.enabled && !o.immutable();
        return moved && o.day >= today;
    }
    if o.immutable() {
        return wanted.as_ref() != Some(&o.rules);
    }
    let Some(wanted) = wanted.filter(|_| is.enabled) else {
        o.cancelled = true;
        return false;
    };
    let mut fresh = o.clone();
    fresh.rules = wanted.clone();
    fresh.postponed = 0;
    fresh.cancelled = false;
    let too_late = o.fixed.is_some() || fresh.cutoff_instant(zone) <= now.wall;

    if o.cancelled {
        if !moved {
            return false;
        }
        if too_late {
            return o.day >= today;
        }
        fresh.skipped = false;
        *o = fresh;
        return false;
    }
    if was.time != is.time && !too_late {
        *o = fresh;
        return false;
    }
    let kept = o.clone();
    o.rules = wanted;
    o.rules.day.time = kept.rules.day.time;
    let cutoff_into_past = o.fixed.is_none() && o.cutoff_instant(zone) <= now.wall;
    if cutoff_into_past {
        o.rules.cutoff = kept.rules.cutoff;
    }
    was.time != is.time || cutoff_into_past
}
