//! Teaching her a routine by voice or in the typed bar: "Bundan sonra «sinema» deyince ışığı kıs,
//! müziği durdur". She says it back and keeps it only on a yes, with the checks of the settings
//! page. Only the user's own sentence teaches: it is no [`Action`], so no model, file, timer or
//! routine can.

use std::cell::RefCell;

use super::{
    routines::{Routine, add, all, has, pieces, same, step},
    *,
};

/// How many routines are named aloud.
const MAX_NAMED: usize = 6;
/// The same sentence missed again within this time gets the hint in [`hint`].
const AGAIN: Duration = Duration::from_secs(2 * 60);
const NONE_YET: &str =
    "Henüz bir rutin yok. «Bundan sonra sinema deyince ışığı kıs» gibi söyle, öğreneyim.";
const WHICH: &str = "Hangi rutini sileyim? Adıyla söyle.";
const ONE_ONLY: &str = "Bir seferde tek bir söz öğretebilirsin.";

/// What the open question is about.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Asked {
    /// Whether to keep this routine, in place of the one of its name if there is one.
    Keep {
        new: Routine,
        replaces: bool,
    },
    Forget(String),
}

#[derive(Debug, PartialEq)]
struct Lesson {
    phrase: String,
    commands: String,
    /// Said with "bundan sonra" or "öğren", which only a lesson begins with.
    sure: bool,
}

#[derive(Debug, PartialEq)]
enum Wish {
    Teach(Lesson),
    List,
    /// The name, empty when none was said.
    Forget(String),
}

thread_local! {
    /// The sentence missed last, and when.
    static MISSED: RefCell<Option<(String, Instant)>> = const { RefCell::new(None) };
}

/// Whether `text` changes a routine, once it is agreed to.
pub(crate) fn changes(text: &str) -> bool {
    wish(text).is_some_and(|wish| !matches!(wish, Wish::List))
}

/// Whether `text` teaches, lists or deletes a routine.
pub(super) fn asked(text: &str) -> bool {
    wish(text).is_some()
}

/// Whether `text` has the form of a lesson. Its commands may go on after a pause, so it is never
/// taken for whole; asked on the engine's thread, where the routines and the table are not.
pub(super) fn begins(text: &str) -> bool {
    lesson(text).is_some()
}

/// Takes `text` when it is about the routines; `false` when it is not.
pub(super) fn heard(text: &str) -> bool {
    let Some(wish) = wish(text) else {
        return false;
    };
    outdate();
    match wish {
        Wish::Teach(lesson) => teach(&lesson),
        Wish::List => show(NyxState::Happy, &listed(), true),
        Wish::Forget(name) => forget(&name),
    }
    true
}

/// Takes `text` as the answer to `asked`: only a yes keeps or deletes anything, and what is no
/// answer is a new sentence.
pub(super) fn answer(asked: Asked, text: &str) {
    let agreed = agreed(&asked, text);
    end_dialog();
    match (agreed, asked) {
        (Some(true), Asked::Keep { new, replaces }) => {
            island::said(text);
            let mut routines = all();
            if replaces {
                routines.retain(|r| !same(&r.phrase, &new.phrase));
            }
            // Checked again, as the page may have changed them while she asked.
            let kept = add(&mut routines, &new.phrase, &new.commands)
                .and_then(|()| crate::shell::keep_routines(routines));
            told(kept.map(|()| format!("Tamam, «{}» deyince yaparım.", new.phrase)));
        }
        (Some(true), Asked::Forget(phrase)) => {
            island::said(text);
            let mut routines = all();
            routines.retain(|r| !same(&r.phrase, &phrase));
            let kept = crate::shell::keep_routines(routines);
            told(kept.map(|()| format!("Tamam, «{phrase}» rutinini sildim.")));
        }
        (Some(false), _) => {
            why::note(why::Why::Declined);
            crate::speech::stop();
            show(NyxState::Idle, "", false);
        }
        (None, _) if with(|s| s.typed) => respond(text, Trigger::Hotkey),
        (None, _) => respond(text, Trigger::Listen),
    }
}

/// `why`, the line for `text` that nothing knew, with one sentence more when the same was missed
/// just before: how to teach it.
pub(super) fn hint(text: &str, why: &str) -> String {
    let phrase = bare(text);
    let nameable = why == unmatched(text)
        && !text.trim_end().ends_with('?')
        && !nyx_memory::looks_secret(text)
        // "Çıkıyorum" may be a name, "bugün çok yoruldum" is talk.
        && (phrase.split_whitespace().count() == 1 || !nyx_talk::states(text))
        && add(&mut Vec::new(), phrase, "ışığı aç").is_ok();
    let before = MISSED.take();
    if !nameable {
        return why.to_owned();
    }
    if before.is_some_and(|(said, at)| same(&said, text) && at.elapsed() < AGAIN) {
        return format!(
            "{why} Bana öğretebilirsin: «Bundan sonra {phrase} deyince ışığı aç» gibi söyle."
        );
    }
    MISSED.set(Some((text.to_owned(), Instant::now())));
    why.to_owned()
}

fn told(result: Result<String, String>) {
    match result {
        Ok(line) => show(NyxState::Happy, &line, true),
        Err(why) => show(NyxState::Error, &why, true),
    }
}

fn teach(lesson: &Lesson) {
    let phrase = named(&lesson.phrase).unwrap_or(&lesson.phrase);
    if !phrase.is_empty() && lesson.commands.is_empty() {
        return told(Err(format!("«{phrase}» deyince ne yapacağımı da söyle.")));
    }
    if marker(&folded(&lesson.commands), 0).is_some() {
        return told(Err(ONE_ONLY.to_owned()));
    }
    let mut routines = all();
    let at = routines.iter().position(|r| same(&r.phrase, phrase));
    let old = at.map(|at| routines.remove(at));
    if let Err(why) = add(&mut routines, phrase, &steps(&lesson.commands).join(", ")) {
        return told(Err(why));
    }
    let Some(new) = routines.pop() else { return };
    if old
        .as_ref()
        .is_some_and(|r| same(&r.commands, &new.commands))
    {
        return told(Ok(format!("«{phrase}» deyince zaten bunu yapıyorum.")));
    }
    let question = match &old {
        Some(old) => format!(
            "«{phrase}» rutini zaten var: {}. Şununla değiştireyim mi: {}?",
            old.commands.trim_end_matches('.'),
            new.commands
        ),
        None => format!("«{phrase}» deyince {}?", said_back(&new.commands)),
    };
    let replaces = old.is_some();
    ask_here(&question, |s| {
        s.lesson = Some(Asked::Keep { new, replaces });
    });
}

fn forget(name: &str) {
    if name.is_empty() {
        return told(Err(WHICH.to_owned()));
    }
    let Some(routine) = all().into_iter().find(|r| same(&r.phrase, name)) else {
        return told(Err(format!("«{name}» diye bir rutin yok.")));
    };
    ask_here(
        &format!("«{}» rutinini sileyim mi?", routine.phrase),
        |s| {
            s.lesson = Some(Asked::Forget(routine.phrase));
        },
    );
}

/// The names of the routines, at most [`MAX_NAMED`] of them.
fn listed() -> String {
    let all = all();
    if all.is_empty() {
        return NONE_YET.to_owned();
    }
    let names: Vec<String> = (all.iter().take(MAX_NAMED))
        .map(|r| format!("«{}»", r.phrase))
        .collect();
    let names = names.join(", ");
    match all.len().saturating_sub(MAX_NAMED) {
        0 => format!("{} rutin var: {names}.", all.len()),
        more => format!(
            "{} rutin var: {names} ve {more} tane daha. Hepsi Asistan sayfasında.",
            all.len()
        ),
    }
}

/// A yes or no to `asked`, which its own verbs answer too: "kaydet", "sil", "değiştirme". A no
/// with more words after it is still a no, as what it adds would run now.
fn agreed(asked: &Asked, text: &str) -> Option<bool> {
    let folded = nyx_intent::fold(text);
    let deletes = matches!(asked, Asked::Forget(_));
    let words: Vec<&str> = folded
        .split(' ')
        .map(|word| match word {
            "kaydet" | "ogren" | "degistir" if !deletes => "evet",
            "sil" | "unut" | "kaldir" if deletes => "evet",
            "sil" | "unut" => "hayir",
            "kaydetme" | "ogrenme" | "degistirme" | "silme" | "unutma" | "kaldirma" | "yapma"
            | "kalsin" | "istemem" | "gerek" | "olmaz" => "hayir",
            "yap" | "isterim" => "evet",
            word => word,
        })
        .collect();
    match words.first() {
        Some(&("hayir" | "yok" | "istemiyorum")) => Some(false),
        _ => agrees(&words.join(" ")),
    }
}

fn wish(text: &str) -> Option<Wish> {
    if let Some(lesson) = lesson(text) {
        let taught = lesson.sure || orderly(&lesson);
        return taught.then_some(Wish::Teach(lesson));
    }
    if lists(text) {
        return Some(Wish::List);
    }
    forgets(text).map(Wish::Forget)
}

/// "Bundan sonra sinema deyince …", "sinema dediğimde artık …" and "sinema dersem …" as its name
/// and commands, by their form alone.
fn lesson(text: &str) -> Option<Lesson> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let folded = folded(text);
    let start = address(&folded);
    let (from, mut sure, mut opened) = opener(&folded, start);
    let (at, to, mine) = marker(&folded, from)?;
    let (rest, also_sure, also_opened) = opener(&folded, to);
    sure |= also_sure;
    opened |= also_opened;
    if !opened && !mine {
        return None;
    }
    Some(Lesson {
        phrase: phrase(&words[from..at], &folded[from..at]),
        commands: bare(&words[rest..].join(" ")).to_owned(),
        sure,
    })
}

/// Each word as [`nyx_intent::fold`] has it, so the places stay those of the words.
fn folded(text: &str) -> Vec<String> {
    text.split_whitespace().map(nyx_intent::fold).collect()
}

/// How many words only call her.
fn address(folded: &[String]) -> usize {
    let calls = |word: &&String| ["hey", "nyx", "lutfen"].contains(&word.as_str());
    folded.iter().take_while(calls).count()
}

/// Where what follows "bundan sonra", "artık" or "öğren" at `from` begins, whether one that only
/// begins a lesson is among them, and whether there is any.
fn opener(folded: &[String], from: usize) -> (usize, bool, bool) {
    const SURE: &[&[&str]] = &[
        &["bundan", "sonra"],
        &["bundan", "boyle"],
        &["ogren"],
        &["sunu", "ogren"],
        &["bunu", "ogren"],
        &["sana", "ogreteyim"],
        &["sana", "bir", "sey", "ogreteyim"],
    ];
    let (mut at, mut sure) = (from, false);
    loop {
        let rest = &folded[at..];
        let begins = |words: &&&[&str]| {
            rest.len() >= words.len() && rest.iter().zip(words.iter()).all(|(a, b)| a == b)
        };
        if let Some(words) = SURE.iter().find(begins) {
            at += words.len();
            sure = true;
        } else if rest.first().is_some_and(|word| word == "artik") {
            at += 1;
        } else {
            return (at, sure, at > from);
        }
    }
}

/// The first "deyince" from `from` on: where it begins and ends, and whether it is surely the user
/// who will say the words before it.
fn marker(folded: &[String], from: usize) -> Option<(usize, usize, bool)> {
    (from..folded.len()).find_map(|at| {
        let next = folded.get(at + 1).map_or("", String::as_str);
        match folded[at].as_str() {
            "deyince" | "diyince" | "soyleyince" => Some((at, at + 1, false)),
            "dedigimde" | "dersem" | "soyledigimde" | "soylersem" => Some((at, at + 1, true)),
            "dedigim" if ["zaman", "an", "anda"].contains(&next) => Some((at, at + 2, true)),
            _ => None,
        }
    })
}

/// The name among `words`, without its quotes and what only leads to it ("ben sana …").
fn phrase(words: &[&str], folded: &[String]) -> String {
    let mut from = 0;
    while let Some(word) = folded.get(from) {
        let leads = match word.as_str() {
            "sana" | "eger" => true,
            // "Ben çıkıyorum" may be all of it.
            "ben" => !(folded.last()).is_some_and(|w| w.ends_with("um") || w.ends_with("im")),
            _ => false,
        };
        if !leads || from + 1 == words.len() {
            break;
        }
        from += 1;
    }
    bare(&words[from..].join(" ")).to_owned()
}

/// `text` without the quotes and marks around it.
fn bare(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || "'\"‘’“”«»„.,:;!?…".contains(c))
}

/// Whether what is not surely a lesson is one: its commands hold an order, and its name is a name.
/// "Artık öyle deyince kızıyorum" is talk.
fn orderly(lesson: &Lesson) -> bool {
    let name = nyx_intent::fold(&lesson.phrase);
    let last = name.rsplit(' ').next().unwrap_or_default();
    if ["", "ne", "oyle", "boyle", "bunu", "sunu", "onu"].contains(&last) {
        return false;
    }
    steps(&lesson.commands).iter().any(|piece| {
        let verb = piece.rsplit(' ').next().is_some_and(|w| verb(w).is_some());
        // "Işığı kapattın" tells her what she did.
        let did = ["din", "tin", "dun", "tun"];
        let told = nyx_talk::states(piece)
            || (did.iter()).any(|end| nyx_intent::fold(piece).ends_with(end));
        verb || orders(piece) && !cancels(piece) && !told
    })
}

/// "Hangi rutinler var?", "Ne öğrendin benden?"
fn lists(text: &str) -> bool {
    let folded = folded(text);
    let words: Vec<&str> = (folded[address(&folded)..].iter())
        .map(String::as_str)
        .collect();
    let has = |among: &[&str]| words.iter().any(|w| among.contains(w));
    let what = has(&["ne", "neler", "neleri"]);
    let learned = what && has(&["ogrendin"]) && (has(&["benden"]) || words.len() == 2)
        || what && has(&["ogrettim"]) && has(&["sana"]);
    let routines = words.iter().any(|w| w.starts_with("rutinler"))
        && (what || has(&["hangi", "say", "soyle", "listele", "goster"]));
    words.len() <= 5 && (learned || routines)
}

/// The name in "sinema rutinini unut". "Unut …" is the memory's unless there is such a routine.
fn forgets(text: &str) -> Option<String> {
    const VERBS: &[&str] = &["unut", "sil", "kaldir"];
    const ROUTINE: &[&str] = &["rutin", "rutini", "rutinini", "rutinimi"];
    let folded = folded(text);
    let mut words: Vec<(&str, &str)> = (text.split_whitespace())
        .zip(folded.iter().map(String::as_str))
        .skip(address(&folded))
        .collect();
    while words.pop_if(|(_, w)| *w == "lutfen").is_some() {}
    let said = |words: &[(&str, &str)]| {
        let words: Vec<&str> = words.iter().map(|(word, _)| *word).collect();
        bare(&words.join(" ")).to_owned()
    };
    match words.as_slice() {
        [name @ .., (_, routine), (_, verb)]
            if ROUTINE.contains(routine) && VERBS.contains(verb) =>
        {
            let other = ["liste", "yapilacak", "ajanda", "takvim", "hatirlatici"];
            let kept = !(name.iter()).any(|(_, w)| other.iter().any(|o| w.starts_with(o)));
            let name = said(name);
            (kept || has(&name)).then_some(name)
        }
        [(_, verb), name @ .., (_, routine)]
            if ROUTINE.contains(routine) && VERBS.contains(verb) =>
        {
            Some(said(name)).filter(|name| has(name))
        }
        _ => None,
    }
}

/// The commands of a spoken list. Whisper hears few commas, so it is cut after a verb as well
/// ("ışığı kıs müziği durdur", "ışığı kısıp müziği durdur").
fn steps(commands: &str) -> Vec<String> {
    let mut steps = Vec::new();
    for piece in pieces(commands) {
        let parts = parts(&piece);
        // "Kapıyı aç şarkısını çal" is one song, not two orders.
        let title = || {
            parts.iter().any(|part| step(part).is_err())
                && matches!(
                    step(&piece),
                    Ok((Action::Search(..) | Action::Playlist(_), _))
                )
        };
        if parts.len() > 1 && title() {
            steps.push(piece);
        } else {
            steps.extend(parts);
        }
    }
    steps
}

/// `piece` cut after each of its verbs, without the words that only join the parts.
fn parts(piece: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    for word in piece.split_whitespace().chain([""]) {
        let joined = ORDERS
            .iter()
            .find(|v| forms(v).0 == nyx_intent::normalize(word));
        if !word.is_empty() {
            words.push(joined.unwrap_or(&word));
        }
        // A verb alone says nothing, and "aç" may begin a title.
        let ends = joined.is_some() || verb(word).is_some();
        if word.is_empty() || ends && words.len() > 1 {
            let part = tidy(&std::mem::take(&mut words));
            parts.extend(Some(part).filter(|part| !part.is_empty()));
        }
    }
    parts
}

/// The words of one command without "sonra", "bir de" before it and "lütfen" after it.
fn tidy(words: &[&str]) -> String {
    let folded: Vec<String> = words.iter().map(|w| nyx_intent::fold(w)).collect();
    let mut from = 0;
    while let Some(word) = folded.get(from) {
        let also = word == "bir" && folded.get(from + 1).is_some_and(|w| w == "de");
        if also {
            from += 2;
        } else if ["ve", "sonra", "ardindan", "de", "da", "lutfen"].contains(&word.as_str()) {
            from += 1;
        } else {
            break;
        }
    }
    let polite = folded[from..].iter().rev().take_while(|w| *w == "lutfen");
    let to = words.len() - polite.count();
    bare(&words[from..to].join(" ")).to_owned()
}

/// The verb of an order `word` is.
fn verb(word: &str) -> Option<&'static str> {
    let word = nyx_intent::normalize(word);
    ORDERS.iter().copied().find(|verb| *verb == word)
}

/// "Durdurup" and "durdurayım" of "durdur".
fn forms(verb: &str) -> (String, String) {
    let vowel = |c: &char| "aeıioöuü".contains(*c);
    let (close, open, last) = match verb.chars().rev().find(vowel) {
        Some('a' | 'ı') => ('ı', 'a', 'ı'),
        Some('o' | 'u') => ('u', 'a', 'ı'),
        Some('ö' | 'ü') => ('ü', 'e', 'i'),
        _ => ('i', 'e', 'i'),
    };
    let stem = match verb {
        "git" => "gid".to_owned(),
        _ if verb.ends_with(|c| vowel(&c)) => format!("{verb}y"),
        _ => verb.to_owned(),
    };
    (format!("{stem}{close}p"), format!("{stem}{open}y{last}m"))
}

/// The commands as her question: "ışığı kısıp müziği durdurayım mı"; those without a verb she
/// knows are only listed.
fn said_back(commands: &str) -> String {
    let steps = pieces(commands);
    let split = |step: &String| {
        let (rest, last) = step.rsplit_once(' ')?;
        Some((rest.to_owned(), forms(verb(last)?)))
    };
    let Some(steps) = steps.iter().map(split).collect::<Option<Vec<_>>>() else {
        return format!("şunları yapayım mı: {}", steps.join(", "));
    };
    let many = steps.len();
    let mut line = String::new();
    for (at, (rest, (and, last))) in steps.into_iter().enumerate() {
        if at + 1 == many {
            line.push_str(&format!("{rest} {last} {}", ask_word(&last)));
        } else {
            let comma = if at + 2 < many { "," } else { "" };
            line.push_str(&format!("{rest} {and}{comma} "));
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::{
        super::routines::tests::fresh,
        super::tests::{dictation_begins, shown, utterance},
        *,
    };
    use crate::command::Media;

    const CINEMA: &str = "Bundan sonra 'sinema' deyince ışığı kıs, müziği durdur.";

    /// The routines, as "sinema: ışığı kıs, müziği durdur".
    fn kept() -> Vec<String> {
        all()
            .iter()
            .map(|r| format!("{}: {}", r.phrase, r.commands))
            .collect()
    }

    /// What she says to the typed `text`.
    fn told_to(text: &str) -> String {
        shown();
        assert_eq!(typed(text, false), Ok(()), "{text}");
        shown().pop().unwrap_or_default()
    }

    #[test]
    fn a_name_and_its_commands_are_read_from_many_wordings() {
        fresh(&[]);
        for (text, phrase, commands) in [
            (CINEMA, "sinema", "ışığı kıs, müziği durdur"),
            (
                "Nyx, bundan sonra sinema deyince ışığı kıs müziği durdur",
                "sinema",
                "ışığı kıs, müziği durdur",
            ),
            (
                "Bundan böyle “iyi geceler” dediğimde ışığı kapat ve sesi kıs.",
                "iyi geceler",
                "ışığı kapat, sesi kıs",
            ),
            (
                "artık çıkıyorum dersem ışığı kapat",
                "çıkıyorum",
                "ışığı kapat",
            ),
            (
                "Öğren: sinema deyince ışığı kısıp müziği durdur",
                "sinema",
                "ışığı kıs, müziği durdur",
            ),
            (
                "Şunu öğren, sinema diyince ışığı kıs, sonra müziği durdur lütfen",
                "sinema",
                "ışığı kıs, müziği durdur",
            ),
            (
                "Sinema deyince bundan sonra ışığı kıs bir de saat kaç",
                "Sinema",
                "ışığı kıs, saat kaç",
            ),
            ("Sinema dediğimde ışığı kıs", "Sinema", "ışığı kıs"),
            ("Sinema dediğim zaman ışığı kıs", "Sinema", "ışığı kıs"),
            (
                "bundan sonra ben sana sinema dediğimde ışığı kıs",
                "sinema",
                "ışığı kıs",
            ),
            (
                "bundan sonra ben çıkıyorum deyince ışığı kapat",
                "ben çıkıyorum",
                "ışığı kapat",
            ),
            (
                "bundan sonra uyuyorum deyince 10 dakika sonra ışığı kapat",
                "uyuyorum",
                "10 dakika sonra ışığı kapat",
            ),
            (
                "bundan sonra ders zamanı deyince spotify'dan ateş ve su çal, sesi yüzde 20 yap",
                "ders zamanı",
                "spotify'dan ateş ve su çal, sesi yüzde 20 yap",
            ),
        ] {
            let Some(Wish::Teach(lesson)) = wish(text) else {
                panic!("{text}")
            };
            assert_eq!(lesson.phrase, phrase, "{text}");
            assert_eq!(steps(&lesson.commands).join(", "), commands, "{text}");
            assert!(!whole(text), "more may follow a pause: {text}");
        }
    }

    #[test]
    fn she_says_it_back_and_keeps_it_only_on_a_yes() {
        fresh(&[]);
        for (yes, keeps) in [
            ("hayır", false),
            ("Hayır, mavi yap", false),
            ("Yok, sesi kıs", false),
            ("İstemiyorum, sesi kıs", false),
            ("vazgeç", false),
            ("kaydetme", false),
            ("unut gitsin", false),
            ("evet", true),
        ] {
            assert_eq!(
                told_to(CINEMA),
                "«sinema» deyince ışığı kısıp müziği durdurayım mı?"
            );
            assert!(asks() && kept().is_empty(), "nothing is kept unasked");
            let line = told_to(yes);
            assert!(!asks() && with(|s| s.lesson.is_none()), "{yes}");
            if keeps {
                assert_eq!(line, "Tamam, «sinema» deyince yaparım.");
                assert_eq!(kept(), ["sinema: ışığı kıs, müziği durdur"]);
            } else {
                assert!(kept().is_empty(), "{yes}");
            }
            assert!(gate::ran().is_empty(), "teaching runs nothing: {yes}");
        }
        respond("Sinema.", Trigger::Wake);
        assert!(!gate::ran().is_empty(), "and the name runs it");
        fresh(&[]);
    }

    #[test]
    fn a_spoken_answer_counts_and_a_new_sentence_is_one() {
        fresh(&[]);
        respond(CINEMA, Trigger::Wake);
        assert_eq!(mood(), Some(NyxState::Listening));
        follow_up("Evet, kaydet.");
        assert_eq!(kept().len(), 1);
        respond("Bundan sonra film deyince sesi kıs", Trigger::Wake);
        follow_up("müziği aç");
        assert_eq!(gate::ran(), [Action::Media(Media::Play)]);
        assert_eq!(kept().len(), 1, "it is no yes");
        // An old question takes no later yes.
        respond("Bundan sonra film deyince sesi kıs", Trigger::Wake);
        no_answer();
        respond("evet", Trigger::Wake);
        assert_eq!(kept().len(), 1);
        fresh(&[]);
    }

    #[test]
    fn commands_without_a_known_verb_are_listed_in_the_question() {
        fresh(&[]);
        for (commands, line) in [
            ("ışığı aç", "ışığı açayım mı"),
            ("sesi yüzde 20 yap", "sesi yüzde 20 yapayım mı"),
            (
                "ışığı söndür, müziği oynat, sesi kıs",
                "ışığı söndürüp, müziği oynatıp sesi kısayım mı",
            ),
            ("siteye git", "siteye gideyim mi"),
            ("haberleri oku", "haberleri okuyayım mı"),
            ("saati söyle", "saati söyleyeyim mi"),
            (
                "ışığı aç, saat kaç",
                "şunları yapayım mı: ışığı aç, saat kaç",
            ),
        ] {
            assert_eq!(said_back(commands), line);
        }
    }

    #[test]
    fn what_the_page_refuses_is_refused_with_the_reason() {
        fresh(&[("çıkıyorum", "ışığı kapat")]);
        let six = "saat kaç, ".repeat(7);
        for (text, why) in [
            (
                "bundan sonra ışığı kapat deyince müziği durdur",
                "zaten bir komut",
            ),
            (
                "bundan sonra hangi rutinler var deyince sesi kıs",
                "zaten bir komut",
            ),
            ("bundan sonra hey nyx deyince sesi kıs", "Benim adım"),
            ("bundan sonra evet deyince sesi kıs", "durdurma ya da yanıt"),
            (
                "bundan sonra tamam deyince sesi kıs",
                "durdurma ya da yanıt",
            ),
            ("bundan sonra dur deyince sesi kıs", "en az 4"),
            ("bundan sonra peki deyince sesi kıs", "çok geçer"),
            ("bundan sonra bilmiyorum deyince sesi kıs", "çok geçer"),
            (
                "bundan sonra geri al deyince sesi kıs",
                "durdurma ya da yanıt",
            ),
            ("bundan sonra deyince sesi kıs", "sözü yaz"),
            ("bundan sonra sinema deyince", "ne yapacağımı"),
            ("bundan sonra sinema deyince kahve yap", "«kahve yap»"),
            ("artık sinema deyince kahve yap", "«kahve yap»"),
            (
                "bundan sonra sinema deyince ışığı kıs kahve yap",
                "«kahve yap»",
            ),
            (
                "bundan sonra sinema deyince bilgisayarı kapat",
                "bilgisayar rutinle",
            ),
            ("bundan sonra sinema deyince wifi kapat", "Wi-Fi"),
            ("sinema dediğimde wifi kapat", "Wi-Fi"),
            (
                "bundan sonra sinema deyince ekranda not defterini aç",
                "ekran görev",
            ),
            (
                "bundan sonra sinema deyince indirilenler klasörünü aç",
                "dosya ve",
            ),
            ("bundan sonra sinema deyince çıkıyorum", "başka bir rutini"),
            (
                "bundan sonra sinema deyince perde deyince ışığı kıs",
                "tek bir söz",
            ),
            (
                "bundan sonra sinema deyince çıkıyorum rutinini sil",
                "rutinde çalışmaz",
            ),
            (&format!("bundan sonra sinema deyince {six}"), "en çok 6"),
        ] {
            let line = told_to(text);
            assert!(line.contains(why), "{text}: {line}");
            assert!(!asks(), "{text}");
            assert_eq!(mood(), Some(NyxState::Error), "{text}");
        }
        assert_eq!(kept(), ["çıkıyorum: ışığı kapat"]);
        assert!(gate::ran().is_empty());
        fresh(&[]);
    }

    #[test]
    fn a_routine_of_that_name_is_replaced_only_after_she_said_so() {
        fresh(&[("Sinema", "ışığı kapat"), ("film", "sesi kıs")]);
        let line = told_to(CINEMA);
        assert_eq!(
            line,
            "«sinema» rutini zaten var: ışığı kapat. \
             Şununla değiştireyim mi: ışığı kıs, müziği durdur?"
        );
        told_to("hayır");
        assert_eq!(kept(), ["Sinema: ışığı kapat", "film: sesi kıs"]);
        told_to(CINEMA);
        told_to("değiştir");
        assert_eq!(
            kept(),
            ["film: sesi kıs", "sinema: ışığı kıs, müziği durdur"]
        );
        assert!(told_to(CINEMA).contains("zaten bunu yapıyorum"));
        assert!(!asks());
        fresh(&[]);
    }

    #[test]
    fn one_made_on_the_page_while_she_asks_is_not_written_over() {
        fresh(&[]);
        told_to(CINEMA);
        let mut routines = all();
        assert_eq!(add(&mut routines, "sinema", "sesi kıs"), Ok(()));
        routines::set(routines);
        assert!(told_to("evet").contains("zaten var"));
        assert_eq!(kept(), ["sinema: sesi kıs"]);
        fresh(&[]);
    }

    #[test]
    fn a_routine_is_deleted_only_on_a_yes() {
        fresh(&[("sinema", "ışığı kıs"), ("iyi geceler", "sesi kıs")]);
        for text in [
            "Sinema rutinini unut",
            "Nyx, sinema rutinini sil lütfen.",
            "unut sinema rutinini",
        ] {
            assert_eq!(told_to(text), "«sinema» rutinini sileyim mi?");
            told_to("hayır");
            assert_eq!(kept().len(), 2, "{text}");
        }
        told_to("iyi geceler rutinini kaldır");
        assert_eq!(
            told_to("evet, sil"),
            "Tamam, «iyi geceler» rutinini sildim."
        );
        assert_eq!(kept(), ["sinema: ışığı kıs"]);
        assert_eq!(told_to("spor rutinini sil"), "«spor» diye bir rutin yok.");
        assert_eq!(told_to("rutini sil"), WHICH);
        assert!(!asks());
        fresh(&[]);
    }

    #[test]
    fn she_names_what_she_was_taught_but_not_without_end() {
        fresh(&[]);
        assert_eq!(told_to("Ne öğrendin benden?"), NONE_YET);
        fresh(&[("sinema", "ışığı kıs"), ("çıkıyorum", "sesi kıs")]);
        for text in [
            "Ne öğrendin benden?",
            "Benden neler öğrendin",
            "Hangi rutinler var?",
            "Nyx, rutinlerim neler?",
            "Sana ne öğrettim?",
            "Rutinleri say",
        ] {
            let line = told_to(text);
            assert_eq!(line, "2 rutin var: «sinema», «çıkıyorum».", "{text}");
        }
        let many: Vec<(String, &str)> =
            (0..9).map(|n| (format!("rutin {n}"), "sesi kıs")).collect();
        let many: Vec<(&str, &str)> = many.iter().map(|(p, c)| (p.as_str(), *c)).collect();
        fresh(&many);
        let line = told_to("hangi rutinler var");
        assert!(line.contains("«rutin 5» ve 3 tane daha"), "{line}");
        assert!(!line.contains("«rutin 6»"), "{line}");
        fresh(&[]);
    }

    #[test]
    fn what_only_sounds_like_teaching_is_left_alone() {
        fresh(&[("sinema", "ışığı kıs")]);
        for text in [
            "ışığı kıs, müziği durdur",
            "bundan sonra sesi kıs",
            "bundan sonraki şarkıya geç",
            "artık ışığı kapat",
            "artık yeter",
            "öğren bakalım hava nasıl",
            "bana ingilizce öğret",
            "Discord kapanınca ışığı kıs",
            "10 dakika sonra ışığı kapat",
            "sinema",
            "sinema modunu aç",
            "bugün ne öğrendin okulda",
            "artık öyle deyince kızıyorum",
            "annem gel deyince gittim",
            "annem gel deyince kapıyı aç",
            "ışığı aç dediğimde açmadın",
            "dün sinema dediğimde ışığı kapattın",
            "ne dersem yap",
            "ne dersin",
            "sen ne diyorsun",
            "unut kediyi",
            "bunu unut",
            "unut spor rutinini",
            "hatırla kedimin adı Pamuk",
            "listemden süt almayı sil",
            "listemden spor rutinini sil",
            "sabah rutini nasıl olmalı",
            "rutin kontrole gidiyorum",
            "rutinleri sil",
            "yarın 10'da toplantıyı hatırlat",
            "deyince ne demek",
            "saat kaç",
            "evet",
            "dur",
        ] {
            assert_eq!(wish(text), None, "{text}");
        }
        #[derive(serde::Deserialize)]
        struct Entry {
            phrases: Vec<String>,
        }
        let table = include_str!("../../../intent/data/phrases.tr.json");
        let table: Vec<Entry> = serde_json::from_str(table).unwrap();
        for text in table.into_iter().flat_map(|e| e.phrases) {
            assert_eq!(wish(&text), None, "{text}");
        }
        fresh(&[]);
    }

    #[test]
    fn only_the_users_own_sentence_teaches() {
        fresh(&[]);
        for text in [CINEMA, "hangi rutinler var", "sinema rutinini sil"] {
            // A timer reads its sentence by the rules alone, and a routine by its steps.
            run_timed(text);
            assert!(step(text).is_err(), "{text}");
            // A TV may say it while she listens on after an answer.
            with(|s| s.window = Some(true));
            assert!(in_window(text), "{text}");
            assert_eq!(shown().pop().as_deref(), Some(NEEDS_NAME), "{text}");
            assert!(!asks(), "{text}");
            with(|s| s.window = None);
        }
        // Said into another program's window.
        fresh(&[]);
        dictation_begins(0);
        super::super::heard(0, utterance(CINEMA));
        assert!(!asks() && with(|s| s.lesson.is_none()));
        end_dictation();
        assert!(kept().is_empty() && cloud::sent().is_empty());
        fresh(&[]);
    }

    #[test]
    fn a_sentence_missed_twice_gets_one_hint_how_to_teach_it() {
        fresh(&[]);
        let text = "zırtapoz gecesi";
        let why = unmatched(text);
        assert_eq!(told_to(text), why, "the first time");
        let line = told_to("Zırtapoz gecesi.");
        assert!(line.starts_with("Anlamadım: «Zırtapoz gecesi.»"), "{line}");
        assert!(
            line.contains("«Bundan sonra Zırtapoz gecesi deyince"),
            "{line}"
        );
        assert_eq!(told_to(text), why, "nor does she go on about it");
        for text in [
            "zırtapoz nedir?",
            "şifrem kedi1234",
            "peki",
            "bugün çok yoruldum",
        ] {
            let why = unmatched(text);
            for _ in 0..3 {
                assert_eq!(hint(text, &why), why, "{text}");
            }
        }
        let other = "Bulut yanıt vermedi.";
        assert_eq!(hint(text, other), other);
        assert_eq!(hint(text, other), other);
        // Another sentence between them starts anew, and so does time.
        hint(text, &why);
        hint("başka bir laf", &unmatched("başka bir laf"));
        assert_eq!(hint(text, &why), why);
        MISSED.set(Some((
            text.to_owned(),
            Instant::now().checked_sub(AGAIN).unwrap(),
        )));
        assert_eq!(hint(text, &why), why);
        MISSED.take();
        fresh(&[]);
    }

    #[test]
    fn a_taught_routine_is_in_the_file_as_one_of_the_page() {
        fresh(&[]);
        let path = std::env::temp_dir().join(format!("nyx-teach-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        island::keep_in(Some(path.clone()));
        told_to(CINEMA);
        told_to("evet");
        let mut page = Vec::new();
        add(&mut page, "sinema", "ışığı kıs, müziği durdur").unwrap();
        assert_eq!(HubPrefs::load(&path).routines, page);
        told_to("sinema rutinini sil");
        told_to("evet");
        assert!(HubPrefs::load(&path).routines.is_empty());
        // One that cannot be kept is not used either.
        let gone = path.with_extension("yok").join("hub.json");
        std::fs::write(path.with_extension("yok"), "").unwrap();
        island::keep_in(Some(gone));
        told_to(CINEMA);
        assert!(told_to("evet").contains("kaydedilemedi"));
        assert!(kept().is_empty());
        island::keep_in(None);
        let _ = std::fs::remove_file(path.with_extension("yok"));
        let _ = std::fs::remove_file(&path);
        fresh(&[]);
    }
}
