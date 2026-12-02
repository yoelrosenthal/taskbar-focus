//! Everything that talks to Windows lives under here, so the timer and config
//! layers stay portable and testable.

pub mod dnd;
pub mod registry;
pub mod sound;

/// How long Windows keeps a notification banner on screen: the user's
/// "Dismiss notifications after this amount of time" accessibility setting,
/// five seconds unless they changed it.
pub fn notification_display_time() -> std::time::Duration {
    let secs = registry::Key::open_read("Control Panel\\Accessibility")
        .and_then(|k| k.get_u32("MessageDuration"))
        .unwrap_or(5);
    std::time::Duration::from_secs(u64::from(secs.clamp(5, 30)))
}
