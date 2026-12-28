# Taskbar Focus

A focus timer for Windows that mutes notifications while you work and can end
the working day by locking the PC.

## Language

### PC lock

**PC lock**:
The locking of the PC by the app: an end-of-day lock, a daily lock or a
one-off lock.
_Avoid_: Scheduled lock, lock screen, auto-lock, shutdown, curfew

**End-of-day lock**:
A PC lock at a time set for that day of the week. Each day of the week has its
own configuration.

**Daily lock**:
A named PC lock at its own time on the weekdays chosen for it, with its own
locked period, besides the end-of-day lock. Like a one-off lock, its cutoff is
5 minutes before its lock time; skipping it skips that day only. Up to six are
kept in the configuration.
_Avoid_: Recurring lock, extra lock, scheduled lock

**One-off lock**:
A PC lock set by hand for a number of minutes from now, with its own locked
period, that happens once. Its cutoff is 5 minutes before its lock time, and
until then it can be cancelled. At most one is set at a time.
_Avoid_: Timed lock, lock timer, manual lock

**Lock time**:
The local time of day at which a PC lock is due.
_Avoid_: End time, deadline

**Postponement**:
A deliberate, manual move of one day's PC lock to a later time.
_Avoid_: Snooze, delay, push-off

**Cutoff**:
The moment, a set interval before the lock time, after which a PC lock
can no longer be postponed.
_Avoid_: Grace period, deadline

**Strict lock**:
An optional mode in which, after the cutoff, the app's own controls cannot
cancel that day's PC lock. Distinct from Strict focus, which guards a
running focus session.
_Avoid_: Commitment mode, hard lock

**Lock warning**:
A notice that something is approaching: a cutoff, a lock time, or the lock that
follows a late return.
_Avoid_: Reminder, alert

**Skip**:
A deliberate cancellation of one day's PC lock, made before the cutoff or,
on a day without a strict lock, on the warning shown when returning after the
lock time.
_Avoid_: Dismiss, disable

**Locked period**:
The time the PC is kept locked after a PC lock, unless the rules let the user
end it early.
_Avoid_: Lockout, cooldown, grace period

**Return window**:
The time after a lock time within which a person who returns to the PC is still
locked out.
_Avoid_: Grace period, catch-up window

**Relock delay**:
The time allowed between unlocking during a locked period and being locked again.
_Avoid_: Grace period, countdown
