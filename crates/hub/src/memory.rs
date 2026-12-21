//! What Nyx remembers: the spoken "hatırla", "unut" and "ne hatırlıyorsun", the user's sentences
//! and her answers kept as episodes, and the notes that ride along with a cloud request. Only
//! while the user turned the memory on. Nothing said to Kübra reaches it: her sentences and
//! codes never go through `voice::respond`, which is the only caller of [`episode`]. The file
//! lives in `%LOCALAPPDATA%\GearTech\Nyx\memory.db`; no audio is kept. It is used on the main
//! thread only, one short statement at a time.

use std::cell::{Cell, RefCell};

use nyx_memory::{Error, Kind, Memory, Role, Target};

/// The most notes a cloud request carries, and their bytes in all.
const NOTES: usize = 5;
const NOTE_BYTES: usize = 600;
/// How many facts "ne hatırlıyorsun" names, and how much of each.
const SPOKEN: usize = 3;
const SPOKEN_CHARS: usize = 60;
const MAX_REPLY: usize = 220;
const OFF: &str = "Hafıza kapalı, Ayarlar'dan açabilirsin.";

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static STORE: RefCell<Option<Memory>> = const { RefCell::new(None) };
    /// Tells this run's talk from another's.
    static SESSION: String = format!("{:x}", crate::commands_log::now());
}

pub fn set_on(on: bool) {
    ON.set(on);
}

pub fn on() -> bool {
    ON.get()
}

/// A spoken memory command.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Remember(String),
    /// What to forget; none is the fact told last.
    Forget(Option<String>),
    Status,
}

/// The memory command `text` is, if it is one: "hatırla: …", "bunu hatırla …", "unut …",
/// "bunu unut" or "ne hatırlıyorsun". A whole word is needed, so "hatırlat" is not one.
pub fn parse(text: &str) -> Option<Command> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let plain = |w: &str| nyx_memory::lower(w.trim_matches(|c: char| !c.is_alphanumeric()));
    let first = plain(words.first()?);
    if words.len() <= 4
        && ["ne", "neler"].contains(&first.as_str())
        && words.iter().any(|w| plain(w) == "hatırlıyorsun")
    {
        return Some(Command::Status);
    }
    let skip = usize::from(["bunu", "şunu"].contains(&first.as_str()));
    let head = plain(words.get(skip)?);
    let rest = words[skip + 1..].join(" ");
    let rest = rest.trim_matches(|c: char| !c.is_alphanumeric()).to_owned();
    match head.as_str() {
        "hatırla" => Some(Command::Remember(rest)),
        "unut" => Some(Command::Forget((!rest.is_empty()).then_some(rest))),
        _ => None,
    }
}

/// What kind of fact `text` seems to be; anything else is a plain fact.
fn kind_of(text: &str) -> Kind {
    let lower = nyx_memory::lower(text);
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if has(&[
        "seviyorum",
        "severim",
        "sevmem",
        "favori",
        "tercih",
        "istemiyorum",
    ]) {
        Kind::Preference
    } else if has(&["her zaman", "asla", "hiçbir zaman", "kural"]) {
        Kind::Rule
    } else if has(&["proje"]) {
        Kind::Project
    } else if has(&["yarın", "doğum günü", "tarih", "randevu"]) {
        Kind::Date
    } else {
        Kind::Fact
    }
}

/// Runs a memory command and answers with what Nyx says: `Ok` for what was done, `Err` for why
/// not.
pub fn run(command: Command) -> Result<String, String> {
    if !on() {
        return Err(OFF.to_owned());
    }
    let done = match command {
        Command::Remember(text) => {
            with(|m| m.remember(kind_of(&text), &text)).map(|_| "Tamam, hatırlayacağım.".into())
        }
        // A bare "unut" would delete whatever was told last, so the subject is asked for.
        Command::Forget(None) => return Err("Neyi unutayım? Konuyu söyle.".into()),
        Command::Forget(Some(query)) => match with(|m| m.forget(Target::Query(&query))) {
            Ok(Some(_)) => Ok("Unuttum.".into()),
            Ok(None) => return Err("Bunu hatırlamıyorum.".into()),
            Err(e) => Err(e),
        },
        Command::Status => with(|m| m.recent_facts(SPOKEN)).map(|(facts, total)| {
            if total == 0 {
                return "Henüz bir şey hatırlamıyorum.".to_owned();
            }
            let shown: Vec<String> = facts
                .iter()
                .map(|f| f.text.chars().take(SPOKEN_CHARS).collect())
                .collect();
            format!("{total} şey hatırlıyorum: {}.", shown.join("; "))
                .chars()
                .take(MAX_REPLY)
                .collect()
        }),
    };
    done.map_err(|e| match e {
        Error::Empty => "Neyi hatırlayayım?".into(),
        Error::TooLong => "Bu çok uzun, kısaltıp söyle.".into(),
        Error::Secret => "Şifre ya da anahtar gibi şeyleri saklamam.".into(),
        Error::Full => "Hafıza dolu, bazı şeyleri unutmamı söyle.".into(),
        Error::Folder(_) | Error::Db(_) => "Kaydedemedim.".into(),
    })
}

/// Keeps one thing said as an episode while the memory is on. Only the main thread's `respond`,
/// `follow_up` and the cloud's answers call it, never anything for Kübra.
pub fn episode(role: Role, text: &str) {
    if on() {
        let session = SESSION.with(Clone::clone);
        // A refused secret is no failure; a broken file is told once per sentence.
        let _ = with(|m| m.log_episode(role, text, &session));
    }
}

/// The notes to send with a cloud request for `text`: few, short, and nothing while the memory
/// is off.
pub fn notes(text: &str) -> Vec<String> {
    if !on() {
        return Vec::new();
    }
    with(|m| m.context(text, NOTES, NOTE_BYTES)).unwrap_or_default()
}

/// Deletes everything remembered; the file is made first if it is not there yet.
pub fn forget_all() {
    // The command log shows its own note on the same page.
    let _ = with(Memory::forget_all);
}

/// Runs `f` on the one open memory, opening it first. A failure is shown on the settings page
/// and handed back, so no caller takes it for success.
fn with<R>(f: impl FnOnce(&Memory) -> Result<R, Error>) -> Result<R, Error> {
    let result = STORE.with_borrow_mut(|store| match store {
        Some(memory) => f(memory),
        None => f(store.insert(open()?)),
    });
    if let Err(e @ (Error::Db(_) | Error::Folder(_))) = &result {
        crate::voice::noted(format!("Hafıza çalışmıyor: {e}"));
    }
    result
}

#[cfg(not(test))]
fn open() -> Result<Memory, Error> {
    let folder = |e: &dyn std::fmt::Display| Error::Folder(e.to_string());
    let dir = nyx_voice::local_app_data()
        .map_err(|e| folder(&e))?
        .join(r"GearTech\Nyx");
    std::fs::create_dir_all(&dir).map_err(|e| folder(&e))?;
    let memory = Memory::open(&dir.join("memory.db"))?;
    memory.prune(nyx_memory::EPISODE_DAYS, nyx_memory::MAX_EPISODES)?;
    Ok(memory)
}

#[cfg(test)]
fn open() -> Result<Memory, Error> {
    Memory::open_in_memory()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_memory_commands_are_told_apart() {
        let remember = |t: &str| Some(Command::Remember(t.into()));
        assert_eq!(
            parse("hatırla: favori rengim mavi"),
            remember("favori rengim mavi")
        );
        assert_eq!(
            parse("Hatırla favori rengim mavi."),
            remember("favori rengim mavi")
        );
        assert_eq!(
            parse("bunu hatırla toplantı yarın 10'da"),
            remember("toplantı yarın 10'da")
        );
        assert_eq!(parse("bunu hatırla"), remember(""));
        assert_eq!(
            parse("unut favori rengim"),
            Some(Command::Forget(Some("favori rengim".into())))
        );
        assert_eq!(parse("bunu unut"), Some(Command::Forget(None)));
        assert_eq!(parse("ne hatırlıyorsun"), Some(Command::Status));
        assert_eq!(parse("neler hatırlıyorsun?"), Some(Command::Status));
        for other in [
            "bana su içmeyi hatırlat",
            "hatırlatıcı kur",
            "ışığı aç",
            "unutma beni",
            "ne hatırlıyorsun bu ışık hakkında konuşurken söyle",
        ] {
            assert_eq!(parse(other), None, "{other}");
        }
    }

    #[test]
    fn the_memory_is_shut_while_off_and_works_while_on() {
        set_on(false);
        assert_eq!(
            run(Command::Remember("kedim Pamuk".into())),
            Err(OFF.into())
        );
        episode(Role::User, "kedim Pamuk");
        assert!(notes("kedim").is_empty());
        set_on(true);
        assert_eq!(
            run(Command::Remember("favori rengim mavi".into())),
            Ok("Tamam, hatırlayacağım.".into())
        );
        assert_eq!(
            run(Command::Status),
            Ok("1 şey hatırlıyorum: favori rengim mavi.".into())
        );
        assert_eq!(notes("rengim ne"), ["favori rengim mavi"]);
        assert_eq!(
            run(Command::Forget(Some("rengim".into()))),
            Ok("Unuttum.".into())
        );
        assert_eq!(
            run(Command::Forget(Some("rengim".into()))),
            Err("Bunu hatırlamıyorum.".into())
        );
        assert_eq!(
            run(Command::Status),
            Ok("Henüz bir şey hatırlamıyorum.".into())
        );
        // A bare "unut" deletes nothing.
        run(Command::Remember("kedimin adı Pamuk".into())).unwrap();
        assert!(run(Command::Forget(None)).is_err());
        assert_eq!(notes("kedimin adı"), ["kedimin adı Pamuk"]);
        forget_all();
        assert_eq!(
            run(Command::Remember(String::new())),
            Err("Neyi hatırlayayım?".into())
        );
        // A credential is told no, and nothing of it is kept, as a fact or as talk.
        assert!(run(Command::Remember("wifi şifresi kedi1234".into())).is_err());
        episode(Role::User, "şifrem kedi1234");
        assert!(notes("wifi şifresi kedi1234").is_empty());
        forget_all();
        set_on(false);
    }

    #[test]
    fn a_cloud_request_carries_few_short_notes() {
        set_on(true);
        for i in 0..40 {
            let _ = run(Command::Remember(format!(
                "lamba notu {i}: {}",
                "ayrıntı ".repeat(25)
            )));
        }
        let notes = notes("lamba");
        assert!(notes.len() <= NOTES && !notes.is_empty());
        assert!(notes.iter().map(String::len).sum::<usize>() <= NOTE_BYTES);
        forget_all();
        set_on(false);
    }
}
