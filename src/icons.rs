//! The icons a daily lock can carry, drawn from the icon font Windows ships.
//!
//! The settings file names an icon in plain words, such as `coffee`, so that it
//! can be edited by hand. Daily locks carried an emoji before they carried an
//! icon, so each icon also knows the emoji it replaces.

use serde::{Deserialize, Deserializer};

/// An icon on offer.
pub struct Icon {
    /// What the settings file calls it, and what the picker shows.
    pub name: &'static str,
    /// Its character in the icon font.
    pub glyph: &'static str,
    /// Other words that find it, separated by spaces.
    words: &'static str,
    /// The emoji it stands in for.
    emoji: &'static str,
}

const fn icon(
    name: &'static str,
    glyph: &'static str,
    words: &'static str,
    emoji: &'static str,
) -> Icon {
    Icon {
        name,
        glyph,
        words,
        emoji,
    }
}

/// Every icon on offer, in the order the picker shows them. All are in both
/// Segoe Fluent Icons and Segoe MDL2 Assets.
#[rustfmt::skip]
pub const ALL: &[Icon] = &[
    icon("coffee", "\u{EC32}", "cafe tea break drink breakfast cup rest", "☕🍵"),
    icon("food", "\u{ED56}", "lunch dinner eat meal snack pizza supper", "🍕🍽🍔🥪🍴🥗🍜"),
    icon("groceries", "\u{EC09}", "supermarket shopping bread bag food", "🥖🥐"),
    icon("water", "\u{EB42}", "drink drop hydrate", "💧🥤🚰"),
    icon("walk", "\u{E805}", "run exercise stroll steps move hike", "🚶🏃🥾"),
    icon("stretch", "\u{E776}", "body yoga exercise move stand", "🤸🧍"),
    icon("sleep mask", "\u{EC94}", "nap rest eyes night", "😪"),
    icon("health", "\u{E95E}", "gym workout heartbeat doctor exercise medicine", "🏋💪💊🩺"),
    icon("temperature", "\u{E9CA}", "thermometer fever sick weather hot cold", "🌡🤒"),
    icon("eyes", "\u{E890}", "rest look view screen", "👀👁"),
    icon("calm", "\u{E8BE}", "leaf meditate relax nature breathe garden", "🧘🍃🌱🌳"),
    icon("plant", "\u{EC0A}", "leaves garden nature water flowers", "🌿🪴🌷🌸"),
    icon("night", "\u{E708}", "moon sleep bed evening bedtime rest", "🌙😴🛌💤🛏"),
    icon("sun", "\u{E706}", "morning day outside daylight", "☀🌞"),
    icon("sunrise", "\u{ED39}", "sunset morning dawn evening dusk", "🌅🌄🌇"),
    icon("cloud", "\u{E753}", "weather sky", "☁"),
    icon("fire", "\u{ECAD}", "flame candle hot cook", "🔥🕯"),
    icon("home", "\u{E80F}", "house leave", "🏠🏡"),
    icon("neighbourhood", "\u{E913}", "neighborhood street outside park tree house", "🏘"),
    icon("family", "\u{EBDA}", "kids children people", "👪👨👩👶"),
    icon("people", "\u{E716}", "friends team meeting group", "👥🤝"),
    icon("community", "\u{F1AD}", "volunteer charity friends love", "🫂"),
    icon("person", "\u{E77B}", "me self user", "👤🙋"),
    icon("speak", "\u{EFA9}", "talk voice presentation call", "🗣"),
    icon("smile", "\u{E76E}", "happy face fun", "😀🙂😊"),
    icon("laugh", "\u{E899}", "happy fun joke", "😄😂😆"),
    icon("heart", "\u{EB51}", "love date", "❤💕"),
    icon("party", "\u{ED55}", "balloon birthday celebrate", "🎈🎉🎂"),
    icon("gift", "\u{F133}", "present surprise box birthday", "🎁"),
    icon("thought", "\u{EA91}", "think reflect dream bubble", "💭🤔"),
    icon("car", "\u{E804}", "drive commute pickup vehicle", "🚗🚘"),
    icon("family car", "\u{E811}", "drive school run pickup suv", "🚙"),
    icon("taxi", "\u{EC81}", "cab ride", "🚕🚖"),
    icon("bus", "\u{E806}", "commute transport ride", "🚌🚍"),
    icon("traffic", "\u{EF31}", "lights stop commute road", "🚦🚥"),
    icon("train", "\u{E7C0}", "commute transport rail subway metro", "🚆🚂🚇🚉"),
    icon("plane", "\u{E709}", "flight travel trip airport", "✈🛫"),
    icon("ship", "\u{E7E3}", "boat ferry travel", "⛴🚢⛵"),
    icon("place", "\u{ECAF}", "map location pin errand", "📍🗺"),
    icon("directions", "\u{E816}", "navigate route map turn", "🧭"),
    icon("world", "\u{E774}", "globe earth travel web", "🌍🌎🌏🌐"),
    icon("work", "\u{E821}", "briefcase job office", "💼"),
    icon("contact", "\u{E8D4}", "badge id person card", "📇🪪"),
    icon("office", "\u{E731}", "building city work", "🏢🏬"),
    icon("city", "\u{EC06}", "town buildings downtown", "🏙🌆"),
    icon("bank", "\u{E825}", "temple money prayer building", "🏦🏛🕍⛪🕌"),
    icon("computer", "\u{E770}", "laptop pc screen", "💻🖥"),
    icon("code", "\u{E943}", "program develop braces", ""),
    icon("bug", "\u{EBE8}", "debug insect fix", "🐛🐞"),
    icon("keyboard", "\u{E765}", "type typing", "⌨"),
    icon("settings", "\u{E713}", "gear options setup", "⚙"),
    icon("wifi", "\u{E701}", "internet network online offline", "📶🛜"),
    icon("print", "\u{E749}", "printer paper", "🖨"),
    icon("chart", "\u{EAFC}", "trend growth stocks report up", "📈📊"),
    icon("report", "\u{EB05}", "pie statistics analysis", ""),
    icon("folder", "\u{E838}", "files documents", "📁📂"),
    icon("document", "\u{E8A5}", "file page paper", "📄📃"),
    icon("robot", "\u{E99A}", "bot ai", "🤖"),
    icon("books", "\u{E8F1}", "library study learn read", "📚"),
    icon("book", "\u{E82D}", "read study learn prayer", "📖📕📗📘📙"),
    icon("school", "\u{E7BE}", "education class lesson graduation learn", "🎓🏫"),
    icon("certificate", "\u{EB95}", "exam award diploma", "🏅🏆"),
    icon("measure", "\u{EB3C}", "ruler design geometry maths", "📐📏"),
    icon("write", "\u{E70F}", "pencil edit journal note", "✏📝✍"),
    icon("sign", "\u{EE56}", "signature pen form contract", "🖊🖋"),
    icon("paint", "\u{E790}", "art palette draw craft", "🎨"),
    icon("brush", "\u{E771}", "paint art decorate", "🖌"),
    icon("easel", "\u{E8AE}", "art class whiteboard present", ""),
    icon("puzzle", "\u{EA86}", "play piece hobby", "🧩"),
    icon("game", "\u{E7FC}", "play controller", "🎮🕹"),
    icon("music", "\u{E8D6}", "song practice note", "🎵🎶🎼🎹"),
    icon("playlist", "\u{E90B}", "songs listen queue", ""),
    icon("headphones", "\u{E7F6}", "listen podcast music", "🎧"),
    icon("speaker", "\u{E7F5}", "audio sound music", "🔈"),
    icon("sound", "\u{E767}", "volume loud noise", "🔊"),
    icon("microphone", "\u{E720}", "sing record voice", "🎤🎙"),
    icon("tv", "\u{E7F4}", "television watch show screen", "📺"),
    icon("movie", "\u{E8B2}", "film cinema watch", "🎬🎥"),
    icon("theatre", "\u{F131}", "theater audience show concert cinema", "🎭🎟"),
    icon("camera", "\u{E722}", "photo picture", "📷📸"),
    icon("phone", "\u{E717}", "call ring", "📞📱☎"),
    icon("support", "\u{E95B}", "headset help call customer", ""),
    icon("video call", "\u{E714}", "meeting camera zoom", "📹"),
    icon("chat", "\u{E8BD}", "message talk", "💬🗨"),
    icon("conversation", "\u{E8F2}", "messages talk discuss", "🗯"),
    icon("mail", "\u{E715}", "email letter post", "✉📧📨"),
    icon("send", "\u{E724}", "message submit paper plane", "📤"),
    icon("news", "\u{E8A1}", "newspaper read article", "📰🗞"),
    icon("announcement", "\u{E789}", "megaphone news", "📣📢"),
    icon("bell", "\u{EA8F}", "alarm reminder ring", "🔔🛎"),
    icon("warning", "\u{E7BA}", "alert caution important", "⚠"),
    icon("siren", "\u{E781}", "alarm emergency light", "🚨"),
    icon("clock", "\u{E823}", "time hour", "🕐🕒🕛⏰"),
    icon("timer", "\u{E916}", "stopwatch countdown", "⏱⏲⏳"),
    icon("speed", "\u{EC49}", "gauge fast dashboard", "🏎"),
    icon("pause", "\u{E769}", "break stop rest", "⏸"),
    icon("play", "\u{E768}", "start go", "▶"),
    icon("repeat", "\u{E895}", "sync again routine habit", "🔁🔄"),
    icon("calendar", "\u{E787}", "date day appointment", "📅📆🗓"),
    icon("checklist", "\u{E9D5}", "tasks todo done plan", "✅📋☑"),
    icon("done", "\u{E8FB}", "check tick finish complete", "✔"),
    icon("clipboard", "\u{F0E3}", "list notes form", ""),
    icon("idea", "\u{EA80}", "light bulb lamp think", "💡"),
    icon("energy", "\u{E945}", "lightning power bolt", "⚡"),
    icon("star", "\u{E734}", "favourite favorite special", "⭐🌟"),
    icon("flag", "\u{E7C1}", "goal finish milestone", "🚩🏁🎯"),
    icon("pin", "\u{E718}", "important remember", "📌"),
    icon("like", "\u{E8E1}", "thumbs up good", "👍"),
    icon("heartbreak", "\u{EA92}", "sad", "💔"),
    icon("shopping", "\u{E7BF}", "cart groceries store buy", "🛒"),
    icon("bag", "\u{E719}", "shop store buy", "🛍👜"),
    icon("card", "\u{E8C7}", "credit pay bills money", "💳💰💵"),
    icon("label", "\u{E8EC}", "tag price sale", "🏷"),
    icon("parcel", "\u{F158}", "package box delivery post", "📦"),
    icon("calculator", "\u{E8EF}", "maths accounts budget", "🧮"),
    icon("cleaning", "\u{EA99}", "broom chores tidy sweep", "🧹🧽"),
    icon("laundry", "\u{EC80}", "washing machine clothes dryer", "🧺👕"),
    icon("rubbish", "\u{E74D}", "trash bin garbage waste", "🗑"),
    icon("repair", "\u{E90F}", "wrench fix tool maintenance", "🔧🔨"),
    icon("tools", "\u{EC7A}", "screwdriver wrench diy build", "🛠🪛"),
    icon("building work", "\u{E822}", "construction dig renovate", "🚧👷"),
    icon("haircut", "\u{E8C6}", "scissors cut craft", "✂💇"),
    icon("hairdryer", "\u{EC5A}", "hair dry beauty groom", ""),
    icon("key", "\u{E8D7}", "door house", "🔑"),
    icon("lock", "\u{E72E}", "secure private stop", "🔒🔐"),
    icon("shield", "\u{EA18}", "protect safe security", "🛡"),
    icon("power", "\u{E7E8}", "off shutdown stop", "🔌"),
    icon("turtle", "\u{EA79}", "slow pet animal", "🐢"),
    icon("fingerprint", "\u{E928}", "identity touch", ""),
];

/// The icon called `name`, ignoring case, or the one that stands in for the
/// emoji `name`.
pub fn find(name: &str) -> Option<&'static Icon> {
    let name = name.trim().to_lowercase();
    ALL.iter().find(|i| i.name == name).or_else(|| {
        let emoji = plain_emoji(&name)?;
        ALL.iter().find(|i| i.emoji.contains(emoji))
    })
}

/// The one character `emoji` is made of besides its skin tone, its gender and
/// the marks that join them. `None` for an emoji joined from several, which
/// means something else than its first part.
fn plain_emoji(emoji: &str) -> Option<char> {
    let extra = |ch: &char| {
        matches!(
            ch,
            '\u{FE0F}' | '\u{200D}' | '\u{2640}' | '\u{2642}' | '\u{1F3FB}'..='\u{1F3FF}'
        )
    };
    let mut parts = emoji.chars().filter(|ch| !extra(ch));
    let only = parts.next().filter(|ch| !ch.is_ascii())?;
    parts.next().is_none().then_some(only)
}

/// The name [`find`] knows `saved` by, empty when it knows none.
pub fn clean(saved: &str) -> String {
    find(saved).map_or(String::new(), |i| i.name.to_string())
}

/// The character of the icon called `name`, empty when there is none.
pub fn glyph(name: &str) -> &'static str {
    find(name).map_or("", |i| i.glyph)
}

/// The icons `typed` finds: those with a word starting with each word of it,
/// the ones it names first. Nothing typed finds them all.
pub fn search(typed: &str) -> Vec<&'static Icon> {
    let typed = typed.trim().to_lowercase();
    let starts = |words: &str, t: &str| words.split(' ').any(|w| w.starts_with(t));
    let mut found: Vec<_> = ALL
        .iter()
        .filter(|i| {
            typed
                .split_whitespace()
                .all(|t| starts(i.name, t) || starts(i.words, t))
        })
        .collect();
    found.sort_by_key(|i| !i.name.starts_with(&typed));
    found
}

/// Read an icon's name, or the emoji saved before there were icons, as
/// [`clean`] does.
pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(clean(&String::deserialize(d)?))
}
