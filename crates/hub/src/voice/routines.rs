//! The user's own spoken routines: a phrase ("çıkıyorum") and the ordinary commands it stands for
//! ("ışığı kapat, müziği durdur"). Saying exactly the phrase runs them one after another. Every
//! command is mapped by the rules alone, when it is saved and again when it runs, so neither a
//! model nor the cloud has a part in one.

use std::{cell::RefCell, collections::VecDeque};

use super::*;

/// The most routines, and the most characters and commands of one.
pub(crate) const MAX_ROUTINES: usize = 32;
const MAX_PHRASE: usize = 60;
const MAX_COMMANDS: usize = 200;
pub(crate) const MAX_ACTIONS: usize = 6;
/// A phrase of one word shorter than this is said by accident too easily.
const MIN_WORD: usize = 4;
/// Longer ones that are said in passing all the time; no phrase is made of these alone.
const COMMON: &[&str] = &[
    "acaba", "artik", "bana", "belki", "bence", "boyle", "bunu", "burada", "cunku", "daha",
    "efendim", "falan", "galiba", "gibi", "hadi", "haydi", "iste", "lutfen", "nasil", "neden",
    "nerede", "orada", "oyle", "peki", "sana", "simdi", "sonra", "sunu", "yani",
];
/// Whole answers in passing, which are said to her and to others all the time.
const PASSING: &[&str] = &[
    "anladim",
    "anlamadim",
    "biliyorum",
    "bilmem",
    "bilmiyorum",
    "bos ver",
    "bosver",
    "fark etmez",
    "istemem",
    "isterim",
    "istiyorum",
    "kalsin",
    "olmaz",
    "olsun",
    "rica ederim",
];

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Routine {
    pub phrase: String,
    pub commands: String,
}

/// A routine that runs, or the cloud's several commands: what is left of it while a command works on
/// a thread.
struct Run {
    ticket: u64,
    left: VecDeque<(Action, String)>,
    lines: Vec<String>,
    failed: bool,
    /// For the cloud's: the end says how many were done.
    count: Option<Count>,
    /// Ended by something that takes no new ticket, as a screen order.
    stopped: bool,
}

/// How the cloud's commands went so far.
#[derive(Default)]
struct Count {
    done: usize,
    not: usize,
    /// Which file was meant is asked once the others are through, as a question ends a run.
    choice: Option<paths::Choice>,
}

thread_local! {
    static ROUTINES: RefCell<Vec<Routine>> = const { RefCell::new(Vec::new()) };
    /// Each waits for a command on a thread, and [`command::later`] runs only a few of those.
    static RUNS: RefCell<Vec<Run>> = const { RefCell::new(Vec::new()) };
}

pub fn all() -> Vec<Routine> {
    ROUTINES.with_borrow(Clone::clone)
}

/// The settings page changed the routines, or they were read at the start.
pub fn set(routines: Vec<Routine>) {
    ROUTINES.set(routines);
    habit::routines_changed();
}

/// The routines in `hub.json`: an entry of the wrong shape or size, a second one of the same
/// phrase and any past the limit are left out, so they never cost the other choices.
pub fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Routine>, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    let mut kept: Vec<Routine> = Vec::new();
    for entry in value.as_array().into_iter().flatten() {
        if kept.len() == MAX_ROUTINES {
            break;
        }
        if let Ok(routine) = <Routine as serde::Deserialize>::deserialize(entry)
            && fits(&routine.phrase, &routine.commands).is_ok()
            && !kept.iter().any(|r| same(&r.phrase, &routine.phrase))
        {
            kept.push(routine);
        }
    }
    Ok(kept)
}

/// Adds a routine from the settings page, or says why it cannot.
pub fn add(routines: &mut Vec<Routine>, phrase: &str, commands: &str) -> Result<(), String> {
    let phrase = phrase.trim();
    // The wake word is not part of what is heard after it.
    let phrase = named(phrase).unwrap_or(phrase);
    let commands = commands.trim();
    fits(phrase, commands)?;
    if stops(phrase) {
        return Err(format!(
            "«{phrase}» bir durdurma ya da yanıt sözü, rutin olamaz."
        ));
    }
    if nyx_intent::fold(phrase).split(' ').next() == Some("kubra") {
        return Err("Kübra'nın adıyla başlayan bir söz rutin olamaz.".into());
    }
    let folded = nyx_intent::fold(phrase);
    if folded.split(' ').all(|word| ["hey", "nyx"].contains(&word)) {
        return Err("Benim adım rutin olamaz.".into());
    }
    if passing(phrase) {
        return Err(format!(
            "«{phrase}» konuşurken çok geçer, yanlışlıkla çalışır. Başka bir söz seç."
        ));
    }
    if routines.iter().any(|r| same(&r.phrase, phrase)) {
        return Err(format!("«{phrase}» için bir rutin zaten var."));
    }
    if orders(phrase)
        || small::asks(phrase)
        || crate::watch::parse(phrase).is_some()
        || crate::check::parse(phrase).is_some()
        || agenda::parse(phrase).is_some_and(|wish| wish.sure())
    {
        return Err(format!("«{phrase}» zaten bir komut, başka bir söz yaz."));
    }
    if routines.len() >= MAX_ROUTINES {
        return Err(format!("En çok {MAX_ROUTINES} rutin eklenebilir."));
    }
    for piece in pieces(commands) {
        if same(&piece, phrase) || routines.iter().any(|r| same(&r.phrase, &piece)) {
            return Err("Bir rutin başka bir rutini çalıştıramaz.".into());
        }
        step(&piece)?;
    }
    routines.push(Routine {
        phrase: phrase.to_owned(),
        commands: commands.to_owned(),
    });
    Ok(())
}

/// Whether both sides are there and within their bounds.
pub(crate) fn fits(phrase: &str, commands: &str) -> Result<(), String> {
    let letters = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).count();
    let pieces = pieces(commands).len();
    Err(if letters(phrase) == 0 {
        "Söyleyeceğin sözü yaz.".to_owned()
    } else if pieces == 0 {
        "Yapılacak komutları yaz.".to_owned()
    } else if phrase.chars().count() > MAX_PHRASE {
        format!("Söz en çok {MAX_PHRASE} harf olabilir.")
    } else if commands.chars().count() > MAX_COMMANDS {
        format!("Komutlar en çok {MAX_COMMANDS} harf olabilir.")
    } else if phrase.chars().chain(commands.chars()).any(breaks) {
        "Söz ve komutlar tek satır, düz yazı olmalı.".to_owned()
    } else if phrase.split_whitespace().count() == 1 && letters(phrase) < MIN_WORD {
        format!("Tek sözcük en az {MIN_WORD} harf olmalı, yoksa yanlışlıkla çalışır.")
    } else if pieces > MAX_ACTIONS {
        format!("Bir rutinde en çok {MAX_ACTIONS} komut olabilir.")
    } else {
        return Ok(());
    })
}

/// Whether what `phrase` means could be taught: it is no command, no answer and nothing said in
/// passing.
pub(crate) fn nameable(phrase: &str) -> bool {
    add(&mut Vec::new(), phrase, "ışığı aç").is_ok()
}

/// Whether `c` breaks a line or turns the direction of the text after it.
pub(crate) fn breaks(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The same words, whatever their case and punctuation, as [`commands_log::learned`] has it.
pub(super) fn same(a: &str, b: &str) -> bool {
    nyx_intent::normalize(a) == nyx_intent::normalize(b)
}

/// Whether `text` is said in passing all the time: common words, thanks, "bilmiyorum", or what goes
/// on after a command ("biraz daha", "bir saniye").
fn passing(text: &str) -> bool {
    let folded = nyx_intent::fold(text);
    let mut words = folded.split(' ').filter(|word| *word != "nyx").peekable();
    let said = words.clone().collect::<Vec<_>>().join(" ");
    words.peek().is_some() && words.all(|word| COMMON.contains(&word))
        || PASSING.contains(&said.as_str())
        || (crate::talk::ends(text) && nyx_talk::closes(text).is_none())
        || more::says(text)
        || pause::only(text)
}

/// Whether `text` stops her, answers a yes or no, tells her to be quiet, or takes back or corrects
/// what she did, which a routine of that phrase would keep from being done ever again.
fn stops(text: &str) -> bool {
    cancels(text)
        || agrees(text).is_some()
        || journal::undoes(text)
        || journal::after_no(text).is_some()
        || nyx_talk::closes(text) == Some(nyx_talk::Ending::Quiet)
        || matches!(rules(text).1, Some(Ok((Action::Stop, _))))
}

/// The commands of a list: cut at commas, but not at that of a number, and at a "ve" after the verb
/// of an order, as the one in "ateş ve su çal" belongs to the title.
pub(crate) fn pieces(commands: &str) -> Vec<String> {
    let ordered = |words: &[&str]| {
        let key = nyx_intent::key(&words.join(" "));
        let last = key.rsplit(' ').next().unwrap_or_default();
        ORDERS.iter().any(|verb| nyx_intent::key(verb) == last)
    };
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let mut pieces = Vec::new();
    let mut from = 0;
    let commas = commands.match_indices(',').map(|(at, _)| at);
    for at in commas.chain([commands.len()]) {
        let after = commands.get(at + 1..).and_then(|rest| rest.chars().next());
        if digit(commands[..at].chars().next_back()) && digit(after) {
            continue;
        }
        let mut words: Vec<&str> = Vec::new();
        for word in commands[from..at].split_whitespace() {
            if nyx_intent::fold(word) == "ve" && (words.is_empty() || ordered(&words)) {
                pieces.push(std::mem::take(&mut words).join(" "));
            } else {
                words.push(word);
            }
        }
        pieces.push(words.join(" "));
        from = (at + 1).min(commands.len());
    }
    pieces.retain(|piece| piece.chars().any(char::is_alphanumeric));
    pieces
}

/// The command `piece` is and its reply, as the rules have it in [`known`], or why it cannot be in
/// a routine.
pub(crate) fn step(piece: &str) -> Result<(Action, String), String> {
    use nyx_kubra::Action as Kubra;
    let no = |why: &str| Err(format!("«{piece}»: {why}"));
    if crate::kubra::named(piece) {
        return no("Kübra'nın işleri rutinde çalışmaz.");
    }
    if crate::screen::goal(piece).is_some() || crate::screen::question(piece) {
        return no("ekran görevleri rutinde çalışmaz.");
    }
    // Before the rules, as in [`take`].
    if document::ask(piece, Trigger::Listen).is_some() {
        return no(NO_FILES);
    }
    if memory::parse(piece).is_some()
        || nyx_talk::translation(piece).is_some()
        || crate::watch::parse(piece).is_some()
        || crate::check::parse(piece).is_some()
        || crate::extras::taken(piece)
        || agenda::parse(piece).is_some_and(|wish| wish.sure() || !does(piece))
        || errands(piece)
    {
        return no("bu komut rutinde çalışmaz.");
    }
    if let Some(ask) = nyx_weather::ask(piece) {
        return Ok((Action::Weather(ask), String::new()));
    }
    let (delayed, ruled) = rules(piece);
    let (action, reply) = match calculated(piece, ruled) {
        Some(Ok(found)) => found,
        Some(Err(command::WHICH_LIST)) => return no("çalma listesinin adını da yaz."),
        Some(Err(why)) => return no(why),
        None if delayed => return no(TIMED_MISS),
        None => match site::heard(piece, &sites()) {
            Some(url) => (Action::Site(url), SITE_REPLY.to_owned()),
            None if paths::heard(piece).is_some() => return no(NO_FILES),
            None => {
                return no(match nyx_kubra::rules::parse(piece) {
                    Some(Kubra::Shutdown | Kubra::Restart | Kubra::Sleep | Kubra::Lock) => {
                        "bilgisayar rutinle kapatılamaz, yeniden başlatılamaz ya da kilitlenemez."
                    }
                    _ => "bu komutu anlamadım. Komutları virgülle ayır.",
                });
            }
        },
    };
    match refused(&action) {
        Some(why) => no(why),
        None => Ok((action, reply)),
    }
}

const NO_FILES: &str = "dosya ve klasör komutları rutinde çalışmaz.";

/// Why `action` has no place in a routine: it cuts something off or may ask back.
fn refused(action: &Action) -> Option<&'static str> {
    match action {
        Action::Radio(_, false) => Some("Wi-Fi ve Bluetooth rutinle kapatılamaz."),
        Action::Path(_) => Some(NO_FILES),
        Action::Stop => Some("durdurma sözü rutinde çalışmaz."),
        Action::Later(_, action) => refused(action),
        Action::App(apps) if apps.len() > 1 => Some("birden çok program uyuyor, adını tam yaz."),
        Action::Power(_)
        | Action::Color(_)
        | Action::Brightness(_)
        | Action::LightStep(_)
        | Action::Screen(_)
        | Action::SetScreen(_)
        | Action::Radio(_, true)
        | Action::CancelTimers
        | Action::Scene(_)
        | Action::Mode(_)
        | Action::Media(_)
        | Action::Volume(_)
        | Action::SetVolume(_)
        | Action::Open(_)
        | Action::App(_)
        | Action::Site(_)
        | Action::Search(..)
        | Action::Playlist(_)
        | Action::Weather(_)
        | Action::Calc(_)
        | Action::Time => None,
    }
}

/// The commands of the routine `text` is. A stop word is none, even one written into `hub.json`.
fn find(text: &str) -> Option<String> {
    let commands = ROUTINES.with_borrow(|all| {
        let routine = all.iter().find(|r| same(&r.phrase, text))?;
        Some(routine.commands.clone())
    })?;
    (!stops(text)).then_some(commands)
}

pub(crate) fn has(text: &str) -> bool {
    find(text).is_some()
}

/// [`commands_log::learned`], unless `text` is a routine, which goes before a correction.
pub(super) fn learned(text: &str) -> Option<String> {
    if has(text) {
        commands_log::answered();
        return None;
    }
    commands_log::learned(text)
}

/// Runs the routine `text` is; `false` when it is none.
pub(super) fn run(text: &str) -> bool {
    let Some(commands) = find(text) else {
        return false;
    };
    let mut steps = Vec::new();
    let mut lines = Vec::new();
    for piece in pieces(&commands) {
        match step(&piece) {
            Ok((action, reply)) => steps.push((piece, action, reply)),
            Err(why) => lines.push(why),
        }
    }
    outdate();
    // Without the wake word it does no more than its commands would.
    if !steps
        .iter()
        .all(|(piece, action, _)| permitted(piece, action))
    {
        show(NyxState::Error, NEEDS_NAME, true);
        return true;
    }
    keep(Role::User, text);
    if steps.is_empty() {
        missed(text, &lines.join(" "));
        return true;
    }
    let actions: Vec<Action> = steps.iter().map(|(_, action, _)| action.clone()).collect();
    commands_log::record(text, Tier::Rule, &actions);
    go_on_with(Run {
        ticket: with(|s| s.ticket),
        left: steps.into_iter().map(|(_, a, reply)| (a, reply)).collect(),
        failed: !lines.is_empty(),
        lines,
        count: None,
        stopped: false,
    });
    true
}

/// Runs the cloud's `actions` one after another, so none is refused for too many at once, and tells
/// at the end how many were done and why the others were not.
pub(super) fn several(actions: Vec<Action>) {
    let ticket = with(|s| {
        s.ticket += 1;
        s.ticket
    });
    go_on_with(Run {
        ticket,
        left: actions.into_iter().map(|a| (a, DONE.to_owned())).collect(),
        lines: Vec::new(),
        failed: false,
        count: Some(Count::default()),
        stopped: false,
    });
}

const DONE: &str = "Tamam.";
const ONE_AT_A_TIME: &str = "Bir dosyayı daha soramadım, onu ayrıca söyle.";

/// A new sentence, or the listen for one, ends what still waits, as a sentence does a task.
pub(super) fn stop() {
    RUNS.with_borrow_mut(|runs| runs.iter_mut().for_each(|run| run.stopped = true));
}

/// Does what is left of `run` until a command works on a thread, whose end [`finished`] takes, or
/// tells how all of it went. One that fails does not keep the others from running.
fn go_on_with(mut run: Run) {
    while let Some((action, reply)) = run.left.pop_front() {
        match command::run(action, reply, run.ticket) {
            Outcome::Done(line) => run.add(Ok(line)),
            Outcome::Failed(why) => run.add(Err(why)),
            Outcome::Running => {
                shown(Outcome::Running);
                return RUNS.with_borrow_mut(|runs| runs.push(run));
            }
        }
    }
    let line = run.line();
    let choice = run.count.as_mut().and_then(|count| count.choice.take());
    if let Some(choice) = choice.filter(|_| with(|s| s.ticket) == run.ticket) {
        ask_choice(choice);
        // Told once the question is answered.
        if run.failed {
            timed_failure(line);
        }
        return;
    }
    ended(run.ticket, if run.failed { Err(line) } else { Ok(line) });
}

/// Goes on with the routine whose command of `ticket` ended; any other result comes back. A new
/// sentence or a cancel meanwhile ends it, as it does a task, and what was not done is told.
pub(super) fn finished(
    ticket: u64,
    result: Result<String, String>,
) -> Option<Result<String, String>> {
    let run = RUNS.with_borrow_mut(|runs| {
        let at = runs.iter().position(|run| run.ticket == ticket)?;
        Some(runs.swap_remove(at))
    });
    let Some(mut run) = run else {
        return Some(result);
    };
    // A routine holds no command that asks which file.
    let choice = run
        .count
        .as_mut()
        .and_then(|c| Some((c, paths::choice(ticket)?)));
    match choice {
        Some((count, choice)) if count.choice.is_none() => count.choice = Some(choice),
        Some(_) => run.add(Err(ONE_AT_A_TIME.into())),
        None => run.add(result),
    }
    if run.left.is_empty() || (!run.stopped && with(|s| s.ticket) == ticket) {
        go_on_with(run);
    } else {
        let left = run.left.len();
        let rest = if run.count.is_some() {
            format!("Yarıda kaldı, {left} komut yapılmadı.")
        } else {
            format!("Rutin yarıda kaldı, {left} komut yapılmadı.")
        };
        let line = if run.failed {
            run.line()
        } else {
            String::new()
        };
        let line = format!("{line} {rest}").trim().to_owned();
        if with(|s| s.ticket) == run.ticket {
            why::or(why::told(&line));
        } else {
            why::late(why::told(&line));
        }
        timed_result(NyxState::Error, line);
    }
    None
}

impl Run {
    /// Keeps what came of a command; the same "Tamam." is said once.
    fn add(&mut self, result: Result<String, String>) {
        self.failed |= result.is_err();
        if let Some(count) = &mut self.count {
            match &result {
                Ok(line) => {
                    count.done += 1;
                    // The count says it.
                    if line == DONE {
                        return;
                    }
                }
                Err(_) => count.not += 1,
            }
        }
        let (Ok(line) | Err(line)) = result;
        if !self.lines.contains(&line) {
            self.lines.push(line);
        }
    }

    /// All that came of it so far, after how many were done.
    fn line(&self) -> String {
        let count = self
            .count
            .as_ref()
            .map(|count| match (count.done, count.not) {
                (done, 0) => format!("Tamam, {done} komutu yaptım."),
                (0, not) => format!("{not} komutu yapamadım."),
                (done, not) => format!("{done} komutu yaptım, {not} komutu yapamadım."),
            });
        let lines = self.lines.iter().cloned();
        count.into_iter().chain(lines).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{super::tests::shown, *};
    use crate::command::{Media, Site};

    pub(crate) fn fresh(routines: &[(&str, &str)]) {
        with(|s| *s = Speech::default());
        RUNS.take();
        set(routines
            .iter()
            .map(|(phrase, commands)| Routine {
                phrase: (*phrase).into(),
                commands: (*commands).into(),
            })
            .collect());
        commands_log::recorded();
        gate::ran();
        shown();
    }

    fn refusal(phrase: &str, commands: &str) -> String {
        let mut routines = all();
        let why = add(&mut routines, phrase, commands).expect_err(phrase);
        assert_eq!(routines, all(), "a refused one is not kept");
        why
    }

    #[test]
    fn a_phrase_and_its_commands_are_kept() {
        fresh(&[]);
        let mut routines = Vec::new();
        for (phrase, commands) in [
            ("çıkıyorum", "ışığı kapat, müziği durdur"),
            ("Nyx, uyuyorum", "Işığı kapat ve müziği durdur."),
            ("eve geldim", "ışığı mavi yap, spotify'dan ateş ve su çal"),
            ("günaydın", "hava nasıl, saat kaç, sitemi aç"),
            ("iyi geceler", "10 dakika ve 30 saniye sonra ışığı kapat"),
        ] {
            assert_eq!(add(&mut routines, phrase, commands), Ok(()), "{phrase}");
        }
        assert_eq!(routines[1].phrase, "uyuyorum", "heard without her name");
    }

    #[test]
    fn a_routine_opens_an_installed_program_by_its_whole_name() {
        fresh(&[("oyun zamanı", "ışığı kapat, Rocket League'i aç")]);
        let apps = crate::apps::install(&["Rocket League", "Blender 4.2", "Blender 3.6"]);
        let mut routines = Vec::new();
        let commands = "ışığı kapat, Rocket League'i aç";
        assert_eq!(add(&mut routines, "maç başlıyor", commands), Ok(()));
        let why = refusal("çizim yapacağım", "Blender'ı aç");
        assert!(why.contains("birden çok program"), "{why}");
        assert!(run("oyun zamanı"));
        let game = Action::App(vec![apps[0].clone()]);
        assert_eq!(gate::ran(), [Action::Power(false), game]);
    }

    #[test]
    fn what_cannot_be_a_routine_is_refused_with_the_reason() {
        fresh(&[("çıkıyorum", "ışığı kapat")]);
        let good = "ışığı kapat";
        for (phrase, commands, why) in [
            (" ", good, "sözü yaz"),
            ("…", good, "sözü yaz"),
            ("eve geldim", "", "komutları yaz"),
            ("eve geldim", " , ve ,", "komutları yaz"),
            (&"a".repeat(61), good, "60"),
            ("eve geldim", &"a".repeat(201), "200"),
            ("eve\ngeldim", good, "tek satır"),
            ("çık", good, "en az 4"),
            ("dur", good, "en az 4"),
            ("kapan", good, "durdurma"),
            ("iptal et", good, "durdurma"),
            ("vazgeç", good, "durdurma"),
            ("tamam", good, "durdurma"),
            ("yeter", good, "durdurma"),
            ("geri al", good, "durdurma"),
            ("Eski haline getir.", good, "durdurma"),
            ("hayır, mavi yap", good, "durdurma"),
            ("yok, kapatma", good, "durdurma"),
            ("Kübra geldim", good, "Kübra"),
            ("hey Nyx", good, "Benim adım"),
            ("peki", good, "çok geçer"),
            ("bunu geri al", good, "durdurma"),
            ("bilmiyorum", good, "çok geçer"),
            ("Sağ ol!", good, "çok geçer"),
            ("çok teşekkür ederim", good, "çok geçer"),
            ("istemem", good, "çok geçer"),
            ("kalsın", good, "çok geçer"),
            ("fark etmez", good, "çok geçer"),
            ("biraz daha", good, "çok geçer"),
            ("bir saniye", good, "çok geçer"),
            ("ne dedin", good, "zaten bir komut"),
            ("ne kadar kaldı", good, "zaten bir komut"),
            ("yardım", good, "zaten bir komut"),
            ("şimdi nasıl", good, "çok geçer"),
            ("Çıkıyorum!", good, "zaten var"),
            ("ışığı aç", good, "zaten bir komut"),
            ("saat kaç", good, "zaten bir komut"),
            ("hava nasıl", good, "zaten bir komut"),
            ("sistem durumu", good, "zaten bir komut"),
            ("hatırla kediyi", good, "zaten bir komut"),
            ("yarın 10'da toplantıyı hatırlat", good, "zaten bir komut"),
            ("eve geldim", "ışığı kapat, çıkıyorum", "başka bir rutini"),
            ("eve geldim", "eve geldim", "başka bir rutini"),
            (
                "eve geldim",
                "ışığı aç, kahve yap",
                "«kahve yap»: bu komutu anlamadım",
            ),
            ("eve geldim", "ışığı ve müziği kapat", "anlamadım"),
            ("eve geldim", "ışığı kapatma", "anlamadım"),
            ("eve geldim", "Kübra bilgisayarı kapat", "Kübra"),
            ("eve geldim", "bilgisayarı kapat", "bilgisayar rutinle"),
            (
                "eve geldim",
                "bilgisayarı yeniden başlat",
                "bilgisayar rutinle",
            ),
            ("eve geldim", "ekranda not defterini aç", "ekran görevleri"),
            ("eve geldim", "wifi kapat", "Wi-Fi"),
            ("eve geldim", "bluetooth kapat", "Wi-Fi"),
            ("eve geldim", "5 dakika sonra wifi kapat", "Wi-Fi"),
            (
                "eve geldim",
                "masaüstünde raporlar klasörü oluştur",
                "dosya ve klasör",
            ),
            ("eve geldim", "indirilenler klasörünü aç", "dosya ve klasör"),
            (
                "eve geldim",
                "ışığı kapat, notlar dosyasını özetle",
                "dosya ve klasör",
            ),
            ("notlar dosyasını özetle", good, "zaten bir komut"),
            ("eve geldim", "çalma listemi çal", "listesinin adını"),
            ("eve geldim", "ışığı kapat, dur", "durdurma sözü"),
            (
                "eve geldim",
                "yarın 10'da toplantıyı hatırlat",
                "rutinde çalışmaz",
            ),
            ("eve geldim", "hatırla kediyi", "rutinde çalışmaz"),
            (
                "eve geldim",
                "merhaba ingilizceye çevir",
                "rutinde çalışmaz",
            ),
            ("eve geldim", &"saat kaç,".repeat(7), "en çok 6"),
        ] {
            let said = refusal(phrase, commands);
            assert!(said.contains(why), "{phrase:?} {commands:?}: {said}");
        }
        let many: Vec<(String, &str)> = (0..32).map(|n| (format!("rutin {n}"), good)).collect();
        let many: Vec<(&str, &str)> = many.iter().map(|(p, c)| (p.as_str(), *c)).collect();
        fresh(&many);
        assert!(refusal("eve geldim", good).contains("32"));
        assert!(gate::ran().is_empty(), "saving runs nothing");
        fresh(&[]);
    }

    #[test]
    fn a_list_is_cut_between_its_commands_only() {
        for (list, cut) in [
            (
                "ışığı kapat, müziği durdur",
                &["ışığı kapat", "müziği durdur"][..],
            ),
            (
                "ışığı aç ve saat kaç, ve sesi kıs,",
                &["ışığı aç", "saat kaç", "sesi kıs"],
            ),
            ("ateş ve su çal", &["ateş ve su çal"]),
            ("1,5 dolar kaç lira", &["1,5 dolar kaç lira"]),
            ("ışığı ve müziği kapat", &["ışığı ve müziği kapat"]),
            ("", &[]),
        ] {
            assert_eq!(pieces(list), cut, "{list}");
        }
    }

    #[test]
    fn the_commands_run_in_order_and_every_result_is_said() {
        fresh(&[("çıkıyorum", "sesi yüzde 20 yap, ışığı kapat ve saat kaç")]);
        respond("Çıkıyorum.", Trigger::Wake);
        assert_eq!(gate::ran(), [Action::SetVolume(20)], "one at a time");
        let ticket = with(|s| s.ticket);
        shown();
        finish(ticket, Ok("Ses %20.".into()));
        assert_eq!(gate::ran(), [Action::Power(false), Action::Time]);
        let line = shown().join("|");
        // No light in a test: it is said, and the rest still runs.
        for part in ["Ses %20.", "Işık", "Saat "] {
            assert!(line.contains(part), "{line}");
        }
        assert_eq!(mood(), Some(NyxState::Error));
        assert_eq!(
            commands_log::recorded(),
            [("Çıkıyorum.".into(), Tier::Rule)],
            "logged once, as heard"
        );
        // Anything more or less than the phrase is not it.
        for text in ["Ben çıkıyorum.", "çıkıyor"] {
            respond(text, Trigger::Wake);
            assert!(gate::ran().is_empty(), "{text}");
        }
        fresh(&[]);
        respond("Çıkıyorum.", Trigger::Wake);
        assert!(gate::ran().is_empty(), "none without the user's own");
    }

    #[test]
    fn a_stop_ends_the_rest_and_says_so() {
        fresh(&[("çıkıyorum", "sesi yüzde 20 yap, ışığı kapat, müziği durdur")]);
        respond("çıkıyorum", Trigger::Wake);
        let ticket = with(|s| s.ticket);
        respond("dur", Trigger::Wake);
        gate::ran();
        shown();
        finish(ticket, Ok("Ses %20.".into()));
        assert!(gate::ran().is_empty());
        assert!(shown().join("|").contains("2 komut yapılmadı"));
        assert!(RUNS.take().is_empty());
        fresh(&[]);
    }

    #[test]
    fn a_screen_order_or_the_button_ends_the_rest_too() {
        for interrupt in [|| respond("Ekranda not defterini aç", Trigger::Listen), mic] {
            fresh(&[("çıkıyorum", "sesi yüzde 20 yap, ışığı kapat")]);
            respond("çıkıyorum", Trigger::Wake);
            let ticket = with(|s| s.ticket);
            // Neither of them takes a new ticket.
            with(|s| s.mood = None);
            interrupt();
            assert_eq!(with(|s| s.ticket), ticket);
            gate::ran();
            // What waits for a free pill is told at once here.
            with(|s| s.mood = None);
            shown();
            finish(ticket, Ok("Ses %20.".into()));
            assert!(gate::ran().is_empty());
            assert!(shown().join("|").contains("1 komut yapılmadı"));
        }
        fresh(&[]);
    }

    #[test]
    fn the_hotkey_ends_the_rest_as_soon_as_it_is_pressed() {
        for question in [false, true] {
            fresh(&[("çıkıyorum", "sesi yüzde 20 yap, ışığı kapat")]);
            respond("çıkıyorum", Trigger::Wake);
            let ticket = with(|s| s.ticket);
            if question {
                ask_user("ışığı ayarla", "Hangi ışık?");
            }
            heard(0, Event::State(State::Listening));
            gate::ran();
            shown();
            finish(ticket, Ok("Ses %20.".into()));
            assert!(gate::ran().is_empty(), "question {question}");
            assert!(shown().is_empty(), "nothing is said into the microphone");
            let told = with(|s| s.held.iter().any(|(_, l)| l.contains("1 komut yapılmadı")));
            assert!(told, "but once the listen is over");
        }
        // Her own echo is no press.
        fresh(&[("çıkıyorum", "sesi yüzde 20 yap, ışığı kapat")]);
        respond("çıkıyorum", Trigger::Wake);
        wake(true);
        heard(0, Event::State(State::Listening));
        gate::ran();
        finish(with(|s| s.ticket), Ok("Ses %20.".into()));
        assert_eq!(gate::ran(), [Action::Power(false)]);
        fresh(&[]);
    }

    #[test]
    fn a_timer_s_result_waits_for_a_routine_and_neither_is_lost() {
        fresh(&[("çıkıyorum", "sesi yüzde 20 yap, saat kaç")]);
        respond("çıkıyorum", Trigger::Wake);
        let ticket = with(|s| s.ticket);
        shown();
        act_timed(Action::Time, String::new());
        assert!(shown().is_empty() && holding());
        finish(ticket, Ok("Ses %20.".into()));
        let ran = [Action::SetVolume(20), Action::Time, Action::Time];
        assert_eq!(gate::ran(), ran, "the routine went on");
        assert!(shown().join("|").starts_with("Ses %20. Saat "));
        assert!(holding(), "the routine's end is read first");
        show(NyxState::Idle, "", false);
        shown();
        say_held();
        assert_eq!(shown().len(), 1);
        assert!(!holding(), "told once");
        fresh(&[]);
    }

    #[test]
    fn a_delayed_command_of_a_routine_is_set_and_the_others_run() {
        fresh(&[("iyi geceler", "10 dakika sonra ışığı kapat, saat kaç")]);
        respond("iyi geceler", Trigger::Wake);
        let ran = gate::ran();
        let later = Action::Later(Duration::from_secs(600), Box::new(Action::Power(false)));
        assert_eq!(ran, [later, Action::Time]);
        let line = shown().join("|");
        assert!(
            line.contains("sonra yapacağım") && line.contains("Saat "),
            "{line}"
        );
        assert_eq!(crate::timer::cancel().0, 1);
        fresh(&[]);
    }

    #[test]
    fn a_routine_runs_beside_a_screen_task() {
        fresh(&[("çıkıyorum", "sesi yüzde 20 yap, saat kaç")]);
        crate::screen::run_for_test(true);
        task_line("3/15 · kaydır", false);
        respond("çıkıyorum", Trigger::Wake);
        task_line("4/15 · kaydır", false);
        assert!(busy(), "the routine's command is still waited for");
        finish(with(|s| s.ticket), Ok("Ses %20.".into()));
        assert_eq!(gate::ran(), [Action::SetVolume(20), Action::Time]);
        assert!(shown().join("|").contains("Ses %20. Saat "));
        assert!(crate::screen::acts(), "the task goes on");
        crate::screen::run_for_test(false);
        fresh(&[]);
    }

    #[test]
    fn marks_that_turn_or_break_the_text_are_refused() {
        fresh(&[]);
        for mark in ['\u{202e}', '\u{2066}', '\u{200f}', '\u{2028}', '\t', '\0'] {
            let why = refusal(&format!("eve{mark}geldim"), "ışığı kapat");
            assert!(why.contains("tek satır"), "{mark:?}: {why}");
            refusal("eve geldim", &format!("ışığı{mark}kapat"));
        }
    }

    #[test]
    fn a_routine_goes_before_a_correction_and_small_talk() {
        fresh(&[("günaydın", "sesi kıs"), ("Zurna", "müziği aç")]);
        let quieter = [Action::Volume(-10)];
        let music = [Action::Media(Media::Play)];
        respond("Günaydın", Trigger::Wake);
        assert_eq!(gate::ran(), quieter);
        commands_log::teach(&[("günaydın", "saat kaç"), ("zuna", "zurna")]);
        respond("Günaydın", Trigger::Wake);
        assert_eq!(gate::ran(), quieter);
        commands_log::recorded();
        // What a correction gives may be a routine, and the log keeps what was heard.
        respond("Zuna", Trigger::Wake);
        assert_eq!(gate::ran(), music);
        assert_eq!(commands_log::recorded(), [("Zuna".into(), Tier::Rule)]);
        respond("Zurna", Trigger::Wake);
        assert_eq!(commands_log::recorded(), [("Zurna".into(), Tier::Rule)]);
        commands_log::set_on(false);
        gate::ran();
        respond("Zurna", Trigger::Wake);
        assert_eq!(gate::ran(), music, "with the log off");
        fresh(&[]);
    }

    #[test]
    fn a_stop_word_and_an_answer_stay_what_they_are() {
        // Written into hub.json by hand.
        fresh(&[
            ("iptal et", "sesi kıs"),
            ("evet", "sesi kıs"),
            ("mavi olsun", "sesi kıs"),
            ("geri al", "sesi kıs"),
        ]);
        for text in ["İptal et", "evet", "Geri al."] {
            respond(text, Trigger::Listen);
            assert!(!gate::ran().contains(&Action::Volume(-10)), "{text}");
        }
        ask_user("ışıkları yap", "Hangi renk?");
        follow_up("mavi olsun");
        assert!(!gate::ran().contains(&Action::Volume(-10)));
        fresh(&[]);
    }

    #[test]
    fn a_command_no_longer_allowed_is_told_and_the_others_run() {
        fresh(&[
            ("çıkıyorum", "wifi kapat, kahve yap, sesi kıs"),
            ("eve geldim", "kahve yap"),
        ]);
        respond("çıkıyorum", Trigger::Wake);
        assert_eq!(gate::ran(), [Action::Volume(-10)]);
        let ticket = with(|s| s.ticket);
        shown();
        finish(ticket, Ok("Ses %40.".into()));
        let line = shown().join("|");
        for part in ["«wifi kapat»", "«kahve yap»", "Ses %40."] {
            assert!(line.contains(part), "{line}");
        }
        respond("eve geldim", Trigger::Wake);
        assert!(gate::ran().is_empty());
        assert!(shown().join("|").contains("«kahve yap»"));
        fresh(&[]);
    }

    #[test]
    fn without_the_wake_word_a_routine_does_no_more_than_its_commands_would() {
        fresh(&[
            ("iyi geceler", "sesi kıs"),
            ("eve geldim", "sesi kıs, lofi çal"),
        ]);
        go_on("İyi geceler.");
        assert_eq!(gate::ran(), [Action::Volume(-10)]);
        shown();
        go_on("Eve geldim.");
        assert!(gate::ran().is_empty());
        assert!(shown().join("|").contains(NEEDS_NAME));
        respond("Eve geldim.", Trigger::Wake);
        finish(with(|s| s.ticket), Ok("Ses %40.".into()));
        let lofi = Action::Search(Site::Spotify, "lofi".into());
        assert_eq!(gate::ran(), [Action::Volume(-10), lofi]);
        fresh(&[]);
    }

    #[test]
    fn a_broken_list_costs_neither_the_good_ones_nor_the_other_choices() {
        let read = |routines: serde_json::Value| {
            let file = serde_json::json!({"city": "Bursa", "routines": routines});
            let prefs: HubPrefs = serde_json::from_value(file).unwrap();
            assert_eq!(prefs.city, "Bursa");
            prefs.routines
        };
        for broken in [
            serde_json::json!(null),
            serde_json::json!("x"),
            serde_json::json!({"phrase": "x"}),
        ] {
            assert!(read(broken).is_empty());
        }
        let good = serde_json::json!({"phrase": "eve geldim", "commands": "ışığı aç"});
        let kept = read(serde_json::json!([
            7,
            {"phrase": "çıkıyorum"},
            {"phrase": "a".repeat(5000), "commands": "ışığı aç"},
            {"phrase": "çıkıyorum", "commands": "saat kaç,".repeat(9)},
            good,
            {"phrase": "Eve geldim!", "commands": "ışığı kapat"},
        ]));
        assert_eq!(serde_json::json!(kept), serde_json::json!([good]));
        let many: Vec<_> = (0..100)
            .map(|n| serde_json::json!({"phrase": format!("rutin {n}"), "commands": "ışığı aç"}))
            .collect();
        assert_eq!(read(many.into()).len(), MAX_ROUTINES);
    }
}
