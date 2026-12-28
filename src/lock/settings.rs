//! What the user configures about PC locks, and the calendar types the
//! engine works with.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Milliseconds in a minute.
pub const MINUTE: i64 = 60_000;

/// The lengths a lock may be postponed by, in minutes: every 5 minutes below
/// the longest postponement, then the longest itself.
pub fn postpone_lengths(longest: i64) -> Vec<i64> {
    (1..)
        .map(|step| step * 5)
        .take_while(|&m| m < longest)
        .chain([longest])
        .collect()
}

/// A local calendar date, as days since 1970-01-01.
pub type Day = i64;

/// Weekday of a [`Day`], with Monday as 0.
pub fn weekday(day: Day) -> usize {
    (day + 3).rem_euclid(7) as usize
}

/// Minutes after local midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockTime(pub u16);

impl ClockTime {
    /// Read the `17:45` form used in the settings file.
    pub fn from_file(text: &str) -> Option<ClockTime> {
        let (h, m) = text.trim().split_once(':')?;
        let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
        (h < 24 && m < 60).then(|| ClockTime(h * 60 + m))
    }
}

impl Default for ClockTime {
    fn default() -> Self {
        ClockTime(17 * 60 + 45)
    }
}

impl Serialize for ClockTime {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{:02}:{:02}", self.0 / 60, self.0 % 60))
    }
}

impl<'de> Deserialize<'de> for DayLock {
    /// A day whose time cannot be read is turned off: failing would make the
    /// whole settings file unreadable, and guessing could lock at a wrong time.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            enabled: bool,
            #[serde(default)]
            time: Option<toml::Value>,
            #[serde(default)]
            strict: bool,
        }
        let raw = Raw::deserialize(d)?;
        let time = match &raw.time {
            None => Some(ClockTime::default()),
            Some(value) => value.as_str().and_then(ClockTime::from_file),
        };
        Ok(DayLock {
            enabled: raw.enabled && time.is_some(),
            time: time.unwrap_or_default(),
            strict: raw.strict,
        })
    }
}

/// One weekday's PC lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DayLock {
    pub enabled: bool,
    pub time: ClockTime,
    pub strict: bool,
}

/// The `[lock]` section of the settings file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LockSettings {
    pub cutoff_minutes: i64,
    pub warn_before_cutoff_minutes: i64,
    pub warn_before_lock_minutes: i64,
    pub postpone_minutes: i64,
    pub max_postponements: i64,
    pub locked_minutes: i64,
    pub return_window_minutes: i64,
    pub relock_delay_seconds: i64,
    pub monday: DayLock,
    pub tuesday: DayLock,
    pub wednesday: DayLock,
    pub thursday: DayLock,
    pub friday: DayLock,
    pub saturday: DayLock,
    pub sunday: DayLock,
    /// Locks at a time of day on chosen weekdays, besides the end-of-day lock.
    pub daily: Vec<DailyLock>,
}

impl Default for LockSettings {
    fn default() -> Self {
        Self {
            cutoff_minutes: 30,
            warn_before_cutoff_minutes: 10,
            warn_before_lock_minutes: 1,
            postpone_minutes: 30,
            max_postponements: 2,
            locked_minutes: 15,
            return_window_minutes: 30,
            relock_delay_seconds: 10,
            monday: DayLock::default(),
            tuesday: DayLock::default(),
            wednesday: DayLock::default(),
            thursday: DayLock::default(),
            friday: DayLock::default(),
            saturday: DayLock::default(),
            sunday: DayLock::default(),
            daily: Vec::new(),
        }
    }
}

impl LockSettings {
    pub fn day(&self, weekday: usize) -> &DayLock {
        match weekday {
            0 => &self.monday,
            1 => &self.tuesday,
            2 => &self.wednesday,
            3 => &self.thursday,
            4 => &self.friday,
            5 => &self.saturday,
            _ => &self.sunday,
        }
    }

    pub fn day_mut(&mut self, weekday: usize) -> &mut DayLock {
        match weekday {
            0 => &mut self.monday,
            1 => &mut self.tuesday,
            2 => &mut self.wednesday,
            3 => &mut self.thursday,
            4 => &mut self.friday,
            5 => &mut self.saturday,
            _ => &mut self.sunday,
        }
    }

    /// The largest allowed warning before the lock: it may not start before the
    /// cutoff, unless there is no cutoff.
    pub fn max_warn_before_lock(&self) -> i64 {
        match self.cutoff_minutes {
            0 => 30,
            cutoff => cutoff.min(30),
        }
    }

    /// Bring every value into its allowed range.
    pub fn clamp(&mut self) {
        self.cutoff_minutes = self.cutoff_minutes.clamp(0, 720);
        self.warn_before_cutoff_minutes = self.warn_before_cutoff_minutes.clamp(0, 120);
        self.warn_before_lock_minutes = self
            .warn_before_lock_minutes
            .clamp(0, self.max_warn_before_lock());
        self.postpone_minutes = self.postpone_minutes.clamp(1, 240);
        self.max_postponements = self.max_postponements.clamp(0, 10);
        self.locked_minutes = self.locked_minutes.clamp(0, 120);
        self.return_window_minutes = self.return_window_minutes.clamp(0, 240);
        self.relock_delay_seconds = self.relock_delay_seconds.clamp(5, 300);
        self.clean_daily();
    }

    /// Daily locks as the engine can use them: named, within their ranges, no
    /// more than [`MAX_DAILY_LOCKS`], and each with an id of its own.
    fn clean_daily(&mut self) {
        let daily = &mut self.daily;
        daily.retain_mut(|d| {
            d.name = d.name.trim().chars().take(DAILY_LOCK_NAME_MAX).collect();
            d.icon = crate::icons::clean(&d.icon);
            d.locked_minutes = d.locked_minutes.clamp(DAILY_LOCKED.0, DAILY_LOCKED.1);
            !d.name.is_empty()
        });
        daily.truncate(MAX_DAILY_LOCKS);
        let mut seen = Vec::new();
        for i in 0..daily.len() {
            if daily[i].id == 0 || seen.contains(&daily[i].id) {
                daily[i].id = next_daily_id(daily, unix_seconds());
            }
            seen.push(daily[i].id);
        }
    }

    pub fn daily_lock(&self, id: u64) -> Option<&DailyLock> {
        self.daily.iter().find(|d| d.id == id)
    }

    /// The daily lock `id`, if it locks on `day`.
    pub fn daily_on(&self, id: u64, day: Day) -> Option<&DailyLock> {
        self.daily_lock(id).filter(|d| d.days.has(weekday(day)))
    }
}

/// The current time in Unix seconds, from which new daily lock ids are made.
fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_secs())
}

/// The most daily locks there can be.
pub const MAX_DAILY_LOCKS: usize = 6;
/// The longest name a daily lock can have, in characters.
pub const DAILY_LOCK_NAME_MAX: usize = 20;
/// The shortest and longest locked period of a daily lock, in minutes. Like a
/// one-off lock, it always keeps the PC locked for a while.
pub const DAILY_LOCKED: (i64, i64) = (1, 120);

/// An id for a new daily lock: `wanted`, or the next one free above every id
/// in `daily`. `wanted` is the time in seconds, so an id is not reused after
/// its lock is deleted and the record of the old lock is not taken for the new
/// one's.
pub fn next_daily_id(daily: &[DailyLock], wanted: u64) -> u64 {
    let highest = daily.iter().map(|d| d.id).max().unwrap_or(0);
    wanted.max(highest + 1)
}

/// The weekdays a daily lock locks on, Monday as bit 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Days(pub u8);

/// How weekdays are written in the settings file.
pub const DAY_NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
/// The weekdays written out in full, which the settings file also accepts.
const FULL_DAY_NAMES: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

impl Days {
    pub fn has(self, weekday: usize) -> bool {
        self.0 & (1 << weekday) != 0
    }

    pub fn set(&mut self, weekday: usize, on: bool) {
        match on {
            true => self.0 |= 1 << weekday,
            false => self.0 &= !(1 << weekday),
        }
    }

    pub fn any(self) -> bool {
        self.0 & 0x7F != 0
    }
}

impl Serialize for Days {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let names: Vec<&str> = (0..7)
            .filter(|&d| self.has(d))
            .map(|d| DAY_NAMES[d])
            .collect();
        names.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Days {
    /// Names it does not know are left out, so a mistyped day never locks.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(d)?;
        let mut days = Days(0);
        for name in names {
            let name = name.trim().to_ascii_lowercase();
            let known = |i: usize| name == DAY_NAMES[i] || name == FULL_DAY_NAMES[i];
            if let Some(i) = (0..7).find(|&i| known(i)) {
                days.set(i, true);
            }
        }
        Ok(days)
    }
}

/// A lock at a time of day, on chosen weekdays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DailyLock {
    /// Names it in the saved lock state, which outlives renaming.
    pub id: u64,
    pub name: String,
    /// The name of the icon shown before the name, from [`crate::icons`]; empty
    /// for none.
    pub icon: String,
    pub time: ClockTime,
    pub days: Days,
    /// Minutes the PC stays locked.
    pub locked_minutes: i64,
    pub strict: bool,
}

impl<'de> Deserialize<'de> for DailyLock {
    /// One whose time cannot be read locks on no day, for the reason a
    /// [`DayLock`] is turned off. One saved with an emoji, before there were
    /// icons, gets the icon that stands in for it.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default)]
            id: u64,
            #[serde(default)]
            name: String,
            #[serde(default)]
            icon: Option<String>,
            #[serde(default)]
            emoji: String,
            #[serde(default)]
            time: Option<toml::Value>,
            #[serde(default)]
            days: Days,
            #[serde(default = "default_daily_locked")]
            locked_minutes: i64,
            #[serde(default)]
            strict: bool,
        }
        let raw = Raw::deserialize(d)?;
        let time = raw
            .time
            .as_ref()
            .and_then(|v| v.as_str())
            .and_then(ClockTime::from_file);
        Ok(DailyLock {
            id: raw.id,
            name: raw.name,
            icon: raw.icon.unwrap_or(raw.emoji),
            time: time.unwrap_or_default(),
            days: if time.is_some() { raw.days } else { Days(0) },
            locked_minutes: raw.locked_minutes,
            strict: raw.strict,
        })
    }
}

fn default_daily_locked() -> i64 {
    15
}
