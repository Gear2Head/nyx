//! "Neden yapmadın?": why the user's last request was not done. Each place that decides so notes it
//! here; only the latest is kept, in memory alone, and never the words of the request. Only what the
//! user says or types asks for it, so no routine, timer, model or page can.

use std::cell::{Cell, RefCell};

use super::*;

/// The most characters kept of a line she said.
const KEPT: usize = 200;

/// How the last request stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Why {
    /// None was made since Nyx started.
    #[default]
    None,
    /// Not known yet, or it ended without a word.
    Open,
    Done,
    Unclear,
    /// It wanted something opened that no program, site or file is named like.
    NotFound,
    /// The model or the cloud that was to make sense of it gave no answer.
    Helper,
    /// It needs her name first.
    Name,
    /// Said by a voice that is not known to be the owner's.
    Voice,
    Guest,
    /// What was understood is not what the words allow.
    Refused,
    /// She asked something and had no answer.
    Asked,
    /// She only warned, and does it when it is said again.
    Warned,
    Declined,
    Stopped,
    /// Kübra's, a file's or beside a password.
    Private,
    /// The reason in the words she said it with.
    Told(String),
}

impl Why {
    fn line(&self) -> String {
        match self {
            Why::None => "Açıldığımdan beri benden bir şey istemedin.",
            Why::Open => "Son isteğinin sonucunu henüz bilmiyorum, bir hata da görmedim.",
            Why::Done => "Son isteğinde bir aksilik görmedim.",
            Why::Unclear => "Ne istediğini anlayamadım. Başka sözlerle yeniden söyle.",
            Why::NotFound => {
                "Söylediğin adda bir program, site ya da dosya bulamadım. Adını tam söyle."
            }
            Why::Helper => {
                "Kendim anlayamadım, sorduğum yapay zekâdan da yanıt alamadım. Biraz sonra dene."
            }
            Why::Name => "Adımı söylemeden istedin. Bunu ancak önce adımı duyarsam yaparım.",
            Why::Voice => "Konuşan sesi tanıyamadım, o yüzden kod istedim.",
            Why::Guest => "Misafir modu açıktı ve istenen şey misafirlere kapalı.",
            Why::Refused => {
                "Anladığım şey sözlerine uymuyordu, güvenli olsun diye yapmadım. Daha açık söyle."
            }
            Why::Asked => "Sana bir soru sormuştum, yanıtını alamadım.",
            Why::Warned => "Önce seni uyardım. Yine de istiyorsan yeniden söyle.",
            Why::Declined => "Sorduğumda hayır dedin.",
            Why::Stopped => "Durmamı ya da vazgeçmemi istedin.",
            Why::Private => "Son isteğin özeldi, nedenini aklımda tutmadım.",
            Why::Told(line) => return format!("Çünkü olmadı: {line}"),
        }
        .to_owned()
    }
}

thread_local! {
    static LAST: RefCell<Why> = const { RefCell::new(Why::None) };
    /// How many requests there were, to tell whether one is still the last.
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

/// A new request of the user: what became of the one before no longer counts.
pub(crate) fn begin() {
    LAST.set(Why::Open);
    COUNT.set(COUNT.get() + 1);
}

/// The number of the last request, for [`over`].
pub(crate) fn current() -> u64 {
    COUNT.get()
}

/// The request numbered `asked` came to an end that took its time: with another one since, only a
/// failure of it is news.
pub(crate) fn over(asked: u64, state: NyxState, line: &str) {
    if asked == current() {
        answered(state, Some(line));
    } else if state == NyxState::Error {
        late(told(line));
    }
}

/// Notes the reason where it is decided.
pub(crate) fn note(why: Why) {
    LAST.set(why);
}

/// [`note`], unless something nearer to the decision was noted already.
pub(super) fn or(why: Why) {
    LAST.with_borrow_mut(|last| {
        if *last == Why::Open {
            *last = why;
        }
    });
}

/// [`note`] for what was asked earlier and failed only now, unless a newer request is under way.
pub(crate) fn late(why: Why) {
    LAST.with_borrow_mut(|last| {
        if *last != Why::Open {
            *last = why;
        }
    });
}

/// `line` is why the request failed, as it is said.
pub(super) fn told(line: &str) -> Why {
    match line {
        "" | GIVE_UP | command::UNCLEAR => Why::Unclear,
        NEEDS_NAME => Why::Name,
        _ if nyx_memory::looks_secret(line) => Why::Private,
        _ => Why::Told(crate::english::reply(line).chars().take(KEPT).collect()),
    }
}

/// Nothing did what `text` asks; `why` is the line for it.
pub(super) fn missed(text: &str, why: &str) {
    or(match told(why) {
        Why::Told(_) if why == unmatched(text) => Why::Unclear,
        why => why,
    });
    if LAST.with_borrow(|last| *last == Why::Unclear) && opens(text) {
        note(Why::NotFound);
    }
}

/// Whether `text` only wants something opened, which was looked for by its name.
fn opens(text: &str) -> bool {
    let words = small::words(text);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    with(|s| s.window.is_none())
        && timer::split(text).is_none()
        && matches!(
            words.as_slice(),
            [_, .., "ac" | "acsana" | "baslat"] | [_, .., "acar" | "baslatir", "misin"]
        )
}

/// An answer goes on show; `line` is `None` when it may be kept nowhere.
pub(super) fn answered(state: NyxState, line: Option<&str>) {
    match (state, line) {
        (NyxState::Happy, _) => or(Why::Done),
        (NyxState::Error, None) => or(Why::Private),
        (NyxState::Error, Some(line)) => or(told(line)),
        _ => {}
    }
}

/// Does `f`, which is not about the last request.
pub(crate) fn aside<R>(f: impl FnOnce() -> R) -> R {
    let last = LAST.with_borrow(Clone::clone);
    let result = f();
    LAST.set(last);
    result
}

pub(super) fn forget() {
    LAST.take();
}

/// Whether `text` asks why the last request was not done, and nothing else: "ödevimi neden
/// yapmadın" is about something else.
pub(crate) fn asked(text: &str) -> bool {
    const REQUEST: &[&str] = &[
        "sen",
        "bunu",
        "onu",
        "sunu",
        "son",
        "istegimi",
        "dedigimi",
        "soyledigimi",
        "istedigimi",
    ];
    let words = small::words(text);
    let words: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|word| !REQUEST.contains(word))
        .collect();
    let why = |word: &str| ["neden", "niye", "nicin"].contains(&word);
    let undone = |word: &str| {
        [
            "yapmadin",
            "yapamadin",
            "yapmiyorsun",
            "yapamiyorsun",
            "olmadi",
        ]
        .contains(&word)
    };
    matches!(words.as_slice(), [a, b] if why(a) && undone(b) || undone(a) && why(b))
}

/// [`asked`], unless the user made a routine or a correction of these words.
fn asks(text: &str) -> bool {
    asked(text) && !routines::has(text) && commands_log::learned(text).is_none()
}

/// Answers `text` if it asks for the reason; what is under way goes on, and what was heard without
/// her name still needs it.
pub(super) fn heard(text: &str) -> bool {
    if !asks(text) {
        return false;
    }
    end_dialog();
    // Her sentences would cover the answer; one still being thought of only comes after it.
    if with(|s| !std::mem::take(&mut s.saying).is_empty()) {
        talk::cancel();
    }
    island::said(text);
    let line = LAST.with_borrow(Why::line);
    aside(|| small::remark(NyxState::Happy, &line));
    true
}

/// [`heard`] for what the microphone brought into an open question or listen: a TV may say it as
/// well, so it needs her name.
pub(super) fn overheard(text: &str) -> bool {
    // What is to be translated or put on a list may be any words.
    let free =
        with(|s| s.translating.is_some() || s.agenda.as_ref().is_some_and(agenda::Question::free));
    if free || !asks(text) {
        return false;
    }
    if with(|s| s.typed) || named(text).is_some() {
        return heard(text);
    }
    end_dialog();
    aside(|| small::remark(NyxState::Error, NEEDS_NAME));
    true
}

#[cfg(test)]
mod tests {
    use super::{super::tests::shown, *};

    fn fresh() {
        with(|s| *s = Speech::default());
        routines::set(Vec::new());
        small::forget();
        forget();
        commands_log::recorded();
        gate::ran();
        shown();
    }

    fn say(text: &str) -> String {
        shown();
        respond(text, Trigger::Hotkey);
        shown().pop().unwrap_or_default()
    }

    fn why() -> String {
        say("neden yapmadın?")
    }

    #[test]
    fn only_a_question_about_the_last_request_is_one() {
        for text in [
            "Neden yapmadın?",
            "Nyx, niye yapmadın",
            "bunu neden yapmadın",
            "son isteğimi niçin yapamadın",
            "yapmadın, neden",
            "neden olmadı",
        ] {
            assert!(asked(text), "{text}");
            assert!(
                errands(text),
                "{text}: no routine, timer or model starts it"
            );
        }
        for text in [
            "neden",
            "yapmadın",
            "ödevimi neden yapmadın",
            "Ali neden yapmadı",
            "gökyüzü neden mavi",
            "neden yaptın",
            "yarın neden olmadı diye sor",
        ] {
            assert!(!asked(text), "{text}");
        }
    }

    #[test]
    fn nothing_asked_or_nothing_failed_is_said_so() {
        fresh();
        assert_eq!(why(), Why::None.line());
        assert!(!say("saat kaç").is_empty());
        assert_eq!(why(), Why::Done.line());
        assert_eq!(why(), Why::Done.line(), "the question is no request");
    }

    #[test]
    fn the_reason_is_what_was_decided_and_holds_no_word_of_the_request() {
        fresh();
        say("zırtapoz bıldırcın");
        assert_eq!(why(), Why::Unclear.line());
        assert_eq!(why(), Why::Unclear.line(), "asked again");
        say("zırtapoz aç");
        assert_eq!(why(), Why::NotFound.line());
        begin();
        show(
            NyxState::Error,
            "Hafıza kapalı, Ayarlar'dan açabilirsin.",
            true,
        );
        assert_eq!(
            why(),
            "Çünkü olmadı: Hafıza kapalı, Ayarlar'dan açabilirsin."
        );
        say("saat kaç");
        assert_eq!(why(), Why::Done.line(), "a new request replaces it");
    }

    #[test]
    fn a_sentence_dropped_without_a_word_has_its_reason_too() {
        fresh();
        respond("zırtapoz bıldırcın", Trigger::Wake);
        assert_eq!(why(), Why::Unclear.line());
    }

    #[test]
    fn what_comes_later_is_not_taken_for_the_request_s_result() {
        fresh();
        say("zırtapoz bıldırcın");
        show(NyxState::Happy, "Yağmur geliyor.", true);
        show(NyxState::Error, "Pil azalıyor.", true);
        assert_eq!(why(), Why::Unclear.line());
        say("saat kaç");
        show(NyxState::Error, "Pil azalıyor.", true);
        assert_eq!(why(), Why::Done.line());
    }

    #[test]
    fn what_is_private_is_not_kept() {
        fresh();
        begin();
        small::secret("Kasa kilitli.");
        show(NyxState::Error, "Kasa kilitli.", true);
        assert_eq!(why(), Why::Private.line());
        begin();
        show(NyxState::Error, "Şifren kedi1234 yanlış.", true);
        assert!(!why().contains("kedi1234"));
        begin();
        show(NyxState::Error, &"uzun ".repeat(200), true);
        assert!(why().chars().count() < KEPT + 20);
    }

    #[test]
    fn a_question_without_an_answer_a_no_and_a_stop_are_told_apart() {
        fresh();
        let ask = || {
            ask_whether(
                "ışığı pembe",
                "ışıkları pembe yap",
                Action::Power(true),
                String::new(),
            );
            with(|s| s.typed = true);
        };
        ask();
        end_dialog();
        assert_eq!(why(), Why::Asked.line());
        ask();
        follow_up("hayır");
        assert_eq!(why(), Why::Declined.line());
        ask();
        follow_up("vazgeç");
        assert_eq!(why(), Why::Stopped.line());
        say("dur");
        assert_eq!(why(), Why::Stopped.line());
    }

    #[test]
    fn an_open_listen_answers_only_to_her_name_or_the_keyboard() {
        fresh();
        say("zırtapoz bıldırcın");
        ask_user("ışığı pembe", "Hangi oda?");
        with(|s| s.typed = false);
        shown();
        follow_up("neden yapmadın");
        assert_eq!(shown().pop().as_deref(), Some(NEEDS_NAME));
        assert!(!asks_open());
        assert_eq!(why(), Why::Asked.line(), "and that is no new reason");
        ask_user("ışığı pembe", "Hangi oda?");
        with(|s| s.typed = false);
        shown();
        follow_up("Nyx neden yapmadın");
        assert_eq!(shown().pop(), Some(Why::Asked.line()));
        ask_user("ışığı pembe", "Hangi oda?");
        with(|s| s.typed = true);
        shown();
        follow_up("neden yapmadın");
        assert_eq!(shown().pop(), Some(Why::Asked.line()));
    }

    fn asks_open() -> bool {
        super::super::asks()
    }

    #[test]
    fn a_talk_s_listen_needs_her_name_too() {
        fresh();
        say("zırtapoz bıldırcın");
        go_on("neden yapmadın");
        assert_eq!(shown().pop().as_deref(), Some(NEEDS_NAME));
        assert_eq!(why(), Why::Unclear.line());
    }

    #[test]
    fn the_question_lifts_no_gate_of_what_is_under_way() {
        fresh();
        begin();
        with(|s| {
            s.ticket = 7;
            s.window = Some(true);
            s.guess = Some((7, String::new(), "example sitesini aç".into()));
        });
        assert_eq!(why(), Why::Open.line());
        let help = cloud::Help::Actions(vec![Action::Site("https://example.com/".into())]);
        helped(7, Ok(Some(help)));
        assert_eq!(gate::ran(), []);
        assert_eq!(shown().pop().as_deref(), Some(NEEDS_NAME));
        assert_eq!(why(), Why::Name.line());
    }

    #[test]
    fn what_she_says_unasked_is_no_result_of_a_request_under_way() {
        fresh();
        begin();
        timed_result(NyxState::Happy, "Süre doldu.".into());
        assert_eq!(shown().pop().as_deref(), Some("Süre doldu."));
        assert_eq!(why(), Why::Open.line());
        timed_failure("Ağ yok.".into());
        assert_eq!(why(), Why::Open.line());
        run_timed("zırtapoz bıldırcın");
        note(Why::Done);
        timed_failure("Ağ yok.".into());
        assert_eq!(why(), "Çünkü olmadı: Ağ yok.");
        run_timed("zırtapoz bıldırcın");
        assert_eq!(why(), Why::Unclear.line(), "without its words");
    }

    #[test]
    fn an_answer_that_broke_off_is_no_success() {
        fresh();
        begin();
        with(|s| {
            s.ticket = 7;
            s.guess = Some((7, String::new(), "bana bir masal anlat".into()));
        });
        talked(7, Said::Sentence("Bir varmış.".into()));
        talked(7, Said::Failed("model kapandı".into()));
        assert_eq!(why(), Why::Helper.line());
    }

    #[test]
    fn the_question_is_no_answer_of_the_welcome() {
        fresh();
        note(Why::Refused);
        welcome::begin();
        assert!(welcome::waits());
        // Heard by the open question without her name, a TV may have said it.
        shown();
        follow_up("neden yapmadın");
        assert_eq!(shown().pop().as_deref(), Some(NEEDS_NAME));
        assert_eq!(why(), Why::Refused.line());
        with(|s| s.typed = false);
        shown();
        welcome::listen();
        follow_up("Nyx neden yapmadın");
        assert_eq!(shown().pop(), Some(Why::Refused.line()));
        shown();
        assert!(welcome::typed("neden yapmadın"));
        assert_eq!(shown().pop(), Some(Why::Refused.line()));
        assert_eq!(welcome::heard_lines(), 0, "nothing of it is an answer");
        // Nor is an answer a request.
        assert!(welcome::typed("Deniz"));
        assert_eq!(why(), Why::Refused.line());
        welcome::closed();
    }

    #[test]
    fn a_forbidden_order_is_refused() {
        fresh();
        with(|s| {
            s.ticket = 7;
            s.guess = Some((7, String::new(), "ışığı sakın açma".into()));
        });
        begin();
        let help = cloud::Help::Actions(vec![Action::Power(true)]);
        helped(7, Ok(Some(help)));
        assert_eq!(gate::ran(), []);
        assert_eq!(why(), Why::Refused.line());
        with(|s| {
            s.ticket = 9;
            s.guess = Some((9, GIVE_UP.into(), "bir şey".into()));
        });
        begin();
        helped(9, Err("bulut zamanında yanıt vermedi".into()));
        assert_eq!(why(), Why::Helper.line());
    }

    #[test]
    fn a_routine_of_the_same_words_goes_first() {
        fresh();
        routines::set(vec![routines::Routine {
            phrase: "neden olmadı".into(),
            commands: "saat kaç".into(),
        }]);
        assert!(!heard("neden olmadı"));
        routines::set(Vec::new());
        assert!(heard("neden olmadı"));
    }
}
