# Taskbar Focus

A focus timer for Windows that mutes notifications while you work and can end
the working day by locking the PC.

## Language

### PC lock

**PC lock**:
The locking of the PC at a time set for that day of the week. Each day of the
week has its own configuration.
_Avoid_: Scheduled lock, lock screen, auto-lock, shutdown, curfew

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
follows a late return or a start during a locked period.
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
