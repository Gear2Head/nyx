//! Small things said to Nyx about herself: "tekrar et", "daha yavaş konuş". They are looked for only in what the user
//! says or types, so no routine, timer, model or page can bring one.

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

use super::*;

/// How long what she said can be repeated; later nobody means it any more.
const FRESH: Duration = Duration::from_secs(10 * 60);
const NOTHING: &str = "Az önce bir şey söylemedim.";
/// How far one "daha yavaş konuş" moves her tempo, in percent of the normal one.
const STEP: i16 = 15;
const PACED: &str = "Tamam, bundan sonra böyle konuşuyorum.";
const NO_VOICE: &str = "Sesli yanıt kapalı, Ayarlar'dan açabilirsin.";
const PRIVATE: &str = "Son söylediğim özeldi, aklımda tutmadım.";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Repeat,
    Pace(Pace),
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
    /// It asks something.
    question: bool,
    at: Instant,
}

thread_local! {
    static LAST: RefCell<Option<Spoken>> = const { RefCell::new(None) };
    /// A line about to be shown that must not be repeated.
    static SECRET: RefCell<Option<String>> = const { RefCell::new(None) };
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
    let line = (!secret && !nyx_memory::looks_secret(line)).then(|| line.to_owned());
    LAST.set(Some(Spoken {
        state,
        line,
        question,
        at: Instant::now(),
    }));
}

/// `line`, shown next, is Kübra's or a file's: it is said once and never again.
pub(crate) fn secret(line: &str) {
    SECRET.set((!line.is_empty()).then(|| line.to_owned()));
}

/// Forgets what she said.
pub(super) fn forget() {
    LAST.take();
}

/// The words of `text` in small letters and without Turkish ones, marks, her name and what only
/// makes it polite.
fn words(text: &str) -> Vec<String> {
    const IDLE: &[&str] = &["hey", "nyx", "lutfen", "hadi", "peki", "acaba"];
    text.split_whitespace()
        .take(16)
        .map(|w| nyx_intent::fold(w.trim_matches(|c: char| !c.is_alphanumeric())))
        .filter(|w| !w.is_empty() && !IDLE.contains(&w.as_str()))
        .collect()
}

fn asked(text: &str) -> Option<Ask> {
    let words = words(text);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    repeats(&words)
        .then_some(Ask::Repeat)
        .or_else(|| pace(&words).map(Ask::Pace))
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
        ["tekrar", rest @ ..] if matches!(rest, ["et" | "etsene"] | ["eder", "misin"]) => true,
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
    // As any other sentence it ends what is under way.
    end_dialog();
    talk::cancel();
    crate::plan::cancel();
    routines::stop();
    song::cancel();
    outdate();
    with(|s| {
        let turns = s.turns.0 + 1;
        s.window = chat.then_some(true);
        s.turns = if chat { (turns, 0) } else { (0, 0) };
    });
    island::said(text);
    log_talk(meant, Tier::Rule);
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
    }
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
    let (state, line) = LAST.with_borrow(|last| {
        let last = last.as_ref().filter(|last| last.at.elapsed() < FRESH)?;
        Some((last.state, last.line.clone()))
    })?;
    let Some(line) = line else {
        return Some(remark(NyxState::Error, PRIVATE));
    };
    show(state, &line, true);
    Some(line)
}

/// Says `line`, which is about her words and does not take the place of the last ones.
fn remark(state: NyxState, line: &str) -> String {
    let last = LAST.take();
    show(state, line, true);
    LAST.set(last);
    line.to_owned()
}

/// Takes `text`, heard as the answer to an open question of hers, when it only wants to hear that
/// question again, or at another tempo; it stays open.
pub(super) fn again(text: &str) -> bool {
    // What is to be translated may be any words.
    if with(|s| s.translating.is_some()) {
        return false;
    }
    let pace = match asked(text) {
        Some(Ask::Repeat) => None,
        Some(Ask::Pace(pace)) => Some(pace),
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
