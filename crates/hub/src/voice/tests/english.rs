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
    assert!(last_line().contains("Bir şey olunca"), "{}", last_line());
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
    assert_eq!(last_line(), "Şifre ya da anahtar gibi şeyleri saklamam.");
    memory::set_on(false);
    reset();
}
