//! Settings by name, for `--list-settings`, `--get` and `--set`.
//!
//! A name is the path to a value in `config.toml`, such as
//! `behavior.auto_start_break` or `lock.friday.time`; presets are numbered
//! from 0 in the order `--list-settings` shows them, as in
//! `presets.1.focus_minutes` for the second. A change is made on the TOML form of the
//! settings and read back through the same code that loads the file, so a
//! value the file would not accept is refused with the reason it gives.
//! [`START_WITH_WINDOWS`] is the one name that is not in the file.

use toml::Value;

use crate::config::Config;

/// The Start with Windows switch, kept by Windows rather than in the file.
pub const START_WITH_WINDOWS: &str = "start_with_windows";

/// Why a name or value was not accepted, ready to print.
#[derive(Debug, PartialEq, Eq)]
pub struct KeyError(pub String);

/// Every setting as `(name, value)`, the value written as in the file.
pub fn list(config: &Config) -> Vec<(String, String)> {
    let mut out = list_file(config);
    out.push((
        START_WITH_WINDOWS.into(),
        crate::os::autostart::is_on().to_string(),
    ));
    out
}

fn flatten(prefix: &str, value: &Value, out: &mut Vec<(String, String)>) {
    let join = |name: &str| match prefix {
        "" => name.to_string(),
        p => format!("{p}.{name}"),
    };
    match value {
        Value::Table(table) => {
            for (name, v) in table {
                flatten(&join(name), v, out);
            }
        }
        Value::Array(items) if is_group(items) => {
            for (i, v) in items.iter().enumerate() {
                flatten(&join(&i.to_string()), v, out);
            }
        }
        other => out.push((prefix.to_string(), other.to_string())),
    }
}

/// One setting, a string without its quotes so scripts can use it as is.
pub fn get(config: &Config, key: &str) -> Result<String, KeyError> {
    if key == START_WITH_WINDOWS {
        return Ok(crate::os::autostart::is_on().to_string());
    }
    let root = Value::try_from(config).map_err(|e| KeyError(e.to_string()))?;
    match find(&root, key)? {
        Value::String(s) => Ok(s.clone()),
        Value::Table(_) => Err(not_a_value(key)),
        Value::Array(items) if is_group(items) => Err(not_a_value(key)),
        other => Ok(other.to_string()),
    }
}

/// `config` with `key` set to `value`, parsed as the kind of value already
/// there, and any other setting that had to change with it, such as a warning
/// kept within a shorter cutoff. [`START_WITH_WINDOWS`] is not handled here.
pub fn set(
    config: &Config,
    key: &str,
    value: &str,
) -> Result<(Config, Vec<(String, String)>), KeyError> {
    if key.starts_with("lock.")
        && key.ends_with(".time")
        && crate::lock::settings::ClockTime::from_file(value).is_none()
    {
        return Err(KeyError(format!(
            "{key} takes a 24-hour time, not `{value}`\n  taskbar-focus.exe --set {key} 17:30"
        )));
    }
    let named = key.starts_with("lock.daily.");
    let icon = (named && key.ends_with(".icon")).then(|| crate::icons::clean(value));
    if icon.as_deref() == Some("") && !value.trim().is_empty() {
        return Err(KeyError(format!(
            "{key} takes the name of an icon in the lock panel, not `{value}`\n  taskbar-focus.exe --set {key} coffee"
        )));
    }
    if named && key.ends_with(".name") && value.trim().is_empty() {
        return Err(KeyError(format!(
            "{key} cannot be empty; remove it in Settings or the lock panel"
        )));
    }
    let value = icon.as_deref().unwrap_or(value);
    let mut changed = with_value(config, key, value)?;
    keep_active_preset(config, &mut changed, key)?;
    refuse_clamped(&changed, key, value)?;
    let already = problems(config);
    if let Some(why) = problems(&changed)
        .into_iter()
        .find(|p| !already.contains(p))
    {
        return Err(KeyError(format!("{key} not changed. {why}")));
    }
    let before = list_file(config);
    let also = list_file(&changed)
        .into_iter()
        .filter(|(k, v)| k != key && before.iter().any(|(bk, bv)| bk == k && bv != v))
        .collect();
    Ok((changed, also))
}

/// Refuse a number outside the range the settings allow, rather than saving
/// the nearest one in its place.
fn refuse_clamped(changed: &Config, key: &str, value: &str) -> Result<(), KeyError> {
    let Ok(wanted) = value.trim().parse::<i64>() else {
        return Ok(());
    };
    match get(changed, key).ok().and_then(|v| v.parse::<i64>().ok()) {
        Some(kept) if kept != wanted => Err(KeyError(format!(
            "{key} cannot be {wanted}; the nearest allowed value is {kept}\n  \
             taskbar-focus.exe --set {key} {kept}"
        ))),
        _ => Ok(()),
    }
}

/// Everything in `config` the Settings window would refuse to save, one line
/// each. A change is refused only for a problem it adds, so a setting already
/// wrong in the file can still be repaired one value at a time, and does not
/// block changes elsewhere.
fn problems(config: &Config) -> Vec<String> {
    let mut out = Vec::new();
    for (i, p) in config.presets.iter().enumerate() {
        for (field, minutes) in [
            ("focus_minutes", p.focus_minutes),
            ("short_break_minutes", p.short_break_minutes),
            ("long_break_minutes", p.long_break_minutes),
        ] {
            if !minutes.is_finite() || minutes <= 0.0 {
                out.push(format!(
                    "presets.{i}.{field} needs a number of minutes greater than zero."
                ));
            }
        }
        if p.sessions_before_long_break == 0 {
            out.push(format!(
                "presets.{i}.sessions_before_long_break needs at least one session."
            ));
        }
    }
    for (name, keys) in [
        ("hotkeys.toggle", &config.hotkeys.toggle),
        ("hotkeys.skip", &config.hotkeys.skip),
    ] {
        if !keys.trim().is_empty() && crate::ui::hotkeys::parse(keys).is_none() {
            out.push(format!(
                "{name} needs Ctrl, Alt, Shift or Win with a key, such as Ctrl+Alt+F, or nothing."
            ));
        }
    }
    if let Err(why) = crate::ui::shortcuts::validate(&config.shortcuts) {
        out.push(why);
    }
    out
}

/// After `presets.N.name` changes, the active preset follows its new name, and
/// two presets may not share one.
fn keep_active_preset(before: &Config, after: &mut Config, key: &str) -> Result<(), KeyError> {
    let Some(index) = key
        .strip_prefix("presets.")
        .and_then(|rest| rest.strip_suffix(".name"))
        .and_then(|n| n.parse::<usize>().ok())
    else {
        return Ok(());
    };
    let name = after.presets[index].name.trim().to_string();
    if name.is_empty() {
        return Err(KeyError(format!(
            "{key} cannot be empty\n  taskbar-focus.exe --set {key} \"Deep Work\""
        )));
    }
    let taken = after
        .presets
        .iter()
        .enumerate()
        .any(|(i, p)| i != index && p.name.trim().eq_ignore_ascii_case(&name));
    if taken {
        return Err(KeyError(format!(
            "another preset is already named {name}\n  Their names: taskbar-focus.exe --list-settings"
        )));
    }
    if before.presets[index]
        .name
        .eq_ignore_ascii_case(&before.active_preset)
    {
        after.active_preset = after.presets[index].name.clone();
    }
    Ok(())
}

/// Whether going from `before` to `after` loosens strict mode, which a command
/// may do only once someone agrees on screen: strict focus switched off, or
/// any change to the PC lock while a lock day or a daily lock is strict, since
/// its time, cutoff, postponements and locked period all decide how strict it
/// is.
pub fn weakens_strict(before: &Config, after: &Config) -> bool {
    if before.behavior.strict_focus && !after.behavior.strict_focus {
        return true;
    }
    let strict_day = (0..7).any(|d| {
        let day = before.lock.day(d);
        day.enabled && day.strict
    });
    let strict_daily = before.lock.daily.iter().any(|d| d.strict && d.days.any());
    (strict_day || strict_daily) && before.lock != after.lock
}

/// What `--set` prints: the setting as it now is, then anything that changed
/// with it.
pub fn describe(config: &Config, key: &str, also: &[(String, String)]) -> String {
    let mut lines = vec![format!("{key} = {}", get(config, key).unwrap_or_default())];
    lines.extend(
        also.iter()
            .map(|(k, v)| format!("Also changed to fit: {k} = {v}")),
    );
    lines.join("\n")
}

/// The settings in the file, without [`START_WITH_WINDOWS`].
fn list_file(config: &Config) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(root) = Value::try_from(config) {
        flatten("", &root, &mut out);
    }
    out
}

fn with_value(config: &Config, key: &str, value: &str) -> Result<Config, KeyError> {
    let mut root = Value::try_from(config).map_err(|e| KeyError(e.to_string()))?;
    let slot = find_mut(&mut root, key)?;
    *slot = parse_like(slot, key, value)?;
    let mut changed: Config = root
        .try_into()
        .map_err(|e: toml::de::Error| KeyError(format!("{key}: {}", e.message())))?;
    if changed.presets.is_empty() {
        changed.presets = config.presets.clone();
    }
    changed.lock.clamp();
    Ok(changed)
}

/// Parse `bool` text the way people write it.
pub fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Some(true),
        "false" | "off" | "no" | "0" => Some(false),
        _ => None,
    }
}

fn parse_like(old: &Value, key: &str, value: &str) -> Result<Value, KeyError> {
    let wrong = |kind: &str, example: &str| {
        KeyError(format!(
            "{key} takes {kind}, not `{value}`\n  taskbar-focus.exe --set {key} {example}"
        ))
    };
    match old {
        Value::Boolean(_) => parse_bool(value)
            .map(Value::Boolean)
            .ok_or_else(|| wrong("true or false", "true")),
        Value::Integer(_) => value
            .trim()
            .parse()
            .map(Value::Integer)
            .map_err(|_| wrong("a whole number", "15")),
        Value::Float(_) => value
            .trim()
            .parse()
            .map(Value::Float)
            .map_err(|_| wrong("a number", "25")),
        Value::String(_) => Ok(Value::String(value.to_string())),
        Value::Array(items) if !is_group(items) => {
            let example = old.to_string().replace(' ', "");
            format!("v = {value}")
                .parse::<toml::Table>()
                .ok()
                .and_then(|mut t| t.remove("v"))
                .filter(Value::is_array)
                .ok_or_else(|| wrong("a list", &example))
        }
        _ => Err(not_a_value(key)),
    }
}

/// Whether an array holds settings of its own, such as the daily locks,
/// rather than being one value, such as a daily lock's days. An empty one is
/// a value.
fn is_group(items: &[Value]) -> bool {
    !items.is_empty() && items.iter().all(Value::is_table)
}

fn not_a_value(key: &str) -> KeyError {
    KeyError(format!(
        "{key} is a group of settings, not one value\n  \
         Its settings: taskbar-focus.exe --list-settings"
    ))
}

fn unknown(key: &str) -> KeyError {
    KeyError(format!(
        "no setting named {key}\n  All names: taskbar-focus.exe --list-settings"
    ))
}

fn find<'a>(root: &'a Value, key: &str) -> Result<&'a Value, KeyError> {
    let mut at = root;
    for part in key.split('.') {
        at = match at {
            Value::Table(t) => t.get(part),
            Value::Array(items) => part.parse::<usize>().ok().and_then(|i| items.get(i)),
            _ => None,
        }
        .ok_or_else(|| unknown(key))?;
    }
    Ok(at)
}

fn find_mut<'a>(root: &'a mut Value, key: &str) -> Result<&'a mut Value, KeyError> {
    let mut at = root;
    for part in key.split('.') {
        at = match at {
            Value::Table(t) => t.get_mut(part),
            Value::Array(items) => part.parse::<usize>().ok().and_then(|i| items.get_mut(i)),
            _ => None,
        }
        .ok_or_else(|| unknown(key))?;
    }
    Ok(at)
}
