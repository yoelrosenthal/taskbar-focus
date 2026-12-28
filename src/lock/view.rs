//! What the user should currently see: the card on screen and the tray line.

use super::occurrence::{Key, Kind, Occurrence};
use super::settings::{weekday, MINUTE};
use super::{Enforcer, Engine, Moment, Session, Zone};

/// What a button on a card does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Postpone,
    SkipLate,
    EndPeriod,
    Dismiss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKind {
    /// The cutoff is near, or has passed with its warning still open.
    Cutoff { passed: bool },
    /// The lock is near.
    Upcoming,
    /// Returned after the lock time.
    Late,
    /// Unlocked during a locked period.
    Relock,
    /// Windows did not lock.
    Failed,
}

/// A card that should be on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub kind: CardKind,
    /// The lock the card is about.
    pub key: Key,
    pub what: Kind,
    /// The lock time, or the end of the locked period, in Unix ms.
    pub at: i64,
    pub cutoff: i64,
    /// Seconds until the PC locks, for countdown cards.
    pub seconds: Option<i64>,
    pub postpone_minutes: i64,
    pub actions: Vec<Action>,
}

/// What the tray menu shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Hidden,
    /// A lock can still be postponed or skipped.
    Open {
        key: Key,
        lock: i64,
        cutoff: i64,
        left: i64,
        strict: bool,
        today: bool,
        postpone_minutes: i64,
        what: Kind,
    },
    CutoffPassed {
        lock: i64,
        strict: bool,
        what: Kind,
    },
    Next {
        lock: i64,
        what: Kind,
    },
    Skipped {
        next: Option<i64>,
    },
    Late {
        can_skip: bool,
    },
    LockedUntil {
        end: i64,
        /// The full length of the locked period, in ms.
        length: i64,
        can_end: bool,
    },
}

/// What the timer window shows about the coming or current lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Glance {
    /// Before the cutoff warning. `lock` is in Unix ms.
    Ahead { lock: i64, strict: bool, what: Kind },
    /// From the cutoff warning until the cutoff.
    Cutoff {
        lock: i64,
        cutoff: i64,
        strict: bool,
    },
    /// After the cutoff, until the last minute.
    Fixed { lock: i64, strict: bool, what: Kind },
    /// The last minute before a lock, or a late return: ms until the PC locks.
    Countdown { ms: i64 },
    /// Unlocked early: the end of the locked period, and ms until it locks
    /// again.
    Relock { end: i64, ms: i64 },
    /// In the locked period with nothing counting down.
    Locked { end: i64, strict: bool },
}

/// How long before a lock, in ms, the timer window counts down the seconds.
const LAST_MINUTE: i64 = MINUTE;

/// The lock that matters right now, the most pressing first. The tray menu and
/// the timer window both start from this, so they never disagree.
enum Current<'a> {
    /// In a locked period, with the longest time left of any, and the full
    /// length of that period.
    Period {
        left: i64,
        length: i64,
    },
    /// Warning of a late return.
    Late(&'a Occurrence),
    /// A lock past its cutoff, the soonest first.
    Fixed(&'a Occurrence),
    /// A lock that can still be postponed or skipped.
    Adjustable(&'a Occurrence),
    None,
}

impl Engine {
    /// The lock that matters right now.
    fn current(&self, now: Moment, zone: &dyn Zone) -> Current<'_> {
        let all = &self.saved.occurrences;
        if let Some((left, length)) = all
            .iter()
            .filter(|o| o.active())
            .filter_map(|o| {
                o.period
                    .as_ref()
                    .map(|p| (p.left.remaining, o.rules.locked.max(MINUTE)))
            })
            .max_by_key(|(left, _)| *left)
        {
            return Current::Period { left, length };
        }
        if let Some(o) = all
            .iter()
            .filter(|o| o.warning_of_late_return())
            .min_by_key(|o| o.lock_instant(zone))
        {
            return Current::Late(o);
        }
        if let Some(o) = all
            .iter()
            .filter(|o| o.pending() && o.fixed.is_some() && !o.missed(now, zone))
            .min_by_key(|o| o.remaining(now, zone))
        {
            return Current::Fixed(o);
        }
        match self.adjustable(now, zone) {
            Some(i) => Current::Adjustable(&all[i]),
            None => Current::None,
        }
    }

    /// What the timer window should show about locks. Changes nothing.
    pub fn glance(&self, now: Moment, zone: &dyn Zone) -> Option<Glance> {
        let o = match self.current(now, zone) {
            Current::Period { left, .. } => {
                let end = now.wall + left;
                return Some(match self.enforcer {
                    Enforcer::Relock { until } if self.held.is_none() => Glance::Relock {
                        end,
                        ms: until - now.awake,
                    },
                    _ => Glance::Locked {
                        end,
                        strict: self
                            .saved
                            .occurrences
                            .iter()
                            .filter(|o| o.active())
                            .any(|o| o.rules.day.strict),
                    },
                });
            }
            Current::Late(o) => {
                let ms = match o.late_short {
                    Some(short) => short.remaining,
                    None => o.late.map_or(0, |d| d.remaining),
                };
                return Some(Glance::Countdown { ms });
            }
            Current::Fixed(o) | Current::Adjustable(o) => o,
            Current::None => return None,
        };
        let left = o.remaining(now, zone);
        let lock = now.wall + left;
        let strict = o.rules.day.strict;
        let what = o.kind();
        let cutoff = o.cutoff_instant(zone);
        Some(match () {
            _ if left <= LAST_MINUTE => Glance::Countdown { ms: left.max(0) },
            _ if o.fixed.is_some() => Glance::Fixed { lock, strict, what },
            _ if cutoff - now.wall <= o.rules.warn_before_cutoff => Glance::Cutoff {
                lock,
                cutoff,
                strict,
            },
            _ => Glance::Ahead { lock, strict, what },
        })
    }

    /// The card that should be on screen, the most urgent first.
    pub fn card(&mut self, now: Moment, session: Session, zone: &dyn Zone) -> Option<Card> {
        if !session.present() || self.held.is_some() {
            return None;
        }
        self.period_card(now)
            .or_else(|| self.late_card(zone))
            .or_else(|| self.upcoming_card(now, zone))
            .or_else(|| self.cutoff_card(now, zone))
    }

    /// Close a card without changing the lock.
    pub fn dismiss(&mut self, card: &Card) {
        let cutoff = card.cutoff;
        match card.kind {
            CardKind::Failed => self.failure_dismissed = true,
            CardKind::Late | CardKind::Relock => self.countdown_dismissed = true,
            CardKind::Cutoff { .. } => self.change(card.key, |o| o.cutoff_dismissed = Some(cutoff)),
            CardKind::Upcoming => self.change(card.key, |o| o.lock_dismissed = true),
        }
    }

    fn change(&mut self, key: Key, change: impl Fn(&mut Occurrence)) {
        self.saved
            .occurrences
            .iter_mut()
            .filter(|o| o.key() == key && (o.pending() || o.active()))
            .for_each(change);
        self.dirty = true;
    }

    fn period_card(&self, now: Moment) -> Option<Card> {
        let (key, what, period) = self
            .saved
            .occurrences
            .iter()
            .filter(|o| o.active())
            .filter_map(|o| o.period.as_ref().map(|p| (o.key(), o.kind(), p)))
            .max_by_key(|(_, _, p)| p.left.remaining)?;
        let (kind, ms) = match self.enforcer {
            Enforcer::Relock { until } => (CardKind::Relock, Some(until - now.awake)),
            Enforcer::Retry { .. } | Enforcer::Attempting { .. } if self.failure_reported => {
                (CardKind::Failed, None)
            }
            _ => return None,
        };
        let dismissed = match kind {
            CardKind::Failed => self.failure_dismissed,
            _ => self.countdown_dismissed,
        };
        if dismissed {
            return None;
        }
        let end = self.can_end().then_some(Action::EndPeriod);
        Some(Card {
            kind,
            key,
            what,
            at: now.wall + period.left.remaining,
            cutoff: 0,
            seconds: ms.map(whole_seconds),
            postpone_minutes: 0,
            actions: with_dismiss(end),
        })
    }

    fn late_card(&self, zone: &dyn Zone) -> Option<Card> {
        if self.countdown_dismissed {
            return None;
        }
        let o = self
            .saved
            .occurrences
            .iter()
            .filter(|o| o.warning_of_late_return())
            .min_by_key(|o| o.lock_instant(zone))?;
        let left = match o.late_short {
            Some(short) => short.remaining,
            None => o.late?.remaining,
        };
        let skip = (!o.rules.day.strict).then_some(Action::SkipLate);
        Some(Card {
            kind: CardKind::Late,
            key: o.key(),
            what: o.kind(),
            at: o.lock_instant(zone),
            cutoff: 0,
            seconds: Some(whole_seconds(left)),
            postpone_minutes: 0,
            actions: with_dismiss(skip),
        })
    }

    fn upcoming_card(&self, now: Moment, zone: &dyn Zone) -> Option<Card> {
        let o = self
            .saved
            .occurrences
            .iter()
            .filter(|o| {
                let left = o.remaining(now, zone);
                o.pending() && !o.lock_dismissed && left > 0 && left <= o.rules.warn_before_lock
            })
            .min_by_key(|o| o.remaining(now, zone))?;
        Some(Card {
            kind: CardKind::Upcoming,
            key: o.key(),
            what: o.kind(),
            at: now.wall + o.remaining(now, zone),
            cutoff: 0,
            seconds: None,
            postpone_minutes: 0,
            actions: with_dismiss(None),
        })
    }

    /// Shown from before the cutoff until dismissed. It repeats before a moved
    /// cutoff only while another postponement remains.
    fn cutoff_card(&mut self, now: Moment, zone: &dyn Zone) -> Option<Card> {
        let o = self.saved.occurrences.iter_mut().find(|o| {
            let cutoff = o.cutoff_instant(zone);
            let shown = o.cutoff_shown == Some(cutoff);
            let may_show = o.postponements == 0 || o.postponements_left() > 0;
            o.pending()
                && o.rules.warn_before_cutoff > 0
                && o.cutoff_dismissed != Some(cutoff)
                && o.remaining(now, zone) > 0
                && cutoff - now.wall <= o.rules.warn_before_cutoff
                && (shown || (may_show && o.fixed.is_none()))
        })?;
        let cutoff = o.cutoff_instant(zone);
        self.dirty |= o.cutoff_shown != Some(cutoff);
        o.cutoff_shown = Some(cutoff);
        let passed = o.fixed.is_some();
        let postpone = (!passed && o.postponements_left() > 0).then_some(Action::Postpone);
        Some(Card {
            kind: CardKind::Cutoff { passed },
            key: o.key(),
            what: o.kind(),
            at: now.wall + o.remaining(now, zone),
            cutoff,
            seconds: None,
            postpone_minutes: o.rules.postpone / MINUTE,
            actions: with_dismiss(postpone),
        })
    }

    pub fn status(&self, now: Moment, zone: &dyn Zone) -> Status {
        let all = &self.saved.occurrences;
        let today = zone.day_of(now.wall);
        match self.current(now, zone) {
            Current::Period { left, length } => {
                return Status::LockedUntil {
                    end: now.wall + left,
                    length,
                    can_end: self.can_end(),
                }
            }
            Current::Late(o) => {
                return Status::Late {
                    can_skip: !o.rules.day.strict,
                }
            }
            Current::Fixed(o) => {
                return Status::CutoffPassed {
                    lock: now.wall + o.remaining(now, zone),
                    strict: o.rules.day.strict,
                    what: o.kind(),
                }
            }
            Current::Adjustable(o) => {
                return Status::Open {
                    key: o.key(),
                    lock: o.lock_instant(zone),
                    cutoff: o.cutoff_instant(zone),
                    left: o.postponements_left(),
                    strict: o.rules.day.strict,
                    today: o.day == today,
                    postpone_minutes: o.rules.postpone / MINUTE,
                    what: o.kind(),
                }
            }
            Current::None => {}
        }
        let next = self.next_lock(now, zone);
        if all
            .iter()
            .any(|o| o.skipped && o.day == today && o.end_of_day())
        {
            return Status::Skipped {
                next: next.map(|(lock, _)| lock),
            };
        }
        next.map_or(Status::Hidden, |(lock, what)| Status::Next { lock, what })
    }

    /// The next lock of the schedule, end-of-day or daily, within a week.
    fn next_lock(&self, now: Moment, zone: &dyn Zone) -> Option<(i64, Kind)> {
        let today = zone.day_of(now.wall);
        let settings = &self.saved.accepted;
        let pending = |o: &Occurrence| o.pending().then(|| (o.lock_instant(zone), o.kind()));
        let mut ahead = Vec::new();
        for day in today..=today + 7 {
            ahead.push(match self.find(day) {
                Some(o) => pending(o),
                None => {
                    let d = settings.day(weekday(day));
                    d.enabled
                        .then(|| (zone.instant(day, d.time.0), Kind::EndOfDay))
                }
            });
            for d in settings.daily.iter().filter(|d| d.days.has(weekday(day))) {
                ahead.push(match self.find_daily(d.id, day) {
                    Some(o) => pending(o),
                    None => {
                        let o = Occurrence::daily(day, d, settings);
                        Some((o.lock_instant(zone), o.kind()))
                    }
                });
            }
        }
        ahead
            .into_iter()
            .flatten()
            .filter(|(at, _)| *at > now.wall)
            .min_by_key(|(at, _)| *at)
    }

    /// Today's locks, end-of-day and daily, with any one-off lock that is set,
    /// in the order they lock. A lock turned on too late for today is left out.
    pub fn today(&self, now: Moment, zone: &dyn Zone) -> Vec<Line> {
        let today = zone.day_of(now.wall);
        let next = self
            .saved
            .occurrences
            .iter()
            .filter(|o| o.pending() && !o.missed(now, zone))
            .map(|o| o.lock_instant(zone))
            .min();
        let can_skip: Vec<Key> = self
            .adjustables(now, zone)
            .map(|i| self.saved.occurrences[i].key())
            .collect();
        let mut lines: Vec<Line> = self
            .saved
            .occurrences
            .iter()
            .filter(|o| match o.one_off {
                Some(_) => o.pending() || o.active(),
                None => o.day == today && !o.cancelled,
            })
            .map(|o| {
                let at = o.lock_instant(zone);
                let state = match () {
                    _ if o.done => LineState::Done,
                    _ if o.skipped => LineState::Skipped,
                    _ if o.active() => LineState::Locked,
                    _ if o.missed(now, zone) => LineState::Missed,
                    _ if Some(at) == next => LineState::Next,
                    _ => LineState::Later,
                };
                Line {
                    key: o.key(),
                    what: o.kind(),
                    at,
                    state,
                    strict: o.rules.day.strict,
                    can_skip: can_skip.contains(&o.key()),
                }
            })
            .collect();
        lines.sort_by_key(|l| l.at);
        lines
    }
}

/// One of today's locks, as a line of the list on the hover card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub key: Key,
    pub what: Kind,
    /// The lock time, after postponements, in Unix ms.
    pub at: i64,
    pub state: LineState,
    pub strict: bool,
    /// Its cutoff has not passed, so it can still be skipped or postponed.
    pub can_skip: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineState {
    Done,
    Skipped,
    /// In its locked period.
    Locked,
    /// The PC was away when it was due, past the return window.
    Missed,
    /// The next lock to come.
    Next,
    Later,
}

fn with_dismiss(first: Option<Action>) -> Vec<Action> {
    first.into_iter().chain([Action::Dismiss]).collect()
}

fn whole_seconds(ms: i64) -> i64 {
    (ms.max(0) + 999) / 1000
}
