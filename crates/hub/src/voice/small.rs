//! Small things said to Nyx about herself: "tekrar et", "daha yavaş konuş",
//! "ne kadar kaldı", "5 dakika ekle", "neler yapabilirsin". They are looked for only in what the user
//! says or types, so no routine, timer, model or page can bring one.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

use super::*;

/// How long what she said can be repeated; later nobody means it any more.
const FRESH: Duration = Duration::from_secs(10 * 60);
const NOTHING: &str = "Az önce bir şey söylemedim.";
/// What every form of "zamanlayıcı" begins with.
const TIMER: &str = "zamanlayici";
/// The names of the timers in the order they end; no more wait at once.
const NTH: [&str; timer::MAX_WAITING] = [
    "birinci",
    "ikinci",
    "üçüncü",
    "dördüncü",
    "beşinci",
    "altıncı",
    "yedinci",
    "sekizinci",
];
/// The most of them told at once.
const TOLD: usize = 3;
const NO_TIMER: &str = "Çalışan zamanlayıcı yok.";
/// How many examples one answer says, and how many more the island shows beside them.
const SPOKEN: usize = 3;
const SHOWN: usize = 3;
/// About as many characters as the five lines of the pill hold.
const FITS: usize = 180;

/// Whether the light can be reached at all.
fn light() -> bool {
    app::with(|app| !app.light.snapshot().devices.is_empty()).unwrap_or(false)
}

fn talk_ready() -> bool {
    with(|s| s.talk && s.brain)
}

fn folders() -> bool {
    !paths::roots().is_empty()
}

fn city() -> bool {
    !weather::city().is_empty()
}

fn always() -> bool {
    true
}

type Example = (&'static str, fn() -> bool);

/// What can be said to her, and whether it works on this computer with the settings as they are.
/// Neighbours are of different kinds, as they are told together.
const EXAMPLES: &[Example] = &[
    ("ışıkları mor yap", light),
    ("yarın 10'da toplantıyı hatırlat", always),
    ("bu şarkı ne", song::on),
    ("sesi yüzde 40 yap", always),
    ("yarın yağmur yağacak mı", city),
    ("listeme süt ekle", always),
    ("sistem durumu", always),
    ("20 dakika sonra müziği durdur", always),
    ("notlar dosyasını özetle", || talk_ready() && folders()),
    ("250'nin yüzde 18'i kaç", always),
    ("ışıkları kıs", light),
    ("YouTube'da lofi ara", always),
    ("hatırla: anahtar çekmecede", memory::on),
    ("yılbaşına kaç gün kaldı", always),
    ("günaydın'ı almancaya çevir", talk_ready),
    ("brifing ver", always),
    ("nerede kalmıştım", folders),
    ("kopya dosyaları bul", folders),
    ("100 dolar kaç lira", always),
    ("daha yavaş konuş", crate::speech::enabled),
    ("ekran parlaklığını artır", always),
    ("sonraki şarkı", always),
    ("saat kaç", always),
    ("neden yapmadın", always),
];
/// How far one "daha yavaş konuş" moves her tempo, in percent of the normal one.
const STEP: i16 = 15;
const PACED: &str = "Tamam, bundan sonra böyle konuşuyorum.";
const NO_VOICE: &str = "Sesli yanıt kapalı, Ayarlar'dan açabilirsin.";
const PRIVATE: &str = "Son söylediğim özeldi, aklımda tutmadım.";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Repeat,
    Pace(Pace),
    /// How long the timers still wait.
    Left,
    /// One of them is to wait so many seconds longer, or less.
    Shift(i64, Which),
    Help,
}

/// The timer meant, counted from the soonest.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Which {
    /// The one there is.
    Only,
    Nth(usize),
    Last,
}

/// How fast she is to speak from now on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pace {
    Slower,
    Faster,
    Normal,
}

/// What she said last, only in memory.
struct Spoken {
    state: NyxState,
    /// `None` for what is kept nowhere: Kübra's, a file's or beside a password.
    line: Option<String>,
    /// It is a translation the user asked for, which is said again as it is.
    as_is: bool,
    /// The part of it she says, when it is not all; empty for a line only shown.
    aloud: Option<String>,
    /// It asks something.
    question: bool,
    at: Instant,
}

thread_local! {
    static LAST: RefCell<Option<Spoken>> = const { RefCell::new(None) };
    /// A line about to be shown that must not be repeated.
    static SECRET: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Where among the [`EXAMPLES`] that work the next answer begins.
    static NEXT: Cell<usize> = const { Cell::new(0) };
}

/// Notes an answer the island is given.
pub(super) fn answered(state: NyxState, line: &str) {
    if matches!(state, NyxState::Happy | NyxState::Error) && !line.is_empty() {
        note(state, line, false);
    }
}

/// Notes a question she asks.
pub(super) fn questioned(line: &str) {
    note(NyxState::Happy, line, true);
}

fn note(state: NyxState, line: &str, question: bool) {
    // A timer's result may be told together with it.
    let secret = SECRET.with_borrow_mut(|s| s.take_if(|s| line.contains(s.as_str())).is_some());
    let as_is = crate::english::stays(line);
    let line = (!secret && !nyx_memory::looks_secret(line))
        .then(|| crate::english::reply(line).into_owned());
    LAST.set(Some(Spoken {
        state,
        line,
        as_is,
        aloud: None,
        question,
        at: Instant::now(),
    }));
}

/// Whether `line`, shown only later, may be kept.
pub(super) fn keeps(line: &str) -> bool {
    let secret = SECRET.with_borrow(|s| s.as_ref().is_some_and(|s| line.contains(s.as_str())));
    !secret && !nyx_memory::looks_secret(line)
}

/// `line`, shown next, is Kübra's or a file's: it is said once and never again.
pub(crate) fn secret(line: &str) {
    crate::english::as_is(line);
    SECRET.set((!line.is_empty()).then(|| line.to_owned()));
}

/// What she said aloud of her last answer.
#[cfg(all(test, feature = "fake-light"))]
pub(super) fn said_last() -> Option<String> {
    LAST.with_borrow(|last| last.as_ref()?.aloud.clone())
}

/// What she said last, `None` when it may be kept nowhere.
pub(super) fn kept() -> Option<String> {
    LAST.with_borrow(|last| last.as_ref()?.line.clone())
}

/// Forgets what she said.
pub(super) fn forget() {
    LAST.take();
}

/// The words of `text` in small letters and without Turkish ones, marks, her name and what only
/// makes it polite.
pub(super) fn words(text: &str) -> Vec<String> {
    const IDLE: &[&str] = &["hey", "nyx", "lutfen", "hadi", "peki", "acaba"];
    text.split_whitespace()
        .take(16)
        .map(|w| nyx_intent::fold(w.trim_matches(|c: char| !c.is_alphanumeric())))
        .filter(|w| !w.is_empty() && !IDLE.contains(&w.as_str()))
        .collect()
}

/// Whether `text` is one of these, whatever there is to say to it now.
pub(super) fn asks(text: &str) -> bool {
    asked(text).is_some()
}

fn asked(text: &str) -> Option<Ask> {
    let words = words(text);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    repeats(&words)
        .then_some(Ask::Repeat)
        .or_else(|| pace(&words).map(Ask::Pace))
        .or_else(|| left(&words).then_some(Ask::Left))
        .or_else(|| shift(&words))
        .or_else(|| helps(&words).then_some(Ask::Help))
}

/// "Neler yapabilirsin", "yardım". "Bana yardım et" wants something of its own.
fn helps(words: &[&str]) -> bool {
    let words = match words {
        ["sen" | "bana" | "baska", rest @ ..] | ["benim", "icin", rest @ ..] => rest,
        _ => words,
    };
    matches!(
        words,
        ["yardim"]
            | ["ne" | "neler", "yapabilirsin" | "yapabiliyorsun"]
            | ["ne" | "neler", "yapabilirsin" | "yapabiliyorsun", "sen"]
    )
}

/// "Ne kadar kaldı", "zamanlayıcıda kaç dakika kaldı". Named, any other thing is not a timer: the
/// days to a holiday and the battery have answers of their own.
fn left(words: &[&str]) -> bool {
    const TO: &[&str] = &[
        "bitmesine",
        "dolmasina",
        "calmasina",
        "daha",
        "simdi",
        "su",
        "an",
    ];
    let timer = words.first().is_some_and(|w| w.starts_with(TIMER));
    let rest: Vec<&str> = words
        .iter()
        .skip(usize::from(timer))
        .filter(|w| !TO.contains(w))
        .copied()
        .collect();
    match rest.as_slice() {
        ["ne", "kadar", "kaldi"] => true,
        ["ne", "kadar", "sure" | "zaman" | "vakit", "kaldi"] => true,
        ["kac", "saniye" | "dakika" | "saat", "kaldi"] => true,
        ["ne", "durumda"] | ["var", "mi"] => timer,
        ["kac" | "hangi" | "bekleyen", one, "var"] | ["bekleyen", one, "var", "mi"] => {
            one.starts_with(TIMER)
        }
        _ => false,
    }
}

/// "5 dakika ekle", "ikinci zamanlayıcıdan yarım saat azalt". Every other word makes it something
/// else, as a list takes "ekle" too.
fn shift(words: &[&str]) -> Option<Ask> {
    const UNITS: &[&str] = &["saniye", "sn", "dakika", "dk", "saat"];
    const MORE: &[&str] = &["daha", "bir", "bi", "tane"];
    let unit = words.iter().rposition(|w| UNITS.contains(w))?;
    let (amount, end) = words.split_at(unit + 1);
    // The amount is read as that of a delay.
    let end = end.iter().filter(|w| !MORE.contains(w)).copied();
    let said: Vec<&str> = amount.iter().copied().chain(["sonra"]).chain(end).collect();
    let (seconds, rest) = timer::split(&said.join(" "))?;
    let rest: Vec<&str> = rest.split(' ').collect();
    let (which, verb) = match rest.as_slice() {
        [verb] => (Which::Only, verb),
        [one, verb] if one.starts_with(TIMER) || ["sureye", "sureyi", "sureden"].contains(one) => {
            (Which::Only, verb)
        }
        [nth, one, verb] if one.starts_with(TIMER) => (which(nth)?, verb),
        [nth, verb] => (which(nth)?, verb),
        _ => return None,
    };
    let seconds = i64::try_from(seconds).ok()?;
    let by = match *verb {
        "ekle" | "ekler" | "eklesene" | "uzat" => seconds,
        "azalt" | "cikar" | "eksilt" | "kisalt" => -seconds,
        _ => return None,
    };
    Some(Ask::Shift(by, which))
}

/// "Birinci", "ikinciye", "sonuncuyu".
fn which(word: &str) -> Option<Which> {
    if word == "son" || word.starts_with("sonuncu") {
        return Some(Which::Last);
    }
    if ["ilk", "ilkine", "ilkini", "ilkinden"].contains(&word) {
        return Some(Which::Nth(0));
    }
    NTH.iter()
        .position(|nth| word.starts_with(&nyx_intent::fold(nth)))
        .map(Which::Nth)
}

/// "Daha yavaş söyle", "biraz hızlı konuşur musun", "normal hızda konuş"; it has to name speaking,
/// as "daha hızlı" may be about the light or a song.
fn pace(words: &[&str]) -> Option<Pace> {
    const MORE: &[&str] = &["biraz", "daha", "az", "bir", "bi", "cok", "tekrar", "bana"];
    match words {
        ["cok", "hizli", "konusuyorsun"] => return Some(Pace::Slower),
        ["cok", "yavas", "konusuyorsun"] => return Some(Pace::Faster),
        _ => {}
    }
    let rest: Vec<&str> = words
        .iter()
        .filter(|w| !MORE.contains(w))
        .copied()
        .collect();
    let (pace, verb) = match rest.as_slice() {
        ["yavas" | "yavasca", verb @ ..] => (Pace::Slower, verb),
        ["hizli" | "hizlica", verb @ ..] => (Pace::Faster, verb),
        ["normal", "hizda" | "hizla" | "hizinda", verb @ ..] | ["normal", verb @ ..] => {
            (Pace::Normal, verb)
        }
        _ => return None,
    };
    matches!(
        verb,
        ["konus" | "konussana" | "soyle" | "soylesene"]
            | ["konusur", "musun"]
            | ["soyler", "misin"]
    )
    .then_some(pace)
}

/// "Tekrar et", "ne dedin", "bir daha söyle". A bare "bir daha" is no wish to hear it again: it may
/// mean the last command.
fn repeats(words: &[&str]) -> bool {
    let words = match words {
        ["duymadim" | "duyamadim" | "anlamadim", rest @ ..] => rest,
        _ => words,
    };
    let words = match words {
        ["bunu" | "onu" | "sunu" | "bana", rest @ ..] => rest,
        _ => words,
    };
    match words {
        ["tekrarla" | "tekrarlasana"] | ["tekrarlar", "misin"] => true,
        ["tekrar", "et" | "etsene"] | ["tekrar", "eder", "misin"] => true,
        ["tekrar" | "yeniden", rest @ ..] | ["bir" | "bi", "daha", rest @ ..] => {
            matches!(rest, ["soyle" | "soylesene"] | ["soyler", "misin"])
        }
        ["ne", "dedin" | "demistin"]
        | ["ne", "dedin", "sen"]
        | ["sen", "ne", "dedin"]
        | ["az", "once" | "evvel", "ne", "dedin" | "demistin"]
        | ["demin", "ne", "dedin" | "demistin"] => true,
        _ => false,
    }
}

/// Whether `text` is one of these as a whole, so the engine need not wait for more of it.
pub(super) fn whole(text: &str) -> bool {
    text.split_whitespace().nth(1).is_some() && asked(text).is_some()
}

/// Does what `text` asks of the small things; `false` when it asks none.
pub(super) fn heard(text: &str) -> bool {
    take(text, false)
}

/// [`heard`] for what was said after her answer in a talk, without the wake word.
pub(super) fn in_talk(text: &str) -> bool {
    take(text, true)
}

fn take(text: &str, chat: bool) -> bool {
    // What the user calls so, or wrote with "Düzelt" for the same words, goes first.
    let learned = routines::learned(text);
    let meant = learned.as_deref().unwrap_or(text);
    if routines::has(meant) {
        return false;
    }
    let Some(ask) = asked(meant) else {
        return false;
    };
    // In a talk it is about what they talk of, unless a timer runs.
    if chat && ask == Ask::Left && timer::waiting() == 0 {
        return false;
    }
    // As any other sentence it ends what is under way.
    end_dialog();
    talk::cancel();
    crate::plan::cancel();
    routines::stop();
    song::cancel();
    outdate();
    // To hear it again, or slower, asks for nothing new.
    if !matches!(ask, Ask::Repeat | Ask::Pace(_)) {
        why::begin();
    }
    with(|s| {
        let turns = s.turns.0 + 1;
        s.window = chat.then_some(true);
        s.turns = if chat { (turns, 0) } else { (0, 0) };
    });
    island::said(text);
    log_talk(meant, Tier::Rule);
    // A TV may say it as well.
    if chat && matches!(ask, Ask::Shift(..)) {
        show(NyxState::Error, NEEDS_NAME, true);
        return true;
    }
    let line = answer(ask);
    if chat {
        listen_on(text, &line);
    }
    true
}

/// Does `ask`; what she said.
fn answer(ask: Ask) -> String {
    match ask {
        Ask::Repeat => repeat().unwrap_or_else(|| remark(NyxState::Error, NOTHING)),
        Ask::Pace(pace) => match set(pace) {
            Ok(()) => repeat().unwrap_or_else(|| remark(NyxState::Happy, PACED)),
            Err(why) => remark(NyxState::Error, why),
        },
        Ask::Left => tell(Ok(remaining(&timer::left()))),
        Ask::Shift(by, which) => tell(moved(by, which)),
        Ask::Help => {
            let (line, aloud) = examples();
            show_more(NyxState::Happy, &line, &aloud);
            line
        }
    }
}

/// The next examples: the line to show, and the beginning of it to say.
fn examples() -> (String, String) {
    let all: Vec<&str> = EXAMPLES
        .iter()
        .filter(|(_, works)| works())
        .map(|(said, _)| *said)
        .collect();
    let from = NEXT.get() % all.len();
    let mut next = (0..all.len()).map(|i| format!("«{}»", all[(from + i) % all.len()]));
    let first: Vec<String> = next.by_ref().take(SPOKEN).collect();
    let aloud = match first.as_slice() {
        [others @ .., last] => format!("{} ya da {last} diyebilirsin.", others.join(", ")),
        [] => String::new(),
    };
    let mut line = format!("{aloud} Şunlar da var:");
    let mut told = first.len();
    for more in next.take(SHOWN) {
        if line.chars().count() + more.chars().count() + 2 > FITS {
            break;
        }
        let comma = if told > SPOKEN { "," } else { "" };
        line = format!("{line}{comma} {more}");
        told += 1;
    }
    NEXT.set(from + told);
    (line + ".", aloud)
}

/// Shows `line` and says nothing of it, now or when it is asked for again.
pub(super) fn show_silent(state: NyxState, line: &str) {
    put(state, line, true);
    LAST.with_borrow_mut(|last| {
        if let Some(last) = last {
            last.aloud = Some(String::new());
        }
    });
}

/// Shows `line` and says only `aloud` of it; without a voice all is there to read.
pub(super) fn show_more(state: NyxState, line: &str, aloud: &str) {
    if !crate::speech::able() {
        return show(state, line, true);
    }
    put(state, line, true);
    LAST.with_borrow_mut(|last| {
        if let Some(last) = last {
            last.aloud = Some(aloud.to_owned());
        }
    });
    crate::speech::say(aloud);
}

fn tell(result: Result<String, String>) -> String {
    let state = if result.is_ok() {
        NyxState::Happy
    } else {
        NyxState::Error
    };
    let (Ok(line) | Err(line)) = result;
    show(state, &line, true);
    line
}

/// How long `all`, the soonest first, still wait.
fn remaining(all: &[timer::Left]) -> String {
    match all {
        [] => NO_TIMER.to_owned(),
        [one] => command::sentence(&format!("{} için {} kaldı", name(one), short(one.time))),
        _ => format!("{} zamanlayıcı çalışıyor. {}", all.len(), list(all)),
    }
}

/// "Birinci «ışığı kapat», 3 dakika. İkinci …"
fn list(all: &[timer::Left]) -> String {
    let mut lines: Vec<String> = NTH
        .iter()
        .zip(all.iter().take(TOLD))
        .map(|(nth, one)| command::sentence(&format!("{nth} {}, {}", name(one), short(one.time))))
        .collect();
    if all.len() > TOLD {
        lines.push(format!("{} tane daha var.", all.len() - TOLD));
    }
    lines.join(" ")
}

fn name(one: &timer::Left) -> String {
    one.said
        .as_ref()
        .map_or_else(|| "özel bir komut".to_owned(), |said| format!("«{said}»"))
}

/// The time left as one says it: nobody counts the seconds of an hour.
fn short(time: Duration) -> String {
    match time.as_secs() {
        0 => "birkaç saniye".to_owned(),
        s @ 3600.. => timer::spoken(Duration::from_secs(s / 60 * 60)),
        _ => timer::spoken(time),
    }
}

/// Moves the timer `which` by `by` seconds.
fn moved(by: i64, which: Which) -> Result<String, String> {
    let all = timer::left();
    let one = match (all.as_slice(), which) {
        ([], _) => return Err(NO_TIMER.into()),
        ([one], Which::Only) | ([.., one], Which::Last) => one,
        (all, Which::Only) => {
            return Err(format!(
                "Hangisi? {} «Birinciye 5 dakika ekle» gibi söyle.",
                list(all)
            ));
        }
        (all, Which::Nth(n)) => all
            .get(n)
            .ok_or_else(|| format!("O kadar yok, {} zamanlayıcı çalışıyor.", all.len()))?,
    };
    let time = timer::shift(one.id, by)?;
    Ok(format!("Tamam, {} için {} kaldı.", name(one), short(time)))
}

/// Changes her tempo, or says why it stays.
fn set(pace: Pace) -> Result<(), &'static str> {
    if !crate::speech::enabled() {
        return Err(NO_VOICE);
    }
    let (by, why) = match pace {
        Pace::Slower => (Some(-STEP), "Daha yavaş konuşamıyorum."),
        Pace::Faster => (Some(STEP), "Daha hızlı konuşamıyorum."),
        Pace::Normal => (None, "Zaten normal hızımda konuşuyorum."),
    };
    crate::speech::pace(by).then_some(()).ok_or(why)
}

/// Says her last words again; `None` when there are none.
fn repeat() -> Option<String> {
    let (state, line, aloud, as_is) = LAST.with_borrow(|last| {
        let last = last.as_ref().filter(|last| last.at.elapsed() < FRESH)?;
        Some((
            last.state,
            last.line.clone(),
            last.aloud.clone(),
            last.as_is,
        ))
    })?;
    let Some(line) = line else {
        return Some(remark(NyxState::Error, PRIVATE));
    };
    if as_is {
        crate::english::as_is(&line);
    }
    match aloud {
        Some(aloud) if aloud.is_empty() => show_silent(state, &line),
        Some(aloud) => show_more(state, &line, &aloud),
        None => show(state, &line, true),
    }
    Some(line)
}

/// Says `line`, which is about her words and does not take the place of the last ones.
pub(super) fn remark(state: NyxState, line: &str) -> String {
    let last = LAST.take();
    show(state, line, true);
    LAST.set(last);
    line.to_owned()
}

/// Whether `text` only asks to hear her last words again.
pub(super) fn repeats_question(text: &str) -> bool {
    asked(text) == Some(Ask::Repeat)
}

/// Takes `text`, heard as the answer to an open question of hers. A wish to hear that question
/// again, or at another tempo, leaves it open; any other of these is a new sentence.
pub(super) fn again(text: &str) -> bool {
    // What is to be translated or put on a list may be any words.
    if with(|s| s.translating.is_some()) {
        return false;
    }
    let free = with(|s| s.agenda.as_ref().is_some_and(agenda::Question::free));
    let pace = match asked(text) {
        Some(Ask::Repeat) => None,
        Some(Ask::Pace(pace)) => Some(pace),
        Some(_) if !free => {
            with(|s| s.choice = None);
            return heard(text);
        }
        _ => return false,
    };
    let question = LAST.with_borrow(|last| {
        let last = last.as_ref().filter(|last| last.question)?;
        last.line.clone()
    });
    let Some(question) = question else {
        return false;
    };
    FOLLOW.with(Timer::stop);
    if let Some(pace) = pace {
        // At its end she just asks as before.
        let _ = set(pace);
    }
    with(|s| {
        if let Some(dialog) = &mut s.dialog {
            dialog.listening = false;
            dialog.opened = false;
        }
    });
    island::said(text);
    show_question(&question);
    crate::speech::say(&question);
    wait_for_question(0, None);
    true
}

#[cfg(test)]
mod tests {
    use super::{super::tests::shown, *};

    fn fresh() {
        with(|s| *s = Speech::default());
        forget();
        SECRET.take();
        commands_log::recorded();
        gate::ran();
        shown();
    }

    fn say(text: &str) -> String {
        shown();
        respond(text, Trigger::Hotkey);
        shown().pop().unwrap_or_default()
    }

    /// Sentences others take, which stay theirs.
    const OTHERS: &[&str] = &[
        "bir daha",
        "bi daha",
        "tekrar",
        "tekrar çal",
        "müziği tekrar çal",
        "şarkıyı bir daha çal",
        "ışığı tekrar aç",
        "10 dakika sonra tekrar hatırlat",
        "bunu bir daha yapma",
        "Ali ne dedi",
        "bana bir şarkı söyle",
        "bir fıkra daha anlat",
        "anlamadım",
        "saat kaç",
        "söyle",
        "dur",
        "devam et",
        "ışıkları kapat",
        "ışıkları mor yap",
        "sesi kıs",
        "sesi 10 azalt",
        "ışığı azalt",
        "ışığı yavaşça kıs",
        "daha hızlı",
        "ışığı daha yavaş kıs",
        "daha yavaş çal",
        "daha hızlı oku",
        "ramazan bayramına ne kadar kaldı",
        "yılbaşına kaç gün kaldı",
        "yılbaşına ne kadar kaldı",
        "pil ne kadar kaldı",
        "ne kadar yer kaldı",
        "diskte ne kadar yer var",
        "5 dakika sonra ışıkları kapat",
        "10 dakika sonra müziği durdur",
        "zamanlayıcıyı iptal et",
        "zamanlayıcıları sil",
        "90 dakika kaç saat",
        "listeme süt ekle",
        "alışveriş listesine 5 yumurta ekle",
        "yarın 10'da toplantıyı hatırlat",
        "bu şarkı ne",
        "sistem durumu",
        "yarın yağmur yağacak mı",
        "hatırla: 5 dakika ekle",
        "bana yardım et",
        "ne yapıyorsun",
        "ne yapmalıyım",
        "bugün ne yapabiliriz",
        "günaydını ingilizceye çevir",
        "kopya dosyaları bul",
        "Kübra tekrar et",
    ];

    #[test]
    fn sentences_of_others_stay_theirs() {
        for text in OTHERS {
            assert_eq!(asked(text), None, "{text}");
        }
    }

    #[test]
    fn a_wish_to_hear_it_again_is_understood() {
        for text in [
            "tekrar et",
            "Tekrar eder misin?",
            "Nyx, tekrar et lütfen.",
            "tekrarla",
            "tekrar söyle",
            "ne dedin",
            "Ne dedin?",
            "sen ne dedin",
            "az önce ne dedin",
            "bir daha söyle",
            "Bir daha söyler misin?",
            "duyamadım, tekrar et",
        ] {
            assert_eq!(asked(text), Some(Ask::Repeat), "{text}");
            assert!(rules(text).1.is_none(), "no rule loses it: {text}");
        }
        assert!(super::super::whole("ne dedin"));
    }

    #[test]
    fn her_last_answer_is_said_again_and_nothing_is_run_again() {
        fresh();
        assert_eq!(say("tekrar et"), NOTHING);
        say("sesi kıs");
        gate::ran();
        let first = "Ses %40.";
        finish(with(|s| s.ticket), Ok(first.into()));
        assert_eq!(say("ne dedin"), first);
        assert_eq!(say("bir daha söyle"), first, "and again");
        assert_eq!(gate::ran(), [], "the command is not");
        show(NyxState::Idle, "", false);
        show(NyxState::Thinking, "Düşünüyorum…", false);
        assert_eq!(say("tekrar et"), first, "only answers count");
        // Not a day later.
        LAST.with_borrow_mut(|last| {
            last.as_mut().unwrap().at = Instant::now().checked_sub(FRESH).unwrap();
        });
        assert_eq!(say("tekrar et"), NOTHING);
        fresh();
    }

    #[test]
    fn what_is_kept_nowhere_is_not_said_again() {
        fresh();
        let hidden = ["Dosyada maaşlar var.", "Şifren kedi1234."];
        secret(hidden[0]);
        for line in hidden {
            show(NyxState::Happy, line, true);
            let kept = LAST.with_borrow(|last| last.as_ref().unwrap().line.clone());
            assert_eq!(kept, None, "{line}");
            assert_eq!(say("ne dedin"), PRIVATE);
        }
        show(NyxState::Happy, "Tamam.", true);
        assert_eq!(say("ne dedin"), "Tamam.", "the next one is");
        // Held back behind another result, both are told as one.
        secret(hidden[0]);
        show(NyxState::Happy, &format!("Süre doldu. {}", hidden[0]), true);
        assert_eq!(say("ne dedin"), PRIVATE);
        forget_memory();
        assert_eq!(say("ne dedin"), NOTHING);
        fresh();
    }

    #[test]
    fn a_file_s_summary_is_not_said_again() {
        fresh();
        with(|s| {
            s.ticket = 3;
            s.guess = Some((3, String::new(), "notlar dosyasını özetle".into()));
        });
        talked(3, Said::Read("Notlarda sınav tarihleri var.".into()));
        assert_eq!(shown(), ["Notlarda sınav tarihleri var."]);
        assert_eq!(say("tekrar et"), PRIVATE);
        fresh();
    }

    #[test]
    fn an_open_question_is_asked_again_and_stays_open() {
        fresh();
        with(|s| s.typed = true);
        ask_user("ışığı ayarla", "Hangi renk?");
        assert_eq!(shown(), ["Hangi renk?"]);
        follow_up("Ne dedin?");
        assert_eq!(shown(), ["Hangi renk?"]);
        let asked = with(|s| s.dialog.as_ref().map(|d| (d.said.clone(), d.asked)));
        assert_eq!(asked, Some(("ışığı ayarla".into(), 1)), "it cost no turn");
        // What is to be translated may be these very words.
        with(|s| s.translating = Some(nyx_talk::Language::English));
        assert!(!again("ne dedin"));
        fresh();
    }

    #[test]
    fn after_her_answer_in_a_talk_it_needs_no_name() {
        fresh();
        show(NyxState::Happy, "Ankara'da.", true);
        listen_on("Anıtkabir nerede?", "Ankara'da.");
        shown();
        follow_up("Ne dedin?");
        assert!(shown().contains(&"Ankara'da.".to_owned()));
        fresh();
    }

    #[test]
    fn a_wish_for_another_tempo_is_understood() {
        for (text, pace) in [
            ("daha yavaş söyle", Pace::Slower),
            ("Daha yavaş konuş.", Pace::Slower),
            ("yavaş konuş", Pace::Slower),
            ("biraz daha yavaş konuşur musun?", Pace::Slower),
            ("daha yavaş tekrar söyle", Pace::Slower),
            ("çok hızlı konuşuyorsun", Pace::Slower),
            ("daha hızlı konuş", Pace::Faster),
            ("biraz hızlı söyler misin", Pace::Faster),
            ("normal hızda konuş", Pace::Normal),
            ("normal konuş", Pace::Normal),
        ] {
            assert_eq!(asked(text), Some(Ask::Pace(pace)), "{text}");
            assert!(rules(text).1.is_none(), "no rule loses it: {text}");
        }
    }

    fn tempo() -> u16 {
        crate::speech::voices().2
    }

    #[test]
    fn her_tempo_moves_within_its_bounds_and_the_answer_comes_again() {
        fresh();
        crate::speech::pace(None);
        assert_eq!(say("daha hızlı konuş"), PACED);
        assert_eq!(say("normal hızda konuş"), PACED);
        assert_eq!(tempo(), 100);
        show(NyxState::Happy, "Ses %40.", true);
        for slower in [85, 70] {
            assert_eq!(say("daha yavaş söyle"), "Ses %40.");
            assert_eq!(tempo(), slower);
        }
        assert_eq!(say("daha yavaş söyle"), "Daha yavaş konuşamıyorum.");
        assert_eq!(tempo(), 70);
        assert_eq!(say("normal hızda konuş"), "Ses %40.", "not the refusal");
        assert_eq!(tempo(), 100);
        assert_eq!(
            say("normal hızda konuş"),
            "Zaten normal hızımda konuşuyorum."
        );
        // Nobody would hear it.
        crate::speech::set_enabled(false);
        assert_eq!(say("daha yavaş konuş"), NO_VOICE);
        assert_eq!(tempo(), 100);
        crate::speech::set_enabled(true);
        fresh();
    }

    #[test]
    fn a_question_or_an_order_about_the_timers_is_understood() {
        for text in [
            "ne kadar kaldı",
            "Ne kadar kaldı?",
            "daha ne kadar kaldı",
            "ne kadar süre kaldı",
            "kaç dakika kaldı",
            "zamanlayıcıda ne kadar kaldı",
            "zamanlayıcının bitmesine ne kadar kaldı",
            "zamanlayıcı ne durumda",
            "kaç zamanlayıcı var",
            "bekleyen zamanlayıcı var mı",
        ] {
            assert_eq!(asked(text), Some(Ask::Left), "{text}");
            assert!(crate::calc::ask(text).is_none(), "{text}");
        }
        for (text, by, which) in [
            ("5 dakika ekle", 300, Which::Only),
            ("Beş dakika daha ekle.", 300, Which::Only),
            ("yarım saat ekle", 1800, Which::Only),
            ("1 saat 30 dakika ekle", 5400, Which::Only),
            ("zamanlayıcıya 5 dakika ekle", 300, Which::Only),
            ("zamanlayıcıyı 10 dakika uzat", 600, Which::Only),
            ("5 dakika azalt", -300, Which::Only),
            ("zamanlayıcıdan 30 saniye çıkar", -30, Which::Only),
            ("süreyi 2 dakika kısalt", -120, Which::Only),
            ("ilk zamanlayıcıya 5 dakika ekle", 300, Which::Nth(0)),
            ("birinciye 5 dakika ekle", 300, Which::Nth(0)),
            ("ikinci zamanlayıcıya 5 dakika ekle", 300, Which::Nth(1)),
            ("üçüncüden 5 dakika azalt", -300, Which::Nth(2)),
            ("sonuncuya 5 dakika ekle", 300, Which::Last),
        ] {
            assert_eq!(asked(text), Some(Ask::Shift(by, which)), "{text}");
        }
        for text in [
            "5 ekle",
            "5 dakika",
            "saat ekle",
            "listeme 5 dakika ekle",
            "sesi 5 dakika azalt",
        ] {
            assert_eq!(asked(text), None, "{text}");
        }
    }

    fn minutes(waits: &[(u64, &str)]) {
        timer::cancel();
        for (minutes, said) in waits {
            // A little more, so a slow test still reads whole minutes.
            timer::start(Duration::from_secs(minutes * 60 + 3), (*said).into()).unwrap();
        }
    }

    #[test]
    fn the_time_left_is_told_and_the_only_timer_is_moved() {
        fresh();
        minutes(&[]);
        assert_eq!(say("ne kadar kaldı"), NO_TIMER);
        assert_eq!(say("5 dakika ekle"), NO_TIMER);
        minutes(&[(3, "ışığı kapat")]);
        let line = say("zamanlayıcıda ne kadar kaldı");
        assert!(line.starts_with("«ışığı kapat» için 3 dakika"), "{line}");
        let line = say("5 dakika ekle");
        assert!(
            line.starts_with("Tamam, «ışığı kapat» için 8 dakika"),
            "{line}"
        );
        let line = say("zamanlayıcıdan 5 dakika azalt");
        assert!(line.contains("için 3 dakika"), "{line}");
        assert!(say("5 dakika azalt").starts_with("O kadar kalmadı"));
        assert_eq!(timer::waiting(), 1);
        assert_eq!(gate::ran(), []);
        // Its words hold a password.
        minutes(&[(61, "youtube'da şifrem kedi1234 ara")]);
        assert_eq!(
            say("ne kadar kaldı"),
            "Özel bir komut için 1 saat 1 dakika kaldı."
        );
        minutes(&[]);
        fresh();
    }

    #[test]
    fn of_several_timers_the_one_named_is_moved() {
        fresh();
        minutes(&[(10, "sesi kıs"), (3, "ışığı kapat")]);
        let line = say("ne kadar kaldı");
        assert!(
            line.starts_with("2 zamanlayıcı çalışıyor. Birinci «ışığı kapat», 3"),
            "{line}"
        );
        assert!(line.contains("İkinci «sesi kıs», 10"), "{line}");
        let line = say("5 dakika ekle");
        assert!(line.starts_with("Hangisi? Birinci «ışığı kapat»"), "{line}");
        let line = say("ikinciye 5 dakika ekle");
        assert!(
            line.starts_with("Tamam, «sesi kıs» için 15 dakika"),
            "{line}"
        );
        assert!(say("üçüncüye 5 dakika ekle").starts_with("O kadar yok"));
        minutes(&[(1, "a"), (2, "b"), (3, "c"), (4, "ç"), (5, "d")]);
        assert!(say("ne kadar kaldı").ends_with("2 tane daha var."));
        minutes(&[]);
        fresh();
    }

    #[test]
    fn in_a_talk_no_timer_is_moved_and_without_one_the_question_is_not_about_it() {
        fresh();
        minutes(&[]);
        assert!(!in_talk("ne kadar kaldı"));
        minutes(&[(3, "ışığı kapat")]);
        assert!(in_talk("ne kadar kaldı"));
        assert!(shown().pop().unwrap().contains("için 3 dakika"));
        assert!(in_talk("5 dakika ekle"));
        assert_eq!(shown(), [NEEDS_NAME]);
        assert!(timer::left()[0].time < Duration::from_secs(200));
        minutes(&[]);
        fresh();
    }

    #[test]
    fn a_question_about_the_timers_ends_an_open_one() {
        fresh();
        minutes(&[]);
        with(|s| s.typed = true);
        ask_user("ışığı ayarla", "Hangi renk?");
        follow_up("ne kadar kaldı");
        assert_eq!(shown().pop().unwrap(), NO_TIMER);
        assert!(with(|s| s.dialog.is_none()));
        fresh();
    }

    #[test]
    fn a_question_about_what_she_can_do_is_understood() {
        for text in [
            "neler yapabilirsin",
            "Ne yapabilirsin?",
            "sen neler yapabilirsin",
            "Nyx, neler yapabiliyorsun?",
            "başka neler yapabilirsin",
            "yardım",
            "Yardım!",
        ] {
            assert_eq!(asked(text), Some(Ask::Help), "{text}");
        }
        assert!(!super::super::whole("yardım"), "more may follow it");
    }

    #[test]
    fn every_example_is_a_sentence_she_takes() {
        for (text, _) in EXAMPLES {
            let taken = matches!(calculated(text, rules(text).1), Some(Ok(_)))
                || agenda::parse(text).is_some_and(|wish| wish.sure())
                || song::asked(text)
                || crate::watch::parse(text).is_some()
                || nyx_weather::ask(text).is_some()
                || nyx_talk::translation(text).is_some_and(|wish| wish.to.is_some())
                || document::meant(text)
                || memory::parse(text).is_some()
                || errands(text)
                || asked(text).is_some();
            assert!(taken, "{text}");
        }
    }

    #[test]
    fn a_second_ask_brings_other_examples_and_only_what_works_is_named() {
        fresh();
        NEXT.set(0);
        song::start(false, true);
        let first = say("neler yapabilirsin");
        let second = say("yardım");
        for (text, works) in EXAMPLES {
            let text = format!("«{text}»");
            assert!(!(first.contains(&text) && second.contains(&text)), "{text}");
            if !works() {
                assert!(!first.contains(&text) && !second.contains(&text), "{text}");
            }
        }
        for line in [&first, &second] {
            assert!(line.matches('«').count() > SPOKEN, "{line}");
            assert!(line.chars().count() <= FITS, "{line}");
        }
        assert!(!song::on() && !first.contains("bu şarkı ne"));
        song::start(true, true);
        NEXT.set(0);
        assert!(say("ne yapabilirsin").contains("«bu şarkı ne»"));
        fresh();
    }

    #[test]
    fn only_a_few_examples_are_said_aloud() {
        fresh();
        crate::speech::tests::mute(false);
        NEXT.set(0);
        let (line, aloud) = examples();
        assert_eq!(aloud.matches('«').count(), SPOKEN);
        assert!(line.starts_with(&aloud));
        show_more(NyxState::Happy, &line, &aloud);
        let kept = LAST.with_borrow(|last| last.as_ref().unwrap().aloud.clone());
        assert_eq!(kept, Some(aloud), "and as few again on a \"tekrar et\"");
        assert_eq!(say("tekrar et"), line);
        crate::speech::end();
        fresh();
    }

    #[test]
    fn a_routine_of_that_name_goes_first() {
        fresh();
        routines::set(vec![routines::Routine {
            phrase: "tekrar et".into(),
            commands: "sesi kıs".into(),
        }]);
        assert!(!heard("tekrar et"));
        routines::set(Vec::new());
        fresh();
    }
}
