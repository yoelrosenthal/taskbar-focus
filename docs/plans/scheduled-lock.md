# Plan: PC lock

Status: reviewed once for logic, Windows behaviour and user experience, then
revised. Confirmed by the maintainer, including Q27 to Q30 and the defaults in
section 3, and re-reviewed for logic, Windows behaviour and user experience. The
code was reviewed by Opus and Fable.
Implemented. Tried with real locking on a normal day: the lock came on time, each
unlock within the locked period was locked again within 10 seconds, and an unlock
after the period stayed unlocked. Strict days, sleep and Remote Desktop are not yet
tried with real locking.
Vocabulary: see `GLOSSARY.md`.

## 1. Goal

Lock the PC at a time set per weekday. The lock can be postponed only by hand,
and only before a cutoff (30 minutes before the lock by default).

## 2. Agreed behaviour

| # | Decision |
| --- | --- |
| Schedule | Each weekday has its own on/off, lock time and strict switch. Prefilled 5:45 PM, every day off |
| Shared settings | Cutoff 30 min; warning 10 min before the cutoff; warning 1 min before the lock; longest postponement 30 min, at most 2 per day; locked period 15 min; return window 30 min; relock delay 10 s. All configurable |
| Cutoff | Postpone and Skip are unavailable after it, on normal and strict days, except the late-return skip below. It moves with a postponed lock |
| Postponement | Any length from 5 min up to the longest postponement, in 5-minute steps, and the longest itself; the longest is the default. Every postponement counts toward the daily maximum, whatever its length. Adds the chosen length to the lock time. Crossing midnight still belongs to the original day |
| Skip | Cancels one day's lock before the cutoff. Asks for confirmation on a strict day |
| Strict lock | After the cutoff, Exit and `--quit` are refused, the timer window cannot be hidden and is shown again if it was, and that day's lock stays fixed, including its strict switch, until the locked period ends. Every other change applies at once, and Save says so (Q29). Sign-out, shutdown and Task Manager are never blocked |
| Normal day | Settings and Exit keep working after the cutoff |
| Focus session | The lock pauses a running timer. It stays paused until resumed by hand |
| Do Not Disturb | Released by the lock; resuming focus turns it back on |
| Locked period | 0 to 120 min, shared by all days; 0 locks once. It ends at a fixed time and keeps counting while asleep or off |
| Early unlock | Shows "Locked until ..." for the relock delay, then locks again |
| Start during a locked period | Treated as an early unlock: "Locked until ..." for the relock delay, then lock again (Q30, decided by the maintainer, replacing the 1-minute warning first released). Nothing is locked if the period ends within the delay. Each start gives the delay afresh, so restarting the app repeatedly postpones the relock by the delay each time |
| Time format | Shown in the Windows format; `5:45 PM` and `17:45` are both accepted (Q28) |
| Emergency exit | Normal day: an **End locked period** button with confirmation. Strict day: none |
| Asleep, off or app closed | Back within the return window: 1-minute warning, lock, full locked period from then. On a normal day that warning offers **Skip today**; a strict day still locks (Q27). Showing that warning does not extend the window: back after both the window and the warning's deadline, the lock is missed on every day. Back inside the window but after the deadline: a card for the relock delay, with **Skip today** on normal days, then lock (decided by Opus and Fable for the maintainer). Later: skip to the next lock. Already locked at lock time: the period starts at the lock time |
| Persistence | Postponements, skip, passed cutoff and locked period survive an app restart and a clock change |
| Lock failure | Overlay, `activity.log` entry, retry every 30 s until the locked period ends, or for one minute when it is 0 |
| Warnings | Centre overlay, so Do Not Disturb cannot hide them. Before the cutoff: **Postpone 30 min**, with a drop-down of the shorter lengths, and **Dismiss**. Before the lock: **Dismiss** only, apart from the late-return skip. Neither pauses the timer |
| Controls | New **PC lock** settings page; tray line with the next lock, **Postpone** and **Skip**; `--postpone-lock [MINUTES]`, defaulting to the longest and refusing a length not offered; no hotkey |
| Autostart | "Start with Windows" checkbox, off by default |
| Timer window | On a lock day a chip beside the clock shows the lock, changing only at the warning steps: a quiet outline with the lock time ("5:45", or "at 17:45" on a 24-hour clock), filling as a day bar over the last 2 hours; an amber outline "Cutoff 10m" from the cutoff warning; solid amber "24m", minutes to the lock, after the cutoff; in the last minute, and during a late-return warning, the window turns amber with the lock countdown as the big number and the timer small ("Focus 22:49"), without the chip; "Until 6:00" with the relock countdown after an early unlock. "Lock 6:15" or "Skipped" shows for 4 s after a change. Strict days draw the padlock filled. The phase name ("Focus") keeps its place in front of the chip while the clock has to give up no more than a quarter of its width for it, keeping the app icon if it can. Otherwise the name goes, and when the chip needs room, the app icon is left out first, then the clock shrinks from 0.52 of the free width towards 0.40, only as far as needed; room is measured for the widest text the step can show, so nothing shifts as the numbers count down. A label that still does not fit is cut down: phase name, then the longer text, then the padlock alone |
| Hover card | Resting the pointer on the timer window for half a second, while the chip shows, opens a card above it (below when there is no room): the lock time, minutes left, the cutoff, postponements left, a timeline of coloured stretches (grey until the cutoff, amber up to the lock, red while locked, faded where the time has passed) labelled with each start's name and time and a dot at the present, where pointing at a stretch or its start explains it, and before the cutoff **Postpone** (with the same drop-down) and **Skip today**; during a late-return warning on a normal day, **Skip today**; in a locked period on a normal day, **End locked period**. Its buttons light up under the pointer, the split button's two parts separately. The card never takes focus (the Postpone list it opens does, while open), closes once the pointer has left it and the window, and every action is also in the tray menu |
| Menu lines | The tray and right-click menu start with one greyed line in the chip's words: "Lock at 5:45 PM (cutoff 5:15 PM)", "Cutoff in 10 min (5:15 PM)", "Locks in 24 min (5:45 PM)", "Locked until 6:00 PM", "Next lock: Thu 5:45 PM". The lock's actions stay in their own section further down |
| Last seconds | In the last 10 s before the app locks the PC, including the relock countdown, a click-through dark layer fades in on every monitor, following monitors that come and go meanwhile, under the card and the timer window. The lock never waits for it, and a failure to create it is logged once |
| Delivery | Icon is a separate pull request (`release:patch`); this is `release:minor` |

## 3. Design

### `lock` module (pure)

A state machine beside `timer`: input is the schedule, the saved state and the
current time; output is effects. It never calls Windows.

- An **occurrence** is keyed by its original local date. The next one is
  **armed**: saved ahead of its cutoff with every setting that governs it. On
  startup, saved occurrences are brought up to date before newly loaded settings
  apply, so editing the file while the app is closed cannot avoid a strict lock. The last
  accepted weekly schedule is saved too, and every occurrence whose cutoff passed
  while closed is reconciled from it first.
- Pending and active occurrences are kept until they finish, independently of
  the search for the next one.
- The lock's local time is resolved to an instant first. Cutoff and warnings are
  instants derived from it. A local time skipped by daylight saving moves
  forward by the size of the gap; a repeated one uses the first.
  `TzSpecificLocalTimeToSystemTime` matches the second rule but resolves a skipped
  time before the gap, so that case is detected and corrected.
- Before the cutoff a lock follows local time. At the cutoff its instant is
  fixed, so a time-zone change does not move it.
- The cutoff latch applies to every day. On strict days the relock delay is also
  fixed with the lock, as part of that day's lock in the Strict lock row.
- The locked period starts at the first lock attempt, or at the lock time when
  the PC was observed to be locked then. Retries never move its end. With a zero
  period, retries stop after one minute, and strict restrictions hold until the
  lock is confirmed or that minute ends.
- A missed occurrence releases strict restrictions and is not recorded as
  finished, so moving the clock forward and back does not discard it.
- Overlapping occurrences are enforced independently. Ending a normal period
  does not end a strict one.
- Remaining time is checkpointed and never increases. Within one sign-in it uses
  `GetTickCount64`, which counts sleep and ignores clock changes. The sign-in is
  identified by the session's saved logon time, because a lower tick count alone
  misses some reboots. After a new sign-in, or when the logon time cannot
  be read, it is the smaller of the checkpoint and the saved end.
- The late-return warning lasts a fixed 60 s, separate from the
  configurable warning before the lock. Their deadlines are saved, so restarting
  does not renew them. A countdown still ahead of its deadline continues, even
  past the end of the return window.
- "Return" means unlocked and connected with the app running, so a standby wake
  does not spend the warning. "Observed locked" requires the app to have been
  running and awake at that moment; otherwise the asleep rule applies.
- Locking by hand during such a warning starts the period at its deadline, if the
  app was awake then.
- The first attempt is saved immediately before the lock call. With a zero
  period, a restart after a saved attempt never retries on any day: the
  occurrence is finished and `activity.log` records that its outcome is unknown.
  With no saved attempt, the return-window rule applies.
- Only a day newly enabled or retimed counts as changed. If the cutoff of its
  current lock, or the cutoff the new time would have today, has already passed,
  it starts with its next occurrence, and Save says so. Raising the cutoff past
  the present keeps the coming lock's old cutoff, and Save says so; pending warnings, attempts
  and periods are otherwise kept. Disabling a normal day cancels its lock and
  warnings if no attempt was made, and its other settings apply at once until
  then; a period already started keeps its end.
- Every action (postpone, skip, end, exit, save) is validated when it executes,
  after any confirmation, against the occurrence, the latch and the current time.
- If the app was not running and cannot know whether the PC was locked at the
  lock time, it is treated as unlocked.

### Persistence

`%APPDATA%\taskbar-focus\lock.toml`, written atomically on every state change,
plus the periodic checkpoint. A failed write produces a visible warning. An
unreadable file is renamed and reported, and the app starts with no pending lock.
A file that cannot be read because another program holds it is left alone, and
nothing is saved until a restart. A settings file that cannot be used keeps the
schedule last accepted. Values out of range are corrected on load. The temporary
file is flushed before it replaces the old one; a failed save is retried; a failed replacement
keeps the old one.

### `os::lock`

- `LockWorkStation` (`Win32_System_Shutdown`) only starts the lock. It fails if
  the session was unlocked at the call and no lock notification arrives within
  5 s, measured on the existing timer, never by sleeping on the UI thread.
- Never called while the session is locked, disconnected or inside the relock
  delay. Retries do not reopen the failure overlay.
- `WTSRegisterSessionNotification` (`Win32_System_RemoteDesktop`) with
  `NOTIFY_FOR_THIS_SESSION`, checking the session id, and unregistered before the
  window is destroyed.
- Connection and lock state are separate. Disconnected is not locked, and a
  disconnect does not clear a known lock or restart a period already running. A
  lock due while disconnected runs on reconnection under the return-window rule.
- Registration comes before any lock and is retried until it succeeds; until then
  the lock state is unknown. The query is repeated on resume. State is learned from notifications. The
  startup query is `WTSInfoEx`, trusted only when it succeeds with `Level` 1,
  because 0 means locked. Failed or unknown means unknown: attempt a due lock, but
  a missing notification is then not reported as a failure. Visibility and `OpenInputDesktop` are not used.
- The relock delay uses `QueryUnbiasedInterruptTime`, so it pauses in sleep and
  hibernation but not in Modern Standby.

### `os::autostart`

A quoted `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value, present only
while the checkbox is on. For Scoop, use the shim if present, else `current`,
never the version directory. Verify across an update made while the app is closed.
A command over 260 characters is refused with a message. Task Manager's own startup
switch is never touched; the README says it can still stop the app from starting.

### Orchestrator and UI

- `Orchestrator::tick` drives the lock engine; `UiEvent` gains lock variants.
- Locking sends `Pause` directly and clears `alert_paused_timer`.
- A PC lock explicitly requests the DND release, because pausing an
  already paused timer has no effect and `apply` returns early. Suppression is
  persisted until the timer starts or resumes and is restored before startup can
  engage DND.
- Lock overlays use their own window slot and a generalised card with up to two
  buttons. Countdown cards (early unlock, late return) have no dimmed
  area, because it would block every click during the countdown, and always
  have **Dismiss**, which closes the card without stopping the countdown. Unlike alerts, a click on the dimmed area does not close them, and
  they stay until dismissed or no longer relevant.
- The cutoff warning repeats before a moved cutoff while a postponement remains.
  It offers **Postpone** only then, and drops it once the cutoff passes while
  still showing the lock time. If a short postponement leaves the new cutoff
  inside the warning, the warning does not reopen at once.
- **Postpone** is a split button: the main part postpones by the longest
  postponement, and its arrow opens a list of 5, 10, ... up to the longest, in
  bold, each with the lock time it gives ("15 min → 6:00"). The list is drawn
  in the card's dark colours rather than as a Windows menu, and works like one:
  it is a window of its own that takes the keyboard while open, unlike the
  cards, and Escape or a click elsewhere closes it, as does a lock coming due.
  The tray menu's Postpone submenu shows the same lines. A longest postponement that is not a multiple of 5 is offered after
  the 5-minute steps below it, so existing settings keep working unchanged.
- The early-unlock card counts down and carries **End locked period** on
  normal days. While its confirmation is open the card is hidden and that
  countdown is paused in the engine, not only on screen.
- When locked periods overlap, "Locked until ..." shows the latest end, and **End
  locked period** is offered only while no strict period is active.
- Exit and `--quit` are refused on a strict day. `WM_CLOSE` still closes the
  window, because Task Manager uses it. `WM_QUERYENDSESSION` is never refused.
- A lock due while a menu, confirmation or message box is open cancels it first,
  then runs from the main loop. If the nested loop has not closed after 2 s, it
  runs from there. The countdown paused by **End locked period** is not due. A nested loop that takes `WM_QUIT` posts it again. `WM_COPYDATA` copies the
  command, posts it and returns, so a refusal never blocks the caller.
- Refusals, failed `lock.toml` writes and the Save notice are shown on a lock
  overlay, or a dialog from Settings. `UiEvent::Warn` is a tray toast that Do Not
  Disturb hides. The Save notice appears only when a lock change does not
  apply to the coming lock: a fixed strict lock, or a passed cutoff. Forwarded commands return nothing.
- PC lock page: one compact row per weekday (on/off, time, strict), then cutoff,
  postponement, maximum and locked period, then the remaining timings under
  **Advanced**. Restore defaults covers the page. **Start with Windows** is on
  the General page, since it is not only about the lock.
- Bounds: cutoff 0 to 720 min; warning before cutoff 0 to 120; warning before
  lock 0 to 30 and not above the cutoff unless the cutoff is 0; postponement 1 to
  240; maximum 0 to 10; locked period 0 to 120; return window 0 to 240; relock
  delay 5 to 300 s. Values outside are clamped on load and rejected on Save
  with a message giving the allowed range or time format.
- Times use the Windows short time pattern (`LOCALE_SSHORTTIME`), without seconds.
  Input accepts 24-hour and 12-hour forms with the locale's separator and markers
  as well as `:` and AM/PM.
- Tray line by state: hidden with no lock enabled; lock time and cutoff, with
  a **Postpone lock** submenu of the same lengths and the postponements left
  (disabled at 0), and **Skip today**; lock time
  with "cutoff passed"; "next ..." when no lock remains today; "skipped, next ...";
  "locked until ...", with **End locked period** when it is allowed. During a
  normal-day late-return warning it offers **Skip today**.
- Postpone and Skip act only on the lock they were shown for: one whose original
  date, or cutoff, is today, or whose cutoff warning has begun. A lock
  just after midnight is named by its time, since its cutoff is the day before.
- The overlay is not keyboard or screen-reader accessible today. The same actions
  are in the tray menu, and postponement is in the CLI.

## 4. Transparency and docs

`--explain` and `SECURITY.md` state the lock call, relocking, session
notifications, the refused Exit and the optional Run value, and what is never
blocked; both currently promise no autostart or a single registry write. Also
`activity.log`, `--help`, `README.md` and the test list in `AGENTS.md`. List
`lock.toml` in `--explain` and the README, and say to turn off **Start with
Windows** before uninstalling.

## 5. Verification

- A few tests of the pure engine only: cutoff moving with postponement, midnight,
  armed strict occurrences across restart, the return window, clock changes,
  daylight saving, and remaining time never increasing.
- A debug build uses its own data directory, mutex and window class and records
  lock calls instead of making them, so a development run never reaches the
  maintainer's settings or a running copy. A release build has no such switch.
- Real runs, with the maintainer's agreement because they lock the PC: lock,
  relock, already locked, sleep across the lock time, restart during the locked
  period, Remote Desktop, a menu and a confirmation open at lock time, sign-out
  and Task Manager on a strict day, DND release from paused focus, lock failure,
  a Scoop update, and that the logon time is stable across lock, unlock and
  reconnection.
- Screenshots of the PC lock page, tray menu, each overlay, the timer window at
  each chip step and size, the hover card and the dark layer from the maintainer.

## 6. Known limits

- Task Manager, another administrator, deleting `lock.toml`, or not starting the
  app all defeat it. The password still works during the locked period.
- After a reboot or new sign-in, moving the clock forward can end a locked period
  early.
- Any program running as the user can close the app's window with `WM_CLOSE`.
- In Modern Standby the relock delay keeps running.
- A wrong clock at the cutoff fixes the lock to that moment, so correcting the
  clock afterwards does not move the lock.
- Overlays do not show on the lock screen and may be hidden by full-screen
  programs. The lock never depends on one being seen.
- Security software may notice an unsigned program that relocks and refuses Exit.
