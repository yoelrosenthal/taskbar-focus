# Security Policy

## Reporting a vulnerability

Please report privately via GitHub's **Report a vulnerability** button on the
Security tab, rather than opening a public issue.

## Verifying a download

Release binaries are built by GitHub Actions and carry a build provenance
attestation:

```
gh attestation verify taskbar-focus.exe --repo yoelrosenthal/taskbar-focus
```

This proves the binary was produced from the tagged commit by this
repository's workflow. Checksums are in `SHA256SUMS.txt`.

Releases are **not** Authenticode-signed, so Windows will warn about an unknown
publisher. That is expected. **This project will never ask you to install a
certificate in order to run it** — treat any such instruction, from any source,
as a red flag.

## What this application does to your system

It toggles Windows "Do not disturb" during focus sessions, which requires an
`HKCU` registry write and restarting the per-user `WpnUserService_*`. Some
endpoint security products flag that pattern.

To see exactly what it touches on your machine:

```
taskbar-focus.exe --explain
```

It is read-only and works without the app running. Full detail, including the
complete Windows API inventory, is in `--explain`.

Do Not Disturb is on by default and can be switched off: set `enabled = false`
under `[dnd]` in the config and no registry write or service control occurs,
except once at startup to undo the changes of an earlier run that ended without
restoring them. Apart from that, the read-only `ntdll` lookup happens only while
a muted indicator (`mute_tray_icon` or `mute_window`) is on.

PC locks are off until you switch on a day. They lock the PC with
`LockWorkStation`, and lock it again if it is unlocked during the locked period. The
app always asks Windows to report locks and unlocks of your own session, even when
every day is off. On a strict day the
app's own Exit and `--quit` are refused, and its timer window cannot be hidden,
between the cutoff and the end of the locked period. In the last 10 seconds before
a lock, a dark layer that clicks pass through covers every screen. Signing out,
shutting down, Task Manager and your password are never blocked. Some endpoint security products may notice a program that locks
the PC repeatedly.

**Start with Windows** is off by default. While it is on, the app keeps one value
in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

## Scope

- No network access, no telemetry, no auto-update.
- Runs as the invoking user; never requests elevation.
- Writes only to `%APPDATA%\taskbar-focus\` and the `HKCU` values described above.
