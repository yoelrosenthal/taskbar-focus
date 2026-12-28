//! Command-line interface.
//!
//! Every verb is also what a second instance forwards to the running one, so
//! `taskbar-focus.exe --start` from a script controls the timer already in the
//! tray instead of launching a rival copy. The second instance waits for the
//! running one to say how the command went, prints that, and exits with one of
//! the [`exit`] codes.

/// Exit codes, the same for every command.
pub mod exit {
    /// Done, or nothing to do because it already was.
    pub const OK: i32 = 0;
    /// Turned down: past a cutoff, a strict lock in force, a confirmation
    /// answered "keep", or no such preset. The reason is printed.
    pub const REFUSED: i32 = 1;
    /// The command line itself was wrong.
    pub const USAGE: i32 = 2;
    /// The command needs the app running, and it is not.
    pub const NOT_RUNNING: i32 = 3;
}

/// What the running instance returns from `WM_COPYDATA` when it will answer
/// the window it was given. An older version returns 1 and never answers.
pub const WILL_ANSWER: isize = 2;

/// A single instruction, from the command line or from another instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// No arguments: run the app (or surface the existing instance).
    Run,
    StartFocus,
    StartBreak,
    Stop,
    Pause,
    Resume,
    Toggle,
    Skip,
    Preset(String),
    /// Postpone today's PC lock by these minutes, or by the longest
    /// postponement.
    PostponeLock(Option<i64>),
    /// Skip the coming PC lock, or the late-return warning's lock. A one-off
    /// lock is cancelled.
    SkipLock,
    /// Set a one-off lock: lock in `lead` minutes, keep locked for `locked`.
    LockIn {
        lead: i64,
        locked: i64,
        strict: bool,
    },
    EndLockedPeriod,
    OpenSettings,
    ShowTimer,
    HideTimer,
    /// Put the timer window back to its default size and place.
    ResetTimer,
    /// Report the timer and the PC lock, as JSON when asked.
    Status {
        json: bool,
    },
    ListSettings,
    GetSetting(String),
    SetSetting(String, String),
    Quit,
    Help,
    Version,
    /// Print exactly what the program does to the system, then exit.
    Explain,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError(pub String);

impl Command {
    /// Wire format for [`WM_COPYDATA`] between instances.
    pub fn encode(&self) -> String {
        match self {
            Command::Run => "run".into(),
            Command::StartFocus => "start".into(),
            Command::StartBreak => "break".into(),
            Command::Stop => "stop".into(),
            Command::Pause => "pause".into(),
            Command::Resume => "resume".into(),
            Command::Toggle => "toggle".into(),
            Command::Skip => "skip".into(),
            Command::Preset(n) => format!("preset:{n}"),
            Command::PostponeLock(None) => "postpone-lock".into(),
            Command::PostponeLock(Some(m)) => format!("postpone-lock:{m}"),
            Command::SkipLock => "skip-lock".into(),
            Command::LockIn {
                lead,
                locked,
                strict,
            } => format!(
                "lock-in:{lead}:{locked}{}",
                if *strict { ":strict" } else { "" }
            ),
            Command::EndLockedPeriod => "end-locked-period".into(),
            Command::OpenSettings => "settings".into(),
            Command::ShowTimer => "show-timer".into(),
            Command::HideTimer => "hide-timer".into(),
            Command::ResetTimer => "reset-timer".into(),
            Command::Status { json: false } => "status".into(),
            Command::Status { json: true } => "status:json".into(),
            Command::ListSettings => "list-settings".into(),
            Command::GetSetting(key) => format!("get:{key}"),
            Command::SetSetting(key, value) => format!("set:{key}={value}"),
            Command::Quit => "quit".into(),
            Command::Help => "help".into(),
            Command::Version => "version".into(),
            Command::Explain => "explain".into(),
        }
    }

    pub fn decode(s: &str) -> Option<Command> {
        Some(match s {
            "run" => Command::Run,
            "start" => Command::StartFocus,
            "break" => Command::StartBreak,
            "stop" => Command::Stop,
            "pause" => Command::Pause,
            "resume" => Command::Resume,
            "toggle" => Command::Toggle,
            "skip" => Command::Skip,
            "postpone-lock" => Command::PostponeLock(None),
            "skip-lock" => Command::SkipLock,
            "end-locked-period" => Command::EndLockedPeriod,
            "settings" => Command::OpenSettings,
            "show-timer" => Command::ShowTimer,
            "hide-timer" => Command::HideTimer,
            "reset-timer" => Command::ResetTimer,
            "status" => Command::Status { json: false },
            "status:json" => Command::Status { json: true },
            "list-settings" => Command::ListSettings,
            "quit" => Command::Quit,
            "help" => Command::Help,
            "version" => Command::Version,
            "explain" => Command::Explain,
            other => {
                let (verb, rest) = other.split_once(':')?;
                match verb {
                    "postpone-lock" => Command::PostponeLock(Some(rest.parse().ok()?)),
                    "lock-in" => {
                        let mut parts = rest.split(':');
                        let lead = parts.next()?.parse().ok()?;
                        let locked = parts.next()?.parse().ok()?;
                        let strict = match (parts.next(), parts.next()) {
                            (None, None) => false,
                            (Some("strict"), None) => true,
                            _ => return None,
                        };
                        Command::LockIn {
                            lead,
                            locked,
                            strict,
                        }
                    }
                    "preset" => Command::Preset(rest.to_string()),
                    "get" => Command::GetSetting(rest.to_string()),
                    "set" => {
                        let (key, value) = rest.split_once('=')?;
                        Command::SetSetting(key.to_string(), value.to_string())
                    }
                    _ => return None,
                }
            }
        })
    }

    /// Commands that only make sense to hand to a running instance.
    pub fn is_remote_control(&self) -> bool {
        !matches!(
            self,
            Command::Run | Command::Help | Command::Version | Command::Explain
        )
    }

    /// Commands that report back without changing anything, so they never
    /// start the app when it is not running.
    pub fn only_asks(&self) -> bool {
        matches!(
            self,
            Command::Status { .. } | Command::ListSettings | Command::GetSetting(_)
        )
    }

    /// Commands that work on the settings file when the app is not running.
    pub fn is_setting(&self) -> bool {
        matches!(
            self,
            Command::ListSettings | Command::GetSetting(_) | Command::SetSetting(..)
        )
    }
}

pub const HELP: &str = concat!(
    "Taskbar Focus ",
    env!("CARGO_PKG_VERSION"),
    r#" - a focus/Pomodoro timer for the Windows tray.

USAGE:
    taskbar-focus.exe [COMMAND]

With no command, starts the app (or brings the running one to the front).
Commands go to the running instance, wait for it, print what happened and exit
with 0 done, 1 refused (the reason is printed), 2 wrong command line, or 3 the
app is not running (for --status). Actions start the app if it is not running.

TIMER:
    --start             Start (or restart) a focus session
    --break             Start a break now
    --stop              Stop the current session and go idle
    --pause             Pause the current session
    --resume            Resume a paused session
    --toggle            Start, pause or resume, depending on state
    --skip              End the current interval and move to the next
    --preset <NAME>     Switch to a named preset, e.g. --preset "Deep Work 90/15"
    --status [--json]   Print the timer and the coming PC lock

PC LOCK:
    --postpone-lock [MINUTES]
                        Postpone the next PC lock, before its cutoff. MINUTES is
                        5, 10, ... up to the longest postponement, which is the
                        default
    --skip-lock         Skip the next PC lock, or the lock of a late-return
                        warning. A one-off lock is cancelled
    --lock-in <MINUTES> [--for <MINUTES>] [--strict]
                        Lock the PC once, MINUTES from now (1 to 720), and
                        keep it locked for --for minutes (1 to 120, default
                        15). It can be cancelled until 5 minutes before
    --end-locked-period End the locked period after an early unlock

With strict focus, stopping or skipping a running focus session asks on screen
first, as do skipping a strict lock and ending a locked period. The command
waits for that answer.

WINDOWS:
    --settings          Open the Settings window
    --show-timer        Show the timer window
    --hide-timer        Hide the timer window
    --reset-timer       Put the timer window back to its default size and place

SETTINGS:
    --list-settings     Print every setting as key = value
    --get <KEY>         Print one setting
    --set <KEY> <VALUE> Change one setting, with the same rules as the Settings
                        window. Works on the settings file when the app is not
                        running

OTHER:
    --quit              Exit the running instance. Refused after the cutoff of a
                        strict lock, until its locked period ends
    --explain           Report exactly what this program does to your system,
                        including the real registry paths it would write.
                        Read-only: running it changes nothing.
    -h, --help          Show this help
    -V, --version       Show the version

EXAMPLES:
    taskbar-focus.exe --start
    taskbar-focus.exe --status --json
    taskbar-focus.exe --postpone-lock 15
    taskbar-focus.exe --lock-in 30 --for 15
    taskbar-focus.exe --get lock.cutoff_minutes
    taskbar-focus.exe --set behavior.auto_start_break false
    taskbar-focus.exe --set lock.friday.time 17:30

In PowerShell, capture or pipe the output, for example
`taskbar-focus.exe --status | Out-String`, so the shell waits for the result
and sets $LASTEXITCODE.
"#
);

/// Parse process arguments (excluding argv[0]).
pub fn parse<I, S>(args: I) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut it = args.into_iter().peekable();
    let Some(first) = it.next() else {
        return Ok(Command::Run);
    };
    let arg = first.as_ref();
    let cmd = match arg {
        "--start" | "--focus" => Command::StartFocus,
        "--break" => Command::StartBreak,
        "--stop" => Command::Stop,
        "--pause" => Command::Pause,
        "--resume" => Command::Resume,
        "--toggle" => Command::Toggle,
        "--skip" | "--next" => Command::Skip,
        "--postpone-lock" => match it.next() {
            None => Command::PostponeLock(None),
            Some(m) => match m.as_ref().trim().parse::<i64>() {
                Ok(m) if m > 0 => Command::PostponeLock(Some(m)),
                _ => {
                    return Err(ParseError(format!(
                        "--postpone-lock takes a number of minutes, not `{}`\n  \
                         taskbar-focus.exe --postpone-lock 15",
                        m.as_ref()
                    )))
                }
            },
        },
        "--skip-lock" => Command::SkipLock,
        "--lock-in" => lock_in(&mut it)?,
        "--end-locked-period" => Command::EndLockedPeriod,
        "--settings" => Command::OpenSettings,
        "--show-timer" => Command::ShowTimer,
        "--hide-timer" => Command::HideTimer,
        "--reset-timer" => Command::ResetTimer,
        "--status" => match it.next() {
            None => Command::Status { json: false },
            Some(flag) if flag.as_ref() == "--json" => Command::Status { json: true },
            Some(other) => {
                return Err(ParseError(format!(
                    "--status takes only --json, not `{}`\n  taskbar-focus.exe --status --json",
                    other.as_ref()
                )))
            }
        },
        "--list-settings" => Command::ListSettings,
        "--get" => Command::GetSetting(needed(
            &mut it,
            "--get needs a setting name\n  taskbar-focus.exe --get lock.cutoff_minutes\n  \
             All names: taskbar-focus.exe --list-settings",
        )?),
        "--set" => {
            let key = needed(
                &mut it,
                "--set needs a setting name and a value\n  \
                 taskbar-focus.exe --set behavior.auto_start_break false\n  \
                 All names: taskbar-focus.exe --list-settings",
            )?;
            match key.split_once('=') {
                Some((k, v)) => Command::SetSetting(k.trim().to_string(), v.trim().to_string()),
                None => {
                    let value = it.next().map(|v| v.as_ref().trim().to_string()).ok_or_else(
                        || {
                            ParseError(format!(
                                "--set needs a value for {key}\n  taskbar-focus.exe --set {key} <VALUE>"
                            ))
                        },
                    )?;
                    Command::SetSetting(key, value)
                }
            }
        }
        "--quit" | "--exit" => Command::Quit,
        "-h" | "--help" | "/?" => Command::Help,
        "-V" | "--version" => Command::Version,
        "--explain" => Command::Explain,
        "--preset" => Command::Preset(needed(
            &mut it,
            "--preset needs a preset name\n  taskbar-focus.exe --preset \"Deep Work 90/15\"",
        )?),
        other => {
            return Err(ParseError(format!(
                "unrecognised argument `{other}` (try --help)"
            )))
        }
    };
    if let Some(extra) = it.next() {
        return Err(ParseError(format!(
            "unexpected extra argument `{}`",
            extra.as_ref()
        )));
    }
    Ok(cmd)
}

/// The rest of `--lock-in MINUTES [--for MINUTES] [--strict]`.
fn lock_in<I, S>(it: &mut std::iter::Peekable<I>) -> Result<Command, ParseError>
where
    I: Iterator<Item = S>,
    S: AsRef<str>,
{
    let example = "taskbar-focus.exe --lock-in 30 --for 15";
    let minutes = |value: Option<S>, flag: &str| -> Result<i64, ParseError> {
        let value = value
            .ok_or_else(|| ParseError(format!("{flag} needs a number of minutes\n  {example}")))?;
        value
            .as_ref()
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|m| *m > 0)
            .ok_or_else(|| {
                ParseError(format!(
                    "{flag} takes a number of minutes, not `{}`\n  {example}",
                    value.as_ref()
                ))
            })
    };
    let lead = minutes(it.next(), "--lock-in")?;
    let mut locked = None;
    let mut strict = false;
    while let Some(flag) = it.next_if(|a| matches!(a.as_ref(), "--for" | "--strict")) {
        match flag.as_ref() {
            "--strict" => strict = true,
            _ if locked.is_some() => {
                return Err(ParseError(format!(
                    "--for may only be given once\n  {example}"
                )))
            }
            _ => locked = Some(minutes(it.next(), "--for")?),
        }
    }
    Ok(Command::LockIn {
        lead,
        locked: locked.unwrap_or(DEFAULT_LOCKED_MINUTES),
        strict,
    })
}

/// How long `--lock-in` keeps the PC locked when `--for` is not given.
const DEFAULT_LOCKED_MINUTES: i64 = 15;

/// The next argument, or `what` as the error when it is missing or blank.
fn needed<I, S>(it: &mut I, what: &str) -> Result<String, ParseError>
where
    I: Iterator<Item = S>,
    S: AsRef<str>,
{
    it.next()
        .map(|v| v.as_ref().trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ParseError(what.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_survives_the_ipc_round_trip() {
        let all = [
            Command::Run,
            Command::StartFocus,
            Command::StartBreak,
            Command::Stop,
            Command::Pause,
            Command::Resume,
            Command::Toggle,
            Command::Skip,
            Command::Preset("Deep Work 90/15".into()),
            Command::PostponeLock(None),
            Command::PostponeLock(Some(15)),
            Command::SkipLock,
            Command::LockIn {
                lead: 30,
                locked: 15,
                strict: false,
            },
            Command::LockIn {
                lead: 1,
                locked: 1,
                strict: true,
            },
            Command::EndLockedPeriod,
            Command::OpenSettings,
            Command::ShowTimer,
            Command::HideTimer,
            Command::ResetTimer,
            Command::Status { json: false },
            Command::Status { json: true },
            Command::ListSettings,
            Command::GetSetting("lock.cutoff_minutes".into()),
            Command::SetSetting("lock.friday.time".into(), "17:30".into()),
            Command::SetSetting("hotkeys.toggle".into(), "Ctrl+Alt+=".into()),
            Command::Quit,
            Command::Help,
            Command::Version,
            Command::Explain,
        ];
        for c in all {
            assert_eq!(Command::decode(&c.encode()).as_ref(), Some(&c), "{c:?}");
        }
    }
}
