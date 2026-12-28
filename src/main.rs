//! taskbar-focus - a focus/Pomodoro timer that lives in the Windows tray.
//!
//! Module map:
//!
//! ```text
//!   timer         pure state machine (Idle / Focus / Break / Paused)
//!   config        TOML settings and presets in %APPDATA%
//!   config_keys   settings by dotted name, for the command line
//!   session       restoring an interrupted interval after a restart
//!   lock          pure PC lock engine, and its saved state
//!   clock         elapsed-time source, immune to clock changes and sleep
//!   cli           argument parsing, shared with the single-instance IPC
//!   remote        handing a command to the running instance for an answer
//!   output        printing from a GUI subsystem program
//!   orchestrator  the seam: timer effects -> OS actions
//!   os::dnd       Do Not Disturb control (see its module docs first!)
//!   os::lock      locking the PC, and knowing whether it is locked
//!   os::localtime local times, in the Windows format
//!   os::autostart the optional Start with Windows value
//!   os::sound     Windows scheme aliases for timer cues
//!   ui            tray icon, alerts, settings window, message pump
//! ```
//!
//! The dependency direction is strictly `ui -> orchestrator -> {timer, os}`;
//! `timer`, `lock` and `config` never reach into Windows, which is what makes them
//! testable on any machine.

#![windows_subsystem = "windows"]

/// The name shown to people wherever the app names itself: tooltips,
/// notifications, window titles and messages. The executable, the command
/// line and the settings folder keep the `taskbar-focus` spelling.
pub const APP_NAME: &str = "Taskbar Focus";

/// Set for the app started by [`start_detached`], which runs as the app with
/// nowhere to print. Without it, a copy started from a console would see that
/// console and start another copy in turn.
const DETACHED: &str = "TASKBAR_FOCUS_DETACHED";

mod audit;
mod cli;
mod clock;
mod config;
mod config_keys;
mod explain;
mod icons;
mod lock;
mod orchestrator;
mod os;
mod output;
mod remote;
mod session;
mod timer;
mod ui;

use cli::{exit, Command};
use output::Sink;
use remote::Sent;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let detached = std::env::var_os(DETACHED).is_some();
    let sink = match detached {
        true => Sink::Nowhere,
        false => output::sink(),
    };
    let command = match cli::parse(&args) {
        Ok(c) => c,
        Err(e) => {
            output::err(
                sink,
                &format!(
                    "{APP_NAME}: {}\n\nEvery command: taskbar-focus.exe --help",
                    e.0
                ),
                true,
            );
            std::process::exit(exit::USAGE);
        }
    };

    match command {
        Command::Help => return output::out(sink, cli::HELP, true),
        Command::Version => {
            return output::out(
                sink,
                &format!("{APP_NAME} {}", env!("CARGO_PKG_VERSION")),
                true,
            )
        }
        Command::Explain => return output::out(sink, &explain::report(), true),
        _ => {}
    }

    let (already_running, mutex) = acquire_single_instance();
    if already_running {
        std::process::exit(forward(&command, sink));
    }
    if command.is_setting() {
        std::process::exit(setting_without_app(&command, sink));
    }
    if command.only_asks() {
        output::err(sink, &format!("{APP_NAME} is not running."), true);
        std::process::exit(exit::NOT_RUNNING);
    }
    if command == Command::Quit {
        return;
    }
    if !detached && (sink == Sink::Console || output::any_redirected()) {
        drop(mutex);
        std::process::exit(start_detached(&command, sink));
    }
    let _mutex = mutex;

    let first_run = config::is_first_run();
    let (config, config_lost) = config::Config::load_checked();
    let timer = if config.behavior.restore_session_on_restart {
        session::restore().unwrap_or_default()
    } else {
        session::clear();
        timer::Timer::new()
    };

    output::release(sink);
    audit::log_start(config.dnd.enabled);

    if let Some(outcome) = os::dnd::recover_if_needed() {
        audit::log(&format!(
            "recovery: previous run exited uncleanly with DND on -> {outcome:?}"
        ));
    }
    if let Err(e) = ui::app::run(config, config_lost, timer, command, first_run) {
        output::err(sink, &format!("{APP_NAME} failed to start: {e}"), true);
        std::process::exit(1);
    }
}

/// Hand `command` to the running instance and print how it went. Returns the
/// exit code.
///
/// An action waits for its outcome only when there is somewhere to print it;
/// otherwise, as from a shortcut or a hotkey tool, it is handed over and the
/// running app shows any refusal itself. Questions always wait, and their
/// answer goes to a message box when there is nowhere else.
fn forward(command: &Command, sink: Sink) -> i32 {
    if !command.is_remote_control() {
        return exit::OK;
    }
    let asks = command.only_asks() || command.is_setting();
    let wait = asks || sink != Sink::Nowhere;
    match remote::send(command, wait) {
        Sent::Answered(code, text) => {
            match code {
                exit::OK => output::out(sink, &text, asks),
                _ => output::err(sink, &text, asks),
            }
            code
        }
        Sent::Delivered if wait => {
            output::err(
                sink,
                &format!(
                    "The running {APP_NAME} is an older version that cannot say how a \
                     command went, or knows no such command. Restart it: \
                     taskbar-focus.exe --quit, then taskbar-focus.exe"
                ),
                true,
            );
            exit::REFUSED
        }
        Sent::Delivered => exit::OK,
        Sent::NotRunning => {
            output::err(
                sink,
                &format!("{APP_NAME} is already running, but its window could not be found."),
                true,
            );
            exit::NOT_RUNNING
        }
    }
}

/// Start the app as a process of its own, then hand it `command` and print the
/// outcome. Returns the exit code.
///
/// Used whenever someone can read our output, so the command's outcome and
/// exit code reach them as they would with the app already running. A caller
/// reading a pipe or a file also waits for it to close, so running the app
/// in this process would keep a PowerShell pipeline or a script waiting until
/// the app exits.
fn start_detached(command: &Command, sink: Sink) -> i32 {
    output::stop_inheriting();
    let started = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .env(DETACHED, "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    });
    if let Err(e) = started {
        output::err(sink, &format!("{APP_NAME} could not be started. {e}"), true);
        return exit::REFUSED;
    }
    if !remote::wait_until_running(std::time::Duration::from_secs(20)) {
        output::err(
            sink,
            &format!("{APP_NAME} was started but did not open its window."),
            true,
        );
        return exit::REFUSED;
    }
    match command {
        Command::Run => {
            output::out(sink, &format!("{APP_NAME} started."), false);
            exit::OK
        }
        _ => forward(command, sink),
    }
}

/// `--list-settings`, `--get` and `--set` on the settings file, while the app
/// is not running to apply them. Returns the exit code.
fn setting_without_app(command: &Command, sink: Sink) -> i32 {
    let config = match config::Config::read() {
        Ok(c) => c,
        Err(e) => {
            output::err(sink, &e, true);
            return exit::REFUSED;
        }
    };
    let usage = |e: config_keys::KeyError| {
        output::err(sink, &e.0, true);
        exit::USAGE
    };
    match command {
        Command::ListSettings => {
            let lines: Vec<String> = config_keys::list(&config)
                .into_iter()
                .map(|(k, v)| format!("{k} = {v}"))
                .collect();
            output::out(sink, &lines.join("\n"), true);
            exit::OK
        }
        Command::GetSetting(key) => match config_keys::get(&config, key) {
            Ok(value) => {
                output::out(sink, &value, true);
                exit::OK
            }
            Err(e) => usage(e),
        },
        Command::SetSetting(key, value) if key == config_keys::START_WITH_WINDOWS => {
            let Some(on) = config_keys::parse_bool(value) else {
                return usage(config_keys::KeyError(format!(
                    "{key} takes true or false, not `{value}`\n  taskbar-focus.exe --set {key} true"
                )));
            };
            match os::autostart::set(on) {
                Ok(()) => {
                    output::out(sink, &format!("{key} = {on}"), false);
                    exit::OK
                }
                Err(e) => {
                    output::err(sink, &format!("Start with Windows not changed. {e}"), true);
                    exit::REFUSED
                }
            }
        }
        Command::SetSetting(key, value) => {
            let (changed, also) = match config_keys::set(&config, key, value) {
                Ok(c) => c,
                Err(e) => return usage(e),
            };
            if config_keys::weakens_strict(&config, &changed) {
                output::err(
                    sink,
                    &format!(
                        "Not changed: {key} loosens a strict setting, and only the \
                         running app can ask you on screen first. Start it, then run \
                         this again.\n  taskbar-focus.exe"
                    ),
                    true,
                );
                return exit::REFUSED;
            }
            if let Err(e) = changed.save() {
                output::err(sink, &format!("Settings not saved. {e}"), true);
                return exit::REFUSED;
            }
            output::out(sink, &config_keys::describe(&changed, key, &also), false);
            exit::OK
        }
        _ => exit::OK,
    }
}

/// Holds the single-instance mutex open until dropped. Owning it *is* the
/// point; it is dropped early only to let a detached app take over.
struct MutexGuard(HANDLE);
unsafe impl Send for MutexGuard {}

impl Drop for MutexGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

fn acquire_single_instance() -> (bool, Option<MutexGuard>) {
    let name = ui::wide(ui::app::MUTEX_NAME);
    unsafe {
        match CreateMutexW(None, true, name.as_pcwstr()) {
            Ok(h) => {
                let existed = windows::Win32::Foundation::GetLastError() == ERROR_ALREADY_EXISTS;
                (existed, Some(MutexGuard(h)))
            }

            Err(_) => (false, None),
        }
    }
}
