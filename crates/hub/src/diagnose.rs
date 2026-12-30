//! "Tanı dosyası": one click saves what helps to find a fault as a ZIP in the Downloads folder.
//! Nothing is sent, and what it holds is told beside the button.
//!
//! It takes only what is on a list, never a file as it is: the lines of the self-check, which name
//! no folder and no account, the version of Windows, the switches of `hub.json` without anything
//! written in it, and of each crash the time, the version, the thread, the place and only the kind
//! of its message. So no key, sentence, copied text or user name can come along.

use std::{fs, path::PathBuf};

use serde_json::Value;

use crate::{
    check, command, gate,
    island::{self, clock},
    shell,
};

/// The files of the ZIP, and what is told of each.
const FILES: [(&str, &str); 4] = [
    ("kontrol.txt", "Kendini kontrol satırları"),
    ("bilgisayar.txt", "Nyx ve Windows sürümü, bellek"),
    ("ayarlar.txt", "hangi ayar açık, hangisi kapalı"),
    ("cokmeler.txt", "son çökmelerin zamanı ve koddaki yeri"),
];

/// The groups of `hub.json` whose switches are told too. The other groups have the user's words
/// as names.
const GROUPS: [&str; 3] = ["speech", "alerts", "breaks"];

/// How messages of Rust itself begin; the rest of one, and every other message, may hold anything.
const KINDS: [&str; 12] = [
    "called `Option::unwrap()` on a `None` value",
    "called `Result::unwrap()` on an `Err` value",
    "called `Result::unwrap_err()` on an `Ok` value",
    "index out of bounds",
    "attempt to",
    "byte index",
    "range start index",
    "range end index",
    "slice index starts at",
    "assertion",
    "RefCell already",
    "internal error: entered unreachable code",
];

/// Saves the ZIP; the Sistem page tells how it went.
pub fn save() {
    let begun = gate::pass("diagnosis").and_then(|()| {
        let report = check::shown().report;
        let prefs = island::read_prefs().and_then(|prefs| serde_json::to_value(prefs).ok());
        std::thread::Builder::new()
            .name("nyx-diagnose".into())
            .spawn(move || {
                let saved = write(&report, prefs.as_ref());
                // Fails only while the app quits.
                let _ = slint::invoke_from_event_loop(move || shell::diagnosed(&told(saved)));
            })
            .map(drop)
            .map_err(|e| e.to_string())
    });
    if let Err(why) = begun {
        shell::diagnosed(&told(Err(why)));
    }
}

/// Opens the folder the ZIP is in.
pub fn open() {
    // Explorer may take a while to come up.
    let _ = std::thread::Builder::new()
        .name("nyx-diagnose-open".into())
        .spawn(|| island::downloads().map(|folder| command::open_file(&folder)));
}

/// The name of the ZIP, or why there is none, as the page shows it.
fn told(saved: Result<String, String>) -> Result<String, String> {
    let name = saved.map_err(|why| format!("Tanı dosyası kaydedilemedi: {why}"))?;
    let mut text = format!(
        "İndirilenler klasörüne kaydettim: {name}. Hiçbir yere gönderilmedi; paylaşmak istersen kendin gönderirsin. İçindekiler:"
    );
    for (file, what) in FILES {
        text += &format!("\n{file}: {what}");
    }
    text += "\nŞifre, anahtar, söylediğin veya yazdığın söz, pano ve kullanıcı adın içinde yok.";
    Ok(text)
}

fn write(report: &str, prefs: Option<&Value>) -> Result<String, String> {
    let crashes = nyx_voice::local_app_data()
        .ok()
        .and_then(|local| fs::read(local.join(crate::crash::PLACE)).ok())
        .unwrap_or_default();
    let texts = [
        report.to_owned(),
        computer(),
        prefs.map(switches).unwrap_or_default(),
        crashed(&String::from_utf8_lossy(&crashes)),
    ];
    let files = FILES.map(|(name, _)| name).into_iter().zip(texts);
    let files: Vec<(&str, String)> = files
        .map(|(name, text)| {
            let none = text.is_empty().then(|| "Kayıt yok.".to_owned());
            // Notepad and every other program then read the Turkish letters right.
            (name, format!("\u{feff}{}\n", none.unwrap_or(text)))
        })
        .collect();
    let now = clock::now();
    let stem = format!("Nyx-tani-{}-{:02}-{:02}", now.year, now.month, now.day);
    let folder = island::downloads().ok_or("İndirilenler klasörü bulunamadı.")?;
    let path: PathBuf = nyx_share::zip::zip_texts(&files, &folder, &stem)?;
    let name = path.file_name().unwrap_or_default();
    Ok(name.to_string_lossy().into_owned())
}

fn computer() -> String {
    let unknown = |_| "bilinmiyor".to_owned();
    let memory = sysinfo::System::new().map(|mut system| {
        system.refresh_memory();
        format!("{} GB", system.total_memory().div_ceil(1 << 30))
    });
    format!(
        "Nyx {}\nWindows: {} ({})\nBellek: {}\nİşlemci: {} iş parçacığı",
        check::VERSION,
        sysinfo::System::long_os_version().unwrap_or_else(unknown),
        sysinfo::System::kernel_version().unwrap_or_else(unknown),
        memory.unwrap_or_else(unknown),
        std::thread::available_parallelism().map_or(0, usize::from),
    )
}

/// The switches of `hub.json`, "island: açık". Only what is on or off is taken, so nothing written.
fn switches(prefs: &Value) -> String {
    let of = |group: Option<&str>| {
        let within = group.map_or(Some(prefs), |name| prefs.get(name));
        let all = within.and_then(Value::as_object).into_iter().flatten();
        all.filter_map(move |(name, value)| {
            let word = if value.as_bool()? {
                "açık"
            } else {
                "kapalı"
            };
            let group = group.map(|name| format!("{name}.")).unwrap_or_default();
            Some(format!("{group}{name}: {word}"))
        })
        .collect::<Vec<_>>()
    };
    let mut lines = of(None);
    lines.extend(GROUPS.iter().flat_map(|name| of(Some(name))));
    lines.join("\n")
}

/// The lines of `crash.txt` without what a message may hold and where the program was built.
fn crashed(log: &str) -> String {
    let lines = log.lines().filter_map(|line| {
        let mut parts = line.splitn(5, " | ");
        let mut next = || parts.next();
        let (time, version, thread) = (next()?, next()?, next()?);
        let (place, message) = (next()?, next()?);
        let plain = |text: &str, also: &str| {
            text.chars()
                .all(|c| c.is_ascii_alphanumeric() || also.contains(c))
        };
        if !plain(time, "-: ") || !plain(version, ". ") {
            return None;
        }
        let thread = if plain(thread, "-_") { thread } else { "?" };
        let kind = KINDS.iter().find(|kind| message.starts_with(**kind));
        let kind = kind.unwrap_or(&"ileti çıkarıldı");
        Some(format!(
            "{time} | {version} | {thread} | {} | {kind}",
            source(place)
        ))
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// `place` from its crate on: what comes before is a folder of the computer that built it.
fn source(place: &str) -> String {
    let place = place.replace('\\', "/");
    let parts: Vec<&str> = place.split('/').collect();
    // "crates/hub/src/x.rs:1:2", or "…/slint-1.19.1/src/x.rs:1:2".
    let from = parts.iter().rposition(|part| *part == "src");
    from.and_then(|src| src.checked_sub(1))
        .map_or(parts[parts.len() - 1].to_owned(), |at| {
            parts[at..].join("/")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::HubPrefs;

    #[test]
    fn a_crash_keeps_its_place_but_no_name_and_no_words() {
        let log = r"2026-12-30 10:00:01 | Nyx 0.2.0 | main | crates\hub\src\voice.rs:12:5 | called `Option::unwrap()` on a `None` value
2026-12-30 10:00:02 | Nyx 0.2.0 | nyx-voice | C:\Users\Ayşe\.cargo\registry\src\index-1\slint-1.19.1\src\a.rs:7:1 | annemi ara dedi
2026-12-30 10:00:03 | Nyx 0.2.0 | Ayşe'nin | C:\Users\Ayşe\x.rs:7:1 | byte index 4 is out of bounds of annemi ara
şifrem 1234 | a | b | c | d
şifrem 1234
";
        assert_eq!(
            crashed(log),
            "2026-12-30 10:00:01 | Nyx 0.2.0 | main | hub/src/voice.rs:12:5 | called `Option::unwrap()` on a `None` value
2026-12-30 10:00:02 | Nyx 0.2.0 | nyx-voice | slint-1.19.1/src/a.rs:7:1 | ileti çıkarıldı
2026-12-30 10:00:03 | Nyx 0.2.0 | ? | x.rs:7:1 | byte index"
        );
        assert_eq!(crashed(""), "");
    }

    #[test]
    fn of_the_settings_only_what_is_on_or_off_is_told() {
        const WORDS: &str = "gizlisöz";
        let words = || WORDS.to_owned();
        let prefs = HubPrefs {
            memory: true,
            sites: [(words(), words())].into(),
            words: [(words(), words())].into(),
            pins: vec![words()],
            folders: vec![format!(r"C:\Users\{WORDS}").into()],
            city: words(),
            calendar: words(),
            spotify: words(),
            ludusavi: words(),
            ..HubPrefs::default()
        };
        let text = switches(&serde_json::to_value(prefs).unwrap());
        assert!(text.contains("memory: açık") && text.contains("duck: kapalı"));
        assert!(text.lines().any(|l| l.starts_with("alerts.")), "{text}");
        assert!(!text.contains(WORDS), "{text}");
        for line in text.lines() {
            let (_, word) = line.split_once(": ").unwrap();
            assert!(["açık", "kapalı"].contains(&word), "{line}");
        }
    }

    #[test]
    fn what_is_in_it_is_told_and_a_failure_too() {
        let text = told(Ok("Nyx-tani.zip".into())).unwrap();
        assert!(FILES.iter().all(|(file, _)| text.contains(file)));
        assert!(text.contains("Nyx-tani.zip") && text.contains("gönderilmedi"));
        assert!(
            told(Err("disk dolu".into()))
                .unwrap_err()
                .ends_with("disk dolu")
        );
        assert!(computer().contains(check::VERSION));
        gate::held();
        save();
        assert_eq!(gate::held(), ["diagnosis"], "a test saves nothing");
    }
}
