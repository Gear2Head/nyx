//! Reminders and the to-do list by voice, on top of `nyx-agenda`: which sentences are theirs, what
//! is asked when one leaves something open, and telling the user what is due. The file lives in
//! `%LOCALAPPDATA%\GearTech\Nyx\agenda.db`; one worker thread owns it and looks for what is due.
//! Texts are only shown and spoken: none is run, logged, remembered or handed to a model.

use std::{
    cell::{Cell, RefCell},
    io::ErrorKind,
    path::{Component, Path, PathBuf, Prefix},
    sync::mpsc,
    time::{Duration, Instant},
};

use nyx_agenda::{
    Agenda, Calendar, Cancelled, Due, Error, Item, MAX_AT_ONCE, MAX_ITEMS, Miss, Reminder, Said,
    Task, Todo, Wall, Zone, same_text,
};
use nyx_light::ui::NyxState;
use slint::{Timer, TimerMode};

use crate::{
    command::sentence,
    island::{self, clock},
    screen,
    settings::HubPrefs,
    speech, system, timer, voice,
    watch::{self, Alerts},
};

/// The longest the worker waits before it looks again, so sleep and a changed clock are caught.
const LOOK: Duration = Duration::from_secs(60);
/// How often a due reminder looks for its moment.
const TICK: Duration = Duration::from_secs(2);
/// The most a due reminder waits for Nyx to finish, so a state that never ends cannot hold it.
const BUSY_MAX: Duration = Duration::from_secs(120);
/// How often it is looked whether what she tells is heard by now, how long that may take to begin,
/// and in all.
const HEAR: Duration = Duration::from_millis(50);
const BEGIN: Duration = Duration::from_secs(10);
const HEAR_MAX: Duration = Duration::from_secs(120);
/// The next try after one that nobody could hear or see.
const RETRY: Duration = Duration::from_secs(60);
/// A reminder told this many seconds late says when it was.
const LATE: i64 = 5 * 60;
/// For this many seconds "tekrar hatırlat" means the reminders told last.
const AGAIN: i64 = 30 * 60;
/// "Katıl" stands on the island from this many seconds before a meeting to this many after its
/// start, or to its end.
const JOIN_BEFORE: i64 = 5 * 60;
const JOIN_AFTER: i64 = 10 * 60;
/// The meetings of this many seconds ahead are read at once. After it, or when the file changes,
/// it is read again; one that could not be read, sooner.
const MEETINGS_FOR: i64 = 60 * 60;
const MEETINGS_RETRY: i64 = 5 * 60;
/// The most reminders one list reads.
const MAX_LISTED: usize = 50;
const DAY: i64 = 24 * 60 * 60;
/// The briefing goes on without the reminders after this.
const BRIEFING_WAIT: Duration = Duration::from_secs(4);
/// The longest the end waits for jobs still queued, a new reminder among them.
#[cfg(not(test))]
const QUIT_WAIT: Duration = Duration::from_secs(3);

const WHEN: &str = "Ne zaman hatırlatayım?";
const WHAT: &str = "Neyi hatırlatayım?";
const WHAT_TIME: &str = "Saat kaçta hatırlatayım?";
const NO_ZONE: &str = "Saat dilimini okuyamadım, hatırlatıcı kuramıyorum.";
pub const UNREAD: &str = "Hatırlatıcılarını okuyamadım.";

/// The days a list is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Today,
    Tomorrow,
    Week,
    All,
}

/// What a sentence asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Add(Said),
    /// The reminders told last once more; asks what is meant when there is none, or, unless it is
    /// `sure`, was no sentence for this module.
    Again {
        said: Said,
        sure: bool,
    },
    Cancel {
        words: String,
        sure: bool,
    },
    Task {
        task: Task,
        sure: bool,
    },
    List(Span),
    Remove(Reminder),
    RemoveTodo(Todo),
    Ask(Question),
    Refuse(&'static str),
    /// The user said no.
    Leave,
}

impl Wish {
    /// Whether the sentence is surely for this module. "Toplantıyı iptal et" and "süt almayı
    /// yaptım" are only when something kept fits, and any rule goes first.
    pub fn sure(&self) -> bool {
        match self {
            Wish::Again { sure, .. } | Wish::Cancel { sure, .. } | Wish::Task { sure, .. } => *sure,
            _ => true,
        }
    }

    /// It with `text` put to each text of it, and `items` to each thing for the list.
    pub fn with_words(
        self,
        text: &dyn Fn(&str) -> String,
        items: &dyn Fn(&str) -> Vec<String>,
    ) -> Self {
        let said = |said: Said| Said {
            text: text(&said.text),
            ..said
        };
        match self {
            Wish::Add(s) => Wish::Add(said(s)),
            Wish::Again { said: s, sure } => Wish::Again {
                said: said(s),
                sure,
            },
            Wish::Cancel { words, sure } => Wish::Cancel {
                words: text(&words),
                sure,
            },
            Wish::Task { task, sure } => Wish::Task {
                task: match task {
                    Task::Add(things) => Task::Add(things.iter().flat_map(|t| items(t)).collect()),
                    Task::Tick(words) => Task::Tick(text(&words)),
                    Task::List => Task::List,
                },
                sure,
            },
            Wish::Ask(question) => Wish::Ask(Question {
                text: text(&question.text),
                ..question
            }),
            other => other,
        }
    }

    /// Whether it only looks for what to delete by words that may mean something else.
    pub fn looks(&self) -> bool {
        matches!(
            self,
            Wish::Cancel { .. }
                | Wish::Task {
                    task: Task::Tick(_),
                    ..
                }
        )
    }
}

/// A question and what its answer completes.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub text: String,
    open: Open,
}

#[derive(Clone, Debug, PartialEq)]
enum Open {
    /// This sentence names no time.
    Time(String),
    /// The time is only a guess.
    Guess(Said),
    /// The time is known, but not of what.
    What(Said),
    /// What goes on the to-do list.
    Item,
    /// Which one to delete, and the words that were said for it.
    Which(String, Vec<Reminder>),
    WhichTodo(String, Vec<Todo>),
}

/// What comes of a [`Wish`].
#[derive(Debug, PartialEq)]
pub enum Reply {
    Said(Result<String, String>),
    Ask(Question),
    /// It was no sentence for this module after all.
    Pass,
}

impl Question {
    /// Whether any words answer it, so that a command among them must be looked for first.
    pub fn free(&self) -> bool {
        matches!(self.open, Open::What(_) | Open::Item)
    }
}

fn question(text: impl Into<String>, open: Open) -> Question {
    Question {
        text: text.into(),
        open,
    }
}

/// What `text` asks of the reminders or the to-do list, if anything.
pub fn parse(text: &str) -> Option<Wish> {
    match zone() {
        Some(zone) => understand(text, now(), &zone),
        None => nyx_agenda::wants_reminder(text).then_some(Wish::Refuse(NO_ZONE)),
    }
}

/// Whether `text` is a whole reminder, so the engine need not wait for more; on its thread.
pub fn whole(text: &str) -> bool {
    // "Hatırlat bana yarın 10'da" may go on with what.
    let ends = |(_, w): &(&str, String)| {
        ["hatirlat", "uyandir", "kur"]
            .iter()
            .any(|verb| w.starts_with(verb))
    };
    if !words(text).last().is_some_and(ends) {
        return false;
    }
    match parse(text) {
        Some(Wish::Add(_)) => true,
        Some(Wish::Ask(question)) => matches!(question.open, Open::Guess(_)),
        _ => false,
    }
}

fn understand(text: &str, now: i64, zone: &Zone) -> Option<Wish> {
    let asks = nyx_agenda::wants_reminder(text);
    // "10 dakika sonra ışıkları kapat" is the command timer's.
    if !asks && timer::split(text).is_some() {
        return None;
    }
    let words = words(text);
    let has = |starts: &[&str]| {
        words
            .iter()
            .any(|(_, w)| starts.iter().any(|s| w.starts_with(s)))
    };
    if let Some(task) = nyx_agenda::task(text) {
        let sure = has(&["liste", "yapilacak"]);
        return Some(Wish::Task { task, sure });
    }
    if let Some(span) = listed(&words) {
        return Some(Wish::List(span));
    }
    if let Some(wish) = cancelled(&words) {
        return Some(wish);
    }
    if let Some(said) = postponed(&words, now, zone) {
        return Some(Wish::Again { said, sure: false });
    }
    if !asks {
        return None;
    }
    let said = nyx_agenda::parse(text, now, zone);
    // "Yağmur yağacaksa haber ver" is about something else than a moment.
    if !has(&["hatirlat", "uyandir", "alarm", "unutturma"]) {
        let when = words
            .iter()
            .any(|(_, w)| w.ends_with("sa") || w.ends_with("se"));
        if when || said.is_err() || nyx_weather::ask(text).is_some() {
            return None;
        }
    }
    Some(match said {
        Ok(said) => wanted(said, now, zone),
        Err(Miss::NoTime) => Wish::Ask(question(WHEN, Open::Time(text.to_owned()))),
        Err(miss) => Wish::Refuse(refusal(miss)),
    })
}

fn refusal(miss: Miss) -> &'static str {
    match miss {
        Miss::NoTime => WHEN,
        Miss::Past => "O zaman geçti, hatırlatıcı kurmadım.",
        Miss::Impossible => "Öyle bir zaman yok ya da çok uzak, hatırlatıcı kurmadım.",
        Miss::Unsupported => {
            "Böyle bir tekrarı kuramıyorum. Her gün, haftanın bir günü, ayda bir ya da yılda bir olur."
        }
        Miss::Negative => {
            "Tamam, hatırlatıcı kurmadım. Kurulu olanı silmek için «hatırlatıcısını iptal et» de."
        }
        Miss::TooLong => "Bu çok uzun, kısaltıp söyle.",
    }
}

/// The reminder `said`, or the question about what it leaves open.
fn wanted(said: Said, now: i64, zone: &Zone) -> Wish {
    if said.guessed {
        let when = sentence(&moment(&said, now, zone));
        let when = when.trim_end_matches('.');
        let text = format!("{when} {} hatırlatayım?", voice::ask_word(when));
        return Wish::Ask(question(text, Open::Guess(said)));
    }
    const AGAIN: &[&str] = &[
        "tekrar", "yine", "bunu", "sunu", "onu", "bir", "daha", "sonra",
    ];
    if words(&said.text)
        .iter()
        .all(|(_, w)| AGAIN.contains(&w.as_str()))
    {
        return Wish::Again { said, sure: true };
    }
    Wish::Add(said)
}

/// "yarın saat 10:00'da", "her gün saat 08:00'de"
fn moment(said: &Said, now: i64, zone: &Zone) -> String {
    match &said.repeat {
        Some(repeat) => nyx_agenda::every(repeat),
        None => nyx_agenda::when(said.moment, now, zone),
    }
}

/// Each word of `text` as said and as compared, without the polite ones at its ends.
fn words(text: &str) -> Vec<(&str, String)> {
    const POLITE: &[&str] = &[
        "lutfen", "misin", "musun", "misiniz", "bana", "hadi", "nyx", "tamam",
    ];
    let mut words: Vec<(&str, String)> = text
        .split_whitespace()
        .take(64)
        .map(|raw| (raw, nyx_intent::fold(&raw.replace(['\'', '’'], ""))))
        .filter(|(_, word)| !word.is_empty())
        .collect();
    let polite = |word: &(&str, String)| POLITE.contains(&word.1.as_str());
    while words.last().is_some_and(polite) {
        words.pop();
    }
    while words.first().is_some_and(polite) {
        words.remove(0);
    }
    words
}

fn join(words: &[(&str, String)]) -> String {
    let raw: Vec<&str> = words.iter().map(|(raw, _)| *raw).collect();
    raw.join(" ")
}

/// How a reminder is called, whatever the ending.
fn names_one(word: &str) -> bool {
    ["hatirlatici", "hatirlatma", "alarm"]
        .iter()
        .any(|noun| word.starts_with(noun))
}

/// The days "bugün ne var" or "hatırlatıcılarım neler" asks about. Every word must be known:
/// "bugün televizyonda ne var" is not about the user's day.
fn listed(words: &[(&str, String)]) -> Option<Span> {
    const NOUNS: &[&str] = &["randevu", "etkinlik", "takvim", "ajanda"];
    const ASK: &[&str] = &[
        "ne", "neler", "neleri", "nedir", "nasil", "hangi", "kac", "oku", "soyle", "goster",
        "listele", "say", "var", "mi",
    ];
    const FILL: &[&str] = &[
        "bana", "benim", "icin", "kurulu", "bekleyen", "yaklasan", "tum", "butun", "olan", "tane",
        "bir", "sey",
    ];
    // With these only a named day makes it a question about the day.
    const MINE: &[&str] = &[
        "neyim",
        "is",
        "isim",
        "islerim",
        "programim",
        "programimda",
        "planim",
        "planlarim",
        "yapacagim",
        "yapmam",
        "lazim",
        "gerekiyor",
    ];
    let (mut span, mut noun, mut ask, mut var, mut mine) = (None, false, false, false, false);
    for (_, word) in words {
        let word = word.as_str();
        match word {
            "bugun" | "bugunku" => span = Some(Span::Today),
            "yarin" | "yarinki" => span = Some(Span::Tomorrow),
            "hafta" | "haftaki" => span = Some(Span::Week),
            "bu" => {}
            _ if names_one(word) || NOUNS.iter().any(|n| word.starts_with(n)) => noun = true,
            _ if MINE.contains(&word) => mine = true,
            _ if ASK.contains(&word) => {
                var |= word == "var";
                ask |= word != "var" && word != "mi";
            }
            _ if FILL.contains(&word) => ask |= word == "sey",
            _ => return None,
        }
    }
    let day = span.is_some() && (mine || (var && ask));
    let named = noun && (ask || var);
    (day || named).then(|| span.unwrap_or(Span::All))
}

/// "toplantı hatırlatıcısını iptal et", "alarmı kapat", and, not surely about a reminder,
/// "yarınki toplantıyı iptal et".
fn cancelled(words: &[(&str, String)]) -> Option<Wish> {
    let folded: Vec<&str> = words.iter().map(|(_, w)| w.as_str()).collect();
    let (rest, stops) = match folded.as_slice() {
        [
            ..,
            "iptal",
            "et" | "eder" | "edelim" | "edersin" | "etsene" | "edebilir",
        ] => (&words[..words.len() - 2], true),
        ["iptal", "et", ..] => (&words[2..], true),
        [.., "iptal"] => (&words[..words.len() - 1], true),
        [
            ..,
            "sil" | "siler" | "silsene" | "silebilir" | "kaldir" | "kaldirir" | "kaldirabilir"
            | "kapat" | "kapatir" | "kapatabilir" | "vazgec",
        ] => (&words[..words.len() - 1], false),
        _ => return None,
    };
    let sure = rest.iter().any(|(_, w)| names_one(w));
    let left: Vec<_> = rest
        .iter()
        .filter(|(_, w)| !names_one(w))
        .cloned()
        .collect();
    // The command timer has its own words.
    let timer = left.iter().any(|(_, w)| w.starts_with("zamanlayici"));
    if timer || !(sure || stops && !left.is_empty()) {
        return None;
    }
    let all = |w: &str| ["tum", "butun", "hepsini"].contains(&w);
    if sure && left.iter().any(|(_, w)| all(w)) {
        return Some(Wish::Refuse("Hepsini birden silmem, tek tek söyle."));
    }
    let words = join(&left);
    Some(Wish::Cancel { words, sure })
}

/// "10 dakika ertele", said of the reminder told last.
fn postponed(words: &[(&str, String)], now: i64, zone: &Zone) -> Option<Said> {
    let (last, rest) = words.split_last()?;
    if !["ertele", "erteler", "ertelesene"].contains(&last.1.as_str()) {
        return None;
    }
    let rest = match rest.split_last() {
        Some((after, rest)) if after.1 == "sonraya" => rest,
        _ => rest,
    };
    let said = format!("{} sonra hatırlat", join(rest));
    let said = nyx_agenda::parse(&said, now, zone).ok()?;
    (said.text.is_empty() && !said.guessed).then_some(said)
}

/// "Faturayı iptal et", said in answer to `question`: what goes into it when any words do, else
/// which reminder to delete. No wish to end the question, as "iptal et" and "bunu iptal et" are.
pub fn instead(question: &Question, text: &str) -> Option<Wish> {
    const THIS: &[&str] = &[
        "bu",
        "isi",
        "islemi",
        "vazgectim",
        "bosver",
        "artik",
        "hemen",
    ];
    let Some(Wish::Cancel { words, sure }) = parse(text) else {
        return None;
    };
    let bare = nyx_intent::fold(&meant(&words))
        .split_whitespace()
        .all(|w| THIS.contains(&w));
    if bare || refuses(&words) {
        return None;
    }
    match &question.open {
        Open::What(said) if !sure => Some(Wish::Add(Said {
            text: text.to_owned(),
            ..said.clone()
        })),
        Open::Item if !sure => Some(Wish::Task {
            task: Task::Add(nyx_agenda::items(text)),
            sure: true,
        }),
        _ => Some(Wish::Cancel { words, sure: true }),
    }
}

/// Whether `text` only turns a question down.
fn refuses(text: &str) -> bool {
    const REFUSALS: &[&str] = &[
        "bosver",
        "bos ver",
        "gerek yok",
        "gerekmez",
        "gerek kalmadi",
        "kalsin",
        "neyse",
        "istemiyorum",
        "istemem",
        "hicbir sey",
        "hicbiri",
        "hicbirini",
        "onemli degil",
        "unut",
        "unut gitsin",
    ];
    let words: Vec<String> = words(text).into_iter().map(|(_, w)| w).collect();
    let said = words.join(" ");
    REFUSALS.contains(&said.strip_prefix("hayir ").unwrap_or(&said))
}

/// What the answer `text` makes of the question; `agreed` is a bare yes or no. `None` when it
/// answers nothing.
pub fn answer(question: &Question, text: &str, agreed: Option<bool>) -> Option<Wish> {
    let Some(zone) = zone() else {
        return Some(Wish::Refuse(NO_ZONE));
    };
    answered(question, text, agreed, now(), &zone)
}

fn answered(
    asked: &Question,
    text: &str,
    agreed: Option<bool>,
    now: i64,
    zone: &Zone,
) -> Option<Wish> {
    if refuses(text) {
        return Some(Wish::Leave);
    }
    // "İkincisi değil", "7 değil": what it is not picks nothing.
    let not = agreed.is_none() && words(text).iter().any(|(_, w)| w == "degil");
    match &asked.open {
        Open::Which(..) | Open::WhichTodo(..) if not => None,
        Open::Guess(_) if not => Some(Wish::Ask(question(WHAT_TIME, asked.open.clone()))),
        Open::Time(said) => {
            if agreed == Some(false) {
                return Some(Wish::Leave);
            }
            // "On" alone is no time, "saat on" is.
            let mut miss = None;
            for text in [format!("{said} {text}"), format!("{said} saat {text}")] {
                match nyx_agenda::parse(&text, now, zone) {
                    Ok(said) => return Some(wanted(said, now, zone)),
                    Err(Miss::NoTime) => {}
                    Err(why) => miss = miss.or(Some(why)),
                }
            }
            miss.map(|miss| Wish::Refuse(refusal(miss)))
        }
        Open::Guess(said) => match agreed {
            Some(true) => {
                let said = Said {
                    guessed: false,
                    ..said.clone()
                };
                Some(wanted(said, now, zone))
            }
            Some(false) => Some(Wish::Ask(question(WHAT_TIME, asked.open.clone()))),
            None => retimed(said, text, now, zone).map(|said| wanted(said, now, zone)),
        },
        Open::What(_) | Open::Item if agreed == Some(false) => Some(Wish::Leave),
        // A whole wish of its own is not what the other one is about.
        Open::What(_) | Open::Item if let Some(wish) = understand(text, now, zone) => matches!(
            wish,
            Wish::Add(_)
                | Wish::Ask(_)
                | Wish::Task {
                    task: Task::Add(_),
                    ..
                }
        )
        .then_some(wish),
        Open::What(said) => Some(Wish::Add(Said {
            text: text.to_owned(),
            ..said.clone()
        })),
        Open::Item => Some(Wish::Task {
            task: Task::Add(nyx_agenda::items(text)),
            sure: true,
        }),
        Open::Which(words, found) => match chosen(text, agreed, found) {
            Some(Some(one)) => Some(Wish::Remove(one)),
            Some(None) => Some(Wish::Leave),
            None => Some(Wish::Cancel {
                words: format!("{words} {}", meant(text)),
                sure: true,
            }),
        },
        Open::WhichTodo(words, found) => match chosen(text, agreed, found) {
            Some(Some(one)) => Some(Wish::RemoveTodo(one)),
            Some(None) => Some(Wish::Leave),
            None => Some(Wish::Task {
                task: Task::Tick(format!("{words} {}", meant(text))),
                sure: true,
            }),
        },
    }
}

/// `said` at the time `text` corrects its guess to: "akşam", "19:00", "sabah 8'de".
fn retimed(said: &Said, text: &str, now: i64, zone: &Zone) -> Option<Said> {
    let text = meant(text);
    let (hour, minute, _) = zone.wall(said.moment).clock();
    let hour = if hour % 12 == 0 { 12 } else { hour % 12 };
    let day = moment(said, now, zone);
    let day = day.split(" saat ").next().unwrap_or_default();
    let at = format!("{hour}:{minute:02}'da");
    // "Akşam" keeps the hour and the day; what names both stands alone.
    let mut tries = vec![
        format!("{day} {text} {at}"),
        format!("{day} {text}"),
        format!("{day} saat {text}"),
    ];
    if said.repeat.is_none() {
        tries.extend([format!("{text} {at}"), text.clone(), format!("saat {text}")]);
    }
    let found: Vec<Said> = tries
        .iter()
        .filter_map(|t| nyx_agenda::parse(&format!("{t} hatırlat"), now, zone).ok())
        .filter(|found| found.text.is_empty() && found.repeat.is_some() == said.repeat.is_some())
        .collect();
    let best = found.iter().find(|f| !f.guessed).or(found.first())?;
    Some(Said {
        text: said.text.clone(),
        ..best.clone()
    })
}

/// `text` without the words that only answer.
fn meant(text: &str) -> String {
    const FILLER: &[&str] = &[
        "hayir", "yok", "evet", "olsun", "olan", "olani", "onu", "bunu", "sunu", "degil",
    ];
    let mut words = words(text);
    words.retain(|(_, w)| !FILLER.contains(&w.as_str()) && !names_one(w));
    join(&words)
}

/// The one of `found` an answer like "ikincisi" picks, `Some(None)` for a no, `None` when it
/// says something else.
fn chosen<T: Clone>(text: &str, agreed: Option<bool>, found: &[T]) -> Option<Option<T>> {
    match (agreed, found) {
        (Some(false), _) => return Some(None),
        (Some(true), [one]) => return Some(Some(one.clone())),
        _ => {}
    }
    let folded = nyx_intent::fold(&meant(text));
    let at = match folded.as_str() {
        "1" | "bir" | "ilk" | "ilki" | "ilkini" | "birinci" | "birincisi" | "birincisini" => 0,
        "2" | "iki" | "ikinci" | "ikincisi" | "ikincisini" => 1,
        "3" | "uc" | "ucuncu" | "ucuncusu" | "ucuncusunu" => 2,
        "son" | "sonuncu" | "sonuncusu" | "sonuncusunu" => found.len().checked_sub(1)?,
        _ => return None,
    };
    found.get(at).cloned().map(Some)
}

/// Does `wish` and hands `done`, on the main thread, what comes of it. Main thread only.
pub fn run(wish: Wish, done: impl FnOnce(Reply) + Send + 'static) {
    match crate::english::put_back(wish) {
        Wish::Ask(question) => done(Reply::Ask(question)),
        Wish::Refuse(why) => done(Reply::Said(Err(why.to_owned()))),
        Wish::Leave => done(Reply::Said(Ok("Tamam, bir şey yapmadım.".to_owned()))),
        wish => {
            let ways = Ways::now();
            queue(Box::new(move |store| {
                let reply = store.reply(wish, now(), &ways);
                deliver(move || done(reply));
            }));
        }
    }
}

/// How a reminder can reach the user, by the settings.
struct Ways {
    alerts: Alerts,
    speaks: bool,
    shows: bool,
}

impl Ways {
    fn now() -> Self {
        let (speaks, shows) = ways();
        Self {
            alerts: watch::alerts(),
            speaks,
            shows,
        }
    }

    /// What the user must know about a reminder that comes at `hour`.
    fn warning(&self, hour: u32) -> &'static str {
        match (self.alerts.hushed(hour), self.speaks, self.shows) {
            (_, false, false) => ". Ada da sesli yanıt da kapalı, biri açılana kadar haber veremem",
            (true, _, true) => ". O saat sessiz saatlerde, yalnızca yazarım",
            (true, _, false) => ". O saat sessiz saatlerde, bitince söylerim",
            _ => "",
        }
    }
}

/// Whether she speaks, and whether the island is there.
#[cfg(not(test))]
fn ways() -> (bool, bool) {
    (speech::able(), island::enabled())
}

#[cfg(test)]
use tests::ways;

/// When a file was last written, and its size.
type Stamp = (std::time::SystemTime, u64);

/// A meeting of the calendar with a link to join it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Meeting {
    name: String,
    link: String,
    start: i64,
    end: i64,
}

impl Meeting {
    fn near(&self, now: i64) -> bool {
        let late = self.start + JOIN_AFTER;
        let over = if self.end > self.start {
            late.min(self.end)
        } else {
            late
        };
        (self.start - JOIN_BEFORE..over).contains(&now)
    }
}

/// The name of the meeting that can be joined now, the closest one of several, and the time until
/// it begins. Main thread only.
pub fn meeting() -> Option<(String, Option<Duration>)> {
    let now = now();
    let near = MEETINGS.with_borrow(|(all, joined)| {
        all.iter()
            .filter(|m| m.near(now) && !joined.contains(m))
            .min_by_key(|m| (m.start - now).abs())
            .cloned()
    });
    let said = near.as_ref().map(|m| {
        let left = u64::try_from(m.start - now).ok().filter(|left| *left > 0);
        (m.name.clone(), left.map(Duration::from_secs))
    });
    OFFERED.set(near);
    said
}

/// The user clicked "Katıl": opens the link of the meeting shown, in the browser or its program.
pub fn attend() {
    let Some(meeting) = OFFERED.take() else {
        return;
    };
    let link = meeting.link.clone();
    MEETINGS.with_borrow_mut(|(_, joined)| {
        joined.retain(|m| m.start > meeting.start - DAY);
        joined.push(meeting);
    });
    open_link(link);
}

/// Windows may block, so not on the main thread.
#[cfg(not(test))]
fn open_link(link: String) {
    let failed = || {
        deliver(|| {
            // It can be tried again.
            MEETINGS.with_borrow_mut(|(_, joined)| joined.pop());
            voice::timed_result(
                NyxState::Error,
                "Toplantı bağlantısını açamadım.".to_owned(),
            );
        });
    };
    let opened = std::thread::Builder::new()
        .name("nyx-join".into())
        .spawn(move || {
            if crate::command::open_url(&link).is_err() {
                failed();
            }
        });
    if opened.is_err() {
        failed();
    }
}

#[cfg(test)]
use tests::open_link;

/// The reminders and what goes with them, owned by the worker.
struct Store {
    /// Where the reminders are, or why that is not known.
    path: Result<PathBuf, String>,
    agenda: Option<Agenda>,
    /// The calendar file the user chose.
    calendar: Option<PathBuf>,
    /// The state of that file when its meetings were read, and until when they do.
    meetings: Option<(Option<Stamp>, i64)>,
    /// The reminders told last, by their ids and texts, and when.
    last: Option<(Vec<(i64, String)>, i64)>,
    /// The last look failed, and the user was told.
    failed: bool,
}

impl Store {
    fn new(path: Result<PathBuf, String>) -> Self {
        Self {
            path,
            agenda: None,
            calendar: None,
            meetings: None,
            last: None,
            failed: false,
        }
    }

    /// The reminders, opened and, the first time, made.
    fn open(&mut self) -> Result<&Agenda, String> {
        if self.agenda.is_none() {
            let path = self.path.clone()?;
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            }
            let (agenda, broken) = Agenda::open(&path).map_err(|e| e.to_string())?;
            self.agenda = Some(agenda);
            deliver(|| USED.set(true));
            if let Some(broken) = broken {
                let name = broken.file_name().unwrap_or_default().to_string_lossy();
                let line = format!(
                    "Hatırlatıcı dosyası bozuktu. {name} adıyla sakladım, içindekiler yüklenmedi."
                );
                deliver(move || voice::timed_result(NyxState::Error, line));
            }
        }
        self.agenda.as_ref().ok_or_else(String::new)
    }

    /// The reminders if there ever were any; nothing is made for who never uses them.
    fn kept(&mut self) -> Result<Option<&Agenda>, String> {
        if self.agenda.is_none() && !self.path.clone()?.try_exists().map_err(|e| e.to_string())? {
            return Ok(None);
        }
        self.open().map(Some)
    }

    fn reply(&mut self, wish: Wish, now: i64, ways: &Ways) -> Reply {
        let sure = wish.sure();
        match self.fulfil(wish, now, ways) {
            Ok(reply) => reply,
            // Nothing is known of a sentence that may be no wish at all.
            Err(_) if !sure => Reply::Pass,
            Err(why) => Reply::Said(Err(why)),
        }
    }

    fn fulfil(&mut self, wish: Wish, now: i64, ways: &Ways) -> Result<Reply, String> {
        let zone = zone().ok_or(NO_ZONE)?;
        let last = self.last.clone().filter(|(.., at)| now - at <= AGAIN);
        let calendar = self.calendar.clone();
        // Only a wish to keep something makes the file.
        let makes = matches!(
            wish,
            Wish::Add(_)
                | Wish::Task {
                    task: Task::Add(_),
                    ..
                }
        );
        let agenda = if makes {
            Some(self.open().map_err(noted)?)
        } else {
            self.kept().map_err(noted)?
        };
        let says = |line: String| Ok(Reply::Said(Ok(sentence(&line))));
        let gone = |reminder: &Reminder| {
            let id = reminder.id;
            deliver(move || {
                HELD.with_borrow_mut(|held| {
                    held.due.retain(|d| d.reminder.id != id);
                    if let Some(telling) = &mut held.telling {
                        telling.due.retain(|d| d.reminder.id != id);
                    }
                });
            });
            format!("sildim: {}", named(reminder, now, &zone))
        };
        match (wish, agenda) {
            (Wish::Ask(question), _) => Ok(Reply::Ask(question)),
            (Wish::Refuse(why), _) => Err(why.to_owned()),
            (Wish::Leave, _) => Ok(Reply::Pass),
            (Wish::Add(said), Some(agenda)) => {
                agenda
                    .add(&said.text, said.moment, said.repeat, now)
                    .map_err(why)?;
                says(set(&said, &said.text, now, &zone, ways))
            }
            (Wish::Again { said, sure }, agenda) => {
                if let (Some((last, _)), Some(agenda), None) = (last, agenda, said.repeat) {
                    let mut texts = Vec::new();
                    for (id, text) in last {
                        if agenda.snooze(id, said.moment, now).map_err(why)? {
                            texts.push(text);
                        }
                    }
                    if !texts.is_empty() {
                        return says(set(&said, &texts.join(" ve "), now, &zone, ways));
                    }
                }
                Ok(if sure {
                    Reply::Ask(question(WHAT, Open::What(said)))
                } else {
                    Reply::Pass
                })
            }
            (Wish::List(span), agenda) => {
                let found = items(agenda, calendar.as_deref(), span, now, &zone)?;
                let left = match span {
                    Span::Today => left(agenda, &found.0, now, &zone),
                    _ => String::new(),
                };
                says(format!("{}. {left}", list(&found, span, now, &zone)))
            }
            (Wish::Cancel { words, sure }, agenda) => {
                let found = match agenda {
                    Some(agenda) => agenda.cancel(&words, now, &zone).map_err(why)?,
                    None => Cancelled::Nothing,
                };
                match found {
                    Cancelled::One(reminder) => says(gone(&reminder)),
                    Cancelled::Which(found) => {
                        let names = found.iter().map(|r| named(r, now, &zone)).collect();
                        Ok(Reply::Ask(question(
                            which(names, "sileyim"),
                            Open::Which(words, found),
                        )))
                    }
                    Cancelled::Nothing if sure => Err("Öyle bir hatırlatıcı bulamadım.".into()),
                    Cancelled::Nothing => Ok(Reply::Pass),
                }
            }
            (Wish::Remove(reminder), Some(agenda))
                if agenda.remove(reminder.id).map_err(why)? =>
            {
                says(gone(&reminder))
            }
            (Wish::Remove(_), _) => Err("O hatırlatıcı artık yok.".into()),
            (Wish::RemoveTodo(todo), Some(agenda))
                if agenda.remove_todo(todo.id).map_err(why)? =>
            {
                says(format!("listenden sildim: {}", todo.text))
            }
            (Wish::RemoveTodo(_), _) => Err("O iş listende artık yok.".into()),
            (Wish::Task { task, sure }, agenda) => match (task, agenda) {
                (Task::Add(items), _) if items.is_empty() => {
                    Ok(Reply::Ask(question("Listene ne ekleyeyim?", Open::Item)))
                }
                (Task::Add(items), Some(agenda)) => {
                    let (mut kept, mut left, mut failed) = (Vec::new(), Vec::new(), None);
                    for (i, item) in items.iter().enumerate() {
                        let added = (i < MAX_AT_ONCE).then(|| agenda.add_todo(item, now));
                        match added {
                            Some(Ok(_)) => kept.push(item.as_str()),
                            Some(Err(error)) => {
                                failed = failed.or(Some(error));
                                left.push(item.as_str());
                            }
                            None => left.push(item.as_str()),
                        }
                    }
                    match failed {
                        Some(error) if kept.is_empty() => Err(why(error)),
                        _ => says(nyx_agenda::added(&kept, &left)),
                    }
                }
                (Task::Tick(words), Some(agenda)) => {
                    match agenda.tick(&words, sure).map_err(why)? {
                        Cancelled::One(todo) => says(format!("listenden sildim: {}", todo.text)),
                        Cancelled::Which(found) => {
                            let names = found.iter().map(|t| t.text.clone()).collect();
                            Ok(Reply::Ask(question(
                                which(names, "listenden sileyim"),
                                Open::WhichTodo(words, found),
                            )))
                        }
                        Cancelled::Nothing if sure => Err("Listende öyle bir iş yok.".into()),
                        Cancelled::Nothing => Ok(Reply::Pass),
                    }
                }
                (Task::Tick(_), None) if !sure => Ok(Reply::Pass),
                (Task::List, Some(agenda)) => {
                    let todos = agenda.todos().map_err(why)?;
                    let texts: Vec<&str> = todos.iter().map(|t| t.text.as_str()).collect();
                    says(nyx_agenda::todos(&texts))
                }
                (_, None) => says(nyx_agenda::todos(&[])),
            },
            // It is opened for these, or that failed above.
            (Wish::Add(_), None) => Err("Kaydedemedim.".into()),
        }
    }

    /// The reminders whose moment has come.
    fn due(&mut self) -> Result<Vec<Due>, String> {
        let Some(agenda) = self.kept()? else {
            return Ok(Vec::new());
        };
        let zone = zone().ok_or(NO_ZONE)?;
        agenda.due(now(), &zone).map_err(|e| e.to_string())
    }

    /// Hands on what is due. A failure is told once, until a look works again.
    fn look(&mut self) {
        self.meet();
        match self.due() {
            Ok(due) => {
                self.failed = false;
                if !due.is_empty() {
                    deliver(move || hold(due));
                }
            }
            Err(why) => {
                if !std::mem::replace(&mut self.failed, true) {
                    noted(why);
                    let line = "Hatırlatıcılara bakamıyorum, zamanı gelen olursa söyleyemem.";
                    deliver(move || voice::timed_result(NyxState::Error, line.to_owned()));
                }
            }
        }
    }

    /// Hands on the meetings of the next hour that can be joined.
    fn meet(&mut self) {
        let now = now();
        let Some(path) = &self.calendar else {
            if self.meetings.take().is_some() {
                deliver(|| MEETINGS.with_borrow_mut(|(all, _)| all.clear()));
            }
            return;
        };
        let stamp = std::fs::metadata(path)
            .and_then(|file| Ok((file.modified()?, file.len())))
            .ok();
        // A clock set back makes the hour too long, so it is bounded on both sides.
        let fresh = |(read, until): &(Option<Stamp>, i64)| {
            *read == stamp && (0..=MEETINGS_FOR).contains(&(until - now))
        };
        if self.meetings.as_ref().is_some_and(fresh) {
            return;
        }
        let found = zone().and_then(|zone| Calendar::read(path, &zone).ok());
        // The settings page and the lists tell of a file that cannot be read.
        let next = if found.is_some() {
            MEETINGS_FOR
        } else {
            MEETINGS_RETRY
        };
        self.meetings = Some((stamp, now + next));
        let events = found.map(|c| c.between(now - JOIN_AFTER, now + next + JOIN_BEFORE));
        let all: Vec<Meeting> = events
            .unwrap_or_default()
            .into_iter()
            .filter(|event| !event.all_day)
            .filter_map(|event| {
                let name = event.summary;
                Some(Meeting {
                    name: if name.is_empty() {
                        "Toplantı".into()
                    } else {
                        name
                    },
                    link: event.link?,
                    start: event.start,
                    end: event.end,
                })
            })
            .collect();
        deliver(move || MEETINGS.with_borrow_mut(|(kept, _)| *kept = all));
    }

    /// How long until the next look.
    fn wait(&self) -> Duration {
        let next = self.agenda.as_ref().and_then(|a| a.next().ok().flatten());
        let left = next.map_or(LOOK.as_secs() as i64, |next| next.saturating_sub(now()));
        // One that cannot be given must not turn this into a busy loop.
        Duration::from_secs(left.clamp(1, LOOK.as_secs() as i64) as u64)
    }

    /// What is left of today for the briefing; empty when that is nothing.
    fn today(&mut self) -> String {
        let calendar = self.calendar.clone();
        let (Ok(agenda), Some(zone)) = (self.kept(), zone()) else {
            return UNREAD.to_owned();
        };
        let (span, now) = (Span::Today, now());
        match items(agenda, calendar.as_deref(), span, now, &zone) {
            Ok((items, true)) if items.is_empty() => left(agenda, &items, now, &zone),
            Ok(found) => {
                let line = sentence(&list(&found, span, now, &zone));
                let left = left(agenda, &found.0, now, &zone);
                format!("{line} {left}").trim_end().to_owned()
            }
            Err(why) => why,
        }
    }
}

/// Shows the cause of a failure on the settings page; the reply to say.
fn noted(why: String) -> String {
    deliver(move || voice::noted(format!("Hatırlatıcılar: {why}")));
    "Hatırlatıcı dosyasını açamadım.".to_owned()
}

fn why(error: Error) -> String {
    match error {
        Error::Empty => "Neyi olduğunu anlayamadım.".into(),
        Error::TooLong => "Bu çok uzun, kısaltıp söyle.".into(),
        Error::Moment => "O zaman geçti ya da çok uzak, hatırlatıcı kurmadım.".into(),
        Error::Rule => refusal(Miss::Unsupported).into(),
        Error::Full => "Yer kalmadı, önce birkaçını sil.".into(),
        Error::Db(_) | Error::Aside(_) => {
            noted(error.to_string());
            "Kaydedemedim.".into()
        }
    }
}

/// "tamam, yarın saat 10:00'da hatırlatacağım: toplantıyı", and what is in the way of telling it.
fn set(said: &Said, text: &str, now: i64, zone: &Zone, ways: &Ways) -> String {
    let when = moment(said, now, zone);
    let (hour, ..) = zone.wall(said.moment).clock();
    let warning = ways.warning(hour as u32);
    format!("tamam, {when} hatırlatacağım: {text}{warning}")
}

/// "yarın saat 10:00'da toplantıyı"
fn named(reminder: &Reminder, now: i64, zone: &Zone) -> String {
    let when = match &reminder.repeat {
        Some(repeat) => nyx_agenda::every(repeat),
        None => nyx_agenda::when(reminder.moment, now, zone),
    };
    format!("{when} {}", reminder.text)
}

fn which(names: Vec<String>, verb: &str) -> String {
    let line = match names.as_slice() {
        [one] => format!("{one}. Bunu mu {verb}?"),
        names => format!("hangisini {verb}: {}?", names.join("; ")),
    };
    // Only its first letter is wanted of it.
    sentence(&line).trim_end_matches('.').to_owned()
}

/// The first moment of the day `days` after the one of `now`.
fn midnight(days: i64, now: i64, zone: &Zone) -> i64 {
    let start = |at: i64| {
        let (year, month, day) = zone.wall(at).date();
        Wall::new(year, month, day, 0, 0, 0).map_or(at, |wall| zone.utc(wall))
    };
    // From noon, so a day of 23 or 25 hours is counted right.
    start(start(now) + DAY / 2 + days * DAY)
}

/// The times and texts of `span`, soonest first, and whether the calendar could be read.
type Items = (Vec<(Option<i64>, String)>, bool);

fn items(
    agenda: Option<&Agenda>,
    calendar: Option<&Path>,
    span: Span,
    now: i64,
    zone: &Zone,
) -> Result<Items, String> {
    let day = |days| midnight(days, now, zone);
    let (from, to) = match span {
        Span::Today => (now, day(1)),
        Span::Tomorrow => (day(1), day(2)),
        Span::Week => (now, day(7 - zone.wall(now).weekday())),
        Span::All => (now, day(366)),
    };
    let mut found: Vec<(i64, Option<i64>, String)> = match agenda {
        Some(agenda) => agenda
            .upcoming(from, to, MAX_LISTED, zone)
            .map_err(|e| {
                noted(e.to_string());
                UNREAD.to_owned()
            })?
            .into_iter()
            .map(|r| (r.moment, Some(r.moment), r.text))
            .collect(),
        None => Vec::new(),
    };
    // shortcut: the file is read again for each question; keep it with its time stamp if a big
    // calendar makes the answer slow.
    let calendar = calendar.map(|path| Calendar::read(path, zone));
    let read = !matches!(calendar, Some(Err(_)));
    if let Some(Ok(calendar)) = calendar {
        found.extend(calendar.between(from, to).into_iter().map(|event| {
            let at = (!event.all_day).then_some(event.start);
            (event.start, at, event.summary)
        }));
    }
    found.sort_by_key(|(start, ..)| *start);
    let items = found.into_iter().map(|(_, at, text)| (at, text)).collect();
    Ok((items, read))
}

/// What was put on the to-do list before today and not ticked off, as a sentence of its own; not
/// what is `found` for today already. Empty when there is none.
fn left(agenda: Option<&Agenda>, found: &[(Option<i64>, String)], now: i64, zone: &Zone) -> String {
    let today = midnight(0, now, zone);
    let todos = agenda.map_or(Ok(Vec::new()), Agenda::todos);
    let todos = todos.unwrap_or_else(|e| {
        noted(e.to_string());
        Vec::new()
    });
    let named: Vec<String> = found.iter().map(|(_, text)| same_text(text)).collect();
    let texts: Vec<&str> = todos
        .iter()
        .filter(|todo| todo.created < today && !named.contains(&same_text(&todo.text)))
        .map(|todo| todo.text.as_str())
        .collect();
    if texts.is_empty() {
        String::new()
    } else {
        sentence(&nyx_agenda::left_over(&texts))
    }
}

fn list((found, read): &Items, span: Span, now: i64, zone: &Zone) -> String {
    let items: Vec<Item<'_>> = found
        .iter()
        .map(|(at, text)| Item { at: *at, text })
        .collect();
    let span = match span {
        Span::Today => "bugün",
        Span::Tomorrow => "yarın",
        Span::Week => "bu hafta",
        Span::All => "önümüzdeki günlerde",
    };
    let line = nyx_agenda::list(span, &items, now, zone);
    if *read {
        line
    } else {
        format!("{line}. Takvim dosyasını okuyamadım")
    }
}

/// Hands `done`, on the main thread, what is left of today, for the welcome.
pub fn with_today(done: impl FnOnce(String) + Send + 'static) {
    queue(Box::new(move |store| {
        let line = store.today();
        deliver(move || done(line));
    }));
}

/// The same at once, waiting for it, so never on the main thread.
pub fn for_briefing() -> String {
    let (tx, rx) = mpsc::sync_channel(1);
    queue(Box::new(move |store| {
        // Nobody listens any more after the wait ran out.
        let _ = tx.send(store.today());
    }));
    rx.recv_timeout(BRIEFING_WAIT)
        .unwrap_or_else(|_| UNREAD.to_owned())
}

/// Reminders whose moment has come and that nobody was told of yet.
struct Held {
    due: Vec<Due>,
    /// The user's last input as of the last look, to see whether somebody is there.
    input: Option<u32>,
    /// Since when Nyx is busy with something else.
    busy: Option<Instant>,
    /// Nothing more is told before this: the last written ones are still to be read, or the last
    /// try failed.
    wait: Option<Instant>,
    /// What she tells right now, until it was heard, and since when.
    telling: Option<Telling>,
    /// The settings page says that nothing can tell them.
    warned: bool,
}

struct Telling {
    due: Vec<Due>,
    /// The spoken line that tells them.
    line: Option<u64>,
    since: Instant,
}

thread_local! {
    static HELD: RefCell<Held> = const {
        RefCell::new(Held {
            due: Vec::new(),
            input: None,
            busy: None,
            wait: None,
            telling: None,
            warned: false,
        })
    };
    static NEXT: Timer = Timer::default();
    /// The meetings of the next hour or so, and those the user joined.
    static MEETINGS: RefCell<(Vec<Meeting>, Vec<Meeting>)> = const { RefCell::new((Vec::new(), Vec::new())) };
    /// The one "Katıl" on the island stands for, so that a click never opens another.
    static OFFERED: Cell<Option<Meeting>> = const { Cell::new(None) };
    /// There are reminders or a calendar.
    static USED: Cell<bool> = const { Cell::new(false) };
    /// The calendar file as chosen, and what came of reading it.
    static CALENDAR: RefCell<(String, String)> = const { RefCell::new((String::new(), String::new())) };
}

/// Whether the briefing has reminders or a calendar to ask for. Main thread only.
pub fn used() -> bool {
    USED.get()
}

/// Takes what is due, until it can be told.
fn hold(due: Vec<Due>) {
    let old = HELD.with_borrow_mut(|held| {
        let again = |d: &Due| due.iter().any(|new| new.reminder.id == d.reminder.id);
        // A daily one that came again while it waited is told once.
        let old: Vec<i64> = held
            .due
            .extract_if(.., |d| again(d))
            .map(|d| d.alert)
            .collect();
        // The input of the last look counts only while looks follow one another.
        if held.due.is_empty() && held.telling.is_none() {
            held.input = None;
        }
        held.due.extend(due);
        old
    });
    if !old.is_empty() {
        queue(Box::new(move |store| {
            if let Some(agenda) = &store.agenda {
                for alert in old {
                    let _ = agenda.told(alert);
                }
            }
        }));
    }
    tell();
}

/// What decides whether a due reminder can be told now.
#[derive(Clone, Copy)]
struct Scene {
    locked: bool,
    busy: bool,
    hushed: bool,
    /// Nyx speaks her replies.
    speaks: bool,
    /// The island is there and nothing full-screen covers it.
    seen: bool,
    /// The user touched the computer since the last look.
    there: bool,
    /// A screen task clicks and types, so nobody can tell whether the user does.
    acts: bool,
    /// One of them was missed, so a moment more does no harm.
    missed: bool,
}

impl Scene {
    /// What is shown is read as well.
    fn read(self) -> bool {
        self.seen && self.there
    }
}

/// Whether to tell it aloud (`true`) or only in writing (`false`), or, with `None`, not yet. A game
/// or a full-screen window does not hold back what the user asked to hear at a certain time.
fn manner(scene: Scene) -> Option<bool> {
    let heard = scene.speaks && !scene.hushed && (scene.there || !scene.missed);
    // Shown at once all the same when it can only be read, and again until somebody is there; not
    // in the quiet hours, where the task's next line would cover what is only written.
    let shown = scene.acts && scene.seen && !scene.speaks && !scene.hushed;
    (!scene.locked && !scene.busy && (heard || shown || scene.read())).then_some(!scene.hushed)
}

/// Whether what she tells was heard, once its own line `sounded` or was `cut`, by the user or by
/// another line: `None` until that is known.
fn heard(sounded: bool, cut: bool, speaking: bool, since: Duration) -> Option<bool> {
    if sounded || cut {
        return Some(sounded);
    }
    (since >= if speaking { HEAR_MAX } else { BEGIN }).then_some(false)
}

/// Tells what is held once its moment has come, and looks again until nothing is.
fn tell() {
    if HELD.with_borrow(|held| held.due.is_empty() || held.telling.is_some()) {
        return;
    }
    let now = now();
    let input = system::last_input();
    let acts = screen::acts();
    let hushed = watch::alerts().hushed(clock::now().hour);
    // What is only written in the quiet hours leaves the pill to a screen task.
    let occupied = if hushed {
        voice::occupied()
    } else {
        voice::busy()
    };
    let (there, busy, missed) = HELD.with_borrow_mut(|held| {
        let there = !acts && held.input.is_some() && input != held.input;
        // Nor is the task's last click the user's once it is over.
        held.input = input.filter(|_| !acts);
        held.busy = occupied.then(|| held.busy.unwrap_or_else(Instant::now));
        let waits = held.wait.is_some_and(|until| Instant::now() < until);
        let busy = waits
            || voice::approving()
            // However long it takes, or the reminder would be written down.
            || voice::dictating()
            || voice::song::searching()
            || held.busy.is_some_and(|at| at.elapsed() < BUSY_MAX);
        // The computer may have slept, or she was busy, since the store gave them.
        for one in &mut held.due {
            one.missed |= now - one.reminder.moment > LATE;
        }
        (there, busy, held.due.iter().any(|d| d.missed))
    });
    let (speaks, shows) = ways();
    let scene = Scene {
        locked: system::locked() == Some(true),
        busy,
        hushed,
        speaks,
        seen: shows && !island::covered_now() && !island::asking(),
        there,
        acts,
        missed,
    };
    if !speaks && !shows && !HELD.with_borrow_mut(|held| std::mem::replace(&mut held.warned, true))
    {
        voice::noted(
            "Zamanı gelen bir hatırlatıcı var, ama ada da sesli yanıt da kapalı.".to_owned(),
        );
    }
    if let (Some(aloud), Some(zone)) = (manner(scene), zone()) {
        give(aloud, scene.read(), now, &zone);
    }
    if HELD.with_borrow(|held| held.telling.is_none() && !held.due.is_empty()) {
        NEXT.with(|next| next.start(TimerMode::SingleShot, TICK, tell));
    }
}

/// Tells the first of what is held, together. The user knows of them once they were `read` on the
/// island or, if not, her voice is heard.
fn give(aloud: bool, read: bool, now: i64, zone: &Zone) {
    let due: Vec<Due> = HELD.with_borrow_mut(|held| {
        let some = held.due.len().min(MAX_ITEMS);
        held.due.drain(..some).collect()
    });
    let alerts: Vec<i64> = due.iter().map(|d| d.alert).collect();
    queue(Box::new(move |store| {
        if let Some(agenda) = &store.agenda {
            for alert in alerts {
                // Unnoted, it only comes again more often than it would.
                let _ = agenda.telling(alert);
            }
        }
    }));
    let line = sentence(&nyx_agenda::alert(&due, now, zone));
    let (line, wait) = if aloud {
        voice::why::aside(|| voice::show(NyxState::Happy, &line, true));
        (speech::line(), None)
    } else {
        (None, Some(Instant::now() + watch::show_silently(&line)))
    };
    HELD.with_borrow_mut(|held| {
        held.wait = wait;
        held.telling = Some(Telling {
            due,
            line,
            since: Instant::now(),
        });
    });
    if read {
        settle(true);
    } else {
        NEXT.with(|next| next.start(TimerMode::SingleShot, HEAR, hear));
    }
}

/// Looks whether what she tells is heard by now.
fn hear() {
    let telling = HELD.with_borrow(|held| held.telling.as_ref().map(|t| (t.line, t.since)));
    let Some((line, since)) = telling else {
        return;
    };
    let sounded = line.is_some_and(speech::heard);
    let cut = speech::line() != line;
    match heard(sounded, cut, speech::speaking(), since.elapsed()) {
        Some(heard) => {
            settle(heard);
            tell();
        }
        None => NEXT.with(|next| next.start(TimerMode::SingleShot, HEAR, hear)),
    }
}

/// Ends the telling under way: noted when the user `knows` now, else held for another try.
fn settle(knows: bool) {
    let Some(Telling { due, .. }) = HELD.with_borrow_mut(|held| held.telling.take()) else {
        return;
    };
    if knows {
        HELD.with_borrow_mut(|held| held.warned = false);
        return told(due);
    }
    let alerts: Vec<i64> = due.iter().map(|d| d.alert).collect();
    queue(Box::new(move |store| {
        if let Some(agenda) = &store.agenda {
            for alert in alerts {
                // Unnoted, it may be given up after another end of the app in the middle of it.
                let _ = agenda.untold(alert);
            }
        }
    }));
    HELD.with_borrow_mut(|held| {
        held.due.splice(0..0, due);
        held.wait = Some(Instant::now() + RETRY);
    });
}

/// Notes that the user knows of `due`.
fn told(due: Vec<Due>) {
    let now = now();
    queue(Box::new(move |store| {
        if let Some(agenda) = &store.agenda {
            for one in &due {
                // One that cannot be noted comes once more at the next start.
                let _ = agenda.told(one.alert);
            }
        }
        let last = due.into_iter().map(|d| (d.reminder.id, d.reminder.text));
        store.last = Some((last.collect(), now));
    }));
}

/// The calendar file in the settings, and what came of reading it.
pub fn calendar() -> (String, String) {
    CALENDAR.with_borrow(Clone::clone)
}

/// Keeps the calendar file for the next start and reads it once to say what came of it; an empty
/// one is none.
pub fn set_calendar(text: &str) {
    // Explorer's "Copy as path" puts quotes around it.
    let text = text.trim().trim_matches('"').trim();
    let kept = calendar_file(text).and_then(|file| {
        island::write(|prefs| prefs.calendar = text.to_owned())
            .map_err(|e| format!("Takvim kaydedilemedi ({e}), değişiklik yapılmadı."))?;
        Ok(file)
    });
    match kept {
        Ok(file) => use_calendar(text, Ok(file)),
        Err(why) => CALENDAR.with_borrow_mut(|c| c.1 = why),
    }
    crate::shell::voice_changed();
}

/// The file `text` names; only one on a disk of this computer. One on the network could keep the
/// worker, and so the reminders, waiting.
fn calendar_file(text: &str) -> Result<Option<PathBuf>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(text);
    let on_disk = matches!(
        path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(drive) if system::fixed(drive))
    );
    let ics = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ics"));
    if on_disk && path.is_absolute() && ics {
        Ok(Some(path))
    } else {
        Err("Bilgisayarın kendi diskindeki bir .ics dosyasının tam yolunu yaz.".into())
    }
}

/// Reads `file` from here on; for a refused one, the lists and the settings say what is wrong.
fn use_calendar(text: &str, file: Result<Option<PathBuf>, String>) {
    CALENDAR.set((text.to_owned(), String::new()));
    // No path at all fails as an unreadable file does, without a look at the refused one.
    let (file, refused) = match file {
        Ok(file) => (file, None),
        Err(why) => (Some(PathBuf::new()), Some(why)),
    };
    if file.is_some() {
        USED.set(true);
    }
    let text = text.to_owned();
    queue(Box::new(move |store| {
        store.calendar = file;
        store.meetings = store.meetings.take().map(|_| (None, 0));
        let note = match (&store.calendar, zone()) {
            _ if let Some(why) = refused => why,
            (Some(path), Some(zone)) => match Calendar::read(path, &zone) {
                Ok(calendar) if calendar.skipped > 0 => {
                    format!("Takvim okundu; {} etkinlik anlaşılamadı.", calendar.skipped)
                }
                Ok(_) => "Takvim okundu.".to_owned(),
                Err(e) => format!("Takvim okunamadı: {}.", unread(e.kind())),
            },
            _ => String::new(),
        };
        deliver(move || {
            CALENDAR.with_borrow_mut(|c| {
                // Another file may have been chosen since.
                if c.0 == text {
                    c.1 = note;
                }
            });
            crate::shell::voice_changed();
        });
    }));
}

fn unread(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::NotFound => "dosya yerinde yok",
        ErrorKind::PermissionDenied => "dosyaya erişim izni yok",
        ErrorKind::InvalidData => "bütün bir takvim dosyası değil ya da çok büyük",
        _ => "dosya açılamadı",
    }
}

/// Starts looking for what is due, with the calendar kept at `prefs`.
pub fn start(prefs: &Path) {
    let text = HubPrefs::load(prefs).calendar;
    use_calendar(&text, calendar_file(&text));
}

fn now() -> i64 {
    #[cfg(test)]
    if let Some(now) = tests::CLOCK.get() {
        return now;
    }
    crate::commands_log::now() as i64
}

#[cfg(not(test))]
fn zone() -> Option<Zone> {
    Zone::local()
}

#[cfg(test)]
fn zone() -> Option<Zone> {
    Zone::named("Turkey Standard Time")
}

type Job = Box<dyn FnOnce(&mut Store) + Send>;

#[cfg(not(test))]
static WORKER: std::sync::OnceLock<Option<mpsc::Sender<Job>>> = std::sync::OnceLock::new();

#[cfg(not(test))]
fn file() -> Result<PathBuf, String> {
    let base = nyx_voice::local_app_data().map_err(|e| e.to_string())?;
    Ok(base.join(r"GearTech\Nyx\agenda.db"))
}

/// The thread that owns the reminders; `None` when it could not start.
#[cfg(not(test))]
fn worker() -> Option<mpsc::Sender<Job>> {
    let (jobs, inbox) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("nyx-agenda".into())
        .spawn(move || {
            let mut store = Store::new(file());
            loop {
                match inbox.recv_timeout(store.wait()) {
                    Ok(job) => job(&mut store),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                store.look();
            }
        })
        .ok()?;
    Some(jobs)
}

#[cfg(not(test))]
fn queue(job: Job) {
    let worker = WORKER.get_or_init(worker);
    // Never here instead: the disk is slow, and nothing would look for what is due.
    if !worker.as_ref().is_some_and(|jobs| jobs.send(job).is_ok()) {
        let line =
            "Hatırlatıcılar çalışmıyor, zamanı gelen olursa söyleyemem. Nyx'i yeniden başlat.";
        deliver(move || voice::timed_result(NyxState::Error, line.to_owned()));
    }
}

/// Lets the queued jobs finish at the end, so a reminder set just before a quit is kept.
#[cfg(not(test))]
pub fn stop() {
    NEXT.with(Timer::stop);
    // One cut off by a quit was not told.
    settle(false);
    if let Some(Some(jobs)) = WORKER.get() {
        let (tx, rx) = mpsc::sync_channel(1);
        let last: Job = Box::new(move |_| {
            let _ = tx.send(());
        });
        if jobs.send(last).is_ok() {
            let _ = rx.recv_timeout(QUIT_WAIT);
        }
    }
}

#[cfg(test)]
pub fn stop() {}

/// Runs `f` on the main thread.
#[cfg(not(test))]
fn deliver(f: impl FnOnce() + Send + 'static) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(f);
}

#[cfg(test)]
fn deliver(f: impl FnOnce() + Send + 'static) {
    f();
}

#[cfg(test)]
use tests::queue;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A folder of its own for a test's thread, gone with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let name = format!(
                "nyx-agenda-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            );
            let dir = std::env::temp_dir().join(name.replace(['(', ')'], "-"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// She speaks and the island is there, unless a test says otherwise.
    pub(super) fn ways() -> (bool, bool) {
        WAYS.get()
    }

    thread_local! {
        /// The links that would have been opened.
        static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static WAYS: Cell<(bool, bool)> = const { Cell::new((true, true)) };
        pub(super) static CLOCK: Cell<Option<i64>> = const { Cell::new(None) };
        /// The store goes before its folder.
        static STORE: RefCell<Option<(Store, Folder)>> = const { RefCell::new(None) };
    }

    /// Tests run each job at once on their own thread, in a temporary folder.
    pub(super) fn queue(job: Job) {
        let (mut store, folder) = STORE.take().unwrap_or_else(|| {
            let folder = Folder::new();
            (Store::new(Ok(folder.0.join("agenda.db"))), folder)
        });
        job(&mut store);
        STORE.set(Some((store, folder)));
    }

    /// Tuesday, 22 December 2026, at `hour`, `days` later.
    pub(crate) fn at(days: i64, hour: i64, minute: i64) -> i64 {
        let noon = Wall::new(2026, 12, 22, 0, 0, 0).unwrap();
        zone().unwrap().utc(noon) + days * DAY + hour * 3600 + minute * 60
    }

    pub(crate) fn set_clock(now: i64) {
        CLOCK.set(Some(now));
    }

    /// The worker's look at what is due.
    pub(crate) fn look() {
        queue(Box::new(|store| store.look()));
    }

    /// Drops the store, as the end of the app does; the file stays.
    fn restart() {
        STORE.with_borrow_mut(|store| {
            if let Some((store, _)) = store {
                *store = Store::new(store.path.clone());
            }
        });
        HELD.with_borrow_mut(|held| {
            held.due.clear();
            held.telling = None;
            held.wait = None;
            held.input = None;
        });
    }

    fn folder() -> PathBuf {
        queue(Box::new(|_| {}));
        STORE.with_borrow(|store| store.as_ref().unwrap().1.0.clone())
    }

    fn done(wish: Wish) -> Reply {
        let (tx, rx) = mpsc::sync_channel(1);
        run(wish, move |reply| tx.send(reply).unwrap());
        rx.try_recv().unwrap()
    }

    fn say(text: &str) -> Reply {
        done(parse(text).unwrap_or_else(|| panic!("{text}")))
    }

    fn said(text: &str) -> String {
        match say(text) {
            Reply::Said(Ok(line)) => line,
            other => panic!("{text}: {other:?}"),
        }
    }

    fn asked(reply: Reply) -> Question {
        match reply {
            Reply::Ask(question) => question,
            other => panic!("{other:?}"),
        }
    }

    fn back(question: &Question, text: &str, agreed: Option<bool>) -> Reply {
        done(answer(question, text, agreed).unwrap_or_else(|| panic!("{text}")))
    }

    fn held() -> usize {
        HELD.with_borrow(|held| held.due.len())
    }

    #[test]
    fn a_reminder_is_set_listed_and_cancelled() {
        set_clock(at(0, 9, 0));
        assert_eq!(
            said("Hatırlatıcılarım neler?"),
            "Önümüzdeki günlerde bir işin yok."
        );
        assert!(!folder().join("agenda.db").exists(), "asking makes no file");
        assert_eq!(
            said("Yarın sabah 10'da toplantıyı hatırlat."),
            "Tamam, yarın saat 10:00'da hatırlatacağım: toplantıyı."
        );
        assert_eq!(
            said("her sabah 8'de ilacımı hatırlat"),
            "Tamam, her gün saat 08:00'de hatırlatacağım: ilacımı."
        );
        // Quiet from 23 to 8 unless the user chose otherwise.
        assert_eq!(
            said("yarın sabah 7'de uyandır"),
            "Tamam, yarın saat 07:00'de hatırlatacağım: uyanma vakti. O saat sessiz saatlerde, \
             yalnızca yazarım."
        );
        assert_eq!(said("bugün ne var"), "Bugün bir işin yok.");
        assert_eq!(
            said("Yarın ne var?"),
            "Yarın 3 işin var: 07:00'de uyanma vakti, 08:00'de ilacımı ve 10:00'da toplantıyı."
        );
        assert_eq!(
            said("toplantı hatırlatıcısını iptal et"),
            "Sildim: yarın saat 10:00'da toplantıyı."
        );
        assert!(matches!(
            say("toplantı hatırlatıcısını iptal et"),
            Reply::Said(Err(_))
        ));
        // One day of it is not all of it.
        let open = asked(say("yarınki ilacı iptal et"));
        assert_eq!(open.text, "Her gün saat 08:00'de ilacımı. Bunu mu sileyim?");
        assert_eq!(
            back(&open, "evet", Some(true)),
            Reply::Said(Ok("Sildim: her gün saat 08:00'de ilacımı.".into()))
        );
        assert_eq!(say("aboneliği iptal et"), Reply::Pass);
    }

    pub(super) fn open_link(link: String) {
        OPENED.with_borrow_mut(|opened| opened.push(link));
    }

    /// Has the worker read a calendar with these events on 22 December 2026, and look.
    fn read_events(events: &[(&str, &str, &str, &str)]) {
        let path = folder().join("takvim.ics");
        let mut text = "BEGIN:VCALENDAR\r\n".to_owned();
        for (name, start, end, place) in events {
            text += &format!(
                "BEGIN:VEVENT\r\nSUMMARY:{name}\r\nDTSTART:20261222T{start}00\r\n\
                 DTEND:20261222T{end}00\r\nLOCATION:{place}\r\nEND:VEVENT\r\n"
            );
        }
        std::fs::write(&path, text + "END:VCALENDAR\r\n").unwrap();
        queue(Box::new(move |store| {
            store.calendar = Some(path);
            store.look();
        }));
    }

    #[test]
    fn a_meeting_is_offered_when_near_and_opened_only_by_a_click() {
        let zoom = "https://zoom.us/j/1";
        set_clock(at(0, 9, 50));
        read_events(&[
            ("Ekip", "1000", "1100", zoom),
            (
                "Kısa",
                "1006",
                "1008",
                "https://meet.google.com/abc-defg-hij",
            ),
            ("Sahte", "1000", "1100", "https://zoom.us.example.com/j/1"),
            ("Oda", "1000", "1100", "Oda 3"),
        ]);
        let offer = |minute: i64| {
            set_clock(at(0, 9, 0) + minute * 60);
            look();
            meeting().map(|(name, left)| (name, left.map(|left| left.as_secs() / 60)))
        };
        let ekip = |left| Some(("Ekip".to_owned(), left));
        assert_eq!(offer(54), None);
        assert_eq!(offer(55), ekip(Some(5)));
        assert_eq!(offer(60), ekip(None));
        // The closest one, and a short one only to its end.
        assert_eq!(offer(65), Some(("Kısa".to_owned(), Some(1))));
        assert_eq!(offer(68), ekip(None));
        assert_eq!(offer(70), None);
        assert!(OPENED.take().is_empty(), "nothing opens by itself");
        attend();
        assert!(OPENED.take().is_empty(), "no offer, no link");
        // Once joined it is not offered again, also after the file was read anew.
        assert_eq!(offer(58), ekip(Some(2)));
        attend();
        assert_eq!(OPENED.take(), [zoom]);
        read_events(&[
            ("Ekip", "1000", "1100", zoom),
            ("Yeni", "1005", "1100", zoom),
        ]);
        assert_eq!(offer(59), None);
        assert_eq!(offer(60), Some(("Yeni".to_owned(), Some(5))));
        // No calendar any more.
        queue(Box::new(|store| store.calendar = None));
        assert_eq!(offer(60), None);
        MEETINGS.take();
    }

    #[test]
    fn what_was_not_done_goes_on_to_the_next_day_once() {
        set_clock(at(-1, 9, 0));
        said("listeme süt ekle");
        said("listeme fatura öde ekle");
        assert_eq!(said("bugün ne var"), "Bugün bir işin yok.");
        set_clock(at(0, 9, 0));
        said("listeme Süt ekle");
        said("listeme ekmek ekle");
        let left = "Önceki günlerden 2 iş kaldı: süt ve fatura öde.";
        assert_eq!(said("bugün ne var"), format!("Bugün bir işin yok. {left}"));
        assert_eq!(for_briefing(), left);
        assert_eq!(said("yarın ne var"), "Yarın bir işin yok.");
        // One that is in today's calendar as well is not said twice.
        read_events(&[("Fatura Öde", "1000", "1100", "")]);
        assert_eq!(
            said("bugün ne var"),
            "Bugün 1 işin var: 10:00'da Fatura Öde. Önceki günlerden 1 iş kaldı: süt."
        );
        said("listemden süt sil");
        set_clock(at(3, 9, 0));
        assert_eq!(
            for_briefing(),
            "Önceki günlerden 2 iş kaldı: fatura öde ve ekmek."
        );
    }

    #[test]
    fn a_missing_or_guessed_time_is_asked_for() {
        set_clock(at(0, 15, 0));
        let open = asked(say("toplantıyı hatırlat"));
        assert_eq!(open.text, WHEN);
        assert_eq!(answer(&open, "bilmiyorum", None), None);
        assert_eq!(
            back(&open, "Yarın akşam 8'de.", None),
            Reply::Said(Ok(
                "Tamam, yarın saat 20:00'de hatırlatacağım: toplantıyı.".into()
            ))
        );
        let open = asked(say("yarın 7'de dişçiyi hatırlat"));
        assert_eq!(open.text, "Yarın saat 07:00'de mi hatırlatayım?");
        for (text, agreed, set) in [
            ("evet", Some(true), "yarın saat 07:00'de"),
            ("akşam", None, "yarın saat 19:00'da"),
            ("Hayır, akşam.", None, "yarın saat 19:00'da"),
            ("akşam 8'de", None, "yarın saat 20:00'de"),
            ("19:30", None, "yarın saat 19:30'da"),
            ("cumartesi 14:00", None, "cumartesi günü saat 14:00'te"),
        ] {
            let Reply::Said(Ok(line)) = back(&open, text, agreed) else {
                panic!("{text}");
            };
            assert!(
                line.starts_with(&format!("Tamam, {set} hatırlat")),
                "{text}: {line}"
            );
        }
        let again = asked(back(&open, "hayır", Some(false)));
        assert!(matches!(again.open, Open::Guess(_)));
        assert_eq!(answer(&open, "mavi", None), None);
        let again = asked(back(&open, "akşam 7 değil", None));
        assert_eq!(again.text, WHAT_TIME);
        // Only a time: of what is asked next.
        let open = asked(say("yarın 14:00'te hatırlat"));
        assert_eq!(open.text, WHAT);
        assert_eq!(
            back(&open, "süt almayı", None),
            Reply::Said(Ok(
                "Tamam, yarın saat 14:00'te hatırlatacağım: süt almayı.".into()
            ))
        );
        assert_eq!(answer(&open, "hayır", Some(false)), Some(Wish::Leave));
        for text in [
            "dün 5'te aramayı hatırlat",
            "iki saatte bir su içmeyi hatırlat",
        ] {
            assert!(matches!(say(text), Reply::Said(Err(_))), "{text}");
        }
    }

    #[test]
    fn which_one_is_asked_and_nothing_else_is_deleted() {
        set_clock(at(0, 9, 0));
        said("yarın 14:00'te toplantıyı hatırlat");
        said("cuma günü 15:00'te toplantıyı hatırlat");
        let open = asked(say("toplantı hatırlatıcısını iptal et"));
        assert_eq!(
            open.text,
            "Hangisini sileyim: yarın saat 14:00'te toplantıyı; cuma günü saat 15:00'te toplantıyı?"
        );
        assert_eq!(answer(&open, "hayır", Some(false)), Some(Wish::Leave));
        assert_eq!(answer(&open, "hiçbiri", None), Some(Wish::Leave));
        for text in ["ikincisi değil", "İlki değil.", "yarınki değil"] {
            assert_eq!(answer(&open, text, None), None, "{text}");
        }
        assert_eq!(
            back(&open, "Yarınki olan.", None),
            Reply::Said(Ok("Sildim: yarın saat 14:00'te toplantıyı.".into()))
        );
        assert_eq!(
            back(&open, "ikincisi", None),
            Reply::Said(Ok("Sildim: cuma günü saat 15:00'te toplantıyı.".into()))
        );
        assert!(matches!(back(&open, "ikincisi", None), Reply::Said(Err(_))));
        assert!(matches!(
            say("bütün hatırlatıcıları sil"),
            Reply::Said(Err(_))
        ));
    }

    #[test]
    fn the_to_do_list_by_voice() {
        set_clock(at(0, 9, 0));
        assert_eq!(said("listemde ne var"), "Yapılacaklar listen boş.");
        assert_eq!(say("süt almayı yaptım"), Reply::Pass);
        assert_eq!(said("listeme süt ekle"), "Listene ekledim: süt.");
        assert_eq!(
            said("alışveriş listeme süt, ekmek ve yumurta ekle"),
            "Listene ekledim: süt, ekmek ve yumurta."
        );
        assert_eq!(
            said("listemde ne var"),
            "Yapılacaklar listende 3 iş var: süt, ekmek ve yumurta."
        );
        said("ekmeği listemden sil");
        said("yumurtayı listemden sil");
        let open = asked(say("listeme ekle"));
        assert_eq!(
            back(&open, "faturayı öde", None),
            Reply::Said(Ok("Listene ekledim: faturayı öde.".into()))
        );
        assert_eq!(
            said("yapılacaklarım neler"),
            "Yapılacaklar listende 2 iş var: süt ve faturayı öde."
        );
        assert_eq!(
            said("faturayı listemden sil"),
            "Listenden sildim: faturayı öde."
        );
        assert_eq!(say("ödevimi yaptım"), Reply::Pass);
        // A part of a to-do only asks, and "değil" is no yes.
        said("listeme iyi bir kitap ekle");
        let open = asked(say("iyi yaptım"));
        assert_eq!(open.text, "İyi bir kitap. Bunu mu listenden sileyim?");
        assert_eq!(answer(&open, "ilki değil", None), None);
        assert!(matches!(say("ekmeği listemden sil"), Reply::Said(Err(_))));
    }

    #[test]
    fn the_sentences_of_others_are_left_alone() {
        set_clock(at(0, 9, 0));
        for text in [
            "10 dakika sonra ışıkları kapat",
            "ışıkları 20 saniye sonra kapat",
            "yarım saat sonra alarmı kapat",
            "zamanlayıcıyı iptal et",
            "zamanlayıcıları sil",
            "iptal et",
            "hatırla: yarın 10'da toplantı var",
            "bunu hatırla annemin doğum günü 5 Mayıs",
            "ne hatırlıyorsun",
            "toplantıyı unut",
            "yarın hava nasıl",
            "bugün yağmur yağacak mı",
            "yarın yağmur yağarsa haber ver",
            "yağmur yağınca haber ver",
            "saat kaç",
            "bugün televizyonda ne var",
            "bugün ne var ne yok",
            "bugün ne yapsak acaba",
            "günlük brifing",
            "çalma listemi çal",
            "bu şarkıyı listeme ekle",
            "yarın 10'da toplantım var",
            "ışığı kapat",
            "fotoğrafı sil",
            "",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
        for text in [
            "10 dakika sonra ışıkları kapatmayı hatırlat",
            "yarın sabah 9'da hava durumuna bakmayı hatırlat",
            "yarın sabah 9'da aboneliği iptal etmeyi hatırlat",
        ] {
            assert!(matches!(parse(text), Some(Wish::Add(_))), "{text}");
            assert!(whole(text), "{text}");
        }
        for text in [
            "yarın sabah 10'da toplantıyı",
            "hatırlat bana yarın sabah 10'da",
            "toplantıyı hatırlat",
            "bugün ne var",
        ] {
            assert!(!whole(text), "{text}");
        }
    }

    #[test]
    fn what_is_due_is_told_together_and_noted_only_then() {
        set_clock(at(0, 9, 0));
        said("bugün 14:00'te toplantıyı hatırlat");
        said("bugün 14:00'te ilacı hatırlat");
        look();
        assert_eq!(held(), 0);
        for (now, wait) in [
            (at(0, 9, 0), 60),
            (at(0, 14, 0) - 30, 30),
            (at(0, 15, 0), 1),
        ] {
            set_clock(now);
            queue(Box::new(move |s| assert_eq!(s.wait().as_secs(), wait)));
        }
        set_clock(at(0, 14, 0));
        // The end of the app before anybody was told: it comes again, as missed.
        voice::show(NyxState::Listening, "Dinliyorum…", false);
        look();
        assert_eq!(held(), 2, "not over what Nyx is at");
        restart();
        set_clock(at(0, 16, 0));
        look();
        assert_eq!(held(), 2);
        voice::tests::shown();
        give(true, true, now(), &zone().unwrap());
        assert_eq!(
            voice::tests::shown(),
            [
                "2 hatırlatmayı kaçırdın: bugün saat 14:00'te toplantıyı ve bugün saat 14:00'te ilacı."
            ]
        );
        restart();
        look();
        assert_eq!(held(), 0, "told once");
        voice::show(NyxState::Idle, "", false);
    }

    #[test]
    fn the_reminder_told_last_can_be_had_again() {
        set_clock(at(0, 9, 0));
        assert_eq!(say("10 dakika ertele"), Reply::Pass);
        said("bugün 14:00'te toplantıyı hatırlat");
        set_clock(at(0, 14, 0));
        voice::show(NyxState::Listening, "Dinliyorum…", false);
        look();
        give(true, true, now(), &zone().unwrap());
        assert_eq!(
            said("10 dakika sonra tekrar hatırlat"),
            "Tamam, bugün saat 14:10'da hatırlatacağım: toplantıyı."
        );
        assert_eq!(
            said("beş dakika ertele"),
            "Tamam, bugün saat 14:05'te hatırlatacağım: toplantıyı."
        );
        assert_eq!(
            said("bugün ne var"),
            "Bugün 1 işin var: 14:05'te toplantıyı."
        );
        set_clock(at(0, 18, 0));
        assert_eq!(asked(say("10 dakika sonra tekrar hatırlat")).text, WHAT);
        voice::show(NyxState::Idle, "", false);
    }

    #[test]
    fn what_nobody_heard_or_saw_is_not_told() {
        set_clock(at(0, 9, 0));
        said("bugün 14:00'te toplantıyı hatırlat");
        set_clock(at(0, 14, 0));
        voice::show(NyxState::Listening, "Dinliyorum…", false);
        look();
        let zone = zone().unwrap();
        // The voice never came and the island is off.
        give(true, false, now(), &zone);
        assert_eq!(held(), 0);
        settle(false);
        assert_eq!(held(), 1, "held for another try");
        // Nor do any number of unheard tries.
        for _ in 0..3 {
            give(true, false, now(), &zone);
            settle(false);
        }
        // Not even a second end of the app loses it.
        for _ in 0..3 {
            restart();
            look();
            assert_eq!(held(), 1);
        }
        give(true, false, now(), &zone);
        settle(true);
        restart();
        look();
        assert_eq!(held(), 0);
        voice::show(NyxState::Idle, "", false);
        let ms = Duration::from_millis;
        assert_eq!(heard(false, false, true, ms(3000)), None);
        assert_eq!(heard(true, false, true, ms(3000)), Some(true));
        assert_eq!(
            heard(false, false, false, ms(3000)),
            None,
            "it may still begin"
        );
        assert_eq!(heard(false, false, false, BEGIN), Some(false));
        assert_eq!(heard(false, false, true, HEAR_MAX), Some(false));
    }

    /// Has the reminder of 14:00 told by a voice that can be heard, to nobody at the island.
    pub(crate) fn tell_aloud() {
        speech::tests::mute(false);
        set_clock(at(0, 9, 0));
        said("bugün 14:00'te toplantıyı hatırlat");
        set_clock(at(0, 14, 0));
        voice::show(NyxState::Listening, "Dinliyorum…", false);
        look();
        voice::show(NyxState::Idle, "", false);
        give(true, false, now(), &zone().unwrap());
    }

    /// Ends a round of a test: the store goes with its file.
    pub(crate) fn forget() {
        restart();
        STORE.take();
    }

    /// How many reminders wait to be told once it is known whether the last one was heard.
    pub(crate) fn left() -> usize {
        hear();
        assert!(HELD.with_borrow(|held| held.telling.is_none()));
        held()
    }

    #[test]
    fn a_reply_in_place_of_the_reminder_is_not_the_reminder_heard() {
        tell_aloud();
        voice::show(NyxState::Happy, "Işığı kapattım.", true);
        speech::tests::mute(true);
        assert_eq!(left(), 1);
        restart();
        look();
        assert_eq!(held(), 1);
        voice::show(NyxState::Idle, "", false);
    }

    #[test]
    fn an_input_from_before_the_reminder_is_nobody_there() {
        set_clock(at(0, 9, 0));
        // Only to be read, so somebody must be there.
        WAYS.set((false, true));
        said("bugün 14:00'te çayı hatırlat");
        HELD.with_borrow_mut(|held| held.input = Some(1));
        set_clock(at(0, 14, 0));
        look();
        assert_eq!(held(), 1);
        assert_ne!(HELD.with_borrow(|held| held.input), Some(1));
        voice::show(NyxState::Idle, "", false);
    }

    #[test]
    fn a_reminder_waits_for_an_answer_but_not_for_a_screen_task() {
        let busy = || HELD.with_borrow(|held| held.busy.is_some());
        set_clock(at(0, 9, 0));
        said("bugün 14:00'te çayı hatırlat");
        set_clock(at(0, 14, 0));
        screen::run_for_test(true);
        // The task goes on over a question to a model.
        voice::show(NyxState::Thinking, "Düşünüyorum…", false);
        voice::task_line("3/15 · kaydır", false);
        look();
        assert!(busy());
        assert_eq!(held(), 1, "the answer comes first");
        voice::show(NyxState::Idle, "", false);
        voice::task_line("4/15 · kaydır", false);
        HELD.with_borrow_mut(|held| held.input = Some(1));
        tell();
        // In the quiet hours it is only written, so there it waits for the pill.
        let hushed = watch::alerts().hushed(clock::now().hour);
        assert_eq!(busy(), hushed);
        assert_eq!(
            HELD.with_borrow(|held| held.input),
            None,
            "the task's clicks are not the user's"
        );
        screen::run_for_test(false);
        voice::show(NyxState::Idle, "", false);
    }

    #[test]
    fn what_came_due_while_the_computer_slept_waits_for_somebody() {
        set_clock(at(0, 8, 0));
        said("bugün 09:00'da ilacı hatırlat");
        // Given on time, but there was no moment to tell it before the computer slept.
        set_clock(at(0, 9, 0));
        voice::show(NyxState::Listening, "Dinliyorum…", false);
        look();
        assert!(!HELD.with_borrow(|held| held.due[0].missed));
        set_clock(at(0, 14, 0));
        tell();
        assert!(HELD.with_borrow(|held| held.due[0].missed));
        voice::show(NyxState::Idle, "", false);
    }

    #[test]
    fn a_second_written_batch_leaves_the_first_its_time() {
        set_clock(at(0, 9, 0));
        for i in 0..7 {
            said(&format!("bugün 14:00'te {i} numaralı işi hatırlat"));
        }
        set_clock(at(0, 14, 0));
        voice::show(NyxState::Listening, "Dinliyorum…", false);
        look();
        voice::show(NyxState::Idle, "", false);
        give(false, true, now(), &zone().unwrap());
        assert_eq!(held(), 7 - MAX_ITEMS);
        tell();
        assert_eq!(held(), 7 - MAX_ITEMS);
        let wait = HELD.with_borrow(|held| held.wait).unwrap();
        assert!(wait > Instant::now() + Duration::from_secs(8));
    }

    #[test]
    fn all_that_was_told_together_can_be_had_again() {
        set_clock(at(0, 9, 0));
        said("bugün 13:00'te çayı hatırlat");
        said("bugün 14:00'te toplantıyı hatırlat");
        said("bugün 14:00'te ilacı hatırlat");
        for hour in [13, 14] {
            set_clock(at(0, hour, 0));
            voice::show(NyxState::Listening, "Dinliyorum…", false);
            look();
            give(true, true, now(), &zone().unwrap());
        }
        assert_eq!(
            said("10 dakika sonra tekrar hatırlat"),
            "Tamam, bugün saat 14:10'da hatırlatacağım: toplantıyı ve ilacı."
        );
        voice::show(NyxState::Idle, "", false);
    }

    #[test]
    fn who_cannot_be_reached_is_warned() {
        set_clock(at(0, 9, 0));
        WAYS.set((false, false));
        assert!(said("bugün 14:00'te çayı hatırlat").contains("kapalı, biri açılana kadar"));
        voice::show(NyxState::Listening, "Dinliyorum…", false);
        set_clock(at(0, 14, 0));
        look();
        assert!(HELD.with_borrow(|held| held.warned && held.due.len() == 1));
        WAYS.set((true, false));
        assert!(said("yarın sabah 7'de çayı hatırlat").ends_with("bitince söylerim."));
        voice::show(NyxState::Idle, "", false);
    }

    #[test]
    fn a_free_question_takes_no_refusal_and_no_other_wish() {
        set_clock(at(0, 9, 0));
        let what = asked(say("yarın 14:00'te hatırlat"));
        let item = asked(say("listeme ekle"));
        assert!(what.free() && item.free());
        for text in [
            "boşver",
            "Boş ver.",
            "gerek yok",
            "hayır istemiyorum",
            "neyse",
        ] {
            for open in [&what, &item] {
                assert_eq!(answer(open, text, None), Some(Wish::Leave), "{text}");
            }
        }
        assert_eq!(answer(&what, "hatırlatıcılarım neler", None), None);
        assert_eq!(
            back(&what, "cuma 15:00'te dişçiyi hatırlat", None),
            Reply::Said(Ok(
                "Tamam, cuma günü saat 15:00'te hatırlatacağım: dişçiyi.".into()
            ))
        );
        let time = asked(say("faturayı hatırlat"));
        for open in [&what, &item, &time] {
            for text in [
                "bunu iptal et",
                "iptal et",
                "hatırlatıcıyı iptal et",
                "hayır iptal et",
                "vazgeçtim iptal et",
                "boş ver iptal et",
            ] {
                assert_eq!(instead(open, text), None, "{text}");
            }
        }
        // Said for what to remind of, it is that; it deletes only where nothing of it is asked.
        let text = "Netflix'i iptal et";
        assert!(matches!(instead(&what, text), Some(Wish::Add(said)) if said.text == text));
        assert!(matches!(
            instead(&item, text),
            Some(Wish::Task {
                task: Task::Add(_),
                ..
            })
        ));
        for (open, text) in [(&time, text), (&what, "Netflix'i hatırlatıcısını iptal et")] {
            let words = "Netflix'i".to_owned();
            let wish = Some(Wish::Cancel { words, sure: true });
            assert_eq!(instead(open, text), wish);
        }
    }

    #[test]
    fn a_reminder_waits_only_for_its_moment() {
        let day = Scene {
            locked: false,
            busy: false,
            hushed: false,
            speaks: true,
            seen: true,
            there: false,
            acts: false,
            missed: false,
        };
        assert_eq!(manner(day), Some(true));
        for (scene, how) in [
            (
                Scene {
                    locked: true,
                    there: true,
                    ..day
                },
                None,
            ),
            (
                Scene {
                    busy: true,
                    there: true,
                    ..day
                },
                None,
            ),
            // A game in front: heard all the same.
            (Scene { seen: false, ..day }, Some(true)),
            // Only to be read: not to an empty chair, nor behind a full-screen window.
            (
                Scene {
                    speaks: false,
                    ..day
                },
                None,
            ),
            (
                Scene {
                    speaks: false,
                    there: true,
                    ..day
                },
                Some(true),
            ),
            (
                Scene {
                    speaks: false,
                    seen: false,
                    there: true,
                    ..day
                },
                None,
            ),
            (
                Scene {
                    hushed: true,
                    ..day
                },
                None,
            ),
            (
                Scene {
                    hushed: true,
                    there: true,
                    ..day
                },
                Some(false),
            ),
            (
                Scene {
                    hushed: true,
                    seen: false,
                    there: true,
                    ..day
                },
                None,
            ),
            (
                Scene {
                    missed: true,
                    ..day
                },
                None,
            ),
            (
                Scene {
                    missed: true,
                    there: true,
                    ..day
                },
                Some(true),
            ),
            // The clicks of a screen task tell nothing of the user.
            (
                Scene {
                    speaks: false,
                    acts: true,
                    ..day
                },
                Some(true),
            ),
            (
                Scene {
                    speaks: false,
                    seen: false,
                    acts: true,
                    ..day
                },
                None,
            ),
            (
                Scene {
                    missed: true,
                    acts: true,
                    ..day
                },
                None,
            ),
            (
                Scene {
                    speaks: false,
                    hushed: true,
                    acts: true,
                    ..day
                },
                None,
            ),
        ] {
            assert_eq!(manner(scene), how);
        }
    }

    #[test]
    fn the_briefing_tells_the_rest_of_today_with_the_calendar() {
        set_clock(at(0, 9, 0));
        assert_eq!(for_briefing(), "");
        assert!(!used());
        said("bugün 14:00'te toplantıyı hatırlat");
        assert!(used());
        assert_eq!(for_briefing(), "Bugün 1 işin var: 14:00'te toplantıyı.");
        let file = folder().join("takvim.ics");
        std::fs::write(
            &file,
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nSUMMARY:Dişçi\r\nDTSTART:20261222T160000\r\n\
             DTEND:20261222T170000\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        // As Explorer copies it.
        set_calendar(&format!("\"{}\"", file.display()));
        assert_eq!(
            calendar(),
            (file.display().to_string(), "Takvim okundu.".into())
        );
        let both = "Bugün 2 işin var: 14:00'te toplantıyı ve 16:00'da Dişçi.";
        assert_eq!(for_briefing(), both);
        assert_eq!(said("bugün ne var"), both);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            for_briefing(),
            "Bugün 1 işin var: 14:00'te toplantıyı. Takvim dosyasını okuyamadım."
        );
        set_calendar("");
        assert_eq!(calendar(), (String::new(), String::new()));
        // One written into the settings file by hand is not read, and that is said.
        let network = r"\\sunucu\pay\takvim.ics";
        use_calendar(network, calendar_file(network));
        assert_eq!(calendar().0, network);
        assert!(calendar().1.contains("kendi diskindeki"));
        assert!(said("bugün ne var").contains("Takvim dosyasını okuyamadım"));
        use_calendar("", Ok(None));
    }

    #[test]
    fn only_a_calendar_file_of_this_computer_is_taken() {
        for text in [
            "https://ornek.com/takvim.ics",
            r"\\sunucu\pay\takvim.ics",
            r"\\?\UNC\sunucu\pay\takvim.ics",
            // No such drive, as one on the network is no fixed one either.
            r"\\?\C:\takvim.ics",
            r"takvim.ics",
            r"C:takvim.ics",
            r"C:\takvim.txt",
        ] {
            assert!(calendar_file(text).is_err(), "{text}");
        }
        assert!(calendar_file(r"C:\Belgeler\Takvim.ICS").is_ok_and(|f| f.is_some()));
    }

    #[test]
    fn a_broken_file_is_told_and_never_taken_for_an_empty_one() {
        set_clock(at(0, 9, 0));
        std::fs::write(folder().join("agenda.db"), "bozuk".repeat(500)).unwrap();
        voice::tests::shown();
        look();
        let shown = voice::tests::shown();
        assert!(shown[0].contains("agenda.db.broken-1"), "{shown:?}");
        restart();
        // A folder in its place can be neither opened nor moved aside.
        let _ = std::fs::remove_file(folder().join("agenda.db"));
        std::fs::create_dir_all(folder().join("agenda.db")).unwrap();
        voice::show(NyxState::Idle, "", false);
        assert!(matches!(
            say("yarın 14:00'te toplantıyı hatırlat"),
            Reply::Said(Err(_))
        ));
        assert_eq!(for_briefing(), UNREAD);
        voice::tests::shown();
        look();
        look();
        let told = voice::tests::shown();
        let told = told
            .iter()
            .filter(|l| l.starts_with("Hatırlatıcılara"))
            .count();
        assert_eq!(told, 1);
        voice::show(NyxState::Idle, "", false);
    }
}
