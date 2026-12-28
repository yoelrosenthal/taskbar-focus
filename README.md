<div align="center">

<img src="focus-app-icons/icon-256.png" width="120" alt="Taskbar Focus app icon">

# Taskbar Focus

[![Crates.io](https://img.shields.io/crates/v/taskbar-focus?logo=rust&label=crates.io)](https://crates.io/crates/taskbar-focus)
[![CI](https://github.com/yoelrosenthal/taskbar-focus/actions/workflows/ci.yml/badge.svg)](https://github.com/yoelrosenthal/taskbar-focus/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-007ec6)](LICENSE)
[![Platform: Windows](https://img.shields.io/badge/platform-Windows-0078D4)](#install)

**A small focus timer for the Windows taskbar.**

It mutes notifications while you focus, brings them back for breaks, and can
lock the PC at the end of the day.

Windows 10 or 11 · No administrator rights · No network access

</div>

## Install

With [Scoop](https://scoop.sh):

```powershell
scoop bucket add taskbar-focus https://github.com/yoelrosenthal/taskbar-focus
scoop install taskbar-focus
```

Or download `taskbar-focus.exe` from the
[latest release](https://github.com/yoelrosenthal/taskbar-focus/releases/latest),
or run `cargo install taskbar-focus`.

## Using it

The Taskbar Focus icon is next to the clock. Click the ring to start or
pause, and right-click for everything else.

![Tray menu during a focus session, with today's lock time at the top and the Postpone lock submenu open](docs/images/tray-menu.png)

The ring is red during focus, green during a break and grey when idle. The
crossed-out bell means notifications are muted.

![Progress ring and muted-bell icons in the Windows notification area](docs/images/tray-icons.png)

A small countdown window sits on the desktop. Drag it anywhere, or hide it from
the menu.

![Small timer window showing Focus 24:55](docs/images/timer-window.png)

By default it runs a Pomodoro cycle: focus, short break, focus again, and a long
break every fourth round. It comes with presets for 25/5, 90/15 and 15/3.

## Settings

Double-click the tray icon to open Settings.

![Settings window on the Timer page, with preset and lengths](docs/images/settings-window.png)

You can change the timer lengths, notifications and sounds, Do Not Disturb, the
timer window and all keyboard shortcuts.

## PC lock

Taskbar Focus can lock the PC at a set time on the days you choose. Set the
days and times in **Settings → PC lock**.

### Before the lock

The cutoff is 30 minutes before the lock. Until then you can postpone the lock
or skip today. Ten minutes before the cutoff, a warning opens in the middle of
the screen. **Postpone** adds 30 minutes. Its arrow lists shorter
postponements in 5-minute steps, each with the lock time it gives. You get two
postponements a day, whatever their length.

![Lock warning with the Postpone list open, showing 5 to 30 minutes and the lock time each gives](docs/images/lock-warning.png)

The tray menu shows the lock time on its first line and has the same
actions.

### In the timer window

On a lock day the timer window shows the lock time next to the clock. Near the
cutoff it turns amber and counts down to the cutoff. In the last minute the
whole window turns amber and counts the seconds, and in the last 10 seconds the
screen darkens. Clicks still go through.

Rest the pointer on the timer window to open a card with the lock time, the
cutoff, the postponements left and a timeline: grey until the cutoff, amber up
to the lock, red while the PC stays locked. Point at a stretch to see what it
means. Before the cutoff the card also has **Postpone** and **Skip today**.

![Card above the timer window, with a timeline of grey, amber and red stretches labelled Now 1:34, Cutoff 2:18 and Lock 2:48](docs/images/lock-hover.png)

### After the lock

If you unlock within 15 minutes, the PC locks again after a 10-second warning.
On a normal day the tray menu can end this locked period early.

On a **Strict** day you can't exit the app or end the locked period early, and
after the cutoff you can't hide the timer window. Signing out, shutting down
and your password always work.

The lock only happens while the app is running, so turn on **Start with
Windows**.

### Lock once

To lock the PC once, choose **Lock in...** in the tray menu. Pick how soon it
locks, from 1 minute to 12 hours, how long it stays locked, from 1 minute to 2
hours, and whether it is **Strict**. The panel shows when the PC locks and when it unlocks before you
set it.

The timer window counts down to the lock and shows how long it lasts. You can
cancel or postpone the lock until 5 minutes before it, from the tray menu or
the card over the timer window. Five minutes before, a warning opens, and in
the last minute the timer window counts the seconds. A lock set 5 minutes
or less ahead can't be cancelled.

A one-off lock doesn't change your end-of-day locks. Setting a new one replaces
the one already set, until 5 minutes before it.

### Daily locks

A daily lock locks the PC at the same time on the days you pick, such as lunch
at 12:30 on weekdays, besides the end-of-day lock. To add one, choose **Lock
in...** in the tray menu and switch the panel to **Every day**. Give it a name
and, if you like, an icon: press the box left of the name and pick one, or type to
search, such as "lunch" or "walk". Then set the time with **−** and **+** (5 minutes a
press, an hour with Shift) or a quick pick, choose the days, how long it stays
locked, from 1 minute to 2 hours, and whether it is **Strict**, then press
**Add to schedule**. There is room for six.

Five minutes before a daily lock, a warning opens, and in the last minute the
timer window counts the seconds. Up to that warning you can postpone it, or
skip it for today only, and it locks again on its next day; once the warning
opens, it can no longer be postponed or skipped. A daily lock added less than 5
minutes before its time starts on its next day.

When there are daily locks, the card over the timer window lists all of
today's locks: which are done, which is next, and the end-of-day lock. Press
**✎** beside a daily lock to change or delete it, or **✕** to skip it today.

You can also add, change and delete daily locks in Settings: on the PC lock
page, under **Daily locks**, press **+ Add daily lock** and fill in the lock right there. Each lock
listed has **Edit** and a button that deletes it.

## Shortcuts

| Action | Default |
| --- | --- |
| Start or pause | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>F</kbd> |
| Skip to the next interval | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>B</kbd> |

These work from any app. The tray menu also has a letter for each line.

## Command line

Everything in the tray menu, the timer window's card and the Settings window
also works from a terminal or a script. Each command goes to the running app
and prints what happened. A timer, lock or window command starts the app
first if it is closed.

```powershell
taskbar-focus --start                  # also --break, --pause, --resume, --stop, --skip
taskbar-focus --status                 # the timer and the next PC lock
taskbar-focus --status --json          # the same, as JSON
taskbar-focus --postpone-lock 15       # also --skip-lock, --end-locked-period
taskbar-focus --lock-in 30 --for 15    # lock once, 30 min from now, for 15 min
taskbar-focus --hide-timer             # also --show-timer, --reset-timer, --settings
taskbar-focus --list-settings          # every setting as name = value
taskbar-focus --get lock.friday.time
taskbar-focus --set lock.friday.time 17:30
taskbar-focus --help                   # every command, with examples
```

The exit code tells a script how the command went.

| Code | Meaning |
| --- | --- |
| 0 | Done. |
| 1 | Refused. The message gives the reason, such as a passed cutoff or a strict lock. |
| 2 | Mistyped. The message shows the right form. |
| 3 | The app is not running. |

A command that sets a state can be repeated safely. A second `--pause` leaves
the timer paused and exits with 0, and a second `--skip-lock` says the lock is
already skipped. `--toggle`, `--skip` and `--postpone-lock` act again each
time they run.

Strict focus and strict lock days still ask on screen before they give way,
and so does a `--set` that would loosen them. The command waits for your
answer, and exits with 1 if you keep the setting.

`--set` accepts the same values as the Settings window and refuses a number
outside its range. When the app is closed, `--list-settings`, `--get` and
`--set` read and write the settings file without starting the app. Presets are
numbered from 0, as `--list-settings` shows. You can change them from the
command line, but not add or remove them.

In PowerShell, pipe the output so the shell waits for the answer, as in
`taskbar-focus --status | Out-String`. Redirecting with `>` captures nothing.

## Privacy

No account, no telemetry and no network access. The app keeps its settings as
plain text in `%APPDATA%\taskbar-focus`.

## Uninstall

Turn off **Start with Windows**, then run `scoop uninstall taskbar-focus` or
`cargo uninstall taskbar-focus`, or delete the exe.

## License

[MIT](LICENSE)
