//! "Discord'u kıs", "oyunun sesini aç", "Chrome'u sustur": the volume of one program, as the
//! island's mixer sets it. Only the user's own sentence starts it: it is no command of the rules, so
//! no routine, timer or model reaches it. "Discord'u aç" opens the program and stays with the rules.

use lantern_game::foreground;
use nyx_light::app;

use crate::{
    command::{self, Outcome},
    island::volume::{percent, scalar},
    sessions::{Session, Sessions, Speakers},
};

/// One step of a program's volume and a "biraz", in percent.
const STEP: i32 = 20;
const SMALL_STEP: i32 = 10;
/// The most words such an order has.
const MAX_WORDS: usize = 12;
/// The most words and characters of a program's name that is not in [`PROGRAMS`].
const MAX_NAME: (usize, usize) = (4, 40);
/// How much of a name must fit the beginning of a file's, as in "valorant-win64-shipping".
const MIN_PREFIX: usize = 3;
const WHICH_GAME: &str = "Hangi oyun olduğunu göremiyorum, adıyla söyle.";
const NO_GAME: &str = "Oyun şu an ses çalmıyor.";

/// A program people call by another name than its file's, or without an apostrophe.
#[derive(Debug, PartialEq)]
struct Program {
    name: &'static str,
    /// Folded, without an ending.
    said: &'static [&'static str],
    /// As [`Session::exe`].
    exes: &'static [&'static str],
}

const fn program(
    name: &'static str,
    said: &'static [&'static str],
    exes: &'static [&'static str],
) -> Program {
    Program { name, said, exes }
}

const PROGRAMS: &[Program] = &[
    program(
        "Discord",
        &["discord"],
        &["discord", "discordptb", "discordcanary"],
    ),
    program("Chrome", &["chrome", "google chrome"], &["chrome"]),
    program("Spotify", &["spotify"], &["spotify"]),
    program("Edge", &["edge", "microsoft edge"], &["msedge"]),
    program("Firefox", &["firefox"], &["firefox"]),
    program("Opera", &["opera", "opera gx"], &["opera"]),
    program("Brave", &["brave"], &["brave"]),
    program("Steam", &["steam"], &["steam", "steamwebhelper"]),
    program("WhatsApp", &["whatsapp"], &["whatsapp", "whatsapp.root"]),
    program("Telegram", &["telegram"], &["telegram"]),
    program(
        "Teams",
        &["teams", "microsoft teams"],
        &["ms-teams", "teams"],
    ),
    program("Zoom", &["zoom"], &["zoom"]),
    program("Slack", &["slack"], &["slack"]),
    program("OBS", &["obs"], &["obs64", "obs32"]),
    program("VLC", &["vlc"], &["vlc"]),
    program(
        "Epic Games",
        &["epic", "epic games"],
        &["epicgameslauncher"],
    ),
];

/// Names of what is no program of its own: this computer, its devices and what plays inside another
/// program. They keep whatever else understands them.
const NOT_PROGRAMS: &[&str] = &[
    "nyx",
    "kubra",
    "windows",
    "bilgisayar",
    "pc",
    "youtube",
    "muzi",
    "sarki",
    "video",
    "hoparlor",
    "kulaklik",
    "mikrofon",
    "televizyon",
    "tv",
    "telefon",
    "radyo",
    "isik",
    "isig",
    "lamba",
    "led",
    "ekran",
    "monitor",
    "ve",
    "ile",
];

#[derive(Debug, PartialEq)]
enum Who {
    Program(&'static Program),
    /// The game in front.
    Game,
    /// A name written as one, "Valorant'ın".
    Named(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    /// By so many percent.
    Down(i32),
    /// By so many percent, or back on when it is muted.
    Up(i32),
    To(i32),
    Mute,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verb {
    Down,
    Up,
    Set,
    Mute,
}

/// A word of the order as it was written, and folded.
type Word<'a> = (&'a str, String);

/// Whether `text` turns one program up, down or off.
pub fn asked(text: &str) -> bool {
    parse(text).is_some()
}

/// Every word must belong to the order, so "Discord'un sesi neden kısık" is none.
fn parse(text: &str) -> Option<(Who, Turn)> {
    const FILLER: &[&str] = &[
        "hey", "nyx", "lutfen", "hadi", "simdi", "su", "bu", "bana", "acaba", "zahmet",
    ];
    // "5 dakika sonra Discord'un sesini kıs" names no program "5 dakika sonra Discord".
    if crate::timer::split(text).is_some() || crate::when::tied(text).is_some() {
        return None;
    }
    let mut words: Vec<Word> = text
        .split_whitespace()
        .take(MAX_WORDS + 1)
        .map(|word| (word, nyx_intent::fold(word)))
        .filter(|(_, folded)| !folded.is_empty() && !FILLER.contains(&folded.as_str()))
        .collect();
    if words.len() > MAX_WORDS {
        return None;
    }
    // "bir tık" is no number.
    if let Some(at) = words.iter().position(|(_, w)| w == "tik")
        && at > 0
        && ["bir", "bi"].contains(&words[at - 1].1.as_str())
    {
        words.remove(at - 1);
    }
    let asked = words
        .pop_if(|(_, w)| ["misin", "misiniz", "musun", "musunuz"].contains(&w.as_str()))
        .is_some();
    let verb = words.pop()?.1;
    let toward = words
        .pop_if(|(_, w)| ["asagi", "yukari", "sessize"].contains(&w.as_str()))
        .map(|(_, w)| w);
    let sound = words
        .iter()
        .position(|(_, w)| ["ses", "sesi", "sesini"].contains(&w.as_str()));
    let (verb, plain) = meaning(&verb, toward.as_deref(), asked)?;
    let (name, amount) = match sound {
        Some(at) => {
            let mut amount = &words[at + 1..];
            if words[at].1 == "ses" {
                // "ses seviyesini"
                let (kind, rest) = amount.split_first()?;
                if !["seviyesini", "duzeyini"].contains(&kind.1.as_str()) {
                    return None;
                }
                amount = rest;
            }
            (&words[..at], amount)
        }
        // "Discord'u aç" opens it and "Discord'u kapat" closes it: only these need no "ses".
        None if plain => {
            let from = words
                .iter()
                .rposition(|w| !measures(w))
                .map_or(0, |i| i + 1);
            words.split_at(from)
        }
        None => return None,
    };
    Some((who(name, sound.is_some())?, turn(verb, amount)?))
}

/// What the order's last word does to a volume, with "aşağı", "yukarı" or "sessize" before it, and
/// whether it does so to a program without "ses".
fn meaning(verb: &str, toward: Option<&str>, asked: bool) -> Option<(Verb, bool)> {
    // "kısar" is an order only in "kısar mısın".
    let ends: &[&str] = if asked {
        &["ar", "er", "ir", "ur", "r", "abilir", "ebilir", "yabilir"]
    } else {
        &["", "sana", "sene"]
    };
    let is = |bases: &[&str]| {
        bases
            .iter()
            .filter_map(|base| verb.strip_prefix(base))
            .any(|end| ends.contains(&end))
    };
    Some(match toward {
        Some("sessize") if is(&["al"]) => (Verb::Mute, true),
        Some("asagi") if is(&["al", "cek", "indir"]) => (Verb::Down, false),
        Some("yukari") if is(&["al", "cek", "cikar"]) => (Verb::Up, false),
        Some(_) => return None,
        None if is(&["kis"]) => (Verb::Down, true),
        None if is(&["sustur"]) => (Verb::Mute, true),
        // Whisper writes "kız" for "kıs".
        None if is(&["kiz", "azalt", "dusur", "indir", "alcalt"]) => (Verb::Down, false),
        None if is(&["ac", "artir", "arttir", "yukselt", "cikar"]) => (Verb::Up, false),
        None if is(&["kapat", "kes"]) => (Verb::Mute, false),
        None if is(&["yap", "getir", "ayarla", "cek", "olsun"]) => (Verb::Set, false),
        None => return None,
    })
}

const SMALL: &[&str] = &["biraz", "azicik", "hafif", "hafifce", "tik"];
const LOOSE: &[&str] = &["daha", "geri", "tekrar", "yeniden", "iyice"];
const WHOLLY: &[&str] = &["sonuna", "kadar", "tamamen"];
/// What only follows a ten: "otuz beş".
const UNITS: &[&str] = &[
    "bir", "iki", "uc", "dort", "bes", "alti", "yedi", "sekiz", "dokuz",
];

/// Whether `word` says how much.
fn measures(word: &Word) -> bool {
    let folded = word.1.as_str();
    [SMALL, LOOSE, WHOLLY]
        .iter()
        .any(|list| list.contains(&folded))
        || counts(word)
}

/// Whether `word` belongs to a percentage: "yüzde", "%30'a", "otuz", "beşe".
fn counts((raw, folded): &Word) -> bool {
    let unit = |unit: &&str| {
        folded
            .strip_prefix(*unit)
            .is_some_and(|end| ["", "e", "a", "ye", "ya"].contains(&end))
    };
    folded == "yuzde" || nyx_intent::level(raw).is_some() || UNITS.iter().any(unit)
}

fn turn(verb: Verb, amount: &[Word]) -> Option<Turn> {
    if !amount.iter().all(measures) {
        return None;
    }
    let has = |list: &[&str]| amount.iter().any(|(_, w)| list.contains(&w.as_str()));
    let number: Vec<&str> = amount.iter().filter(|w| counts(w)).map(|w| w.0).collect();
    let level = if number.is_empty() {
        None
    } else {
        Some(i32::from(nyx_intent::level(&number.join(" "))?.min(100)))
    };
    // "yirmiye" and "20'ye" name where to stop, "yirmi" how far to go.
    let there = number.last().is_some_and(|raw| {
        let word = raw.trim_end_matches(|c: char| !c.is_alphanumeric());
        word.ends_with(['a', 'e']) && nyx_intent::fold(word) != "yuzde"
    });
    let step = if has(SMALL) { SMALL_STEP } else { STEP };
    Some(match (verb, level) {
        (Verb::Mute, None) => Turn::Mute,
        (Verb::Mute, Some(_)) => return None,
        (_, None) if has(WHOLLY) => match verb {
            Verb::Down => Turn::Mute,
            _ => Turn::To(100),
        },
        (Verb::Set, None) => return None,
        (Verb::Set, Some(level)) => Turn::To(level),
        (_, Some(level)) if there => Turn::To(level),
        (Verb::Down, level) => Turn::Down(level.unwrap_or(step)),
        (Verb::Up, level) => Turn::Up(level.unwrap_or(step)),
    })
}

/// Whose sound it is. A name Nyx does not know counts only as an owner, with its apostrophe and
/// "ses" after it, as much else can be turned down.
fn who(name: &[Word], sound: bool) -> Option<Who> {
    let no_program = |word: &str| {
        NOT_PROGRAMS
            .iter()
            .any(|no| word == *no || no.len() > 3 && word.starts_with(no))
    };
    let folded: Vec<&str> = name.iter().map(|(_, w)| w.as_str()).collect();
    let folded = folded.join(" ");
    if ["oyun", "oyunu", "oyunun"].contains(&folded.as_str()) {
        return Some(Who::Game);
    }
    let known = PROGRAMS.iter().find(|program| {
        program.said.iter().any(|said| {
            folded.strip_prefix(said).is_some_and(|end| {
                ["", "i", "u", "yi", "yu", "in", "un", "nin", "nun"].contains(&end)
            })
        })
    });
    if let Some(program) = known {
        return Some(Who::Program(program));
    }
    let ((last, _), before) = name.split_last()?;
    let (base, end) = last.split_once(['\'', '’'])?;
    let end = nyx_intent::fold(end);
    let owner = ["in", "un", "nin", "nun"].contains(&end.as_str());
    let plain = !before.iter().any(|(raw, _)| raw.contains(['\'', '’']));
    if !sound
        || !owner
        || !plain
        || name.len() > MAX_NAME.0
        || folded.split(' ').any(no_program)
        || !base.chars().any(char::is_alphanumeric)
    {
        return None;
    }
    let mut said: Vec<&str> = before.iter().map(|(raw, _)| *raw).collect();
    said.push(base);
    let said = said.join(" ");
    (said.chars().count() <= MAX_NAME.1).then_some(Who::Named(said))
}

/// Does what [`parse`] takes; how it went comes back under `ticket`.
pub fn heard(text: &str, ticket: u64) -> Option<Outcome> {
    let (who, turn) = parse(text)?;
    let game = if who == Who::Game { game() } else { None };
    if who == Who::Game && game.is_none() {
        return Some(Outcome::Failed(WHICH_GAME.to_owned()));
    }
    // The levels of a listen that just ended are not the program's own.
    let settled = crate::duck::settle();
    Some(command::later(ticket, move || {
        settled();
        set(&mut Speakers::open()?, &who, game.as_deref(), turn)
    }))
}

/// The program of the game in front as [`Session::exe`], or of the last one the light saw, which the
/// command bar covers while it is typed into.
fn game() -> Option<String> {
    let front = foreground::current();
    let game = app::with(|app| {
        let config = app.game_prefs.borrow().watch.clone();
        front
            .and_then(|window| foreground::classify(&window, &config.profiles, &config.excluded))
            .or_else(|| app.with_game(|g| g.live().game).flatten())
    })
    .flatten()?;
    let exe = game.exe.to_lowercase();
    Some(exe.strip_suffix(".exe").unwrap_or(&exe).to_owned())
}

/// Turns every session of the program together, from the loudest one that plays.
fn set(
    audio: &mut impl Sessions,
    who: &Who,
    game: Option<&str>,
    turn: Turn,
) -> Result<String, String> {
    let failed = |why: String| format!("Ses değiştirilemedi: {why}");
    let all = audio.list().map_err(failed)?;
    let of = |fits: &dyn Fn(&Session) -> bool| -> Vec<&Session> {
        all.iter().filter(|s| fits(s)).collect()
    };
    let (name, mine) = match who {
        Who::Program(p) => (p.name, of(&|s| p.exes.contains(&s.exe.as_str()))),
        Who::Game => ("Oyun", of(&|s| Some(s.exe.as_str()) == game)),
        Who::Named(name) => (name.as_str(), named(&all, name)?),
    };
    if mine.is_empty() {
        return Err(match who {
            Who::Program(_) => format!("{name} şu an ses çalmıyor."),
            Who::Game => NO_GAME.to_owned(),
            Who::Named(_) => format!("{name} adında ses çalan bir program bulamadım."),
        });
    }
    let playing = mine.iter().filter(|s| s.active);
    let now = playing
        .map(|s| percent(s.level))
        .max()
        .or_else(|| mine.iter().map(|s| percent(s.level)).max())
        .unwrap_or(0);
    let muted = mine.iter().all(|s| s.muted);
    let (level, mute) = match turn {
        Turn::Mute => (None, Some(true)),
        Turn::Down(_) if muted => return Ok(format!("{name} zaten sessizde.")),
        Turn::Down(by) => (Some(now - by), None),
        // What was muted at 0 would stay silent.
        Turn::Up(by) if muted => ((now == 0).then_some(by), Some(false)),
        Turn::Up(by) => (Some(now + by), None),
        Turn::To(level) => (Some(level), Some(false)),
    };
    let level = level.map(|level| level.clamp(0, 100));
    let mut result = Err(String::new());
    for one in mine {
        // One that ended in between does not keep the others from it.
        let set = audio.set(&one.id, level.map(scalar), mute);
        if result.is_err() {
            result = set;
        }
    }
    result.map_err(failed)?;
    Ok(match (level, mute) {
        (_, Some(true)) => format!("{name} susturuldu."),
        (None, _) => format!("{name} sesi açıldı, %{now}."),
        (Some(level), _) => format!("{name} sesi %{level}."),
    })
}

/// The sessions of the program called `name`: one of that very name, else the only one whose name
/// begins so.
fn named<'a>(all: &'a [Session], name: &str) -> Result<Vec<&'a Session>, String> {
    let bare = |name: &str| -> String {
        let folded = nyx_intent::fold(name);
        folded.chars().filter(|c| c.is_alphanumeric()).collect()
    };
    let wanted = bare(name);
    let fits = |s: &&Session| [&s.exe, &s.name].iter().any(|n| bare(n) == wanted);
    let same: Vec<_> = all.iter().filter(fits).collect();
    if !same.is_empty() || wanted.len() < MIN_PREFIX {
        return Ok(same);
    }
    let begins = |s: &&Session| {
        [&s.exe, &s.name]
            .iter()
            .any(|n| bare(n).starts_with(&wanted))
    };
    let near: Vec<_> = all.iter().filter(begins).collect();
    match near.iter().find(|s| s.exe != near[0].exe) {
        Some(other) => Err(format!(
            "Birden çok program uyuyor: {} ve {}. Tam adını söyle.",
            near[0].name, other.name
        )),
        None => Ok(near),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        gate,
        sessions::tests::{Fake, plays},
        voice,
    };

    /// The program's name and what is done to it.
    fn read(text: &str) -> Option<(String, Turn)> {
        let (who, turn) = parse(text)?;
        Some((
            match who {
                Who::Program(p) => p.name.to_owned(),
                Who::Game => "oyun".to_owned(),
                Who::Named(name) => name,
            },
            turn,
        ))
    }

    #[test]
    fn a_program_s_sound_is_told_in_many_words() {
        for (text, name, turn) in [
            ("Discord'u kıs", "Discord", Turn::Down(20)),
            ("Discordu kıs.", "Discord", Turn::Down(20)),
            ("Discord'un sesini kıs", "Discord", Turn::Down(20)),
            ("Discord'un sesini biraz kıs", "Discord", Turn::Down(10)),
            ("Discord'u bir tık kıs", "Discord", Turn::Down(10)),
            ("Discord'u kısar mısın?", "Discord", Turn::Down(20)),
            ("Discord'un sesini kız", "Discord", Turn::Down(20)),
            ("hey Nyx, Discord'u kıssana", "Discord", Turn::Down(20)),
            ("Discord'un sesini yüzde otuz yap", "Discord", Turn::To(30)),
            ("Discord'un sesini %30 yap", "Discord", Turn::To(30)),
            ("Discord'un sesini otuz beş yap", "Discord", Turn::To(35)),
            ("Discord'un sesini yirmi bir yap", "Discord", Turn::To(21)),
            ("Discord'un ses seviyesini 40 yap", "Discord", Turn::To(40)),
            ("Discord'un sesi yüzde 50 olsun", "Discord", Turn::To(50)),
            ("Discord'u yüzde yirmiye kıs", "Discord", Turn::To(20)),
            ("Discord'un sesini %20'ye indir", "Discord", Turn::To(20)),
            ("Discord'un sesini yarıya indir", "Discord", Turn::To(50)),
            ("Discord'un sesini yüzde 5 kıs", "Discord", Turn::Down(5)),
            (
                "Discord'un sesini sonuna kadar aç",
                "Discord",
                Turn::To(100),
            ),
            ("Discord'un sesini aşağı çek", "Discord", Turn::Down(20)),
            ("Discord'u sessize al", "Discord", Turn::Mute),
            ("Discord'un sesini kapat", "Discord", Turn::Mute),
            ("oyunun sesini aç", "oyun", Turn::Up(20)),
            ("oyunun sesini açar mısın", "oyun", Turn::Up(20)),
            ("oyunu kıs", "oyun", Turn::Down(20)),
            ("Chrome'u sustur", "Chrome", Turn::Mute),
            ("Google Chrome'u sustur", "Chrome", Turn::Mute),
            ("Chrome'un sesini geri aç", "Chrome", Turn::Up(20)),
            ("Chrome’un sesini yükselt", "Chrome", Turn::Up(20)),
            ("Spotify'ın sesini aç", "Spotify", Turn::Up(20)),
            ("Spotify'ı kıs", "Spotify", Turn::Down(20)),
            ("Epic Games'in sesini kıs", "Epic Games", Turn::Down(20)),
            ("Valorant'ın sesini kıs", "Valorant", Turn::Down(20)),
            (
                "Counter-Strike 2'nin sesini kıs",
                "Counter-Strike 2",
                Turn::Down(20),
            ),
        ] {
            assert_eq!(read(text), Some((name.to_owned(), turn)), "{text}");
        }
    }

    #[test]
    fn what_was_said_before_keeps_its_meaning() {
        for text in [
            "5 dakika sonra Discord'un sesini kıs",
            "Discord kapanınca Spotify'ın sesini kıs",
            "ışığı kıs",
            "ışıkları kıs",
            "Işık'ı kıs",
            "sesi kıs",
            "sesi biraz kıs",
            "sesi aç",
            "sesi kapat",
            "sesi yüzde otuz yap",
            "sesi sustur",
            "sustur",
            "kıs",
            "biraz kıs",
            "müziği kıs",
            "müziği aç",
            "müziği sustur",
            "müziğin sesini kıs",
            "müziğin sesini aç",
            "videonun sesini kıs",
            "şarkının sesini aç",
            "bilgisayarın sesini kıs",
            "bilgisayarın sesini yüzde elli yap",
            "Bilgisayar'ın sesini kıs",
            "hoparlörün sesini aç",
            "kulaklığın sesini kıs",
            "televizyonun sesini kıs",
            "ekranı kıs",
            "ekranın parlaklığını kıs",
            "parlaklığı kıs",
            "Spotify'ı aç",
            "Spotify'da Tarkan aç",
            "Spotify'da Sessiz Gemi çal",
            "Discord'u aç",
            "Discord'u kapat",
            "Chrome'u aç",
            "Chrome'u aç ve sesi kıs",
            "Steam'i aç",
            "oyunu aç",
            "oyun modunu aç",
            "YouTube'u aç",
            "YouTube'un sesini kıs",
            "YouTube'da ses testi aç",
            "Nyx'in sesini aç",
            "Kübra'nın sesini kıs",
            // Neither told, asked, forbidden, for later nor for two.
            "Discord'un sesini kısma",
            "Discord'un sesini kıstım",
            "Discord'un sesi neden kısık",
            "Discord kapanınca sesi kıs",
            "5 dakika sonra Discord'u kıs",
            "Discord'u ve Chrome'u kıs",
            "Discord'u yüzde otuz yap",
            "komşunun sesini kıs",
            "Ahmet'i sustur",
            "",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
        // Nor does it take a sentence of the rules' own table.
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../intent/data/phrases.tr.json")).unwrap();
        for entry in table.as_array().unwrap() {
            for phrase in entry["phrases"].as_array().unwrap() {
                let phrase = phrase.as_str().unwrap();
                assert_eq!(parse(phrase), None, "{phrase}");
            }
        }
    }

    #[test]
    fn only_a_sentence_of_the_user_starts_it() {
        gate::held();
        for text in ["Discord'u kıs", "Chrome'un sesini geri aç", "Spotify'ı kıs"] {
            // Timers, routines and models go by the rules, which do not know it.
            assert!(voice::rules(text).1.is_none(), "{text}");
            gate::ran();
            assert!(voice::typed(text, false).is_ok());
            assert_eq!(gate::held(), ["command"], "{text}");
            assert!(gate::ran().is_empty(), "{text}");
        }
    }

    fn who_of(text: &str) -> Who {
        parse(text).unwrap().0
    }

    fn say(audio: &mut Fake, text: &str) -> Result<String, String> {
        let (who, turn) = parse(text).unwrap();
        set(audio, &who, Some("javaw"), turn)
    }

    #[test]
    fn all_sessions_of_a_program_go_together_and_no_other() {
        let mut audio = Fake::of(vec![
            plays("a", "discord", 80),
            plays("b", "discord", 40),
            plays("c", "chrome", 90),
        ]);
        assert_eq!(
            say(&mut audio, "Discord'u kıs").unwrap(),
            "Discord sesi %60."
        );
        let levels: Vec<i32> = audio.all.iter().map(|s| percent(s.level)).collect();
        assert_eq!(levels, [60, 60, 90]);
        assert_eq!(
            say(&mut audio, "Discord'un sesini yüzde otuz yap").unwrap(),
            "Discord sesi %30."
        );
        assert_eq!(
            say(&mut audio, "Discord'un sesini yüzde 50 kıs").unwrap(),
            "Discord sesi %0."
        );
        assert_eq!(percent(audio.one("c").level), 90);
    }

    #[test]
    fn a_muted_program_comes_back_as_loud_as_it_was() {
        let mut audio = Fake::of(vec![plays("a", "chrome", 70)]);
        assert_eq!(
            say(&mut audio, "Chrome'u sustur").unwrap(),
            "Chrome susturuldu."
        );
        assert!(audio.one("a").muted);
        assert_eq!(
            say(&mut audio, "Chrome'u kıs").unwrap(),
            "Chrome zaten sessizde."
        );
        assert_eq!(
            say(&mut audio, "Chrome'un sesini geri aç").unwrap(),
            "Chrome sesi açıldı, %70."
        );
        assert!(!audio.one("a").muted);
        assert_eq!(percent(audio.one("a").level), 70);
        assert_eq!(
            say(&mut audio, "Chrome'un sesini geri aç").unwrap(),
            "Chrome sesi %90."
        );
        audio.one("a").muted = true;
        say(&mut audio, "Chrome'un sesini 40 yap").unwrap();
        assert!(!audio.one("a").muted, "or it would not be heard");
    }

    #[test]
    fn a_program_without_a_sound_is_told() {
        let mut audio = Fake::of(vec![plays("a", "chrome", 70)]);
        assert_eq!(
            say(&mut audio, "Discord'u kıs").unwrap_err(),
            "Discord şu an ses çalmıyor."
        );
        assert_eq!(
            say(&mut audio, "Blender'ın sesini kıs").unwrap_err(),
            "Blender adında ses çalan bir program bulamadım."
        );
        assert_eq!(say(&mut audio, "oyunu kıs").unwrap_err(), NO_GAME);
        assert!(audio.changes.is_empty());
        audio.broken = true;
        assert_eq!(
            say(&mut audio, "Chrome'u kıs").unwrap_err(),
            "Ses değiştirilemedi: yanıt yok"
        );
    }

    #[test]
    fn the_game_and_a_name_find_their_program() {
        let mut audio = Fake::of(vec![
            plays("game", "javaw", 50),
            plays("v", "valorant-win64-shipping", 50),
            plays("x", "vegas pro", 50),
            plays("y", "vegas movie studio", 50),
        ]);
        assert_eq!(
            say(&mut audio, "oyunun sesini aç").unwrap(),
            "Oyun sesi %70."
        );
        assert_eq!(percent(audio.one("game").level), 70);
        assert_eq!(
            say(&mut audio, "Valorant'ın sesini kıs").unwrap(),
            "Valorant sesi %30."
        );
        let why = say(&mut audio, "Vegas'ın sesini kıs").unwrap_err();
        assert!(why.contains("vegas pro ve vegas movie studio"), "{why}");
        assert!(say(&mut audio, "Vegas Pro'nun sesini kıs").is_ok());
        assert_eq!(percent(audio.one("y").level), 50);
        assert_eq!(
            who_of("Vegas Pro'nun sesini kıs"),
            Who::Named("Vegas Pro".into())
        );
    }
}
