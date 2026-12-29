//! English from the ear to the command, while English is the chosen language.

use nyx_lang::Language;

use super::*;
use crate::language;

fn commands() -> impl Iterator<Item = (&'static str, &'static str)> {
    [
        include_str!("../../../../english/testdata/commands.en.txt"),
        include_str!("../../../../english/testdata/unseen.en.txt"),
    ]
    .into_iter()
    .flat_map(str::lines)
    .filter(|line| !line.starts_with('#'))
    .filter_map(|line| line.split_once('|'))
    .map(|(text, turkish)| (text.trim(), turkish.trim()))
    .filter(|(_, turkish)| *turkish != "-")
}

fn english() {
    reset();
    language::test(Language::English);
    commands_log::recorded();
    gate::ran();
    SHOWN.take();
}

/// Whether one of the rules takes `text`, whatever comes of it.
fn taken(text: &str) -> bool {
    orders(text)
        || small::whole(text)
        || crate::watch::parse(text).is_some()
        || crate::check::parse(text).is_some()
        || crate::extras::taken(text)
        || agenda::parse(text).is_some()
        || crate::wait::parse(text).is_some()
        || teach::asked(text)
        || why::asked(text)
        || journal::undoes(text)
        || more::says(text)
        || crate::dictation::wanted(text)
        || cancels(text)
        // "ışıkları kapat ve müziği duraklat" is for the models, as in Turkish.
        || text.split(" ve ").count() > 1 && text.split(" ve ").all(taken)
        || text.strip_prefix("hayır, ").is_some_and(taken)
}

#[test]
fn every_english_command_becomes_one_a_rule_takes() {
    // Known only when there is such a scene, Lychnos is set up, or a break is on.
    const NEEDS: &[&str] = &["sahnesini aç", "neler çalışıyor", "molayı ertele"];
    reset();
    let lost: Vec<String> = commands()
        .filter(|(_, turkish)| !NEEDS.iter().any(|n| turkish.ends_with(n)) && !taken(turkish))
        .map(|(text, turkish)| format!("{text}: {turkish}"))
        .collect();
    assert!(lost.is_empty(), "{}\n{}", lost.len(), lost.join("\n"));
}

#[test]
fn an_english_order_runs_and_is_logged_as_said() {
    english();
    hear("Turn the lights off, please.");
    assert_eq!(gate::ran(), [Action::Power(false)]);
    assert_eq!(
        commands_log::recorded(),
        [("Turn the lights off, please.".to_owned(), Tier::Rule)]
    );
    hear("set the volume to thirty percent");
    assert_eq!(gate::ran(), [Action::SetVolume(30)]);
    // The same words are nothing while Turkish is chosen.
    language::test(Language::Turkish);
    hear("Turn the lights off, please.");
    assert!(gate::ran().is_empty());
    hear("Işıkları kapat.");
    assert_eq!(gate::ran(), [Action::Power(false)]);
    reset();
}

#[test]
fn what_nothing_knows_runs_nothing_and_leaves_for_no_cloud() {
    english();
    with_cloud();
    for text in [
        "don't turn off the lights",
        "my neighbour's lights are on",
        "I turned off the lights",
        "turn of the wifi",
        "leave the dog alone",
        "ışıkları kapat",
        "what did the doctor say about my rash?",
    ] {
        hear(text);
        assert!(gate::ran().is_empty(), "{text}");
        assert!(cloud::sent().is_empty(), "{text}");
        assert!(cloud::held_back(text), "{text}");
        end_dialog();
    }
    reset();
}

#[test]
fn a_model_may_make_no_command_of_english_nothing_knows() {
    talking_with(|_, take| {
        take(
            "[KOMUT] ışığı kapat
",
        );
        Ok(End::Done)
    });
    language::test(Language::English);
    gate::ran();
    hear("could it be darker than this?");
    talk::tests::run_jobs();
    assert!(gate::ran().is_empty());
    reset();
}

#[test]
fn a_delay_and_an_event_hold_in_english() {
    english();
    hear("turn off the lights in ten minutes");
    assert!(matches!(gate::ran()[..], [Action::Later(..)]));
    // Nobody sees the bus, so it is refused and not run now.
    hear("turn off the lights when the bus comes");
    assert!(gate::ran().is_empty());
    assert!(
        last_line().contains("when something happens"),
        "{}",
        last_line()
    );
    reset();
}

#[test]
fn the_words_of_a_reminder_stay_english() {
    english();
    let read = |text: &str| crate::english::put_back(agenda::parse(&in_turkish(text)).unwrap());
    let agenda::Wish::Add(said) = read("remind me to call Dr. Brown in two hours") else {
        panic!("no reminder");
    };
    assert_eq!(said.text, "call Dr. Brown");
    let agenda::Wish::Task { task, sure } = read("add milk, eggs and bread to my shopping list")
    else {
        panic!("no list");
    };
    assert!(sure);
    let things = ["milk", "eggs", "bread"].map(str::to_owned).to_vec();
    assert_eq!(task, nyx_agenda::Task::Add(things));
    let agenda::Wish::Cancel { words, sure } = read("cancel the dentist reminder") else {
        panic!("no cancel");
    };
    assert!(sure && words.contains("dentist"), "{words}");
    reset();
}

#[test]
fn a_near_miss_is_asked_about_and_a_yes_runs_it() {
    english();
    hear("pose the music please");
    assert!(gate::ran().is_empty());
    assert!(last_line().contains("ause the music"), "{}", last_line());
    follow_up(&in_turkish("yes please"));
    assert_eq!(gate::ran(), [Action::Media(crate::command::Media::Pause)]);
    reset();
}

#[test]
fn a_talk_without_her_name_does_no_more_in_english() {
    english();
    for (text, runs) in [("turn off the lights", true), ("open Chrome", false)] {
        with(|s| s.turns = (0, 0));
        listen_on("", "Merhaba.");
        with(|s| {
            if let Some(dialog) = &mut s.dialog {
                dialog.listening = true;
            }
        });
        follow_up(&in_turkish(text));
        assert_eq!(!gate::ran().is_empty(), runs, "{text}");
        end_dialog();
        with(|s| s.window = None);
    }
    reset();
}

#[test]
fn a_code_said_in_english_is_not_kept() {
    english();
    memory::set_on(true);
    hear("remember that my door code is 4721");
    assert_eq!(last_line(), "I don't keep things like passwords or keys.");
    memory::set_on(false);
    reset();
}

#[test]
fn only_a_question_about_the_world_goes_to_a_cloud() {
    for text in [
        "What is my sister's name?",
        "What is Selin hiding?",
        "My father died last year.",
        "How do I hide a pregnancy?",
    ] {
        talking("Let us talk about it.");
        with_cloud();
        language::test(Language::English);
        hear(text);
        talk::tests::run_jobs();
        assert!(cloud::sent().is_empty(), "{text}");
        reset();
    }
    talking("");
    with_cloud();
    language::test(Language::English);
    // Told before, and not for the cloud.
    talk::remember("My sister is ill.", "I'm sorry.");
    hear("Who wrote Hamlet?");
    talk::tests::run_jobs();
    let ticket = with(|s| s.ticket);
    assert_eq!(cloud::sent(), [(ticket, Vec::new())]);
    assert_eq!(cloud::sent_turns(), [Vec::new()]);
    // What comes back is an answer or nothing, never a command.
    let off = Action::Power(false);
    helped(ticket, Ok(Some(cloud::Help::Actions(vec![off]))));
    assert!(gate::ran().is_empty());
    reset();
}

#[test]
fn small_talk_and_talk_are_answered_in_english() {
    talking("Oh no, take it slowly today.");
    language::test(Language::English);
    hear("Thank you!");
    assert!(["You're welcome.", "Any time.", "Don't mention it."].contains(&last_line().as_str()));
    end_dialog();
    hear("Could you cheer me up a little?");
    talk::tests::run_jobs();
    assert_eq!(last_line(), "Oh no, take it slowly today.");
    reset();
}

/// What is shown for the English commands of the test set, in English but for a few. The lines that
/// stay Turkish are printed, for `replies.txt`.
#[test]
fn most_commands_are_answered_in_english() {
    let (mut said, mut missed) = (0, 0);
    let mut turkish = std::collections::BTreeMap::new();
    for (text, turkish_of) in commands() {
        // It opens a window.
        if crate::dictation::wanted(turkish_of) {
            continue;
        }
        english();
        println!("> {text}");
        hear(text);
        for line in SHOWN.take().into_iter().filter(|line| !line.is_empty()) {
            said += 1;
            if crate::english::spoken(&line) == Language::Turkish {
                missed += 1;
                turkish.insert(line, text);
            }
        }
        end_dialog();
        with(|s| s.window = None);
    }
    reset();
    println!("{} of {said} lines stay Turkish: {turkish:#?}", missed);
    assert!(missed * 20 <= said, "{turkish:#?}");
}

/// Told by the line as it came: once put into English it would not be known for a secret.
#[test]
fn a_secret_line_is_not_kept_and_no_text_is_put_into_english() {
    english();
    small::secret("Müzik durdu.");
    show(NyxState::Happy, "Müzik durdu.", true);
    assert_eq!(
        (last_line().as_str(), small::kept()),
        ("Müzik durdu.", None)
    );
    show(NyxState::Happy, "Tamam.", true);
    assert_eq!(small::kept().as_deref(), Some(last_line().as_str()));
    assert_ne!(last_line(), "Tamam.");
    // The next time it is hers again.
    show(NyxState::Happy, "İptal edildi.", true);
    assert_eq!(last_line(), "Cancelled.");
    crate::english::as_is("İptal edildi.");
    show(NyxState::Happy, "İptal edildi.", true);
    assert_eq!(last_line(), "İptal edildi.");
    // Also when it is said again after the island was cleared.
    show(NyxState::Idle, "", false);
    hear("say that again");
    assert_eq!(last_line(), "İptal edildi.");
    reset();
}

#[test]
fn the_reason_of_a_failure_is_told_in_english() {
    english();
    why::begin();
    show(NyxState::Error, GIVE_UP, true);
    hear("why didn't you do it");
    assert!(
        last_line().starts_with("I didn't understand"),
        "{}",
        last_line()
    );
    why::begin();
    show(NyxState::Error, "Işığa ulaşılamadı.", true);
    hear("why didn't you do it");
    assert!(
        last_line().starts_with("Because it didn't work: ") && !last_line().contains('ş'),
        "{}",
        last_line()
    );
    reset();
}

/// The cloud asked before the models of this computer gets no private English either, and no model
/// makes a command of what no rule knows.
#[test]
fn asked_first_the_cloud_gets_no_private_english() {
    let private = include_str!("../../../../english/testdata/private.en.txt");
    let private = private
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'));
    talking("Let us talk about it.");
    first_the_cloud();
    language::test(Language::English);
    for (at, text) in private.enumerate() {
        with(|s| (s.talk, s.llm) = (at % 4 > 0, true));
        hear(text);
        talk::tests::run_jobs();
        end_dialog();
        assert!(cloud::sent().is_empty(), "{text}");
        assert!(cloud::sent_turns().is_empty(), "{text}");
    }
    talking("");
    first_the_cloud();
    language::test(Language::English);
    with(|s| s.llm = true);
    gate::held();
    hear("Who wrote Hamlet?");
    talk::tests::run_jobs();
    assert_eq!(cloud::sent().len(), 1);
    // It fails: the talk of this computer is next, not the model that makes commands.
    helped(with(|s| s.ticket), Ok(None));
    assert!(!gate::held().contains(&"small model".to_owned()));
    reset();
}

/// The language may be changed while the cloud thinks.
#[test]
fn a_question_gets_only_an_answer_in_any_language() {
    talking("");
    with_cloud();
    language::test(Language::English);
    hear("Nyx, who wrote Hamlet?");
    talk::tests::run_jobs();
    assert_eq!(cloud::sent().len(), 1);
    language::test(Language::Turkish);
    gate::ran();
    let off = Action::Power(false);
    helped(
        with(|s| s.ticket),
        Ok(Some(cloud::Help::Actions(vec![off]))),
    );
    assert!(gate::ran().is_empty());
    reset();
}

#[test]
fn a_line_is_read_in_the_language_it_was_put_into() {
    english();
    let line = crate::english::reply("«Çiğdem.txt» açılıyor.");
    assert!(line.starts_with("Opening"), "{line}");
    assert_eq!(crate::english::spoken(&line), Language::English);
    assert_eq!(
        crate::english::spoken("Bunu bilmiyorum."),
        Language::Turkish
    );
    assert_eq!(crate::english::spoken("Paris."), Language::English);
    reset();
}
