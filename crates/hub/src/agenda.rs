//! Reminders and the to-do list by voice, on top of `nyx-agenda`: which sentences are theirs, what
//! is asked when one leaves something open, and telling the user what is due. The file lives in
//! `%LOCALAPPDATA%\GearTech\Nyx\agenda.db`; one worker thread owns it and looks for what is due.
//! Texts are only shown and spoken: none is run, logged, remembered or handed to a model.

use std::{
    cell::{Cell, RefCell},
    path::{Component, Path, PathBuf, Prefix},
    sync::mpsc,
    time::{Duration, Instant},
};

use nyx_agenda::{
    Agenda, Calendar, Cancelled, Due, Error, Item, MAX_ITEMS, Miss, Reminder, Said, Task, Todo,
    Wall, Zone,
};
use nyx_light::ui::NyxState;
use slint::{Timer, TimerMode};

use crate::{
    command::sentence,
    island::{self, clock},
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
/// A reminder told this many seconds late says when it was.
const LATE: i64 = 5 * 60;
/// For this many seconds "tekrar hatırlat" means the reminder told last.
const AGAIN: i64 = 30 * 60;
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
    /// The reminder told last once more; asks what is meant when there is none, or, unless it is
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
            "sil" | "siler" | "silsene" | "kaldir" | "kaldirir" | "kapat" | "kapatir" | "vazgec",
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
    match &asked.open {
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
            Some(false) => Some(Wish::Ask(self::question(
                "Saat kaçta hatırlatayım?",
                asked.open.clone(),
            ))),
            None => retimed(said, text, now, zone).map(|said| wanted(said, now, zone)),
        },
        Open::What(_) | Open::Item if agreed == Some(false) => Some(Wish::Leave),
        Open::What(said) => Some(Wish::Add(Said {
            text: text.to_owned(),
            ..said.clone()
        })),
        Open::Item => Some(Wish::Task {
            task: Task::Add(text.to_owned()),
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
        "hicbiri" | "hicbirini" => return Some(None),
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
    match wish {
        Wish::Ask(question) => done(Reply::Ask(question)),
        Wish::Refuse(why) => done(Reply::Said(Err(why.to_owned()))),
        Wish::Leave => done(Reply::Said(Ok("Tamam, bir şey yapmadım.".to_owned()))),
        wish => {
            let alerts = watch::alerts();
            queue(Box::new(move |store| {
                let reply = store.reply(wish, now(), &alerts);
                deliver(move || done(reply));
            }));
        }
    }
}

/// The reminders and what goes with them, owned by the worker.
struct Store {
    /// Where the reminders are, or why that is not known.
    path: Result<PathBuf, String>,
    agenda: Option<Agenda>,
    /// The calendar file the user chose.
    calendar: Option<PathBuf>,
    /// The reminder told last, by its id, text and when.
    last: Option<(i64, String, i64)>,
    /// The last look failed, and the user was told.
    failed: bool,
}

impl Store {
    fn new(path: Result<PathBuf, String>) -> Self {
        Self {
            path,
            agenda: None,
            calendar: None,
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

    fn reply(&mut self, wish: Wish, now: i64, alerts: &Alerts) -> Reply {
        let sure = wish.sure();
        match self.fulfil(wish, now, alerts) {
            Ok(reply) => reply,
            // Nothing is known of a sentence that may be no wish at all.
            Err(_) if !sure => Reply::Pass,
            Err(why) => Reply::Said(Err(why)),
        }
    }

    fn fulfil(&mut self, wish: Wish, now: i64, alerts: &Alerts) -> Result<Reply, String> {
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
            deliver(move || HELD.with_borrow_mut(|held| held.due.retain(|d| d.reminder.id != id)));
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
                says(set(&said, &said.text, now, &zone, alerts))
            }
            (Wish::Again { said, sure }, agenda) => {
                if let (Some((id, text, _)), Some(agenda), None) = (last, agenda, said.repeat)
                    && agenda.snooze(id, said.moment, now).map_err(why)?
                {
                    return says(set(&said, &text, now, &zone, alerts));
                }
                Ok(if sure {
                    Reply::Ask(question(WHAT, Open::What(said)))
                } else {
                    Reply::Pass
                })
            }
            (Wish::List(span), agenda) => {
                let found = items(agenda, calendar.as_deref(), span, now, &zone)?;
                says(list(&found, span, now, &zone))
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
                (Task::Add(text), _) if text.is_empty() => {
                    Ok(Reply::Ask(question("Listene ne ekleyeyim?", Open::Item)))
                }
                (Task::Add(text), Some(agenda)) => {
                    agenda.add_todo(&text, now).map_err(why)?;
                    says(format!("listene ekledim: {text}"))
                }
                (Task::Tick(words), Some(agenda)) => match agenda.tick(&words).map_err(why)? {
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
                },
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
            Ok((items, true)) if items.is_empty() => String::new(),
            Ok(found) => sentence(&list(&found, span, now, &zone)),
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

/// "tamam, yarın saat 10:00'da hatırlatacağım: toplantıyı", and a word about the quiet hours, as a
/// reminder in them is only written.
fn set(said: &Said, text: &str, now: i64, zone: &Zone, alerts: &Alerts) -> String {
    let when = moment(said, now, zone);
    let (hour, ..) = zone.wall(said.moment).clock();
    let quiet = if alerts.hushed(hour as u32) {
        ". O saat sessiz saatlerde, yalnızca yazarım"
    } else {
        ""
    };
    format!("tamam, {when} hatırlatacağım: {text}{quiet}")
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
}

thread_local! {
    static HELD: RefCell<Held> = const {
        RefCell::new(Held { due: Vec::new(), input: None, busy: None })
    };
    static NEXT: Timer = Timer::default();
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
        held.due.extend(due);
        old
    });
    if !old.is_empty() {
        told(old, None);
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
    /// One of them was missed, so a moment more does no harm.
    missed: bool,
}

/// Whether to tell it aloud (`true`) or only in writing (`false`), or, with `None`, not yet. A game
/// or a full-screen window does not hold back what the user asked to hear at a certain time.
fn manner(scene: Scene) -> Option<bool> {
    let heard = scene.speaks && !scene.hushed && (scene.there || !scene.missed);
    let read = scene.seen && scene.there;
    (!scene.locked && !scene.busy && (heard || read)).then_some(!scene.hushed)
}

/// Tells what is held once its moment has come, and looks again until nothing is.
fn tell() {
    let missed = HELD.with_borrow(|held| held.due.iter().any(|d| d.missed));
    if HELD.with_borrow(|held| held.due.is_empty()) {
        return;
    }
    let input = system::last_input();
    let occupied = voice::occupied();
    let (there, busy) = HELD.with_borrow_mut(|held| {
        let there = held.input.is_some() && input != held.input;
        held.input = input;
        held.busy = occupied.then(|| held.busy.unwrap_or_else(Instant::now));
        (there, held.busy.is_some_and(|at| at.elapsed() < BUSY_MAX))
    });
    let scene = Scene {
        locked: system::locked() == Some(true),
        busy,
        hushed: watch::alerts().hushed(clock::now().hour),
        speaks: speech::enabled(),
        seen: island::enabled() && !island::covered_now(),
        there,
        missed,
    };
    if let (Some(aloud), Some(zone)) = (manner(scene), zone()) {
        give(aloud, now(), &zone);
    }
    if !HELD.with_borrow(|held| held.due.is_empty()) {
        NEXT.with(|next| next.start(TimerMode::SingleShot, TICK, tell));
    }
}

/// Tells the first of what is held, together, and only then notes that the user knows.
fn give(aloud: bool, now: i64, zone: &Zone) {
    let mut due: Vec<Due> = HELD.with_borrow_mut(|held| {
        let some = held.due.len().min(MAX_ITEMS);
        held.due.drain(..some).collect()
    });
    for one in &mut due {
        one.missed |= now - one.reminder.moment > LATE;
    }
    let line = sentence(&nyx_agenda::alert(&due, now, zone));
    if aloud {
        voice::show(NyxState::Happy, &line, true);
    } else {
        watch::show_silently(&line);
    }
    let last = match due.as_slice() {
        [one] => Some((one.reminder.id, one.reminder.text.clone(), now)),
        _ => None,
    };
    told(due.iter().map(|d| d.alert).collect(), last);
}

fn told(alerts: Vec<i64>, last: Option<(i64, String, i64)>) {
    queue(Box::new(move |store| {
        if last.is_some() {
            store.last = last;
        }
        if let Some(agenda) = &store.agenda {
            for alert in alerts {
                // One that cannot be noted comes once more at the next start.
                let _ = agenda.told(alert);
            }
        }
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
        Ok(file) => use_calendar(text, file),
        Err(why) => CALENDAR.with_borrow_mut(|c| c.1 = why),
    }
    crate::shell::voice_changed();
}

/// The file `text` names; only one on a drive of this computer, never a network address.
fn calendar_file(text: &str) -> Result<Option<PathBuf>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let path = PathBuf::from(text);
    let on_disk = matches!(
        path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))
    );
    let ics = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ics"));
    if on_disk && path.is_absolute() && ics {
        Ok(Some(path))
    } else {
        Err("Bilgisayarındaki bir .ics dosyasının tam yolunu yaz.".into())
    }
}

fn use_calendar(text: &str, file: Option<PathBuf>) {
    CALENDAR.set((text.to_owned(), String::new()));
    if file.is_some() {
        USED.set(true);
    }
    let text = text.to_owned();
    queue(Box::new(move |store| {
        store.calendar = file;
        let note = match (&store.calendar, zone()) {
            (Some(path), Some(zone)) => match Calendar::read(path, &zone) {
                Ok(calendar) if calendar.skipped > 0 => {
                    format!("Takvim okundu; {} etkinlik anlaşılamadı.", calendar.skipped)
                }
                Ok(_) => "Takvim okundu.".to_owned(),
                Err(e) => format!("Takvim okunamadı: {e}"),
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

/// Starts looking for what is due, with the calendar kept at `prefs`.
pub fn start(prefs: &Path) {
    let text = HubPrefs::load(prefs).calendar;
    // One that was edited by hand into something else is not read.
    let file = calendar_file(&text).unwrap_or_default();
    use_calendar(&text, file);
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
    // Without the worker the job still runs, here, rather than being lost.
    match WORKER.get_or_init(worker) {
        Some(jobs) => {
            if let Err(mpsc::SendError(job)) = jobs.send(job) {
                job(&mut Store::new(file()));
            }
        }
        None => job(&mut Store::new(file())),
    }
}

/// Lets the queued jobs finish at the end, so a reminder set just before a quit is kept.
#[cfg(not(test))]
pub fn stop() {
    NEXT.with(Timer::stop);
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

    thread_local! {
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
        HELD.with_borrow_mut(|held| held.due.clear());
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
        assert_eq!(
            said("yarınki ilacı iptal et"),
            "Sildim: her gün saat 08:00'de ilacımı."
        );
        assert_eq!(say("aboneliği iptal et"), Reply::Pass);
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
        give(true, now(), &zone().unwrap());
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
        give(true, now(), &zone().unwrap());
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
    fn a_reminder_waits_only_for_its_moment() {
        let day = Scene {
            locked: false,
            busy: false,
            hushed: false,
            speaks: true,
            seen: true,
            there: false,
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
    }

    #[test]
    fn only_a_calendar_file_of_this_computer_is_taken() {
        for text in [
            "https://ornek.com/takvim.ics",
            r"\\sunucu\pay\takvim.ics",
            r"\\?\UNC\sunucu\pay\takvim.ics",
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
