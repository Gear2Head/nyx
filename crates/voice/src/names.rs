//! The user's own names as a hint for whisper, which else writes a name it does not expect as
//! Turkish words that sound like it.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use crate::whisper::BOUNDARY;

/// Whisper reads only the last 224 tokens of a prompt, which would lose the first names. Its tokens
/// hold 1.6 letters of a Turkish list and 1.25 of the worst one tried.
const MAX_CHARS: usize = 270;
const MAX_NAMES: usize = 32;
const MAX_NAME: usize = 32;
/// Names looked at per kind, so a huge library costs nothing.
const MAX_LOOKED_AT: usize = 256;
/// Shows whisper that names come in commands. Whisper never said this one for 80 clips of noise, but
/// "Sesi kıs." in its place for 11 of them: measure before changing it.
const COMMAND: &str = "Işıkları kıs.";

/// What the user may name in a command, the most used first.
#[derive(Clone, Default)]
pub struct Names {
    pub apps: Vec<String>,
    pub folders: Vec<String>,
    pub artists: Vec<String>,
    /// Where something is searched or played: "YouTube'da".
    pub sites: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    App,
    Folder,
    Artist,
    Site,
}

/// The hint whisper gets with each command. Its clones share one text, so whoever keeps one
/// changes it while the engine runs.
#[derive(Clone, Default)]
pub struct NameHint(Arc<Mutex<String>>);

impl NameHint {
    /// Takes hold with the next command whisper hears.
    pub fn set(&self, names: &Names) {
        self.put(name_hint(names));
    }

    /// Whisper gets no hint until the next [`NameHint::set`], e.g. while a code is spoken.
    pub fn clear(&self) {
        self.put(String::new());
    }

    pub fn is_clear(&self) -> bool {
        self.get().is_empty()
    }

    pub(crate) fn get(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn put(&self, hint: String) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = hint;
    }
}

/// Without the names, which are the user's own and must not reach a log.
impl fmt::Debug for NameHint {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("NameHint")
    }
}

/// The names as they sound in commands, "Discord'u, Projects klasörünü, YouTube'da. Işıkları kıs.";
/// empty without a usable name. With too many, each kind keeps its first ones.
pub fn name_hint(names: &Names) -> String {
    let kinds = [
        (Kind::App, &names.apps),
        (Kind::Folder, &names.folders),
        (Kind::Artist, &names.artists),
        (Kind::Site, &names.sites),
    ];
    let mut seen = Vec::new();
    let mut taken: [Vec<String>; 4] = Default::default();
    let mut left = MAX_CHARS - COMMAND.chars().count();
    for at in 0..MAX_LOOKED_AT {
        for ((kind, names), taken) in kinds.iter().zip(&mut taken) {
            let Some(name) = names.get(at).and_then(|name| clean(name)) else {
                continue;
            };
            // "EPIC" folds to a dotless ı, but is the same name.
            let key = fold(&name).replace('ı', "i");
            if seen.len() == MAX_NAMES || seen.contains(&key) {
                continue;
            }
            let item = inflect(&name, *kind);
            // With the ", " or ". " after it.
            let length = item.chars().count() + 2;
            if length <= left {
                left -= length;
                seen.push(key);
                taken.push(item);
            }
        }
    }
    let items = taken.concat();
    if items.is_empty() {
        return String::new();
    }
    format!("{}. {COMMAND}", items.join(", "))
}

/// The name in one line of letters, digits and the few signs names have; `None` when nothing
/// sayable in Latin letters is left or it is too long to be said.
fn clean(name: &str) -> Option<String> {
    if name.len() > MAX_NAME * 8 {
        return None;
    }
    let kept: String = compose(name)
        .chars()
        // Any other accent that follows its letter.
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            '’' => '\'',
            c if c.is_alphanumeric() || "'&+-.#".contains(c) => c,
            // A comma or a line end would end the name for whisper, and a line end the form field.
            _ => ' ',
        })
        .collect();
    let name = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_matches(|c: char| !c.is_alphanumeric() && !"+#".contains(c));
    let latin = name
        .chars()
        .all(|c| !c.is_alphabetic() || c < '\u{250}' || ('\u{1e00}'..'\u{1f00}').contains(&c));
    let fits = name.chars().count() <= MAX_NAME;
    let sayable = latin && fits && name.contains(char::is_alphanumeric);
    (sayable && !name.contains(BOUNDARY)).then(|| name.to_owned())
}

/// The Turkish letters written as a letter and a mark, as macOS and some sites do, in one.
fn compose(name: &str) -> String {
    const PAIRS: [(&str, &str); 12] = [
        ("c\u{327}", "ç"),
        ("C\u{327}", "Ç"),
        ("s\u{327}", "ş"),
        ("S\u{327}", "Ş"),
        ("g\u{306}", "ğ"),
        ("G\u{306}", "Ğ"),
        ("o\u{308}", "ö"),
        ("O\u{308}", "Ö"),
        ("u\u{308}", "ü"),
        ("U\u{308}", "Ü"),
        ("i\u{307}", "i"),
        ("I\u{307}", "İ"),
    ];
    PAIRS
        .iter()
        .fold(name.to_owned(), |name, (pair, one)| name.replace(pair, one))
}

fn fold(text: &str) -> String {
    text.replace('I', "ı").replace('İ', "i").to_lowercase()
}

fn inflect(name: &str, kind: Kind) -> String {
    if kind == Kind::Folder {
        return format!("{name} klasörünü");
    }
    // How "C#" or "Disney+" ends is anyone's guess, and a wrong ending is worse than none.
    if !name.ends_with(char::is_alphanumeric) {
        return name.to_owned();
    }
    let sound = sound(name, kind);
    let last = sound.chars().rev().find_map(vowel).unwrap_or('e');
    let back = "aıou".contains(last);
    if kind == Kind::Site {
        let hard = sound.ends_with(['f', 's', 't', 'k', 'ç', 'ş', 'h', 'p', 'x']);
        let consonant = if hard { 't' } else { 'd' };
        return format!("{name}'{consonant}{}", if back { 'a' } else { 'e' });
    }
    let buffer = if sound.ends_with(|c| vowel(c).is_some()) {
        "y"
    } else {
        ""
    };
    let ending = match last {
        'a' | 'ı' => 'ı',
        'o' | 'u' => 'u',
        'ö' | 'ü' => 'ü',
        _ => 'i',
    };
    format!("{name}'{buffer}{ending}")
}

/// The Turkish vowel a lowercase letter is said as.
fn vowel(c: char) -> Option<char> {
    Some(match c {
        'a' | 'à' | 'á' | 'â' | 'ã' | 'å' | 'ā' => 'a',
        'e' | 'è' | 'é' | 'ê' | 'ë' | 'ä' | 'æ' | 'ē' => 'e',
        'ı' => 'ı',
        'i' | 'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
        'o' | 'ò' | 'ó' | 'ô' | 'õ' | 'ō' => 'o',
        'ö' | 'ø' | 'œ' => 'ö',
        'u' | 'ù' | 'ú' | 'û' | 'ū' => 'u',
        'ü' => 'ü',
        _ => return None,
    })
}

/// The end of a name's last word about as a Turk says it, in lowercase.
/// shortcut: apps and sites are read as English by four rules and everything else as Turkish, so
/// a few get the wrong vowel (Adobe'u); add exceptions if whisper misses a name for it.
fn sound(name: &str, kind: Kind) -> String {
    let english = matches!(kind, Kind::App | Kind::Site);
    // The capital I of "GIMP" has no dotless ı in it.
    let low = if english && name.is_ascii() {
        name.to_lowercase()
    } else {
        fold(name)
    };
    let word = low
        .split(|c: char| !c.is_alphanumeric())
        .rfind(|word| !word.is_empty())
        .unwrap_or_default();
    let digits = word.len() - word.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 {
        return number(&word[word.len() - digits..]).into();
    }
    if !word.contains(|c| vowel(c).is_some() || c == 'y') {
        // Spelled out: every letter's Turkish name ends in "e" but that of "x", iks.
        return if word.ends_with('x') { "iks" } else { "e" }.into();
    }
    let ends_in_y = word
        .strip_suffix('y')
        .filter(|stem| !stem.ends_with(|c| vowel(c).is_some()));
    if let Some(stem) = ends_in_y {
        // Spotify, but Unity.
        return format!("{stem}{}", if stem.ends_with('f') { "ay" } else { "i" });
    }
    if english {
        let silent = word.strip_suffix('e').filter(|stem| {
            stem.contains(|c| vowel(c).is_some()) && !stem.ends_with(|c| vowel(c).is_some())
        });
        if let Some(stem) = silent {
            // Google and Apple, but Chrome and YouTube.
            let before_l = stem.strip_suffix('l').and_then(|s| s.chars().last());
            return if before_l.is_some_and(|c| vowel(c).is_none()) {
                format!("{}ıl", &stem[..stem.len() - 1])
            } else {
                stem.into()
            };
        }
        // Steam.
        return word.replace("ea", "i");
    }
    word.into()
}

/// The last word of a number: "11" ends in "bir", "360" in "altmış".
fn number(digits: &str) -> &'static str {
    const ONES: [&str; 10] = [
        "sıfır", "bir", "iki", "üç", "dört", "beş", "altı", "yedi", "sekiz", "dokuz",
    ];
    const TENS: [&str; 10] = [
        "", "on", "yirmi", "otuz", "kırk", "elli", "altmış", "yetmiş", "seksen", "doksan",
    ];
    let significant = digits.trim_end_matches('0');
    let last = significant
        .bytes()
        .last()
        .map_or(0, |digit| usize::from(digit - b'0'));
    match digits.len() - significant.len() {
        0 => ONES[last],
        _ if last == 0 => ONES[0],
        1 => TENS[last],
        2 => "yüz",
        _ => "bin",
    }
}

/// Whether whisper only read `hint` back, as it may for noise: a run of its words in their order
/// with more names than a sentence has without a verb. The command alone, or after other words,
/// is the user's.
pub(crate) fn echoed(hint: &str, text: &str) -> bool {
    let said = words(text).collect::<Vec<_>>();
    let Some((names, command)) = hint.rsplit_once(". ") else {
        return false;
    };
    // Which name each word of the hint is of; the command's words are of none.
    let items = names.split(", ").enumerate();
    let mut listed: Vec<(Option<usize>, String)> = items
        .flat_map(|(at, item)| words(item).map(move |word| (Some(at), word)))
        .collect();
    let total = listed.last().and_then(|word| word.0).map_or(0, |at| at + 1);
    listed.extend(words(command).map(|word| (None, word)));
    !said.is_empty()
        && listed.windows(said.len()).any(|run| {
            let mut names: Vec<usize> = run.iter().filter_map(|word| word.0).collect();
            names.dedup();
            let with_command = run.last().is_some_and(|word| word.0.is_none());
            let enough = if with_command { total.min(2) } else { 3 };
            names.len() >= enough && run.iter().map(|word| &word.1).eq(&said)
        })
}

/// [`echoed`] for one segment of more: only with the command, as names alone may be the start of
/// the user's own long sentence, whose rest would then run without them.
pub(crate) fn echoed_to_its_end(hint: &str, text: &str) -> bool {
    let said = words(text).collect::<Vec<_>>();
    echoed(hint, text) && said.ends_with(&words(COMMAND).collect::<Vec<_>>())
}

/// The words without the apostrophes, which whisper writes or leaves out as it likes.
fn words(text: &str) -> impl Iterator<Item = String> {
    let folded = fold(text).replace(['\'', '’'], "");
    folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn some() -> Names {
        Names {
            apps: list(&["Discord", "Steam", "Epic Games"]),
            folders: list(&["Projects"]),
            artists: list(&["Måneskin", "Sertab Erener"]),
            sites: list(&["YouTube"]),
        }
    }

    #[test]
    fn names_get_the_endings_they_are_said_with() {
        assert_eq!(
            name_hint(&some()),
            "Discord'u, Steam'i, Epic Games'i, Projects klasörünü, Måneskin'i, Sertab Erener'i, \
             YouTube'da. Işıkları kıs."
        );
        for (said, kind) in [
            ("Valorant'ı", Kind::App),
            ("Chrome'u", Kind::App),
            ("Google'ı", Kind::App),
            ("Edge'i", Kind::App),
            ("Unity'yi", Kind::App),
            ("Spotify'ı", Kind::App),
            ("Trendyol'u", Kind::App),
            ("Hesap Makinesi'yi", Kind::App),
            ("OBS'u", Kind::App),
            ("VLC'yi", Kind::App),
            ("DBX'i", Kind::App),
            ("GIMP'i", Kind::App),
            ("Işık'ı", Kind::App),
            ("IŞIN KARACA'yı", Kind::Artist),
            ("ISSIZ'ı", Kind::Artist),
            ("Windows 11'i", Kind::App),
            ("Baldur's Gate 3'ü", Kind::App),
            ("Left 4'ü", Kind::App),
            ("Rapor 2026'yı", Kind::App),
            ("Kanal 0'ı", Kind::App),
            ("Kanal 40'ı", Kind::App),
            ("Xbox 360'ı", Kind::App),
            ("Forza 500'ü", Kind::App),
            ("Office 2000'i", Kind::App),
            ("Müslüm Gürses'i", Kind::Artist),
            ("Emre'yi", Kind::Artist),
            ("Mor ve Ötesi'yi", Kind::Artist),
            ("Duman'ı", Kind::Artist),
            ("Gülşen'i", Kind::Artist),
            ("Hayko Cepkin'i", Kind::Artist),
            ("Barış Manço'yu", Kind::Artist),
            ("Fikret Kızılok'u", Kind::Artist),
            ("Blur'u", Kind::Artist),
            ("Björk'ü", Kind::Artist),
            ("Spotify'da", Kind::Site),
            ("Netflix'te", Kind::Site),
            ("Twitch'te", Kind::Site),
            ("Google'da", Kind::Site),
            ("GitHub'da", Kind::Site),
            ("Hepsiburada'da", Kind::Site),
            ("Kanal 4'te", Kind::Site),
        ] {
            let name = said.rsplit_once('\'').expect("an ending").0;
            assert_eq!(inflect(name, kind), said);
        }
        for bare in ["C#", "Disney+", "Notepad++"] {
            assert_eq!(clean(bare).as_deref(), Some(bare));
            assert_eq!(inflect(bare, Kind::App), bare);
            assert_eq!(inflect(bare, Kind::Site), bare);
        }
        assert_eq!(inflect("C#", Kind::Folder), "C# klasörünü");
    }

    #[test]
    fn letters_written_as_two_stay_turkish() {
        for (apart, whole) in [
            ("Mu\u{308}slu\u{308}m Gu\u{308}rses", "Müslüm Gürses"),
            ("C\u{327}ag\u{306}an S\u{327}engu\u{308}l", "Çağan Şengül"),
            ("I\u{307}s\u{327}c\u{327}i O\u{308}zo\u{308}n", "İşçi Özön"),
            ("U\u{308} G\u{306} i\u{307}", "Ü Ğ i"),
        ] {
            assert_eq!(clean(apart).as_deref(), Some(whole));
        }
    }

    #[test]
    fn what_is_no_name_leaves_no_hint() {
        assert_eq!(name_hint(&Names::default()), "");
        let names = Names {
            apps: list(&["", " \t\r\n", "...", "Кино", "米津玄師", "\u{200b}"]),
            artists: vec!["a".repeat(MAX_NAME + 1), " ".repeat(5000), BOUNDARY.into()],
            ..Names::default()
        };
        assert_eq!(name_hint(&names), "");
    }

    #[test]
    fn a_name_cannot_leave_its_place() {
        let names = Names {
            apps: vec![
                format!("Steam\r\n--{BOUNDARY}--\r\n"),
                "Epic\r\n\r\nGames\0".into(),
                "Bir, iki\u{2028}\"üç\"".into(),
                "Ma\u{30a}neskin".into(),
                "  EPIC   games ".into(),
                "Epic Games".into(),
            ],
            folders: list(&["", "", "epic games"]),
            ..Names::default()
        };
        assert_eq!(
            name_hint(&names),
            "Epic Games'i, Bir iki üç'ü, Maneskin'i. Işıkları kıs."
        );
    }

    #[test]
    fn too_many_names_keep_the_first_of_each_kind_whole() {
        let many = |kind: &str| (0..500).map(|n| format!("{kind} uzunca {n}")).collect();
        let names = Names {
            apps: many("Oyun"),
            folders: many("Klasör"),
            artists: many("Şarkıcı"),
            sites: many("Site"),
        };
        let hint = name_hint(&names);
        assert!(hint.chars().count() <= MAX_CHARS, "{hint}");
        assert!(hint.chars().count() > MAX_CHARS - 40, "{hint}");
        assert!(hint.ends_with(&format!(". {COMMAND}")));
        for first in ["Oyun", "Klasör", "Şarkıcı", "Site"] {
            assert!(hint.contains(&format!("{first} uzunca 0")), "{hint}");
        }
        let items = hint.rsplit_once(". ").expect("a command").0;
        for item in items.split(", ") {
            let whole = item.ends_with(" klasörünü") || item.contains('\'');
            assert!(whole, "{item}");
        }
        let short = Names {
            apps: (0..100).map(|n| format!("A{n}")).collect(),
            ..Names::default()
        };
        assert_eq!(name_hint(&short).matches('\'').count(), MAX_NAMES);
    }

    #[test]
    fn clones_share_the_hint_and_never_print_it() {
        let hub = NameHint::default();
        let engine = hub.clone();
        hub.set(&some());
        assert_eq!(engine.get(), name_hint(&some()));
        assert_eq!(format!("{engine:?}"), "NameHint");
        hub.clear();
        assert_eq!(engine.get(), "");
    }

    #[test]
    fn an_echo_is_told_from_a_command() {
        let hint = name_hint(&some());
        for echo in [
            hint.as_str(),
            "Discord'u, Steam'i, Epic Games'i",
            "steami epic games'i projects klasörünü",
            "Games'i, Projects klasörünü, Måneskin'i, Sertab",
            "Sertab Erener'i, YouTube'da. Işıkları kıs.",
        ] {
            assert!(echoed(&hint, echo), "{echo}");
        }
        for said in [
            "",
            "Işıkları kıs.",
            "ışıkları kıs",
            "YouTube'da. Işıkları kıs.",
            "Discord'u, Steam'i",
            "Epic Games'i",
            "Projects klasörünü",
            "Discord'u, Steam'i, Epic Games'i aç",
            "Epic Games'i, Steam'i, Discord'u",
            "Discord'u aç, ışıkları kıs.",
        ] {
            assert!(!echoed(&hint, said), "{said}");
        }
        let one = "Discord'u. Işıkları kıs.";
        assert!(echoed(one, one));
        assert!(!echoed(one, "Işıkları kıs."));
        assert!(!echoed(one, "Discord'u"));
        assert!(!echoed("", "Işıkları kıs."));
        assert!(echoed_to_its_end(&hint, &hint));
        assert!(!echoed_to_its_end(
            &hint,
            "Discord'u, Steam'i, Epic Games'i"
        ));
        assert!(!echoed_to_its_end(&hint, "Işıkları kıs."));
    }
}
