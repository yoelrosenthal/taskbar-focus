# Changelog

All notable changes to Taskbar Focus are recorded here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and
the project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Sections below the marker are written by the release workflow when a pull
request is merged into `main`; there is no need to edit them by hand.

<!-- next-release -->

## [0.13.1] - 2027-01-01

### Fixed

- grow the lock and confirmation cards to fit their text

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.13.0...v0.13.1

## [0.13.0] - 2026-12-28

### Added

- add and change daily locks right on the Settings page

### Fixed

- act on review of the daily lock editor

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.12.0...v0.13.0

## [0.12.0] - 2026-12-28

### Added

- searchable icons for daily locks, and a name field that takes paste

### Fixed

- lock panel never outlives its message loop, and icons match on Windows 10
- act on review of the daily lock icons
- hover card no longer crashes on a lock later today

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.11.0...v0.12.0

## [0.11.0] - 2026-12-28

### Added

- daily PC locks, and saved lock buttons removed

### Fixed

- Shift with an arrow moves one weekday, not back two
- act on review of the daily locks pull request
- daily lock title no longer clipped, clearer next-lock wording

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.10.0...v0.11.0

## [0.10.0] - 2026-12-28

### Added

- saved locks can carry an emoji
- saved lock buttons
- lock the PC once, on demand

### Fixed

- act on review of the one-off lock pull request
- smooth the corners of the other dark cards' buttons
- smooth corners and switch in the one-off lock panel
- saving a lock name with Enter resizes the panel too
- saved-lock buttons go in two rows from three, and Settings fits "min"
- saved-lock emoji fit the tray icon, the buttons and the picker
- saved locks read lengths the same way everywhere, and rows end flush
- tray menu crash with saved locks, and saved-lock layout found on the laptop
- saved locks keep changes made elsewhere, and no digit shortcuts
- reword the Strict text in the one-off lock panel
- one-off lock panel and chip details found on the laptop

### Changed

- chore: mention the end-of-day PC lock in the crate description
- chore: swap the tray keyword for do-not-disturb
- chore: list the crate in more crates.io categories

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.9.1...v0.10.0

## [0.9.1] - 2026-12-15

### Fixed

- migrate legacy lock-paused sessions and clear session.toml on idle reset
- reset the Pomodoro timer to idle on PC lock

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.9.0...v0.9.1

## [0.9.0] - 2026-12-10

### Added

- reach every feature from the command line, with answers

### Fixed

- refuse only problems a --set adds, and say which commands repeat safely
- compare preset names without regard to case, as --preset does
- answer a first command in a console, and check --set like Settings
- act on review of the command line
- start the app on its own when a command's output is piped
- confirm loosening a strict setting from --set, and let go of the console

### Changed

- docs: plainer command line section, with an exit code table

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.8.0...v0.9.0

## [0.8.0] - 2026-12-10

### Added

- draw the hover card's timeline as coloured stretches

### Fixed

- shrink the timer clock a little to keep the phase name

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.7.0...v0.8.0

## [0.7.0] - 2026-12-10

### Added

- show the PC lock in the timer window, with a hover card and a last-seconds dim
- postpone a PC lock by a chosen length, and relock at once after a restart

### Changed

- Name a lock coming due among the ways the Postpone list closes
- Address review: share the lock choice, keep the clock below the chip, follow monitors
- docs: keep the README to six screenshots
- Explain the hover card's timeline marks when pointed at, and open the card reliably
- docs: show the PC lock in the timer window, the hover card and the Postpone list
- Draw the postponement lengths as a dark list with the lock time each gives
- Describe the timer window and the refused hide in the user docs, and stop leaking the postpone submenu
- Keep the hover card's details and timeline labels from overlapping

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.6.3...v0.7.0

## [0.6.3] - 2026-12-08

### Fixed

- say only some lock changes wait for a later lock
- explain clearly why a lock change waits for a later lock

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.6.2...v0.6.3

## [0.6.2] - 2026-12-04

### Fixed

- show PC lock times to the nearest minute

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.6.1...v0.6.2

## [0.6.1] - 2026-12-03

### Changed

- docs: describe Strict accurately, add cargo uninstall, and fuller alt text
- docs: make the README shorter and simpler

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.6.0...v0.6.1

## [0.6.0] - 2026-12-03

### Added

- pick lock times with arrows, record shortcuts by pressing them

### Fixed

- record registered global hotkeys, refuse typing keys in Settings boxes, free the new fonts
- pass on keys a shortcut box refuses, so Esc and Ctrl+S still work there

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.5.0...v0.6.0

## [0.5.0] - 2026-12-02

### Added

- lock the PC at a set time, and a redesigned Settings window and tray menu

### Fixed

- count a late return's short countdown in awake time, and qualify the DND wording
- address review of the PC lock pull request

### Changed

- Say that startup recovery is the one exception when Do Not Disturb is off

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.4.3...v0.5.0

## [0.4.3] - 2026-12-02

### Fixed

- name the app Taskbar Focus and keep notifications on screen

### Changed

- Delay muting only after a notification the shell accepted
- Use the documented setting for notification time, and finish the rename

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.4.2...v0.4.3

## [0.4.2] - 2026-12-01

### Changed

- Replace the app icon with an alarm clock under a glass dome
- docs: tighten agent instructions after review
- docs: commit agent instructions

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.4.1...v0.4.2

## [0.4.1] - 2026-08-20

### Changed

- docs: rewrite the 0.4.0 changelog for readers

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.4.0...v0.4.1

## [0.4.0] - 2026-08-20

### Added

- A centre overlay when a focus or break ends, with an optional wait-for-dismiss
  that pauses the timer until you continue.
- A screen flash on every connected monitor, with a short / normal / long /
  extra-long length.
- Tray toast, overlay, and flash as independent options under
  **Settings → Notifications**.
- An option to start another cycle after a long break.
- An option to keep Do Not Disturb on through short breaks, unmuting only on a
  long break.
- A dedicated Strict-focus confirmation instead of a system MessageBox.

### Changed

- New installs, and **Restore defaults**, loop the Pomodoro sequence, show the
  compact timer, ignore time spent asleep, and do not restore a session on
  restart. An existing `config.toml` is left as-is.
- Completion cues use the Windows Asterisk sound, the same as session starts.
- Overlay and flash colour follow the phase being entered: red for focus, green
  for a break.

### Fixed

- Toasts no longer turn off Do Not Disturb during a short break when you asked
  to keep it on.
- Saving Settings no longer clears dependent checkboxes just because their
  parent switch is off.
- The overlay appears on the monitor you are using when the compact timer is
  hidden.
- Strict focus cannot open a second confirmation on top of the first.

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.3.4...v0.4.0

## [0.3.4] - 2026-08-04

### Changed

- docs: keep badges on one row
- docs: split badges across two rows
- docs: add project badges
- docs: refresh user guide and screenshots

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.3.3...v0.3.4

## [0.3.3] - 2026-08-04

### Fixed

- shorten the notification app header

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.3.2...v0.3.3

## [0.3.2] - 2026-08-04

### Fixed

- let focus-start notifications render before DND

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.3.1...v0.3.2

## [0.3.1] - 2026-08-04

### Fixed

- keep notifications queued until DND releases
- show timer notifications around DND transitions

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.3.0...v0.3.1

## [0.3.0] - 2026-08-04

### Added

- draw the icons from the system icon font
- give every setting and page an icon
- group settings into pages with a search box

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.2.0...v0.3.0

## [0.2.0] - 2026-08-03

### Changed

- Harden the release workflow against partial failures
- Drop the muted bell on the application icon
- Update the application icon
- Release automatically when a pull request is merged
- Trim the Windows-only note back to one line
- Say plainly in the README that this is Windows-only
- Show a muted-bell indicator while Do Not Disturb is on

**Full changelog**: https://github.com/yoelrosenthal/taskbar-focus/compare/v0.1.0...v0.2.0

## [0.1.0] - 2026-07-31

### Added

- Initial release: a tray app that toggles Windows "Do not disturb" on a timer,
  with a settings window, a compact window and a `--explain` flag.
- Scoop manifest, so the repository doubles as a Scoop bucket.

### Changed

- Pin the docs.rs build target to Windows.
