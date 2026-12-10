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
break every fourth round. Presets for 25/5, 90/15 and 15/3 are included.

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
or skip today, and 10 minutes before the cutoff a warning opens in the middle
of the screen. **Postpone** adds 30 minutes. Its arrow lists shorter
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
cutoff, the postponements left and a timeline. Point at a mark on the timeline
to see what it means. Before the cutoff the card also has **Postpone** and
**Skip today**.

![Card above the timer window, with the pointer on the timeline's last mark: until 1:08, unlocking before this locks it again](docs/images/lock-hover.png)

### After the lock

If you unlock within 15 minutes, the PC locks again after a 10-second warning.
On a normal day the tray menu can end this locked period early.

On a **Strict** day you can't exit the app or end the locked period early, and
after the cutoff you can't hide the timer window. Signing out, shutting down
and your password always work.

The lock only happens while the app is running, so turn on **Start with
Windows**.

## Shortcuts

| Action | Default |
| --- | --- |
| Start or pause | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>F</kbd> |
| Skip to the next interval | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>B</kbd> |

These work from any app. The tray menu also has a letter for each line.

## Command line

Everything in the tray menu, the timer window's card and the Settings window
can also be done from a terminal or a script. Commands go to the running app
and print what happened:

```powershell
taskbar-focus --start                  # also --break, --pause, --resume, --stop, --skip
taskbar-focus --status                 # the timer and the coming PC lock
taskbar-focus --status --json          # the same, for scripts
taskbar-focus --postpone-lock 15       # also --skip-lock, --end-locked-period
taskbar-focus --hide-timer             # also --show-timer, --reset-timer, --settings
taskbar-focus --list-settings          # every setting as name = value
taskbar-focus --set lock.friday.time 17:30
taskbar-focus --help                   # every command, with examples
```

A command exits with 0 when it was done, 1 when it was refused (the reason is
printed: past the cutoff, a strict lock in force), 2 for a mistyped command
and 3 when the app is not running. Strict focus and strict locks still ask on
screen, as does a `--set` that would loosen them, and the command waits for
your answer. `--set` follows the same rules
as the Settings window, and works on the settings file when the app is
closed.

In PowerShell, capture or pipe the output (`taskbar-focus --status |
Out-String`) so the shell waits for the result.

## Privacy

No account, no telemetry and no network access. Settings are stored as plain
text in `%APPDATA%\taskbar-focus`.

## Uninstall

Turn off **Start with Windows**, then run `scoop uninstall taskbar-focus` or
`cargo uninstall taskbar-focus`, or delete the exe.

## License

[MIT](LICENSE)
