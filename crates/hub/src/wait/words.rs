//! The sentences that start, list and end a wait, read without a model and without looking at the
//! computer: "Discord kapanınca ışığı kıs", "indirme bitince haber ver", "neyi bekliyorsun".

use nyx_intent::fold;

use crate::{timer, voice, when};

/// A longer sentence is no order.
const MAX_WORDS: usize = 24;
/// More words than any program is called by.
const MAX_NAME: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// "Neyi bekliyorsun?"
    List,
    /// "Beklemeyi bırak", of all or of what holds one of these words.
    Cancel {
        name: Vec<String>,
        /// As the user says it, for the answer.
        shown: String,
        /// "Bekleme" alone, which means a wait only while there is one.
        loose: bool,
    },
    Wait(Asked),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub upon: Upon,
    pub then: Then,
    /// The whole sentence, for the list.
    pub said: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Upon {
    Closes(Subject),
    Opens(Subject),
    /// All of those under way, or whichever ends first.
    Download {
        all: bool,
    },
    Song,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Subject {
    /// "Oyun", whichever it is.
    Game,
    Known(&'static Known),
    /// Any other word, which may name a program: folded and as it is shown, the likeliest first.
    Named(Vec<(String, String)>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    /// "Haber ver."
    Tell,
    /// The order, which the rules read again when it runs.
    Run(String),
}

/// A program whose file is called something else than the user calls it.
#[derive(Debug, PartialEq)]
pub struct Known {
    pub name: &'static str,
    /// What it is called, folded.
    said: &'static [&'static str],
    pub exes: &'static [&'static str],
    /// It runs on without a window long after the user closed it, so only its windows count.
    pub lingers: bool,
}

const fn known(
    name: &'static str,
    said: &'static [&'static str],
    exes: &'static [&'static str],
    lingers: bool,
) -> Known {
    Known {
        name,
        said,
        exes,
        lingers,
    }
}

/// The programs of the rules' "… aç" by the file that runs, except those that are a web page or
/// never close.
pub static KNOWN: &[Known] = &[
    known(
        "Chrome",
        &["chrome", "krom", "google chrome"],
        &["chrome.exe"],
        true,
    ),
    known(
        "VS Code",
        &["vscode", "vs code", "visual studio code"],
        &["code.exe"],
        false,
    ),
    known("Spotify", &["spotify"], &["spotify.exe"], false),
    known(
        "Discord",
        &["discord"],
        &["discord.exe", "discordptb.exe", "discordcanary.exe"],
        false,
    ),
    // Its windows belong to the second one.
    known(
        "Steam",
        &["steam"],
        &["steam.exe", "steamwebhelper.exe"],
        false,
    ),
    known("Edge", &["edge", "microsoft edge"], &["msedge.exe"], true),
    known("Firefox", &["firefox"], &["firefox.exe"], false),
    known("Terminal", &["terminal"], &["windowsterminal.exe"], false),
    known(
        "Not Defteri",
        &["not defteri", "notepad"],
        &["notepad.exe"],
        true,
    ),
    known(
        "Hesap Makinesi",
        &["hesap makinesi"],
        &["calculatorapp.exe", "calculator.exe", "calc.exe"],
        true,
    ),
    known(
        "WhatsApp",
        &["whatsapp"],
        &["whatsapp.exe", "whatsapp.root.exe"],
        false,
    ),
    known("Telegram", &["telegram"], &["telegram.exe"], false),
    known(
        "OBS",
        &["obs", "obs studio"],
        &["obs64.exe", "obs32.exe"],
        false,
    ),
    known("Ayarlar", &["ayarlar"], &["systemsettings.exe"], true),
    known(
        "Epic Games",
        &["epic", "epic games"],
        &["epicgameslauncher.exe"],
        false,
    ),
    known("Lychnos", &["lychnos"], &["lychnos.exe"], false),
];

/// The one of [`KNOWN`] called `name`, folded.
pub fn known_by(name: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| k.said.contains(&name))
}

/// Not part of a name or of what is asked.
const FILLERS: &[&str] = &[
    "", "nyx", "hey", "lutfen", "bana", "beni", "benim", "eger", "ne", "zaman", "artik", "hemen",
    "simdi",
];

struct Word<'a> {
    raw: &'a str,
    folded: String,
}

/// What `text` asks this module for, if anything. A name it does not know may be no program at all.
pub fn parse(text: &str) -> Option<Order> {
    let words: Vec<Word> = (text.split_whitespace())
        .take(MAX_WORDS + 1)
        .map(|raw| Word {
            raw,
            folded: fold(raw),
        })
        .collect();
    // "Discord kapandıktan 10 dakika sonra …" would need both; Kübra's tasks never wait.
    if words.len() > MAX_WORDS || timer::split(text).is_some() || crate::kubra::named(text) {
        return None;
    }
    let bare: Vec<&Word> = (words.iter())
        .filter(|w| !FILLERS.contains(&w.folded.as_str()))
        .collect();
    let line = joined(&bare);
    if ["neyi", "neleri", "neler"]
        .iter()
        .any(|what| line == format!("{what} bekliyorsun"))
    {
        return Some(Order::List);
    }
    cancel(&bare).or_else(|| wait(text, &words))
}

/// Whether `text` surely is one of these sentences and whole; without a look at what runs, and
/// from any thread.
pub fn asked(text: &str) -> bool {
    match parse(text) {
        Some(Order::List) => true,
        Some(Order::Cancel { loose, .. }) => !loose,
        Some(Order::Wait(asked)) => {
            let named = matches!(
                asked.upon,
                Upon::Closes(Subject::Named(_)) | Upon::Opens(Subject::Named(_))
            );
            !named && ends(&asked.said, &asked.then)
        }
        None => false,
    }
}

/// Whether nothing is missing at the end of `said`.
fn ends(said: &str, then: &Then) -> bool {
    let Then::Run(order) = then else { return true };
    // The order may come first: "ışığı kıs Discord kapanınca".
    verb_ends(order) || !said.ends_with(order.as_str())
}

fn verb_ends(order: &str) -> bool {
    let key = nyx_intent::key(order);
    let last = key.rsplit(' ').next().unwrap_or_default();
    voice::ORDERS.iter().any(|v| nyx_intent::key(v) == last)
}

fn joined(words: &[&Word]) -> String {
    words
        .iter()
        .map(|w| w.folded.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// "Beklemeyi bırak", "Discord'u beklemeyi iptal et", "indirmeyi bekleme".
fn cancel(words: &[&Word]) -> Option<Order> {
    const WAITS: &[&str] = &[
        "beklemeyi",
        "beklemeni",
        "beklemesini",
        "beklemeleri",
        "beklemelerini",
        "beklediklerini",
        "bekledigini",
        "beklemekten",
    ];
    const ENDS: &[&str] = &[
        "birak",
        "birakabilirsin",
        "kes",
        "sil",
        "durdur",
        "vazgec",
        "iptal",
    ];
    /// What belongs to every wait, or to what was waited for.
    const ANY: &[&str] = &["tum", "butun", "hepsini", "icin"];
    const EVENTS: &[&str] = &["kapanma", "acilma", "bitme"];
    let last = words.last()?.folded.as_str();
    let loose = last == "bekleme";
    let to = if loose {
        words.len() - 1
    } else {
        let end = words.len() - 1 - usize::from(last == "et");
        let at = end.checked_sub(1)?;
        let whole = ENDS.contains(&words[end].folded.as_str())
            && (last != "et" || words[end].folded == "iptal")
            && WAITS.contains(&words[at].folded.as_str());
        whole.then_some(at)?
    };
    let name: Vec<&Word> = (words[..to].iter().copied())
        .filter(|w| {
            !ANY.contains(&w.folded.as_str()) && !EVENTS.iter().any(|e| w.folded.starts_with(e))
        })
        .collect();
    if name.len() > MAX_NAME {
        return None;
    }
    let shown = name.iter().map(|w| shown(w.raw)).collect::<Vec<_>>();
    Some(Order::Cancel {
        shown: shown.join(" "),
        name: name.iter().map(|w| w.folded.clone()).collect(),
        loose,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Event {
    Closes,
    /// "Oyundan çıkınca": only out of something.
    Leaves,
    Opens,
    Ends,
    /// "Dosya inince".
    Lands,
}

/// The event the words around `at` say, and where they begin and end; an event of another kind
/// gives `None` inside.
fn event(words: &[String], at: usize) -> Option<(Option<Event>, usize, usize)> {
    /// "Kapattığımda", which [`when`] does not know.
    const MINE: &[&str] = &[
        "digimda", "digimde", "dugumda", "dugumde", "tigimda", "tigimde",
    ];
    const NOT: &[&str] = &["mayi", "meyi", "maz", "mez", "madi", "medi"];
    const KINDS: &[(&str, Event)] = &[
        ("kapan", Event::Closes),
        ("kapat", Event::Closes),
        ("kapad", Event::Closes),
        ("cik", Event::Leaves),
        ("acil", Event::Opens),
        ("acin", Event::Opens),
        ("acti", Event::Opens),
        ("basla", Event::Opens),
        ("bit", Event::Ends),
        ("tamamlan", Event::Ends),
        ("inin", Event::Lands),
        ("indi", Event::Lands),
        ("iner", Event::Lands),
    ];
    let word = words[at].as_str();
    let mine = MINE.iter().any(|end| word.ends_with(end));
    let many = when::event(words, at).or(mine.then_some(1))?;
    let kind = |word: &str| {
        let found = KINDS.iter().find(|(stem, _)| word.starts_with(stem));
        found.map(|(_, kind)| *kind)
    };
    // "kapanır kapanmaz"
    let twice = ["maz", "mez"].iter().any(|end| word.ends_with(end));
    if twice {
        return Some((kind(word), at - 1, at + many));
    }
    let not = NOT.iter().any(|not| word.contains(not));
    Some((kind(word).filter(|_| !not), at, at + many))
}

fn wait(text: &str, words: &[Word]) -> Option<Order> {
    let folded: Vec<String> = words.iter().map(|w| w.folded.clone()).collect();
    let (kind, from, to) = (0..words.len())
        .rev()
        .find_map(|at| event(&folded, at))
        .and_then(|(kind, from, to)| Some((kind?, from, to)))?;
    let raw = |words: &[Word]| words.iter().map(|w| w.raw).collect::<Vec<_>>().join(" ");
    let (subject, order) = if to < words.len() {
        (&words[..from], &words[to..])
    } else {
        // "Haber ver indirme bitince": the order ends with its verb.
        let at = (1..from).find(|&at| tells(&words[..at]) || verb_ends(&raw(&words[..at])))?;
        (&words[at..from], &words[..at])
    };
    let then = if tells(order) {
        Then::Tell
    } else {
        Then::Run(raw(order))
    };
    let said = text
        .trim()
        .trim_end_matches(['.', '!', '?', ','])
        .to_owned();
    Some(Order::Wait(Asked {
        upon: upon(kind, subject)?,
        then,
        said,
    }))
}

/// Whether the order is only to tell of it.
fn tells(order: &[Word]) -> bool {
    let bare: Vec<&Word> = (order.iter())
        .filter(|w| !FILLERS.contains(&w.folded.as_str()))
        .collect();
    [
        "haber ver",
        "haber verir misin",
        "haber et",
        "haberim olsun",
        "soyle",
        "soyler misin",
        "bildir",
        "hatirlat",
        "uyar",
    ]
    .contains(&joined(&bare).as_str())
}

fn upon(kind: Event, subject: &[Word]) -> Option<Upon> {
    let mut words: Vec<&Word> = (subject.iter())
        .filter(|w| !FILLERS.contains(&w.folded.as_str()))
        .collect();
    let line = joined(&words);
    let line = line.trim_start_matches("bu ").trim_start_matches("su ");
    match kind {
        Event::Ends | Event::Lands => {
            let one = [
                "indirme",
                "indirmem",
                "indirme islemi",
                "dosya indirme",
                "indirilen dosya",
                "indirdigim dosya",
            ];
            let all = [
                "indirmeler",
                "indirmelerim",
                "tum indirmeler",
                "butun indirmeler",
                "indirilenler",
            ];
            let song = ["sarki", "calan sarki", "parca", "calan parca", "muzik"];
            if one.contains(&line) || kind == Event::Lands && line == "dosya" {
                Some(Upon::Download { all: false })
            } else if all.contains(&line) || kind == Event::Lands && line == "dosyalar" {
                Some(Upon::Download { all: true })
            } else {
                (kind == Event::Ends && song.contains(&line)).then_some(Upon::Song)
            }
        }
        Event::Closes | Event::Leaves | Event::Opens => {
            // "Discord uygulaması", "Valorant oyunu"
            while words.len() > 1
                && words.last().is_some_and(|w| {
                    ["uygulama", "program", "pencere", "oyun"]
                        .iter()
                        .any(|noun| w.folded.starts_with(noun))
                })
            {
                words.pop();
            }
            let last = words.last().filter(|_| words.len() <= MAX_NAME)?;
            let out = ["dan", "den", "tan", "ten"];
            let from_it = fold(&last.raw.replace(['\'', '’'], ""));
            if kind == Event::Leaves && !out.iter().any(|end| from_it.ends_with(end)) {
                return None;
            }
            let subject = program(&words)?;
            Some(if kind == Event::Opens {
                Upon::Opens(subject)
            } else {
                Upon::Closes(subject)
            })
        }
    }
}

/// What `words` may be the name of.
fn program(words: &[&Word]) -> Option<Subject> {
    /// They never close, or are no program.
    const NEVER: &[&str] = &[
        "explorer",
        "dosya gezgini",
        "gorev cubugu",
        "bilgisayar",
        "windows",
        "ekran",
    ];
    const ENDINGS: &[&str] = &["dan", "den", "tan", "ten", "yi", "yu", "i", "u"];
    let name = words
        .iter()
        .map(|w| shown(w.raw))
        .collect::<Vec<_>>()
        .join(" ");
    let mut names = vec![(joined(words), name)];
    // "Discordu kapatınca", as whisper may write it without the apostrophe.
    let (whole, name) = names[0].clone();
    for end in ENDINGS {
        if let Some(cut) = whole.strip_suffix(end).filter(|cut| cut.len() >= 3) {
            let kept = name.chars().count().saturating_sub(end.len());
            names.push((cut.to_owned(), name.chars().take(kept).collect()));
        }
    }
    if names.iter().any(|(name, _)| NEVER.contains(&name.as_str())) {
        return None;
    }
    if names.iter().any(|(name, _)| name == "oyun") {
        return Some(Subject::Game);
    }
    if let Some(known) = names.iter().find_map(|(name, _)| known_by(name)) {
        return Some(Subject::Known(known));
    }
    let letters = |name: &str| name.len() >= 2 && name.chars().any(char::is_alphabetic);
    letters(&names[0].0).then_some(Subject::Named(names))
}

/// A word of a name as it is shown: without its ending after an apostrophe, and with a capital.
fn shown(raw: &str) -> String {
    let word = raw.trim_matches(|c: char| !c.is_alphanumeric());
    let word = word.split(['\'', '’']).next().unwrap_or_default();
    let mut chars = word.chars();
    match chars.next() {
        Some('i') => format!("İ{}", chars.as_str()),
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upon_of(text: &str) -> Option<(Upon, Then)> {
        match parse(text)? {
            Order::Wait(asked) => Some((asked.upon, asked.then)),
            _ => None,
        }
    }

    fn program(name: &str) -> Subject {
        Subject::Known(known_by(name).unwrap())
    }

    #[test]
    fn what_happens_and_what_is_done_then_are_told_apart() {
        let run = |order: &str| Then::Run(order.to_owned());
        for (text, upon, then) in [
            (
                "Discord kapanınca ışığı kıs.",
                Upon::Closes(program("discord")),
                run("ışığı kıs."),
            ),
            (
                "Discord'u kapatınca ışığı kıs",
                Upon::Closes(program("discord")),
                run("ışığı kıs"),
            ),
            (
                "discorddan çıkınca haber ver",
                Upon::Closes(program("discord")),
                Then::Tell,
            ),
            (
                "Hesap makinesi kapanır kapanmaz müziği durdur",
                Upon::Closes(program("hesap makinesi")),
                run("müziği durdur"),
            ),
            (
                "Discord uygulamasını kapattığımda ışığı aç",
                Upon::Closes(program("discord")),
                run("ışığı aç"),
            ),
            (
                "ışığı kıs hesap makinesi kapanınca",
                Upon::Closes(program("hesap makinesi")),
                run("ışığı kıs"),
            ),
            (
                "Oyun kapanınca ışığı aç",
                Upon::Closes(Subject::Game),
                run("ışığı aç"),
            ),
            (
                "oyundan çıktığımda bana haber ver",
                Upon::Closes(Subject::Game),
                Then::Tell,
            ),
            (
                "Steam açılınca oyun modunu aç",
                Upon::Opens(program("steam")),
                run("oyun modunu aç"),
            ),
            (
                "oyun başlayınca müziği durdur",
                Upon::Opens(Subject::Game),
                run("müziği durdur"),
            ),
            (
                "İndirme bitince haber ver.",
                Upon::Download { all: false },
                Then::Tell,
            ),
            (
                "haber ver indirme bitince",
                Upon::Download { all: false },
                Then::Tell,
            ),
            (
                "dosya inince söyle",
                Upon::Download { all: false },
                Then::Tell,
            ),
            (
                "tüm indirmeler bittiğinde ışığı yeşil yap",
                Upon::Download { all: true },
                run("ışığı yeşil yap"),
            ),
            (
                "Bu şarkı bitince müziği durdur",
                Upon::Song,
                run("müziği durdur"),
            ),
        ] {
            assert_eq!(upon_of(text), Some((upon, then)), "{text}");
            assert!(asked(text), "{text}");
        }
    }

    #[test]
    fn a_name_nobody_knows_yet_is_kept_with_and_without_its_ending() {
        let Some((Upon::Opens(Subject::Named(names)), Then::Tell)) =
            upon_of("Blender'ı açınca haber ver")
        else {
            panic!("no name");
        };
        assert_eq!(names[0], ("blender".into(), "Blender".into()));
        let Some((Upon::Closes(Subject::Named(names)), _)) = upon_of("blenderi kapatınca söyle")
        else {
            panic!("no name");
        };
        assert!(names.contains(&("blender".into(), "Blender".into())));
        // Nothing is left of what stands before the apostrophe.
        assert!(parse("a'bcdden çıkınca haber ver").is_some());
        assert!(
            !asked("Blender kapanınca ışığı kıs"),
            "it may be no program"
        );
        assert!(!asked("Discord kapanınca ışığı"), "the verb is missing");
    }

    #[test]
    fn what_else_may_happen_is_none_of_these() {
        for text in [
            "Uyuyunca müziği durdur",
            "annem gelince ışığı aç",
            "film bitince ışığı aç",
            "Discord kapanmayınca ışığı kıs",
            "indirme bitmezse haber ver",
            "Discord kapandıktan 10 dakika sonra ışığı kapat",
            "yeni bölüm çıkınca haber ver",
            "bilgisayar kapanınca ışığı kapat",
            "Kübra Discord kapanınca bilgisayarı kapat",
            "Discord kapanınca",
            "kapanınca ışığı kıs",
            "ışığı kıs",
            "yarın indirme bitince haber ver",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_wait_is_listed_and_ended_by_its_own_words() {
        for text in [
            "Neyi bekliyorsun?",
            "nyx neyi bekliyorsun",
            "Neleri bekliyorsun",
        ] {
            assert_eq!(parse(text), Some(Order::List), "{text}");
        }
        for (text, name, of, loose) in [
            ("Beklemeyi bırak.", "", vec![], false),
            ("beklemeyi iptal et", "", vec![], false),
            ("tüm beklediklerini iptal et", "", vec![], false),
            ("beklemekten vazgeç", "", vec![], false),
            (
                "Discord'u beklemeyi bırak",
                "Discord",
                vec!["discord"],
                false,
            ),
            (
                "indirmenin bitmesini beklemeyi iptal et",
                "İndirmenin",
                vec!["indirmenin"],
                false,
            ),
            ("artık bekleme", "", vec![], true),
        ] {
            let name = Order::Cancel {
                shown: name.into(),
                name: of.into_iter().map(str::to_owned).collect(),
                loose,
            };
            assert_eq!(parse(text), Some(name), "{text}");
            assert_eq!(asked(text), !loose, "{text}");
        }
        for text in [
            "bekle",
            "iptal et",
            "müziği beklet",
            "ne bekliyorsun",
            "seni bekliyorum",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
