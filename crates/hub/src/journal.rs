//! What the last commands changed, so "geri al" puts it back and "hayır, mavi yap" replaces it.
//! Kept in memory alone, a few entries for a few minutes; main thread. Only the user's own
//! sentence reaches [`heard`]: neither a routine, a timer, a model nor the cloud takes anything
//! back. What one sentence did, a routine or a task included, is one entry.

use std::{
    cell::{Cell, RefCell},
    sync::Mutex,
    time::{Duration, Instant},
};

use lantern_core::{
    action::{LightAction, MAX_ACTIONS},
    store::LightState,
};
use nyx_light::app::{self, App};

use crate::{
    command::{self, Action, Media, Outcome},
    island, plan, voice,
};

/// How many entries are kept, and for how long.
const MOST: usize = 10;
const KEEP: Duration = Duration::from_secs(10 * 60);
/// How long after a command a "hayır, …" is about it.
const CORRECT: Duration = Duration::from_secs(30);
/// How long the light's own thread may take to show what it was told.
const SETTLE: Duration = Duration::from_millis(300);
/// A colour alone, or the few words of a name, is what a correction may leave the rest out of.
const FEW: usize = 3;

const NOTHING: &str = "Geri alacak bir şey yok.";
const RUNNING: &str = "Son komut daha bitmedi, birazdan yeniden söyle.";
const SAME: &str = "Son komut bir şey değiştirmemişti.";
const UNKNOWN: &str = "Işığın önceki hâlini bilmiyorum, geri alamam.";
const LIGHT_MOVED: &str = "Işık bu arada değişmiş, dokunmadım.";
const OTHER: &str = "Son yaptığımı geri alamam.";
const BEFORE_IT: &str = "Bundan öncekini geri almam için yeniden «geri al» de.";

/// What a sentence asks of the journal.
#[derive(Debug, PartialEq)]
pub enum Wish {
    /// Take the last change back.
    Undo,
    /// A no that orders nothing.
    Leave,
    /// This command and its reply instead of the last one.
    Instead(Action, String),
    /// This command and its reply besides the last one, which stays: "yok ya, ışığı da kapat".
    Besides(Action, String),
}

/// A level that is turned up and down on a thread of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dial {
    Volume,
    /// Spotify's own volume on a phone or speaker.
    Spotify,
    Screen,
}

/// A dial's level before and after; several for as many screens, in the order they are asked.
type Level = (Dial, i32, i32);

/// The switches behind the light modes: music, games, the screen's colour always, and at all.
type Modes = [bool; 4];

#[derive(Clone, Debug)]
struct Entry {
    at: Instant,
    /// Commands of one ticket, or of one task, are one entry.
    group: u64,
    ticket: u64,
    /// The sentence it came from; none for a timer's, which nobody just said.
    said: Option<u64>,
    /// The last command of it, whose kind a bare "kırmızı" keeps.
    action: Action,
    light: Option<(LightState, LightState)>,
    modes: Option<(Modes, Modes)>,
    levels: Vec<Level>,
    /// Why a part of it cannot be taken back.
    stays: Option<&'static str>,
    /// Commands still at work on a thread.
    running: usize,
    /// The wrong command it replaces, which counts again if this one fails.
    instead: Option<Box<Entry>>,
}

/// The command [`command::run`] is at.
struct Run {
    action: Action,
    ticket: u64,
    light: Option<(LightState, LightState)>,
    modes: Option<Modes>,
}

#[derive(Default)]
struct Journal {
    entries: Vec<Entry>,
    /// Counts the user's sentences.
    said: u64,
    /// The latest sentence came right after the command of the last entry.
    open: bool,
    run: Option<Run>,
    /// What the command about to run replaces; it begins from the values before this one.
    wrong: Option<Entry>,
    /// What the light was told last, while it may not show it yet.
    told: Option<(Instant, LightState)>,
}

thread_local! {
    static JOURNAL: RefCell<Journal> = RefCell::default();
}

/// Until when a bare "hayır" may be the beginning of a correction; for the engine's thread.
#[cfg(not(test))]
static AWAITS: Mutex<Option<Instant>> = Mutex::new(None);
// Tests run beside each other on threads of their own.
#[cfg(test)]
thread_local! {
    static AWAITS: Mutex<Option<Instant>> = const { Mutex::new(None) };
}

fn awaited<R>(f: impl FnOnce(&mut Option<Instant>) -> R) -> R {
    let locked = |awaits: &Mutex<_>| f(&mut awaits.lock().unwrap_or_else(|e| e.into_inner()));
    #[cfg(not(test))]
    return locked(&AWAITS);
    #[cfg(test)]
    AWAITS.with(locked)
}

fn with<R>(f: impl FnOnce(&mut Journal) -> R) -> R {
    JOURNAL.with_borrow_mut(f)
}

fn await_no(until: Option<Instant>) {
    awaited(|awaits| *awaits = until);
}

/// She asks something now, so a "hayır" is the answer to that and waits for nothing more.
pub fn asked() {
    await_no(None);
}

/// Whether `text` is a no that may go on: "hayır …, mavi yap" must not end at its comma.
pub fn awaits(text: &str) -> bool {
    let until = awaited(|awaits| *awaits);
    until.is_some_and(|until| Instant::now() < until) && bare_no(text)
}

fn bare_no(text: &str) -> bool {
    after_no(text).is_some_and(str::is_empty)
}

impl Journal {
    fn prune(&mut self) {
        self.entries.retain(|e| e.at.elapsed() < KEEP);
        let over = self.entries.len().saturating_sub(MOST);
        self.entries.drain(..over);
    }

    /// Whether the last entry is what the latest sentence did.
    fn just_now(&self) -> bool {
        let last = self.entries.last();
        last.is_some_and(|e| e.said == Some(self.said) && e.at.elapsed() < CORRECT)
    }

    /// The entry of the command `ticket` that still runs.
    fn waiting(&mut self, ticket: u64) -> Option<usize> {
        let mut all = self.entries.iter().enumerate().rev();
        all.find(|(_, e)| e.ticket == ticket && e.running > 0)
            .map(|(at, _)| at)
    }
}

impl Entry {
    fn new(action: Action, ticket: u64, said: u64) -> Self {
        Self {
            at: Instant::now(),
            group: plan::task(ticket),
            ticket,
            said: (ticket != voice::TIMED).then_some(said),
            action,
            light: None,
            modes: None,
            levels: Vec::new(),
            stays: None,
            running: 0,
            instead: None,
        }
    }

    /// Whether it holds anything to put back.
    fn has_values(&self) -> bool {
        self.light.is_some() || self.modes.is_some() || !self.levels.is_empty()
    }
}

// --- Sentences ----------------------------------------------------------------------------

/// Every sentence of the user is counted, as only the one right after a command corrects it. What
/// one changes past the commands is noted, so "geri al" never takes back an older one for it.
pub fn said(text: &str) {
    with(|j| {
        j.open = j.just_now();
        j.said += 1;
    });
    await_no(None);
    if changes(text) {
        other();
    }
}

/// Something was done that no value brings back.
pub fn other() {
    noted(0, 0);
}

/// [`other`] for what `outcome` tells of, under `ticket`: what failed did nothing, and what runs on
/// a thread counts until [`ended`] says that it did.
pub fn other_by(outcome: &Outcome, ticket: u64) {
    match outcome {
        Outcome::Done(_) => other(),
        Outcome::Running => noted(ticket, 1),
        Outcome::Failed(_) => {}
    }
}

fn noted(ticket: u64, running: usize) {
    with(|j| {
        let mut entry = Entry::new(Action::Stop, ticket, j.said);
        entry.stays = Some(OTHER);
        entry.said = None;
        entry.running = running;
        j.entries.push(entry);
        j.prune();
    });
}

/// Whether `text` changes something that is no command of the table: a note, a reminder, the
/// to-do list, the warnings, a program's volume, a click, a routine, what is copied from a selection.
fn changes(text: &str) -> bool {
    use crate::{agenda, memory, watch};
    !matches!(memory::parse(text), None | Some(memory::Command::Status))
        || matches!(
            watch::parse(text),
            Some(watch::Said::Alerts(_) | watch::Said::Greet(_))
        )
        || crate::saves::asked(text)
        || crate::loud::asked(text)
        || matches!(crate::marks::wish(text), Some(crate::marks::Wish::Click(_)))
        || matches!(
            crate::lychnos::wanted(text),
            Some(crate::lychnos::Wish::Stop(_))
        )
        || crate::voice::teach::changes(text)
        || nyx_talk::selected::wish(text).is_some_and(|wish| wish.copy)
        || agenda::parse(text)
            .is_some_and(|wish| wish.sure() && !matches!(wish, agenda::Wish::List(_)))
}

/// Whether `text` is an order to take the last change back. Whole sentences only: "geri dön" is
/// the song before and "geri sar" the song's own.
pub fn undoes(text: &str) -> bool {
    const ORDERS: &[&str] = &[
        "geri al",
        "geri alsana",
        "geri alir misin",
        "geri alabilir misin",
        "bunu geri al",
        "onu geri al",
        "geri al bunu",
        "geri al onu",
        "geri aliver",
        "geri aliversene",
        "son komutu geri al",
        "yaptigini geri al",
        "son yaptigini geri al",
        "eski haline getir",
        "eski haline getirir misin",
        "eski haline dondur",
        "eski haline al",
        "eskisi gibi yap",
        "eskisi gibi olsun",
    ];
    let text = after_no(text).unwrap_or(text);
    let folded = nyx_intent::fold(text);
    let said = folded.strip_prefix("lutfen ").unwrap_or(&folded);
    ORDERS.contains(&said.strip_suffix(" lutfen").unwrap_or(said))
}

/// Whether `text`, said in a talk without the wake word, takes back or corrects what was just done.
pub fn meant(text: &str) -> bool {
    let last = with(|j| {
        let open = j.just_now();
        j.entries.last().filter(|_| open).map(|e| e.action.clone())
    });
    last.is_some_and(|last| {
        undoes(text) || after_no(text).is_some_and(|rest| instead(rest, &last).is_some())
    })
}

/// What `text` asks of the journal, `None` when it is any other sentence. Without a command right
/// before it a "hayır, …" is taken as ever, unless it only forbids; nor is anything taken back then
/// in a talk without the wake word (`chat`).
pub fn heard(text: &str, chat: bool) -> Option<Wish> {
    let last = with(|j| {
        j.prune();
        let open = j.open;
        j.entries.last().filter(|_| open).map(|e| e.action.clone())
    });
    if undoes(text) {
        return (last.is_some() || !chat).then_some(Wish::Undo);
    }
    let rest = after_no(text)?;
    if forbids(rest) {
        return Some(Wish::Leave);
    }
    let last = last?;
    if declines(rest) {
        return Some(Wish::Leave);
    }
    instead(rest, &last).map(|(action, reply)| {
        if adds(rest) {
            Wish::Besides(action, reply)
        } else {
            Wish::Instead(action, reply)
        }
    })
}

/// Whether `rest` orders one thing more: "ışığı da kapat", "bir de sesi kıs".
fn adds(rest: &str) -> bool {
    let folded = nyx_intent::fold(rest);
    folded
        .split(' ')
        .any(|word| ["da", "de", "ayrica"].contains(&word))
}

/// What follows the no at the beginning of `text`: "hayır öyle değil, mavi yap" leaves "mavi yap".
pub fn after_no(text: &str) -> Option<&str> {
    const NO: &[&str] = &["hayir", "yok", "yanlis", "yo", "yoo"];
    const AROUND: &[&str] = &["oyle", "o", "onu", "bunu", "degil", "ya", "be", "nyx"];
    let mut rest = text.trim();
    let mut no = false;
    loop {
        let (word, more) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let word = nyx_intent::fold(word);
        if NO.contains(&word.as_str()) {
            no = true;
        } else if rest.is_empty() || !no || !(word.is_empty() || AROUND.contains(&word.as_str())) {
            break;
        }
        rest = more.trim_start();
    }
    no.then_some(rest)
}

/// Whether what follows a no forbids something or asks for nothing: "kapatma", "bir şey".
fn forbids(rest: &str) -> bool {
    const NOTHING: &[&str] = &["bir sey", "bir sey yok", "birsey", "hicbir sey"];
    /// Verbs of an order past [`voice::ORDERS`].
    const VERBS: &[&str] = &[
        "al", "arttir", "birak", "degis", "dokun", "dusur", "ekle", "elle", "et", "gonder",
        "indir", "karart", "ol", "parlat", "sil", "yaz", "yukselt",
    ];
    const ENDS: &[&str] = &["", "yin", "yiniz", "sin", "sana", "sene", "yalim", "yelim"];
    const AFTER: &[&str] = &["artik", "dedim", "lutfen", "sakin", "simdi", "ya"];
    let folded = nyx_intent::fold(rest);
    let mut words: Vec<&str> = folded.split(' ').collect();
    while words.last().is_some_and(|w| AFTER.contains(w)) {
        words.pop();
    }
    let Some(last) = words.last() else {
        return false;
    };
    let negates = |verb: &str| {
        let end = last.strip_prefix(verb).unwrap_or_default();
        let end = end.strip_prefix("ma").or_else(|| end.strip_prefix("me"));
        end.is_some_and(|end| ENDS.contains(&end))
    };
    NOTHING.contains(&words.join(" ").as_str())
        || VERBS.iter().any(|verb| negates(verb))
        || voice::ORDERS
            .iter()
            .any(|verb| negates(&nyx_intent::fold(verb)))
}

/// Whether nothing follows the no, or only thanks or words that let things be.
pub fn declines(rest: &str) -> bool {
    const ENOUGH: &[&str] = &[
        "gerek yok",
        "gerekmez",
        "istemiyorum",
        "istemem",
        "bosver",
        "bos ver",
        "kalsin",
        "boyle kalsin",
        "oldugu gibi kalsin",
        "boyle iyi",
        "onemli",
    ];
    const THANKS: &[&str] = &[
        "tesekkurler",
        "tesekkur",
        "ederim",
        "sag",
        "sagol",
        "ol",
        "cok",
        "tamam",
        "lutfen",
    ];
    let folded = nyx_intent::fold(rest);
    ENOUGH.contains(&folded.as_str())
        || folded
            .split(' ')
            .all(|w| w.is_empty() || THANKS.contains(&w))
}

/// The command `rest` corrects `last` to, by the rules alone. A bare value ("kırmızı", "yüzde
/// elli", "kıs") or name is taken for the kind of thing the last command was about.
fn instead(rest: &str, last: &Action) -> Option<(Action, String)> {
    let ruled = |said: &str, fits: &dyn Fn(&Action) -> bool| match voice::rules(said).1 {
        Some(Ok((action, reply))) if fits(&action) => Some((action, reply)),
        _ => None,
    };
    // "Yok, saat kaç" asks something and says nothing against the last command.
    let any = |a: &Action| Kind::of(a) != Kind::Nothing;
    if let Some(value) = bare_value(rest) {
        let found = match Kind::of(last) {
            Kind::Light => ruled(&format!("{value} yap"), &|a| matches!(a, Action::Color(_)))
                .or_else(|| match last {
                    // "Kapat" after a mode is about that, not the light.
                    Action::Mode(_) => {
                        ruled(&format!("modu {rest}"), &|a| matches!(a, Action::Mode(_)))
                    }
                    _ => None,
                })
                .or_else(|| {
                    let level = |a: &Action| matches!(a, Action::Brightness(_));
                    ruled(&format!("parlaklığı {value} yap"), &level)
                })
                .or_else(|| {
                    ruled(&format!("ışığı {rest}"), &|a| {
                        Kind::of(a) == Kind::Light
                    })
                }),
            Kind::Volume => ruled(&format!("sesi {value} yap"), &|a| {
                matches!(a, Action::SetVolume(_))
            })
            .or_else(|| ruled(&format!("sesi {rest}"), &|a| Kind::of(a) == Kind::Volume)),
            Kind::Screen => {
                let screen = |a: &Action| Kind::of(a) == Kind::Screen;
                ruled(&format!("ekran parlaklığını {value} yap"), &screen)
                    .or_else(|| ruled(&format!("ekran parlaklığını {rest}"), &screen))
            }
            Kind::Fixed(_) | Kind::Nothing => None,
        };
        // A colour is the light's whatever went before.
        let color = |a: &Action| matches!(a, Action::Color(_));
        return found
            .or_else(|| ruled(rest, &any))
            .or_else(|| ruled(&format!("{value} yap"), &color));
    }
    ruled(rest, &any).or_else(|| {
        if rest.split_whitespace().count() > FEW {
            return None;
        }
        match last {
            Action::Open(_) => ruled(&format!("{rest} aç"), &|a| matches!(a, Action::Open(_))),
            Action::Mode(_) => ruled(&format!("{rest} modu"), &|a| matches!(a, Action::Mode(_))),
            Action::Scene(_) => ruled(&format!("{rest} sahnesi"), &|a| {
                matches!(a, Action::Scene(_))
            }),
            _ => None,
        }
    })
}

/// `rest` without the words around a value when it names nothing but one: a colour, a level or
/// which way to turn.
fn bare_value(rest: &str) -> Option<String> {
    const AROUND: &[&str] = &[
        "yap",
        "yapsana",
        "olsun",
        "dedim",
        "demistim",
        "demek",
        "istedim",
        "istiyorum",
        "lutfen",
        "renk",
        "rengi",
    ];
    const WAYS: &[&str] = &[
        "ac", "kapat", "sondur", "yak", "kis", "azalt", "dusur", "artir", "arttir", "yukselt",
    ];
    let around = |word: &str| AROUND.contains(&nyx_intent::fold(word).as_str());
    let value = |word: &str| {
        // A digit alone is no level to the table: it only follows a ten.
        nyx_intent::color(word).is_some()
            || nyx_intent::level(word).is_some()
            || nyx_intent::level(&format!("on {word}")).is_some_and(|level| level != 10)
            || nyx_intent::fold(word)
                .split(' ')
                .all(|w| ["yuzde", "sicak", "soguk"].contains(&w) || WAYS.contains(&w))
    };
    let words: Vec<&str> = rest.split_whitespace().filter(|w| !around(w)).collect();
    let bare = !words.is_empty() && words.len() <= FEW && words.iter().all(|w| value(w));
    bare.then(|| words.join(" "))
}

// --- Commands -----------------------------------------------------------------------------

/// What kind of thing a command changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Light,
    Volume,
    Screen,
    /// It leaves something no value brings back, and why.
    Fixed(&'static str),
    /// It only tells something.
    Nothing,
}

impl Kind {
    fn of(action: &Action) -> Self {
        match action {
            Action::Power(_)
            | Action::Color(_)
            | Action::Brightness(_)
            | Action::LightStep(_)
            | Action::Scene(_)
            | Action::Mode(_) => Kind::Light,
            Action::Volume(_) | Action::SetVolume(_) => Kind::Volume,
            Action::Screen(_) | Action::SetScreen(_) => Kind::Screen,
            Action::Playlist(_) => Kind::Fixed("Başlattığım müziği geri alamam."),
            Action::Media(Media::Play) => {
                Kind::Fixed("Başlattığım müziği geri alamam; «müziği durdur» de.")
            }
            Action::Media(Media::Pause) => {
                Kind::Fixed("Durdurduğum müziği geri alamam; «müziği çal» de.")
            }
            Action::Media(Media::Next) => {
                Kind::Fixed("Geçtiğim şarkıyı geri alamam; «önceki şarkı» de.")
            }
            Action::Media(Media::Previous) => {
                Kind::Fixed("Geçtiğim şarkıyı geri alamam; «sonraki şarkı» de.")
            }
            Action::Radio(..) => Kind::Fixed("Wi-Fi ve Bluetooth'u geri alamam, açıkça söyle."),
            Action::Later(..) => {
                Kind::Fixed("Kurduğum zamanlayıcıyı geri alamam; «zamanlayıcıyı iptal et» de.")
            }
            Action::CancelTimers => Kind::Fixed("İptal ettiğim zamanlayıcıyı geri getiremem."),
            Action::Path(_) => Kind::Fixed("Dosya ve klasör işlerini geri alamam."),
            Action::Weather(_) | Action::Calc(_) | Action::Time | Action::Stop => Kind::Nothing,
            // All that is left opens something: an app, a site, a search.
            _ => Kind::Fixed("Açtığım pencereyi geri kapatamıyorum."),
        }
    }

    /// Whether the command of `action` sets the light itself and not only a mode over it.
    fn sets_light(action: &Action) -> bool {
        Kind::of(action) == Kind::Light && !matches!(action, Action::Mode(_))
    }
}

/// `action` is about to run; [`close`] says how that went.
pub fn begin(action: &Action, ticket: u64) {
    if Kind::of(action) == Kind::Nothing {
        return;
    }
    let modes = matches!(action, Action::Mode(_)).then(|| app::with(modes));
    let run = Run {
        action: action.clone(),
        ticket,
        light: None,
        modes: modes.flatten(),
    };
    with(|j| j.run = Some(run));
}

/// Tells the light `actions` and notes what they change. A command that replaces a wrong one goes
/// out together with what undoes it, so nothing in between is seen.
pub fn apply(app: &App, actions: Vec<LightAction>) {
    let now = lamp(app);
    let wrong = with(|j| j.wrong.as_ref()?.light.clone());
    let mut all = wrong.as_ref().map(restore).unwrap_or_default();
    let before = wrong.map_or_else(|| settled(&now), |(before, _)| before);
    if all.len() + actions.len() > MAX_ACTIONS {
        app.apply(all.clone());
        app.apply(actions.clone());
        all.extend(actions);
    } else {
        all.extend(actions);
        app.apply(all.clone());
    }
    if app.draft.borrow().notice.is_empty() {
        let after = foresee(now, &all);
        with(|j| {
            j.told = Some((Instant::now(), after.clone()));
            if let Some(run) = &mut j.run {
                run.light = Some((before, after));
            }
        });
    }
}

/// The light as the command about to run finds it: with what it replaces taken back.
pub fn light_now(app: &App) -> LightState {
    let now = lamp(app);
    match with(|j| j.wrong.as_ref()?.light.clone()) {
        Some(wrong) => foresee(now, &restore(&wrong)),
        None => now,
    }
}

/// The command of [`begin`] ran, or runs on a thread that ends with [`ended`].
pub fn close(outcome: &Outcome) {
    let Some((run, wrong)) = with(|j| Some((j.run.take()?, j.wrong.take()))) else {
        return;
    };
    let failed = matches!(outcome, Outcome::Failed(_));
    let mut entry = with(|j| Entry::new(run.action, run.ticket, j.said));
    let modes = run
        .modes
        .and_then(|before| Some((before, app::with(modes)?)));
    entry.modes = modes.filter(|(before, after)| !failed || before != after);
    entry.light = run.light.filter(|_| !failed);
    if failed && entry.modes.is_none() {
        // The wrong one stands as it did.
        return with(|j| j.entries.extend(wrong));
    }
    // "Işığı kıs" with the light off tells it nothing; what it replaces still has to go.
    if entry.light.is_none()
        && let Some(change) = wrong.as_ref().and_then(|w| w.light.clone())
    {
        app::with(|app| put_back(app, &change));
        entry.light = Some((change.0.clone(), change.0));
    }
    if let Kind::Fixed(why) = Kind::of(&entry.action) {
        entry.stays = Some(why);
    }
    if *outcome == Outcome::Running {
        entry.running = 1;
        entry.instead = wrong.map(Box::new);
    }
    let said = entry.said.is_some();
    with(|j| {
        j.prune();
        match j.entries.last_mut() {
            // Every timer's command has the same ticket.
            Some(last) if said && last.group == entry.group && last.said.is_some() => {
                last.join(entry);
            }
            _ => j.entries.push(entry),
        }
        j.prune();
    });
    if said {
        await_no(Some(Instant::now() + CORRECT));
    }
}

impl Entry {
    /// Takes in the next command of the same sentence: the values before the first stay.
    fn join(&mut self, next: Entry) {
        self.at = next.at;
        self.ticket = next.ticket;
        self.action = next.action;
        self.light = match (self.light.take(), next.light) {
            (Some((before, _)), Some((_, after))) => Some((before, after)),
            (before, after) => before.or(after),
        };
        self.modes = match (self.modes, next.modes) {
            (Some((before, _)), Some((_, after))) => Some((before, after)),
            (before, after) => before.or(after),
        };
        self.turned(next.levels);
        self.stays = self.stays.or(next.stays);
        self.running += next.running;
    }

    fn turned(&mut self, levels: Vec<Level>) {
        for dial in [Dial::Volume, Dial::Spotify, Dial::Screen] {
            let mut old = self.levels.iter_mut().filter(|level| level.0 == dial);
            let new: Vec<_> = levels.iter().filter(|level| level.0 == dial).collect();
            let mut more = Vec::new();
            for level in new {
                match old.next() {
                    Some(old) => old.2 = level.2,
                    None => more.push(*level),
                }
            }
            self.levels.extend(more);
        }
    }
}

/// The command of `ticket` on a thread ended. One that did nothing leaves no entry, or the one it
/// was to replace.
pub fn ended(ticket: u64, result: &Result<String, String>) {
    let worked = result
        .as_ref()
        .is_ok_and(|reply| reply != command::BLUETOOTH_WARNING);
    with(|j| {
        let Some(at) = j.waiting(ticket) else { return };
        let entry = &mut j.entries[at];
        entry.running -= 1;
        if !worked && entry.running == 0 && !entry.has_values() {
            let entry = j.entries.remove(at);
            if let Some(wrong) = entry.instead {
                j.entries.insert(at, *wrong);
            }
        }
    });
}

// --- Taking back --------------------------------------------------------------------------

/// Takes back what the last entry changed and says so; its dials turn on a thread that reports
/// under `ticket`. What cannot be taken back is said, and never an older change taken for it.
pub fn undo(ticket: u64) -> Outcome {
    let entry = with(|j| {
        j.prune();
        j.entries.pop()
    });
    let Some(entry) = entry else {
        return Outcome::Failed(NOTHING.into());
    };
    if entry.running > 0 && entry.stays.is_none() {
        with(|j| j.entries.push(entry));
        return Outcome::Failed(RUNNING.into());
    }
    let mut back = Back::default();
    if entry.light.is_some() || entry.modes.is_some() {
        let found = app::with(|app| light_back(app, &entry));
        match found.unwrap_or_else(|| Err("Işık şu an Lantern'de.".into())) {
            Ok(line) => back.done.push(line),
            Err(why) => {
                // Nothing reached the light; it may be there the next time.
                let away = ![LIGHT_MOVED, SAME, UNKNOWN].contains(&why.as_str());
                if away && entry.levels.is_empty() {
                    with(|j| j.entries.push(entry));
                    return Outcome::Failed(why);
                }
                back.not.push(why);
            }
        }
    }
    back.not.extend(entry.stays.map(str::to_owned));
    if entry.stays.is_some()
        && !entry.has_values()
        && with(|j| j.entries.last().is_some_and(Entry::has_values))
    {
        back.not.push(BEFORE_IT.to_owned());
    }
    if entry.levels.is_empty() {
        return match back.told() {
            Ok(line) => Outcome::Done(line),
            Err(why) => Outcome::Failed(why),
        };
    }
    // Said already of all but the dials.
    let mut left = entry.clone();
    (left.light, left.modes, left.stays) = (None, None, None);
    let mut told = back.clone();
    let turning = command::later(ticket, move || {
        for (dial, result) in turn_back(entry.levels) {
            match result {
                Ok(percent) => back.done.push(dial.again(percent)),
                Err(why) => back.not.push(why),
            }
        }
        back.told()
    });
    let Outcome::Failed(why) = turning else {
        return turning;
    };
    // No dial was turned: the next "geri al" does that.
    with(|j| j.entries.push(left));
    told.not.push(why);
    match told.told() {
        Ok(line) => Outcome::Done(line),
        Err(why) => Outcome::Failed(why),
    }
}

/// What was taken back and what was not, in words.
#[derive(Clone, Debug, Default)]
struct Back {
    done: Vec<String>,
    not: Vec<String>,
}

impl Back {
    fn told(self) -> Result<String, String> {
        let not = self.not.join(" ");
        if self.done.is_empty() {
            return Err(not);
        }
        let done = format!("Geri aldım, {}. {not}", self.done.join(", "));
        Ok(done.trim_end().to_owned())
    }
}

/// Makes ready for `action`, which the user said instead of the last command: what that one
/// changed goes back, or, where `action` sets the same thing, is what it begins from. A light
/// changed by hand since is left as it is.
pub fn correct(action: &Action) {
    let Some(mut entry) = with(|j| j.entries.pop()) else {
        return;
    };
    let light = entry.light.is_some() || entry.modes.is_some();
    let moved = light && app::with(|app| moved(app, &entry)).unwrap_or(true);
    if entry.running > 0 || moved {
        return with(|j| j.entries.push(entry));
    }
    if light {
        app::with(|app| {
            if let Some((before, _)) = entry.modes.take() {
                set_modes(app, before);
            }
            if !Kind::sets_light(action)
                && let Some(change) = entry.light.take()
            {
                put_back(app, &change);
            }
        });
    }
    let kind = Kind::of(action);
    let same = |dial: Dial| match dial {
        Dial::Volume | Dial::Spotify => kind == Kind::Volume,
        Dial::Screen => kind == Kind::Screen,
    };
    let (kept, back) = entry.levels.into_iter().partition(|level| same(level.0));
    entry.levels = kept;
    if !back.is_empty() {
        let mut left = entry.clone();
        (left.light, left.modes, left.stays) = (None, None, None);
        left.levels.clone_from(&back);
        // Under no ticket anybody waits for: only the new command is told.
        let turning = command::later(0, move || {
            turn_back(back);
            Ok(String::new())
        });
        // No dial was turned: "geri al" still can.
        if matches!(turning, Outcome::Failed(_)) {
            with(|j| j.entries.push(left));
        }
    }
    if entry.has_values() {
        with(|j| j.wrong = Some(entry));
    }
}

// --- Dials --------------------------------------------------------------------------------

impl Dial {
    /// How far a level may read from the one set and still be it, as a driver rounds.
    fn slack(self) -> i32 {
        match self {
            Dial::Volume | Dial::Spotify => 1,
            Dial::Screen => 2,
        }
    }

    fn again(self, percent: i32) -> String {
        match self {
            Dial::Volume => format!("ses yine %{percent}"),
            Dial::Spotify => format!("Spotify sesi yine %{percent}"),
            Dial::Screen => format!("ekran parlaklığı yine %{percent}"),
        }
    }

    fn moved(self) -> &'static str {
        match self {
            Dial::Volume => "Ses bu arada değişmiş, dokunmadım.",
            Dial::Spotify => "Spotify'ın sesi bu arada değişmiş, dokunmadım.",
            Dial::Screen => "Ekran parlaklığı bu arada değişmiş, dokunmadım.",
        }
    }
}

/// One turn of a dial on its thread, which notes the level before and after.
pub struct Turn<F> {
    to: F,
    /// The levels it begins from: those before the wrong command, or what is taken back.
    base: Vec<Level>,
    seen: RefCell<Vec<Level>>,
    /// A level was not the one left behind, so somebody else set it.
    moved: Cell<bool>,
}

impl<F: Fn(i32) -> i32> Turn<F> {
    /// On the main thread, right before the command's own.
    pub fn new(to: F) -> Self {
        let base = with(|j| j.wrong.as_ref().map(|wrong| wrong.levels.clone()));
        Self::from(base.unwrap_or_default(), to)
    }

    fn from(base: Vec<Level>, to: F) -> Self {
        Self {
            to,
            base,
            seen: RefCell::default(),
            moved: Cell::new(false),
        }
    }

    /// The level to set where `dial` stands at `now`; asked once for each screen.
    pub fn to(&self, dial: Dial, now: i32) -> i32 {
        let at = self.seen.borrow().iter().filter(|l| l.0 == dial).count();
        let mut base = self.base.iter().filter(|l| l.0 == dial).peekable();
        let known = base.peek().is_some();
        let old = match base.nth(at) {
            Some(&(_, old, new)) if (now - new).abs() <= dial.slack() || now == old => old,
            _ => {
                self.moved.set(self.moved.get() || known);
                now
            }
        };
        let next = (self.to)(old).clamp(0, 100);
        self.seen.borrow_mut().push((dial, old, next));
        next
    }

    /// `dial` was turned for the command of `ticket`; its entry hears it before the command's end.
    pub fn done(self, ticket: u64, dial: Dial) {
        let mut levels = self.seen.take();
        levels.retain(|level| level.0 == dial);
        #[cfg(test)]
        turned(ticket, levels);
        // Fails only while the app quits.
        #[cfg(not(test))]
        let _ = slint::invoke_from_event_loop(move || turned(ticket, levels));
    }
}

fn turned(ticket: u64, levels: Vec<Level>) {
    with(|j| {
        if let Some(at) = j.waiting(ticket) {
            j.entries[at].turned(levels);
        }
    });
}

/// Turns every dial of `levels` back, off the main thread.
fn turn_back(levels: Vec<Level>) -> Vec<(Dial, Result<i32, String>)> {
    let mut dials: Vec<Dial> = levels.iter().map(|level| level.0).collect();
    dials.dedup();
    let turn = Turn::from(levels, |level| level);
    dials
        .into_iter()
        .map(|dial| {
            turn.moved.set(false);
            let set = set_dial(dial, &|now| turn.to(dial, now));
            let result = match set {
                Ok(_) if turn.moved.get() => Err(dial.moved().to_owned()),
                result => result,
            };
            (dial, result)
        })
        .collect()
}

/// Sets `dial` to `to` of its level.
pub fn set_dial(dial: Dial, to: &dyn Fn(i32) -> i32) -> Result<i32, String> {
    #[cfg(all(test, feature = "fake-light"))]
    if let Some(result) = tests::fake_dial(dial, to) {
        return result;
    }
    match dial {
        Dial::Volume => {
            island::volume::change(to).map_err(|why| format!("Ses değiştirilemedi: {why}"))
        }
        Dial::Spotify => match nyx_spotify::volume(to) {
            Ok(Some(percent)) => Ok(percent.into()),
            Ok(None) => Err("Spotify artık orada çalmıyor, sesini geri alamadım.".into()),
            Err(why) => Err(why.to_string()),
        },
        Dial::Screen => {
            let (percent, _) = crate::system::screen(to)?;
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || island::brightness(percent));
            Ok(percent.into())
        }
    }
}

// --- The light ----------------------------------------------------------------------------

fn modes(app: &App) -> Modes {
    let game = app.game_prefs.borrow();
    [
        app.audio_prefs.borrow().on,
        game.watch.enabled,
        game.watch.ambient_always,
        game.react.ambient.enabled,
    ]
}

fn set_modes(app: &App, [music, games, always, ambient]: Modes) {
    if app.audio_prefs.borrow().on != music {
        app.change_audio(|p| p.on = music);
    }
    app.change_game(|p| {
        p.watch.enabled = games;
        p.watch.ambient_always = always;
        p.react.ambient.enabled = ambient;
    });
}

/// The light as it is, or as it was just told to be while its thread is still at that.
fn lamp(app: &App) -> LightState {
    let now = app.light.snapshot().light.clone();
    with(|j| match &j.told {
        Some((at, told)) if at.elapsed() < SETTLE && !fits(told, &now) => LightState {
            power: told.power.or(now.power),
            brightness: told.brightness.or(now.brightness),
            look: told.look.clone().or(now.look),
        },
        _ => {
            j.told = None;
            now
        }
    })
}

/// A fade counts as where it leads: its steps are nobody's change.
fn settled(light: &LightState) -> LightState {
    let mut light = light.clone();
    if let Some(LightAction::Fade {
        color, brightness, ..
    }) = light.look
    {
        light.look = Some(LightAction::Color { color });
        light.brightness = Some(brightness);
    }
    light
}

/// The light after `actions`, as the engine takes them; `None` where it depends on how far a
/// fade was.
fn foresee(mut light: LightState, actions: &[LightAction]) -> LightState {
    for action in actions {
        let fading = matches!(light.look, Some(LightAction::Fade { .. }));
        match action {
            LightAction::Power { on } => {
                if fading && !on {
                    (light.look, light.brightness) = (None, None);
                }
                light.power = Some(*on);
            }
            LightAction::Brightness { percent } => {
                if fading {
                    light.look = None;
                }
                light.brightness = Some(*percent);
            }
            look => {
                if fading {
                    light.brightness = None;
                }
                light.look = Some(look.clone());
                light.power = Some(true);
            }
        }
    }
    light
}

/// Whether `now` is still what was `left`; what is not known of it fits anything.
fn fits(left: &LightState, now: &LightState) -> bool {
    let (left, now) = (settled(left), settled(now));
    (left.power.is_none() || left.power == now.power)
        && (left.brightness.is_none() || left.brightness == now.brightness)
        && (left.look.is_none() || left.look == now.look)
}

/// What brings the light from the second state back to the first, as far as that one is known.
fn restore((before, after): &(LightState, LightState)) -> Vec<LightAction> {
    let (before, after) = (settled(before), settled(after));
    let mut actions = Vec::new();
    if before.power == Some(true) && after.power != before.power {
        actions.push(LightAction::Power { on: true });
    }
    if before.look != after.look {
        actions.extend(before.look);
    }
    if before.brightness != after.brightness {
        actions.extend(
            before
                .brightness
                .map(|percent| LightAction::Brightness { percent }),
        );
    }
    // Last, as a colour turns the light on.
    if before.power == Some(false) && (after.power != before.power || !actions.is_empty()) {
        actions.push(LightAction::Power { on: false });
    }
    actions
}

fn put_back(app: &App, change: &(LightState, LightState)) {
    let actions = restore(change);
    if actions.is_empty() {
        return;
    }
    let now = lamp(app);
    app.apply(actions.clone());
    if app.draft.borrow().notice.is_empty() {
        let told = foresee(now, &actions);
        with(|j| j.told = Some((Instant::now(), told)));
    }
}

/// Whether the light or its modes are no longer what `entry` left.
fn moved(app: &App, entry: &Entry) -> bool {
    let light = entry.light.as_ref();
    light.is_some_and(|(_, after)| !fits(after, &lamp(app)))
        || entry.modes.is_some_and(|(_, after)| after != modes(app))
}

/// Puts the light and its modes back as they were before `entry` and says what they are again.
fn light_back(app: &App, entry: &Entry) -> Result<String, String> {
    if moved(app, entry) {
        return Err(LIGHT_MOVED.into());
    }
    let mut lines = Vec::new();
    if let Some((before, _)) = entry.modes.filter(|(before, after)| before != after) {
        set_modes(app, before);
        lines.push(mode_again(before).to_owned());
    }
    let mut unknown = false;
    if let Some(change) = &entry.light {
        put_back(app, change);
        let again = light_again(change);
        unknown = again.is_none() && settled(&change.0) != settled(&change.1);
        lines.extend(again);
    }
    let notice = app.draft.borrow().notice.clone();
    if lines.is_empty() {
        Err(if unknown { UNKNOWN } else { SAME }.into())
    } else if notice.is_empty() {
        Ok(lines.join(", "))
    } else {
        Err(notice)
    }
}

fn mode_again([music, games, always, ambient]: Modes) -> &'static str {
    if music {
        "müzik modu yine açık"
    } else if games && always && ambient {
        "ekran modu yine açık"
    } else if games {
        "oyun modu yine açık"
    } else {
        "ışık modu yine kapalı"
    }
}

/// What the light is again once `change` is taken back; `None` when that changes nothing.
fn light_again(change: &(LightState, LightState)) -> Option<String> {
    let mut words = Vec::new();
    let back = restore(change);
    if back.contains(&LightAction::Power { on: false }) {
        return Some("ışık yine kapalı".into());
    }
    for action in &back {
        match action {
            LightAction::Power { .. } => {}
            LightAction::Brightness { percent } => words.push(format!("%{percent}")),
            LightAction::Color { color } => words.push(match color_name((*color).into()) {
                Some(name) => name.to_owned(),
                None => "eski renginde".to_owned(),
            }),
            LightAction::White { .. } => words.push("beyaz".to_owned()),
            _ => words.push("eski efektinde".to_owned()),
        }
    }
    if words.is_empty() && !back.is_empty() {
        words.push("açık".to_owned());
    }
    (!words.is_empty()).then(|| format!("ışık yine {}", words.join(" ve ")))
}

/// The name the table knows a colour by.
fn color_name(rgb: [u8; 3]) -> Option<&'static str> {
    const NAMES: &[&str] = &[
        "kırmızı",
        "mavi",
        "yeşil",
        "sarı",
        "turuncu",
        "mor",
        "pembe",
        "beyaz",
        "sıcak beyaz",
        "soğuk beyaz",
        "turkuaz",
        "lacivert",
        "bordo",
        "lila",
    ];
    NAMES
        .iter()
        .copied()
        .find(|name| nyx_intent::color(name) == Some(rgb))
}

// Run with the fake light, as the tests of the shell.
#[cfg(all(test, feature = "fake-light"))]
pub(crate) mod tests {
    use lantern_core::{action::Scene, engine::LinkState};

    use super::*;
    use crate::{commands_log, gate, voice::tests as speech};

    type Job = Box<dyn FnOnce() -> Result<String, String>>;

    thread_local! {
        /// The levels of dials that are no real speakers or screens; none while it is off.
        static DIALS: RefCell<Option<Vec<(Dial, i32)>>> = const { RefCell::new(None) };
        /// Every thread for commands is taken.
        pub(crate) static BUSY: Cell<bool> = const { Cell::new(false) };
        /// What commands would do on their threads.
        static JOBS: RefCell<Vec<(u64, Job)>> = const { RefCell::new(Vec::new()) };
    }

    /// Keeps `job` for [`work`] while there are fake dials, else gives it back.
    pub(crate) fn kept<J: FnOnce() -> Result<String, String> + 'static>(
        ticket: u64,
        job: J,
    ) -> Option<J> {
        if DIALS.with_borrow(Option::is_none) {
            return Some(job);
        }
        JOBS.with_borrow_mut(|jobs| jobs.push((ticket, Box::new(job))));
        None
    }

    pub(super) fn fake_dial(dial: Dial, to: &dyn Fn(i32) -> i32) -> Option<Result<i32, String>> {
        DIALS.with_borrow_mut(|dials| {
            let mut last = Err("yok".to_owned());
            for level in dials.as_mut()?.iter_mut().filter(|level| level.0 == dial) {
                level.1 = to(level.1);
                last = Ok(level.1);
            }
            Some(last)
        })
    }

    fn dials(levels: &[(Dial, i32)]) {
        DIALS.set(Some(levels.to_vec()));
    }

    fn level(dial: Dial) -> i32 {
        DIALS.with_borrow(|d| d.as_ref().unwrap().iter().find(|l| l.0 == dial).unwrap().1)
    }

    /// Does what waits for a thread and reports it as the thread would.
    fn work() {
        for (ticket, job) in JOBS.take() {
            let result = job();
            ended(ticket, &result);
            voice::finish(ticket, result);
        }
    }

    const GREEN: [u8; 3] = [0, 255, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const RED: [u8; 3] = [255, 0, 0];

    /// The app on a fake light that is connected, on, green and at 80.
    pub(crate) struct Lit(std::path::PathBuf);

    impl Lit {
        pub(crate) fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nyx-geri-{}-{label}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            App::start(&dir.join("settings.json"), false, Vec::new()).unwrap();
            until(|app| {
                let snap = app.light.snapshot();
                snap.devices.iter().any(|d| d.state == LinkState::Ready)
            });
            by_hand(vec![
                LightAction::Color {
                    color: GREEN.into(),
                },
                LightAction::Brightness { percent: 80 },
            ]);
            speech::shown();
            commands_log::recorded();
            gate::ran();
            Self(dir)
        }
    }

    impl Drop for Lit {
        fn drop(&mut self) {
            let _ = App::stop();
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn until(met: impl Fn(&App) -> bool) {
        for _ in 0..600 {
            if app::with(&met).expect("the light runs") {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{:?}", app::with(|app| app.light.snapshot().light.clone()));
    }

    /// The light as the page's own controls set it.
    fn by_hand(actions: Vec<LightAction>) {
        settle();
        let after = app::with(|app| {
            let after = foresee(app.light.snapshot().light.clone(), &actions);
            app.apply(actions);
            after
        });
        let after = after.unwrap();
        until(|app| fits(&after, &app.light.snapshot().light));
    }

    /// Waits until the light shows what it was told.
    fn settle() {
        if let Some((_, told)) = with(|j| j.told.clone()) {
            until(|app| fits(&told, &app.light.snapshot().light));
        }
        with(|j| j.told = None);
    }

    pub(crate) fn light() -> LightState {
        settle();
        app::with(|app| app.light.snapshot().light.clone()).unwrap()
    }

    fn color() -> [u8; 3] {
        match light().look {
            Some(LightAction::Color { color }) => color.into(),
            look => panic!("{look:?}"),
        }
    }

    /// Says `text` after the wake word and answers the line shown for it.
    fn say(text: &str) -> String {
        speech::hear(text);
        if app::with(|_| ()).is_some() {
            settle();
        }
        speech::shown().pop().unwrap_or_default()
    }

    fn type_in(text: &str) -> String {
        voice::typed(text, false).unwrap();
        settle();
        speech::shown().pop().unwrap_or_default()
    }

    fn make_older(by: Duration) {
        with(|j| {
            for entry in &mut j.entries {
                entry.at = entry.at.checked_sub(by).unwrap();
            }
        });
    }

    #[test]
    fn a_stopped_process_is_what_geri_al_would_meet_not_an_older_light() {
        assert!(changes("4321 numaralı süreci durdur"));
        assert!(changes("node sürecini durdur"));
        assert!(!changes("hangi portlar kullanımda"));
    }

    #[test]
    fn a_wrong_colour_is_corrected_and_taken_back_to_the_one_before_it() {
        let _lit = Lit::new("done");
        for said in [say as fn(&str) -> String, type_in] {
            said("Mavi yap.");
            assert_eq!(color(), BLUE);
            assert_eq!(said("Hayır, kırmızı yap."), "Işık rengi değiştirildi.");
            assert_eq!(color(), RED);
            assert_eq!(said("Geri al."), "Geri aldım, ışık yine yeşil.");
            assert_eq!(color(), GREEN);
            assert_eq!(light().brightness, Some(80));
            assert_eq!(said("Geri al."), NOTHING);
            assert_eq!(color(), GREEN);
        }
        // Corrected twice it still knows the first.
        say("mavi yap");
        say("hayır kırmızı");
        assert_eq!(color(), RED);
        say("yok, sarı olsun");
        assert_eq!(color(), [255, 255, 0]);
        assert_eq!(say("eski haline getir"), "Geri aldım, ışık yine yeşil.");
        assert_eq!(color(), GREEN);
    }

    #[test]
    fn each_geri_al_takes_back_one_command_more() {
        let _lit = Lit::new("steps");
        app::with(|app| {
            let scene = Scene {
                id: "aksam".into(),
                name: "Akşam".into(),
                actions: vec![
                    LightAction::Gradient {
                        colors: vec![RED.into(), BLUE.into()],
                        period_seconds: 20,
                        style: lantern_core::action::GradientStyle::Breathe,
                    },
                    LightAction::Brightness { percent: 35 },
                ],
            };
            app.light.update_settings(|s| s.scenes.push(scene)).unwrap();
        });
        let start = light();
        say("parlaklığı yüzde kırk yap");
        say("ışığı kapat");
        assert_eq!(light().power, Some(false));
        say("ışığı mavi yap");
        assert_eq!((light().power, color()), (Some(true), BLUE));
        say("akşam sahnesini aç");
        assert_eq!(light().brightness, Some(35));
        say("ışığı kıs");
        assert_eq!(light().brightness, Some(15));

        assert_eq!(say("geri al"), "Geri aldım, ışık yine %35.");
        assert_eq!(say("geri al"), "Geri aldım, ışık yine mavi ve %40.");
        assert_eq!((color(), light().brightness), (BLUE, Some(40)));
        assert_eq!(say("bunu geri al"), "Geri aldım, ışık yine kapalı.");
        assert_eq!((light().power, color()), (Some(false), GREEN));
        assert_eq!(say("yaptığını geri al"), "Geri aldım, ışık yine açık.");
        assert_eq!(say("Lütfen geri al."), "Geri aldım, ışık yine %80.");
        assert_eq!(light(), start);
        assert_eq!(say("geri al"), NOTHING);
    }

    #[test]
    fn a_correction_begins_from_the_light_before_the_wrong_command() {
        let _lit = Lit::new("base");
        say("ışığı kapat");
        say("hayır, kıs");
        assert_eq!((light().power, light().brightness), (Some(true), Some(60)));
        assert_eq!(say("geri al"), "Geri aldım, ışık yine %80.");

        say("ışığı kapat");
        // Off before and too dark to step down: the wrong colour still goes.
        say("mavi yap");
        assert_eq!(say("hayır ışığı kıs"), "Işık kapalı.");
        assert_eq!((light().power, color()), (Some(false), GREEN));

        // Something else was meant: the light is as it was, and only the other thing is left.
        dials(&[(Dial::Volume, 50)]);
        say("ışığı aç");
        say("mavi yap");
        say("hayır, sesi kıs");
        work();
        assert_eq!((color(), level(Dial::Volume)), (GREEN, 40));
        say("geri al");
        work();
        assert_eq!((color(), level(Dial::Volume)), (GREEN, 50));
        assert_eq!(speech::shown().pop().unwrap(), "Geri aldım, ses yine %50.");
    }

    #[test]
    fn what_cannot_be_taken_back_is_said_and_nothing_older_goes_for_it() {
        let _lit = Lit::new("fixed");
        say("mavi yap");
        for (text, why) in [
            ("chrome aç", "Açtığım pencereyi geri kapatamıyorum."),
            (
                "10 dakika sonra ışığı kapat",
                "Kurduğum zamanlayıcıyı geri alamam; «zamanlayıcıyı iptal et» de.",
            ),
            (
                "zamanlayıcıyı iptal et",
                "İptal ettiğim zamanlayıcıyı geri getiremem.",
            ),
            (
                "wifi'yi kapat",
                "Wi-Fi ve Bluetooth'u geri alamam, açıkça söyle.",
            ),
            ("listeme süt ekle", OTHER),
            ("Discord'u kıs", OTHER),
            ("seçileni çevir ve kopyala", OTHER),
            ("bundan sonra sinema deyince ışığı kıs", OTHER),
            ("hatırla: anahtar çekmecede", OTHER),
        ] {
            say(text);
            assert_eq!(say("geri al"), format!("{why} {BEFORE_IT}"), "{text}");
            assert_eq!(color(), BLUE, "{text}");
        }
        // Told so, the next one names what it takes back.
        assert_eq!(say("geri al"), "Geri aldım, ışık yine yeşil.");
        say("chrome aç");
        assert_eq!(say("geri al"), "Açtığım pencereyi geri kapatamıyorum.");
        crate::timer::cancel();
    }

    #[test]
    fn a_command_that_only_tells_or_fails_leaves_the_one_before_it() {
        let _lit = Lit::new("tells");
        say("mavi yap");
        say("saat kaç");
        say("müziği durdur");
        assert_eq!(say("geri al"), "Geri aldım, ışık yine yeşil.");
        say("yeşil yap");
        assert_eq!(say("geri al"), SAME);
    }

    #[test]
    fn a_question_or_one_thing_more_takes_nothing_back() {
        let _lit = Lit::new("besides");
        for text in ["yok, saat kaç", "hayır, saat kaç", "yok ya, sesi de kıs"] {
            say("ışığı mavi yap");
            say(text);
            assert_eq!(color(), BLUE, "{text}");
            say("ışığı yeşil yap");
        }
        say("ışığı mavi yap");
        gate::ran();
        say("yok ya, ışığı da kapat");
        assert_eq!(gate::ran(), [Action::Power(false)]);
        assert_eq!(light().power, Some(false));
        assert_eq!(say("geri al"), "Geri aldım, ışık yine açık.");
        assert_eq!(color(), BLUE, "the first one stayed");
    }

    #[test]
    fn a_command_of_the_extras_is_not_passed_over_for_an_older_one() {
        let lit = Lit::new("extras");
        crate::rain::start(lit.0.join("hub.json"));
        for text in [
            "yağmur uyarısını kapat",
            "ekran görüntüsü al",
            "ofis ağına bağlan",
            "kulaklığıma bağlan",
        ] {
            say("ışığı mavi yap");
            say(text);
            assert_eq!(say("geri al"), format!("{OTHER} {BEFORE_IT}"), "{text}");
            assert_eq!(color(), BLUE, "{text}");
            assert_eq!(say("geri al"), "Geri aldım, ışık yine yeşil.", "{text}");
        }
        crate::rain::stop();
        // One that failed did nothing, at once or on its thread, and one that tells changes nothing.
        dials(&[]);
        for text in [
            "ekran süresini aç",
            "ekran görüntüsü al",
            "ekran sürem ne kadar",
        ] {
            say("ışığı mavi yap");
            say(text);
            for (ticket, _) in JOBS.take() {
                ended(ticket, &Err("olmadı".into()));
            }
            assert_eq!(say("geri al"), "Geri aldım, ışık yine yeşil.", "{text}");
        }
    }

    #[test]
    fn what_a_busy_moment_kept_from_being_taken_back_can_be_the_next_time() {
        let _lit = Lit::new("busy");
        dials(&[(Dial::Volume, 50)]);
        let routine = voice::routines::Routine {
            phrase: "film zamanı".into(),
            commands: "ışığı mavi yap, sesi yüzde yirmi yap".into(),
        };
        voice::routines::set(vec![routine]);
        say("film zamanı");
        work();
        assert_eq!((color(), level(Dial::Volume)), (BLUE, 20));
        BUSY.set(true);
        let busy = "Geri aldım, ışık yine yeşil. Meşgulüm, birazdan dene.";
        assert_eq!(say("geri al"), busy);
        assert_eq!(say("geri al"), "Meşgulüm, birazdan dene.");
        BUSY.set(false);
        say("geri al");
        work();
        assert_eq!((color(), level(Dial::Volume)), (GREEN, 50));
        assert_eq!(say("geri al"), NOTHING);

        // A correction to another kind keeps the volume to be taken back as well.
        say("sesi yüzde yirmi yap");
        work();
        BUSY.set(true);
        say("hayır, ışığı mavi yap");
        BUSY.set(false);
        assert_eq!(color(), BLUE);
        say("geri al");
        say("geri al");
        work();
        assert_eq!((color(), level(Dial::Volume)), (GREEN, 50));
        voice::routines::set(Vec::new());
    }

    #[test]
    fn a_light_changed_by_hand_since_is_not_touched() {
        let _lit = Lit::new("hand");
        let yellow = [255, 255, 0];
        for change in [
            LightAction::Color {
                color: yellow.into(),
            },
            LightAction::Brightness { percent: 10 },
            LightAction::Power { on: false },
        ] {
            say("mavi yap");
            by_hand(vec![change]);
            let left = light();
            assert_eq!(say("geri al"), LIGHT_MOVED);
            assert_eq!(light(), left);
        }
        // A correction runs, and goes back only to what the hand set.
        by_hand(vec![LightAction::Color {
            color: GREEN.into(),
        }]);
        say("mavi yap");
        by_hand(vec![LightAction::Color {
            color: yellow.into(),
        }]);
        say("hayır, kırmızı yap");
        assert_eq!(color(), RED);
        assert_eq!(say("geri al"), "Geri aldım, ışık yine sarı.");
        assert_eq!(say("geri al"), LIGHT_MOVED);
        assert_eq!(color(), yellow);
    }

    #[test]
    fn a_no_that_orders_nothing_runs_nothing() {
        const NOES: &[&str] = &[
            "Hayır kapatma.",
            "Yok bir şey.",
            "Hayır.",
            "Yok.",
            "Hayır, teşekkürler.",
            "hayır sağ ol",
            "hayır mavi yapma",
            "hayır ışığı kapatma",
            "hayır, kapatma dedim",
            "yok, dokunma",
            "hayır hiçbir şey yapma",
            "hayır, gerek yok",
            "hayır böyle kalsın",
            "hayır açmayın",
            "yok geri alma",
            "hayır mavi güzel",
            "hayır kırmızıyı sevmem",
            "yok artık",
            "yanlış anladın",
        ];
        let _lit = Lit::new("noes");
        for before in ["ışığı mavi yap", "saat kaç"] {
            for text in NOES {
                say(before);
                let left = light();
                gate::ran();
                say(text);
                assert_eq!(gate::ran(), [], "{before}, {text}");
                assert_eq!(light(), left, "{before}, {text}");
            }
        }
        for text in ["Hayır kapatma.", "Yok bir şey."] {
            speech::hear("ışığı mavi yap");
            assert_eq!(say(text), "", "no word about it: {text}");
        }
    }

    #[test]
    fn sentences_of_the_music_and_the_clipboard_are_not_taken() {
        for text in [
            "geri",
            "geri sar",
            "geri dön",
            "geri git",
            "10 saniye geri sar",
            "önceki şarkı",
            "eskisi gibi değil",
            "önceki şarkıya geri al",
            "şarkıyı geri al",
            "geri aldım",
            "geri alma",
            "telefonu geri al",
            "eski",
            "son kopyaladığımı getir",
            "geri dönüşüm kutusunu aç",
        ] {
            assert!(!undoes(text), "{text}");
            assert_eq!(heard(text, false), None, "{text}");
        }
        gate::ran();
        say("geri dön");
        assert_eq!(gate::ran(), [Action::Media(Media::Previous)]);
        // And no rule, so neither a timer, a routine nor a model's answer brings one.
        for text in ["geri al", "eski haline getir", "hayır, mavi yap"] {
            assert_eq!(voice::rules(text), (false, None), "{text}");
        }
    }

    #[test]
    fn undo_is_said_in_many_ways() {
        for text in [
            "geri al onu",
            "Geri alıver.",
            "eskisi gibi yap",
            "hayır, eskisi gibi yap",
            "lütfen geri al",
        ] {
            assert!(undoes(text), "{text}");
        }
    }

    #[test]
    fn a_bare_value_keeps_the_kind_of_the_last_command() {
        let to = |rest: &str, last: Action| instead(rest, &last).map(|(action, _)| action);
        let light = || Action::Power(false);
        let chrome = || match voice::rules("chrome aç").1 {
            Some(Ok((action, _))) => action,
            other => panic!("{other:?}"),
        };
        for (rest, last, want) in [
            ("kırmızı", light(), Action::Color(RED)),
            ("kırmızı olsun", Action::Volume(10), Action::Color(RED)),
            ("mavi yap", Action::Volume(10), Action::Color(BLUE)),
            ("mavi dedim", Action::LightStep(20), Action::Color(BLUE)),
            ("sıcak beyaz", light(), Action::Color([255, 180, 107])),
            ("yüzde elli", Action::Brightness(20), Action::Brightness(50)),
            ("yüzde elli", Action::SetVolume(20), Action::SetVolume(50)),
            ("elli yap", Action::Volume(-10), Action::SetVolume(50)),
            ("%50", Action::Volume(-10), Action::SetVolume(50)),
            ("yirmi beş", Action::Screen(20), Action::SetScreen(25)),
            ("aç", light(), Action::Power(true)),
            ("kapat", Action::Power(true), Action::Power(false)),
            ("kıs", Action::LightStep(20), Action::LightStep(-20)),
            ("kıs", Action::Volume(10), Action::Volume(-10)),
            ("artır", Action::Volume(-10), Action::Volume(10)),
            ("azalt", Action::Screen(20), Action::Screen(-20)),
            (
                "kapat",
                Action::Mode(command::Mode::Game),
                Action::Mode(command::Mode::Off),
            ),
            (
                "müzik",
                Action::Mode(command::Mode::Game),
                Action::Mode(command::Mode::Music),
            ),
            // One that names its own thing is what it says.
            ("sesi kıs", light(), Action::Volume(-10)),
            (
                "ışığı yüzde elli yap",
                Action::Volume(10),
                Action::Brightness(50),
            ),
        ] {
            assert_eq!(to(rest, last.clone()), Some(want), "{rest}, {last:?}");
        }
        for name in ["steam", "steam aç"] {
            assert!(
                matches!(to(name, chrome()), Some(Action::Open(app)) if app.name == "steam"),
                "{name}"
            );
        }
        for (rest, last) in [
            ("yüzde elli", chrome()),
            ("steam", light()),
            ("böyle güzel", light()),
            ("on dakika", Action::Volume(10)),
            ("dur", light()),
            ("iptal et", light()),
        ] {
            assert_eq!(to(rest, last.clone()), None, "{rest}, {last:?}");
        }
    }

    #[test]
    fn only_the_sentence_right_after_a_command_corrects_it() {
        let _lit = Lit::new("window");
        let red = || {
            Some(Wish::Instead(
                Action::Color(RED),
                "Işık rengi değiştirildi.".into(),
            ))
        };
        say("mavi yap");
        assert!(meant("geri al") && meant("hayır, kırmızı yap"));
        assert!(!meant("yok artık daha neler") && !meant("hayır"));
        said("hayır, kırmızı yap");
        assert_eq!(heard("hayır, kırmızı yap", false), red());
        // It ran nothing here, so the next one is no longer right after it.
        said("hayır, kırmızı yap");
        assert_eq!(heard("hayır, kırmızı yap", false), None);
        assert_eq!(heard("hayır", false), None, "as ever");
        assert_eq!(heard("geri al", true), None, "in a talk, an old one");
        assert_eq!(heard("geri al", false), Some(Wish::Undo));
        assert!(!meant("geri al") && !meant("hayır, kırmızı yap"));

        say("mavi yap");
        make_older(CORRECT);
        said("hayır, kırmızı yap");
        assert_eq!(heard("hayır, kırmızı yap", false), None, "too late");
        make_older(KEEP);
        assert_eq!(say("geri al"), NOTHING, "long forgotten");

        // A question came between: its answer is no correction of what ran before.
        say("ışığı mavi yap");
        say("Vışılır pembe yap.");
        assert!(voice::asks());
        gate::ran();
        voice::typed("hayır", false).unwrap();
        assert!(!voice::asks());
        assert_eq!(gate::ran(), []);
        assert_eq!(color(), BLUE);
        say("Vışılır pembe yap.");
        voice::typed("Evet.", false).unwrap();
        assert_eq!(color(), [255, 105, 180]);
        assert_eq!(say("geri al"), "Geri aldım, ışık yine mavi.");
        for _ in 0..2 * MOST {
            say("saat kaç");
            other();
        }
        assert_eq!(with(|j| j.entries.len()), MOST);
    }

    #[test]
    fn a_timer_s_command_can_be_taken_back_but_not_corrected() {
        let _lit = Lit::new("timed");
        say("saat kaç");
        voice::run_timed("ışığı kapat");
        voice::run_timed("ışığı mavi yap");
        settle();
        said("hayır, kırmızı yap");
        assert_eq!(heard("hayır, kırmızı yap", false), None);
        assert_eq!(say("geri al"), "Geri aldım, ışık yine kapalı.");
        assert_eq!(say("geri al"), "Geri aldım, ışık yine açık.");
    }

    #[test]
    fn a_routine_is_one_entry_and_tells_what_stays() {
        let _lit = Lit::new("routine");
        let routine = |phrase: &str, commands: &str| voice::routines::Routine {
            phrase: phrase.into(),
            commands: commands.into(),
        };
        voice::routines::set(vec![
            routine("film zamanı", "ışığı mavi yap, parlaklığı yüzde yirmi yap"),
            routine("çalışıyorum", "ışığı kırmızı yap, chrome aç"),
        ]);
        say("film zamanı");
        assert_eq!((color(), light().brightness), (BLUE, Some(20)));
        assert_eq!(say("geri al"), "Geri aldım, ışık yine yeşil ve %80.");
        assert_eq!(say("geri al"), NOTHING);
        say("çalışıyorum");
        assert_eq!(
            say("geri al"),
            "Geri aldım, ışık yine yeşil. Açtığım pencereyi geri kapatamıyorum."
        );
        assert_eq!(color(), GREEN);
        // The commands of one answer of the cloud share a ticket, and those of a task its own.
        for tickets in [[7, 7], [(1 << 62) + 900, (1 << 62) + 901]] {
            plan::begin(5);
            for (ticket, action) in tickets
                .into_iter()
                .zip([Action::Color(BLUE), Action::Brightness(20)])
            {
                command::run(action, String::new(), ticket);
            }
            plan::end(5);
            settle();
            assert_eq!(say("geri al"), "Geri aldım, ışık yine yeşil ve %80.");
        }
    }

    #[test]
    fn the_volume_goes_back_to_what_it_was_before_the_wrong_command() {
        dials(&[(Dial::Volume, 70)]);
        let last = || {
            work();
            speech::shown().pop().unwrap()
        };
        say("sesi yüzde yirmi yap");
        assert_eq!(say("geri al"), RUNNING, "it has not been set yet");
        work();
        assert_eq!(level(Dial::Volume), 20);
        say("saat kaç");
        assert_eq!(say("geri al"), "Düşünüyorum…");
        assert_eq!(last(), "Geri aldım, ses yine %70.");

        say("sesi aç");
        assert_eq!(last(), "Ses %80.");
        say("hayır, kıs");
        assert_eq!(last(), "Ses %60.", "from the 70 before");
        say("hayır, yüzde elli");
        assert_eq!(last(), "Ses %50.");
        say("geri al");
        assert_eq!(last(), "Geri aldım, ses yine %70.");
        assert_eq!(say("geri al"), NOTHING);

        say("sesi kıs");
        work();
        dials(&[(Dial::Volume, 30)]);
        say("geri al");
        assert_eq!(last(), Dial::Volume.moved());
        assert_eq!(level(Dial::Volume), 30);
    }

    #[test]
    fn a_correction_that_fails_leaves_the_wrong_command_to_be_taken_back() {
        dials(&[(Dial::Volume, 70)]);
        say("sesi aç");
        work();
        say("hayır, sesi kıs");
        dials(&[]);
        work();
        dials(&[(Dial::Volume, 80)]);
        say("geri al");
        work();
        assert_eq!(level(Dial::Volume), 70);
        // One that did nothing at all is no entry.
        dials(&[]);
        say("sesi aç");
        work();
        assert_eq!(say("geri al"), NOTHING);
    }

    #[test]
    fn every_screen_goes_back_to_its_own_level() {
        let screens = [(Dial::Screen, 40), (Dial::Screen, 90)];
        dials(&screens);
        let turn = Turn::new(|now| now + 20);
        for (_, now) in screens {
            turn.to(Dial::Screen, now);
        }
        let levels = turn.seen.borrow().clone();
        assert_eq!(levels, [(Dial::Screen, 40, 60), (Dial::Screen, 90, 100)]);
        // A screen answers a step beside what it was given.
        dials(&[(Dial::Screen, 61), (Dial::Screen, 100)]);
        assert_eq!(turn_back(levels.clone()), [(Dial::Screen, Ok(90))]);
        assert_eq!(DIALS.take().unwrap(), screens);
        dials(&[(Dial::Screen, 60), (Dial::Screen, 10)]);
        let moved = Dial::Screen.moved().to_owned();
        assert_eq!(turn_back(levels), [(Dial::Screen, Err(moved))]);
        assert_eq!(
            DIALS.take().unwrap(),
            [(Dial::Screen, 40), (Dial::Screen, 10)],
            "the one nobody touched goes back"
        );
    }

    #[test]
    fn a_light_mode_is_switched_back() {
        let _lit = Lit::new("mode");
        let on = || app::with(modes).unwrap();
        let start = on();
        app::with(|app| set_modes(app, [false; 4]));
        say("oyun modunu aç");
        assert!(on()[1]);
        assert_eq!(say("geri al"), "Geri aldım, ışık modu yine kapalı.");
        assert_eq!(on(), [false; 4]);
        say("oyun modunu aç");
        say("hayır, mavi yap");
        assert_eq!((on(), color()), ([false; 4], BLUE));
        say("oyun modunu aç");
        app::with(|app| set_modes(app, [false; 4]));
        assert_eq!(say("geri al"), LIGHT_MOVED);
        app::with(|app| set_modes(app, start));
    }

    #[test]
    fn a_light_out_of_reach_keeps_the_change_for_later() {
        let lit = Lit::new("away");
        say("mavi yap");
        let settings = lit.0.join("settings.json");
        App::stop().unwrap();
        assert_eq!(say("geri al"), "Işık şu an Lantern'de.");
        App::start(&settings, false, Vec::new()).unwrap();
        until(|app| {
            let snap = app.light.snapshot();
            snap.devices.iter().any(|d| d.state == LinkState::Ready)
                && snap.light.power == Some(true)
        });
        assert_eq!(say("geri al"), "Geri aldım, ışık yine yeşil.");
    }

    #[test]
    fn the_light_is_foreseen_as_the_engine_sets_it() {
        let _lit = Lit::new("foresee");
        let fade = || LightAction::Fade {
            color: RED.into(),
            brightness: 30,
            seconds: 60,
        };
        let blue = || LightAction::Color { color: BLUE.into() };
        let steps: [&[LightAction]; 7] = [
            &[fade()],
            &[LightAction::Brightness { percent: 50 }],
            &[LightAction::Power { on: false }],
            &[blue(), LightAction::Power { on: false }],
            &[fade(), blue()],
            &[LightAction::White { kelvin: 3000 }, fade()],
            &[LightAction::Power { on: false }],
        ];
        for actions in steps {
            let before = light();
            app::with(|app| apply(app, actions.to_vec()));
            let after = light();
            let change = (settled(&before), foresee(before, actions));
            assert!(fits(&change.1, &after), "{actions:?}: {after:?}");
            app::with(|app| put_back(app, &change));
            assert!(fits(&change.0, &light()), "{actions:?} taken back");
            app::with(|app| apply(app, actions.to_vec()));
            settle();
        }
    }

    #[test]
    fn only_a_bare_no_waits_for_the_rest() {
        assert!(bare_no("Hayır.") && bare_no("hayır, öyle değil"));
        for text in ["hayır kapat", "evet", "kapat", ""] {
            assert!(!bare_no(text), "{text}");
        }
    }

    #[test]
    fn the_log_gets_the_sentences_and_nothing_is_corrected_in_it() {
        let _lit = Lit::new("log");
        commands_log::teach(&[]);
        for text in ["mavi yap", "hayır, kırmızı yap", "geri al"] {
            say(text);
        }
        use commands_log::Tier::Rule;
        let want = ["mavi yap", "hayır, kırmızı yap", "geri al"].map(|t| (t.to_owned(), Rule));
        assert_eq!(commands_log::recorded(), want);
        assert_eq!(commands_log::learned("mavi yap"), None);
        commands_log::set_on(false);
    }

    #[test]
    fn every_name_of_a_colour_is_the_table_s() {
        for name in ["yeşil", "sıcak beyaz", "lila"] {
            assert_eq!(color_name(nyx_intent::color(name).unwrap()), Some(name));
        }
        assert_eq!(color_name([1, 2, 3]), None);
    }
}
