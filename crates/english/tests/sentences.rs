//! The English sentence set: what has to be understood, and what must not trigger anything.

use nyx_english::read;

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// `text` and the Turkish it has to become; none where it is no command Nyx could know.
fn commands() -> impl Iterator<Item = (&'static str, Option<&'static str>)> {
    let first = lines(include_str!("../testdata/commands.en.txt"));
    let second = lines(include_str!("../testdata/unseen.en.txt"));
    first.chain(second).map(|line| {
        let (text, turkish) = line.split_once('|').unwrap();
        (text.trim(), Some(turkish.trim()).filter(|t| *t != "-"))
    })
}

/// What must run nothing, and what comes of it.
fn silent() -> impl Iterator<Item = &'static str> {
    lines(include_str!("../testdata/silent.en.txt")).chain(
        commands()
            .filter(|(_, turkish)| turkish.is_none())
            .map(|(text, _)| text),
    )
}

#[test]
fn every_command_is_understood() {
    let mut wrong = Vec::new();
    let mut all = 0;
    for (text, turkish) in commands() {
        let Some(turkish) = turkish else { continue };
        all += 1;
        let read = read(text).map(|r| r.turkish);
        if read.as_deref() != Some(turkish) {
            wrong.push(format!("{text}: {read:?}, not {turkish:?}"));
        }
    }
    println!("{} of {all} English commands understood", all - wrong.len());
    assert!(all >= 200, "{all}");
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn what_is_only_said_in_the_room_runs_nothing() {
    let all = silent().count();
    let heard: Vec<String> = silent()
        .filter_map(|text| Some(format!("{text}: {}", read(text)?.turkish)))
        .collect();
    println!("{} of {all} silent sentences triggered", heard.len());
    assert!(all >= 100, "{all}");
    assert!(heard.is_empty(), "{}\n{}", heard.len(), heard.join("\n"));
}

/// The other language's sentences are not for this reader: what one short word is in Turkish
/// another is in English, so only the chosen language is tried.
#[test]
fn turkish_sentences_are_not_read_as_english() {
    #[derive(serde::Deserialize)]
    struct Row {
        text: String,
    }
    let rows: Vec<Row> = serde_json::from_str(include_str!(
        "../../intent/testdata/test_utterances.tr.json"
    ))
    .unwrap();
    assert!(rows.len() >= 150);
    let read: Vec<&str> = rows
        .iter()
        .filter(|row| read(&row.text).is_some())
        .map(|row| row.text.as_str())
        .collect();
    assert!(read.is_empty(), "{read:?}");
}

/// Why the Turkish rules never see an English sentence as it is: they would run some of them for
/// something else, or for nothing that was asked.
#[test]
fn the_turkish_table_would_misread_english() {
    let intents = nyx_intent::Intents::builtin();
    let taken: Vec<String> = silent()
        .chain(commands().map(|(text, _)| text))
        .filter_map(|text| {
            let found = intents.match_text(text)?;
            Some(format!("{text}: {}", found.intent))
        })
        .collect();
    println!(
        "the Turkish table takes {}\n{}",
        taken.len(),
        taken.join("\n")
    );
    assert!(!taken.is_empty());
}

/// Every calculation it makes is one the calculator works out.
#[test]
fn the_calculator_knows_its_sentences() {
    let today = nyx_calc::Date::new(2026, 3, 1).unwrap();
    let sums = [
        "kaç eder",
        "yüzde",
        "karekök",
        "yarısı",
        "gün var",
        "gün kaldı",
        "hangi gün",
        "gün sonra",
    ];
    let units = [
        " kaç euro",
        " kaç dolar",
        " kaç lira",
        " kaç kilometre",
        " kaç santigrat",
        " kaç fit",
        " kaç santimetre",
        " kaç libre",
        " kaç gram",
        " kaç dakika",
    ];
    let mut asked = 0;
    for (text, turkish) in commands() {
        let Some(turkish) = turkish else { continue };
        let own =
            turkish.starts_with(|c: char| c.is_ascii_digit()) || turkish.starts_with("karekök");
        let sum = sums.iter().any(|s| turkish.contains(s)) && !turkish.contains(" yap") && own;
        if sum || units.iter().any(|u| turkish.ends_with(u)) {
            asked += 1;
            assert!(nyx_calc::ask(turkish, today).is_some(), "{text}: {turkish}");
        }
    }
    assert!(asked >= 25, "{asked}");
}

#[test]
fn nothing_private_is_ever_taken_for_a_question_about_the_world() {
    let lines = |text: &'static str| {
        text.lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect::<Vec<_>>()
    };
    let private = lines(include_str!("../testdata/private.en.txt"));
    let world = lines(include_str!("../testdata/public.en.txt"));
    let leaks: Vec<_> = private.iter().filter(|t| nyx_english::public(t)).collect();
    assert!(leaks.is_empty(), "{leaks:#?}");
    let kept: Vec<_> = world.iter().filter(|t| !nyx_english::public(t)).collect();
    println!(
        "{} of {} questions about the world may go; kept: {kept:#?}",
        world.len() - kept.len(),
        world.len()
    );
    // One that is kept costs an answer, not a secret.
    assert!(kept.len() * 10 <= world.len(), "{kept:#?}");
}
