//! English in front of the Turkish rules. Every rule of Nyx reads Turkish: the table of
//! `nyx-intent`, the calendar, the weather, the calculator, the timers and all that the hub asks
//! about a sentence before it does anything. So an English sentence is not matched by a second set
//! of them, but turned into the Turkish sentence that says the same: "turn the lights off in ten
//! minutes" is "10 dakika sonra ışıkları kapat". What is checked for Turkish, then, is checked for
//! English as well, by the same code: what cuts a radio, what needs her name or a yes, what is
//! private.
//!
//! Only whole sentences are known here (see [`grammar`]); [`read`] gives `None` for every other
//! one, and nothing guesses at its meaning but [`guesses`], which only ever leads to a question.
//!
//! Only a user who chose English comes here, and then only English is tried: most short words of
//! one language are something in the other ("on" is ten, "at" is a horse, "can" is a soul).

mod grammar;
mod number;
mod parts;
mod public;
mod replies;
mod time;
mod tokens;
mod unfinished;

pub use public::public;
pub use replies::{reply, spoken};

use std::sync::LazyLock;

use grammar::{Found, Grammar, fill};
use tokens::{Token, tokens};
pub use unfinished::unfinished;

/// The rules are part of the program, and the tests read them.
static RULES: LazyLock<Grammar> = LazyLock::new(|| {
    Grammar::parse(include_str!("../data/rules.txt")).expect("the embedded rules are valid")
});
static ANSWERS: LazyLock<Grammar> = LazyLock::new(|| {
    Grammar::parse(include_str!("../data/answers.txt")).expect("the embedded answers are valid")
});

/// What stands in the Turkish sentence for the user's own words of a reminder or a list. English
/// ones would be read as Turkish there: "call him on Monday" has a ten in it.
pub const HELD: &str = "Qxqx";

/// What an English sentence says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The same in Turkish, as the rules know it.
    pub turkish: String,
    /// The words [`HELD`] stands for, as they were said.
    pub held: Option<String>,
    /// A word had to be put right to understand it: "turn of the lights". Such a sentence never
    /// cuts a radio.
    pub repaired: bool,
    /// Some of it is the user's own words, taken as they are: a title, a name, a note. Nothing
    /// here judged those.
    pub free: bool,
}

/// What a sentence may have been meant as, for a question.
#[derive(Clone, Debug, PartialEq)]
pub struct Guess {
    /// The English sentence to ask about.
    pub said: String,
    pub turkish: String,
    /// How near it is, up to 1.
    pub score: f32,
}

/// Said around an order; none of it changes what is meant.
const BEFORE: &[&str] = &[
    "hey nyx",
    "hi nyx",
    "ok nyx",
    "okay nyx",
    "nyx",
    "hey",
    "hi",
    "hello",
    "ok",
    "okay",
    "please",
    "alright",
    "all right",
    "so",
    "well",
    "um",
    "uh",
    "just",
    "now",
    "can you",
    "could you",
    "would you",
    "will you",
    "can you please",
    "could you please",
    "would you please",
    "i want you to",
    "i would like you to",
    "i need you to",
    "i would like to",
    "go ahead and",
    "quickly",
    "kindly",
    "hey there",
    "good morning",
    "good evening",
    "good night",
    "maybe",
    "can we",
    "could we",
    "let us",
    "it is dark",
    "it is dark in here",
    "it is too dark",
    "it is too dark in here",
    "it is so dark in here",
    "it is too bright",
    "it is too bright in here",
    "i am going to bed",
    "i am going to sleep",
    "i am leaving",
    "i am home",
];
const AFTER: &[&str] = &[
    "please",
    "now",
    "right now",
    "for me",
    "thanks",
    "thank you",
    "nyx",
    "will you",
    "would you",
    "could you",
    "can you",
    "ok",
    "okay",
    "immediately",
    "right away",
    "real quick",
    "quickly",
    "if you can",
    "if you could",
    "if possible",
    "again please",
    "at once",
    "already",
];
/// A question that is an order only when it is asked politely.
const THINGS: &[&str] = &[
    "light",
    "lights",
    "lamp",
    "lamps",
    "led",
    "leds",
    "wifi",
    "bluetooth",
    "volume",
    "sound",
    "music",
    "brightness",
    "screen",
    "game",
    "gaming",
    "all",
    "my",
    "the",
];
/// Before what an earlier order should have been: "no, make it blue".
const INSTEAD: &[&str] = &[
    "no i meant",
    "no i said",
    "i meant",
    "i said",
    "no wait",
    "no",
    "nope",
    "actually",
    "wait",
    "not that",
];

/// The Turkish sentence for `text`; `None` for one that is not surely one of those known.
pub fn read(text: &str) -> Option<Reading> {
    let said = tokens(text)?;
    let asked = text.trim_end().ends_with('?');
    let said = asked_to(said);
    whole(&said, asked, 0).or_else(|| repaired(&said, asked))
}

/// "Would you mind turning it off" as "please turn it off".
fn asked_to(mut said: Vec<Token>) -> Vec<Token> {
    const DOING: &[(&str, &str)] = &[
        ("turning", "turn"),
        ("switching", "switch"),
        ("opening", "open"),
        ("playing", "play"),
        ("setting", "set"),
        ("making", "make"),
        ("dimming", "dim"),
        ("pausing", "pause"),
        ("stopping", "stop"),
        ("putting", "put"),
        ("lowering", "lower"),
        ("raising", "raise"),
        ("muting", "mute"),
        ("skipping", "skip"),
        ("starting", "start"),
        ("adding", "add"),
        ("reminding", "remind"),
        ("checking", "check"),
        ("telling", "tell"),
        ("showing", "show"),
    ];
    let at = said.windows(3).position(|w| {
        ["would", "do"].contains(&w[0].word.as_str()) && w[1].word == "you" && w[2].word == "mind"
    });
    if let Some(at) = at
        && let Some(doing) = said.get_mut(at + 3)
        && let Some((_, order)) = DOING.iter().find(|(doing_, _)| *doing_ == doing.word)
    {
        (*order).clone_into(&mut doing.word);
        said.splice(at..at + 3, tokens("please").unwrap_or_default());
    }
    said
}

/// What answers an open question: a yes, a no, "the second one", a time. `None` for what is no
/// such answer, which may be a new sentence or the user's own words.
pub fn answer(text: &str) -> Option<String> {
    let said = tokens(text)?;
    views(&said).find_map(|part| {
        let (rule, found) = ANSWERS.find(part)?;
        Some(fill(&rule.turkish, &found))
    })
}

/// Whether nothing more has to be waited for after `text`. English names things last, so one that
/// ends in the user's own words or in a number may go on: "play Bohemian", "wake me at seven".
pub fn whole_sentence(text: &str) -> bool {
    let number = |t: &Token| number::number(std::slice::from_ref(t), 0).is_some();
    let ends = tokens(text).is_some_and(|said| said.last().is_some_and(|last| !number(last)));
    ends && !unfinished(text) && (read(text).is_some_and(|r| !r.free) || answer(text).is_some())
}

/// Whether `text`, which is no command, is still said to somebody who answers: a question, a
/// greeting, "tell me …". After a wake word heard by mistake anything else was meant for others.
pub fn meant(text: &str) -> bool {
    const FIRST: &[&str] = &[
        "what",
        "who",
        "whose",
        "where",
        "when",
        "why",
        "how",
        "which",
        "is",
        "are",
        "am",
        "was",
        "were",
        "do",
        "does",
        "did",
        "can",
        "could",
        "would",
        "will",
        "should",
        "have",
        "has",
        "tell",
        "explain",
        "describe",
        "write",
        "suggest",
        "recommend",
        "help",
        "hello",
        "hi",
        "hey",
        "good",
        "thanks",
        "thank",
        "bye",
        "goodbye",
        "define",
        "compare",
        "give",
        "let",
    ];
    let Some(said) = tokens(text) else {
        return false;
    };
    text.trim_end().ends_with('?')
        || said
            .first()
            .is_some_and(|t| FIRST.contains(&t.word.as_str()))
}

/// The separate things of "milk, eggs and bread", when each is a word or two; else `text` as one.
pub fn items(text: &str) -> Vec<String> {
    let parts: Vec<String> = text
        .replace(" and ", ",")
        .split(',')
        .map(|part| part.trim().trim_end_matches(['.', '!', '?']))
        .map(|part| {
            part.strip_prefix("and ")
                .or(part.strip_prefix("some "))
                .unwrap_or(part)
        })
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    // "Call mum and dad" is one thing to do.
    const DOING: &[&str] = &[
        "call", "buy", "clean", "pay", "send", "write", "fix", "book", "wash", "email", "text",
        "meet", "visit", "ask", "tell", "check", "finish", "read", "make", "take", "pick", "get",
    ];
    let first = parts
        .first()
        .and_then(|p| p.split(' ').next())
        .unwrap_or_default()
        .to_lowercase();
    let short = parts.iter().all(|p| p.split(' ').count() <= 3);
    if parts.len() > 1 && short && !DOING.contains(&first.as_str()) {
        parts
    } else {
        vec![text.trim().to_owned()]
    }
}

/// Whether `text` seems to hold a password or a code in the ways English says one, besides what is
/// looked for in any language ("password", a key's prefix, a long number).
pub fn secret(text: &str) -> bool {
    let Some(said) = tokens(text) else {
        // Too long to judge.
        return true;
    };
    let word = |i: usize| said.get(i).map_or("", |t: &Token| t.word.as_str());
    let code = |i: usize| {
        let w = word(i);
        [
            "passcode",
            "passcodes",
            "passphrase",
            "login",
            "logins",
            "credentials",
            "cvv",
            "cvc",
            "pincode",
        ]
        .contains(&w)
            || ["pin", "pins", "pass", "code", "codes", "key", "combination"].contains(&w)
    };
    let sure = |i: usize| {
        code(i)
            && !["pin", "pins", "pass", "code", "codes", "key", "combination"].contains(&word(i))
    };
    // "My code is 4721", "4721 is the door code", "the key is under the mat" is none.
    let digits = |t: &Token| t.word.chars().filter(char::is_ascii_digit).count();
    let valued = said.iter().any(|t| digits(t) >= 3)
        || said
            .windows(3)
            .any(|w| w.iter().all(|t| number::small(&t.word).is_some()));
    (0..said.len()).any(|i| sure(i) && said.len() > 1 || code(i) && valued)
}

/// Whether the Turkish order `turkish` runs only when it was said as it is written: it cuts off
/// what the user may need to take it back.
fn exact_only(turkish: &str) -> bool {
    turkish.contains("wifi'yi kapat") || turkish.contains("bluetooth'u kapat")
}

/// `said` without what is only polite, the longest first: "now playing" may still be a title.
fn views(said: &[Token]) -> impl Iterator<Item = &[Token]> {
    let edge = |list: &[&str], part: &[Token], front: bool| {
        list.iter()
            .filter_map(|words| {
                let len = words.split(' ').count();
                let from = if front {
                    0
                } else {
                    part.len().checked_sub(len)?
                };
                let there = part.get(from..from + len)?;
                there
                    .iter()
                    .map(|t| t.word.as_str())
                    .eq(words.split(' '))
                    .then_some(len)
            })
            .max()
    };
    let mut starts = vec![0];
    while let Some(len) = edge(BEFORE, &said[starts[starts.len() - 1]..], true) {
        starts.push(starts[starts.len() - 1] + len);
    }
    let mut ends = vec![said.len()];
    while let Some(len) = edge(AFTER, &said[..ends[ends.len() - 1]], false) {
        ends.push(ends[ends.len() - 1] - len);
    }
    starts
        .into_iter()
        .flat_map(move |from| ends.clone().into_iter().map(move |to| (from, to)))
        .filter(|(from, to)| from < to)
        .map(|(from, to)| &said[from..to])
}

/// How deep one sentence may stand in another: "from now on when I say …, … in ten minutes".
const DEEP: usize = 3;

fn whole(said: &[Token], asked: bool, depth: usize) -> Option<Reading> {
    let polite = said
        .iter()
        .any(|t| ["can", "could", "would", "will", "please"].contains(&t.word.as_str()));
    views(said).find_map(|part| {
        // "Lights off?" asks how they are.
        if asked && !polite && THINGS.contains(&part[0].word.as_str()) && RULES.find(part).is_some()
        {
            return None;
        }
        rule(part).or_else(|| (depth < DEEP).then(|| composed(part, depth))?)
    })
}

fn rule(part: &[Token]) -> Option<Reading> {
    let (rule, mut found) = RULES.find(part)?;
    let free = has_words(&found);
    let held = found.iter_mut().find(|(name, _)| name == "held");
    let held = held.map(|(_, words)| std::mem::replace(words, HELD.to_owned()));
    // "Set the lights to full" fills no amount.
    if rule.turkish.contains("{level}") && !has(&found, "level") {
        found.push(("level".to_owned(), "100".to_owned()));
    }
    Some(Reading {
        turkish: fill(&rule.turkish, &found),
        held,
        repaired: false,
        free,
    })
}

fn has(found: &Found, name: &str) -> bool {
    found.iter().any(|(n, _)| n == name)
}

fn starts(part: &[Token], words: &str) -> bool {
    let len = words.split(' ').count();
    part.len() > len
        && part
            .iter()
            .map(|t| t.word.as_str())
            .take(len)
            .eq(words.split(' '))
}

/// One sentence made of others: a correction, a delay, a wait, a lesson, two orders.
fn composed(part: &[Token], depth: usize) -> Option<Reading> {
    let inner = |part: &[Token]| whole(part, false, depth + 1).filter(|r| r.held.is_none());
    let wrap = |r: Reading, turkish: String| Some(Reading { turkish, ..r });
    for lead in INSTEAD {
        if starts(part, lead) {
            let rest = &part[lead.split(' ').count()..];
            let r = inner(rest)?;
            let turkish = format!("hayır, {}", r.turkish);
            return wrap(r, turkish);
        }
    }
    if let Some(lesson) = taught(part) {
        return Some(lesson);
    }
    // "When Discord closes, dim the lights", "dim the lights when Discord closes"
    for at in 1..part.len() {
        if let Some(event) = event(&part[..at])
            && let Some(r) = order_or_word(&part[at..], depth)
        {
            return happens(&event, r, part.len() - at);
        }
        if let Some(event) = event(&part[at..])
            && let Some(r) = order_or_word(&part[..at], depth)
        {
            return happens(&event, r, at);
        }
    }
    // "In 10 minutes turn off the lights", "turn off the lights at 10 pm"
    for (len, when) in time::when(part, 0) {
        if let Some(r) = part.get(len..).filter(|p| !p.is_empty()).and_then(inner) {
            let turkish = format!("{when} {}", r.turkish);
            return wrap(r, turkish);
        }
    }
    for at in 1..part.len() {
        let when = time::when(part, at)
            .into_iter()
            .find(|(len, _)| at + len == part.len());
        if let Some((_, when)) = when
            && let Some(r) = inner(&part[..at])
        {
            let turkish = format!("{when} {}", r.turkish);
            return wrap(r, turkish);
        }
    }
    // Two orders, each whole by itself.
    let (orders, free) = several(part)?;
    Some(Reading {
        turkish: orders.join(" ve "),
        held: None,
        repaired: false,
        free,
    })
}

/// The orders of "turn off the lights and pause the music", at least two, and whether one of them
/// has words of the user's.
fn several(part: &[Token]) -> Option<(Vec<String>, bool)> {
    let mut orders = Vec::new();
    let mut free = false;
    let mut from = 0;
    for at in 1..=part.len() {
        let joins = |t: &Token| ["and", "then"].contains(&t.word.as_str());
        let comma = part[at - 1].raw.ends_with([',', '.', ';']);
        if at < part.len() && !joins(&part[at]) && !comma {
            continue;
        }
        let mut one = &part[from..at];
        while one.first().is_some_and(joins) {
            one = &one[1..];
        }
        // What does not read alone may go on: "play Earth, Wind and Fire".
        let Some(r) = views(one).find_map(rule).filter(|r| r.held.is_none()) else {
            if at == part.len() {
                return None;
            }
            continue;
        };
        free |= r.free;
        orders.push(r.turkish);
        from = at;
    }
    // "Again and again" is no two orders.
    let twice = orders.windows(2).any(|two| two[0] == two[1]);
    (orders.len() > 1 && !twice && from == part.len()).then_some((orders, free))
}

/// An order, or "let me know".
fn order_or_word(part: &[Token], depth: usize) -> Option<Reading> {
    let line: Vec<&str> = part.iter().map(|t| t.word.as_str()).collect();
    let tell = [
        "let me know",
        "tell me",
        "notify me",
        "alert me",
        "ping me",
        "give me a shout",
    ];
    if tell.contains(&line.join(" ").trim_start_matches("please ")) {
        return Some(Reading {
            turkish: "haber ver".to_owned(),
            held: None,
            repaired: false,
            free: false,
        });
    }
    whole(part, false, depth + 1).filter(|r| r.held.is_none())
}

/// Something that Nyx cannot see happen.
const UNSEEN: &str = "o iş olunca";

/// "When Discord closes" as "Discord kapanınca"; one that Nyx cannot see is "o olunca", which she
/// refuses with the reason instead of running the order at once.
fn event(part: &[Token]) -> Option<String> {
    let lead = ["when", "once", "as soon as", "after", "whenever", "if"];
    let lead = lead.iter().find(|lead| starts(part, lead))?;
    let rest: Vec<&str> = part[lead.split(' ').count()..]
        .iter()
        .map(|t| t.word.as_str())
        .collect();
    let line = rest.join(" ");
    let mut line = line.as_str();
    for word in ["the ", "my ", "this "] {
        line = line.strip_prefix(word).unwrap_or(line);
    }
    let ends = |ends: &[&str]| ends.iter().find_map(|end| line.strip_suffix(end));
    let closing = [
        " closes",
        " is closed",
        " ends",
        " exits",
        " quits",
        " finishes",
        " stops",
        " shuts down",
        " is done",
        " is finished",
        " is over",
        " finishes downloading",
        " has finished",
        " is complete",
        " completes",
    ];
    let opening = [
        " opens",
        " starts",
        " launches",
        " is open",
        " is opened",
        " starts up",
    ];
    if let Some(what) = ends(&closing) {
        match what {
            "download" | "file" => return Some("indirme bitince".to_owned()),
            "downloads" | "all downloads" | "all the downloads" => {
                return Some("tüm indirmeler bitince".to_owned());
            }
            "song" | "track" | "music" => return Some("bu şarkı bitince".to_owned()),
            "game" => return Some("oyun kapanınca".to_owned()),
            _ => {}
        }
        if let Some(app) = app(what) {
            return Some(format!("{app} kapanınca"));
        }
    }
    if let Some(what) = ends(&opening) {
        if what == "game" {
            return Some("oyun başlayınca".to_owned());
        }
        if let Some(app) = app(what) {
            return Some(format!("{app} açılınca"));
        }
    }
    for (leave, turkish) in [
        ("i close ", "kapanınca"),
        ("i quit ", "kapanınca"),
        ("i exit ", "kapanınca"),
        ("i leave ", "kapanınca"),
        ("i open ", "açılınca"),
        ("i start ", "açılınca"),
    ] {
        if let Some(what) = line.strip_prefix(leave) {
            if what == "the game" || what == "my game" {
                return Some(format!("oyun {turkish}"));
            }
            return app(what).map(|app| format!("{app} {turkish}"));
        }
    }
    // "If you can" and the like are only polite, and "after" may be a title's.
    (*lead != "after" && line.contains(' ') && !line.starts_with("you ")).then(|| UNSEEN.to_owned())
}

/// The order `r` of so many `words` once `event` happens. What the event was is lost when nothing
/// knows it, so nothing after this can judge the sentence: it holds words of the user's own. "When
/// was the last time" is no order to tell the time.
fn happens(event: &str, r: Reading, words: usize) -> Option<Reading> {
    let unseen = event == UNSEEN;
    (!unseen || words > 1).then(|| Reading {
        turkish: format!("{event} {}", r.turkish),
        held: None,
        repaired: r.repaired,
        free: r.free || unseen,
    })
}

fn app(name: &str) -> Option<String> {
    let said = tokens(name)?;
    parts::read(parts::Kind::App, &said, 0)
        .into_iter()
        .find(|(len, _)| *len == said.len())
        .map(|(_, app)| app)
}

/// "From now on when I say cinema, dim the lights and pause the music".
fn taught(part: &[Token]) -> Option<Reading> {
    let lead = [
        "from now on when i say",
        "from now on whenever i say",
        "from now on if i say",
        "when i say",
        "whenever i say",
        "learn this when i say",
        "learn when i say",
    ];
    let lead = lead.iter().find(|lead| starts(part, lead))?;
    let rest = &part[lead.split(' ').count()..];
    (1..rest.len().min(8)).find_map(|at| {
        let (name, orders) = rest.split_at(at);
        let one = views(orders)
            .find_map(rule)
            .filter(|r| r.held.is_none())
            .map(|r| vec![r.turkish]);
        let orders = one.or_else(|| Some(several(orders)?.0))?;
        let name: Vec<&str> = name.iter().map(|t| t.raw.as_str()).collect();
        let name = name.join(" ");
        let name = name.trim_matches(|c: char| !c.is_alphanumeric());
        Some(Reading {
            turkish: format!("bundan sonra «{name}» deyince {}", orders.join(", ")),
            held: None,
            repaired: false,
            free: true,
        })
    })
}

/// Sounds alike, or is a slip of the finger: what may stand for a word of the rules.
const ALIKE: &[(&str, &str)] = &[
    ("of", "off"),
    ("lites", "lights"),
    ("lice", "lights"),
    ("lies", "lights"),
    ("lied", "light"),
    ("write", "light"),
    ("rights", "lights"),
    ("right", "light"),
    ("dem", "dim"),
    ("deem", "dim"),
    ("him", "dim"),
    ("paws", "pause"),
    ("pores", "pause"),
    ("ladder", "louder"),
    ("allowed", "louder"),
    ("quitter", "quieter"),
    ("quieter", "quieter"),
    ("mood", "mute"),
    ("moot", "mute"),
    ("whether", "weather"),
    ("wether", "weather"),
    ("tern", "turn"),
    ("torn", "turn"),
    ("time are", "timer"),
    ("blew", "blue"),
    ("read", "red"),
    ("grain", "green"),
    ("scream", "screen"),
    ("king", "gaming"),
    ("two", "to"),
    ("too", "to"),
    ("tomorow", "tomorrow"),
    ("tommorow", "tomorrow"),
];

/// Tries `said` with one word put right that the rules do not know, or that sounds like one they
/// do. Never for what must be said as it is written, and never when two readings differ.
fn repaired(said: &[Token], asked: bool) -> Option<Reading> {
    // A long sentence with one odd word is talk, not a command heard badly.
    if said.len() > 12 {
        return None;
    }
    let mut found: Option<Reading> = None;
    for at in 0..said.len() {
        let word = said[at].word.as_str();
        let alike = ALIKE
            .iter()
            .filter(|(heard, _)| *heard == word)
            .map(|(_, meant)| *meant);
        let near: Vec<&str> = if word.len() < 4 || RULES.words.contains(word) {
            Vec::new()
        } else {
            let mut near: Vec<&str> = RULES
                .words
                .iter()
                .map(String::as_str)
                .filter(|w| w.as_bytes()[0] == word.as_bytes()[0] && one_apart(w, word))
                // A short word is another one with any letter changed, but not with two swapped.
                .filter(|w| w.len() >= 5 && word.len() >= 5 || sorted(w) == sorted(word))
                .collect();
            near.sort_unstable();
            near
        };
        for meant in alike.chain(near) {
            let mut fixed = said.to_vec();
            fixed[at].word = meant.to_owned();
            fixed[at].raw = meant.to_owned();
            // Only a sentence of the rules alone; one with a part of the user's words is not sure.
            let Some(reading) = whole(&fixed, asked, DEEP)
                .filter(|r| r.held.is_none() && !exact_only(&r.turkish) && !takes_words(&fixed))
            else {
                continue;
            };
            if found.as_ref().is_some_and(|f| f.turkish != reading.turkish) {
                return None;
            }
            found = Some(Reading {
                repaired: true,
                ..reading
            });
        }
    }
    found
}

/// Whether the rule of `said` takes words of the user's as they are, which any slip would fit.
fn takes_words(said: &[Token]) -> bool {
    views(said)
        .find_map(|part| RULES.find(part))
        .is_some_and(|(_, found)| has_words(&found))
}

fn has_words(found: &Found) -> bool {
    found.iter().any(|(name, _)| {
        let name = name.trim_end_matches(|c: char| c.is_ascii_digit());
        ["q", "name", "program", "site", "text", "held", "city"].contains(&name)
    })
}

fn sorted(word: &str) -> Vec<char> {
    let mut letters: Vec<char> = word.chars().collect();
    letters.sort_unstable();
    letters
}

/// Whether one letter more, less, other or changed over makes `a` into `b`.
fn one_apart(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 || a == b {
        return false;
    }
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[same..], &b[same..]);
    match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Less => *a == b[1..],
        std::cmp::Ordering::Greater => a[1..] == *b,
        std::cmp::Ordering::Equal => {
            a[1..] == b[1..] || a.len() > 1 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..]
        }
    }
}

/// Words that turn an order round; a guess must not swap them, whatever its letters.
const SIDES: &[&str] = &[
    "on", "off", "up", "down", "louder", "quieter", "brighter", "dimmer", "darker", "next",
    "previous", "mute", "unmute", "enable", "disable", "increase", "decrease", "raise", "lower",
    "not", "never", "no",
];

/// What `text` may have been, heard wrongly: the nearest of the known sentences, for a question.
/// One that says "don't" or tells of something is none.
pub fn guesses(text: &str) -> Vec<Guess> {
    let Some(said) = tokens(text) else {
        return Vec::new();
    };
    let Some(part) = views(&said).last() else {
        return Vec::new();
    };
    let words: Vec<&str> = part.iter().map(|t| t.word.as_str()).collect();
    const TELLS: &[&str] = &[
        "i", "he", "she", "they", "we", "it", "was", "were", "did", "had", "not", "never", "if",
        "who", "why",
    ];
    if !(2..=8).contains(&words.len()) || words.iter().any(|w| TELLS.contains(w)) {
        return Vec::new();
    }
    let line = words.join(" ");
    let sides = |line: &str| -> Vec<String> {
        let mut found: Vec<String> = line
            .split(' ')
            .filter(|w| SIDES.contains(w))
            .map(str::to_owned)
            .collect();
        found.sort();
        found
    };
    let mine = sides(&line);
    let mut found: Vec<Guess> = Vec::new();
    for rule in RULES
        .rules
        .iter()
        .filter(|r| !exact_only(&r.turkish) && !r.turkish.contains('{'))
    {
        let near = rule
            .examples
            .iter()
            .filter(|e| e.contains(' ') && e.len().abs_diff(line.len()) * 3 <= line.len())
            .map(|e| (score(e, &line), e))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((score, example)) = near.filter(|(score, e)| *score >= 0.78 && sides(e) == mine)
        {
            found.push(Guess {
                said: example.clone(),
                turkish: rule.turkish.clone(),
                score,
            });
        }
    }
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    found.truncate(3);
    found
}

/// How alike two lines are, letter by letter, from 0 to 1.
fn score(a: &str, b: &str) -> f32 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let swap = before + usize::from(x != y);
            before = row[j + 1];
            row[j + 1] = swap.min(before + 1).min(row[j] + 1);
        }
    }
    1.0 - row[b.len()] as f32 / a.len().max(b.len()).max(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turkish(text: &str) -> Option<String> {
        read(text).map(|r| r.turkish)
    }

    #[test]
    fn a_no_is_never_passed_over() {
        for text in [
            "don't turn off the lights",
            "do not ever turn the lights off",
            "never turn on the lights",
            "I didn't say turn off the lights",
            "turn off the lights, no don't",
        ] {
            assert_eq!(turkish(text), None, "{text}");
        }
    }

    #[test]
    fn a_radio_goes_off_only_as_written() {
        assert_eq!(
            turkish("turn off the wifi").as_deref(),
            Some("wifi'yi kapat")
        );
        for text in [
            "turn of the wifi",
            "trun off the wifi",
            "turn off the bluetoth",
        ] {
            assert_eq!(turkish(text), None, "{text}");
            assert!(
                guesses(text).iter().all(|g| !exact_only(&g.turkish)),
                "{text}"
            );
        }
        // Nor is a file made of a slip.
        assert_eq!(turkish("creat a folder called taxes"), None);
    }

    #[test]
    fn an_event_nobody_sees_is_not_now() {
        for text in [
            "turn off the lights when my brother arrives",
            "when the bus comes, turn off the lights",
        ] {
            assert_eq!(
                turkish(text).as_deref(),
                Some("o iş olunca ışıkları kapat"),
                "{text}"
            );
        }
    }

    #[test]
    fn the_users_own_words_stay_as_they_are() {
        let read = read("Remind me to call Dr. Brown on Monday at half past five").unwrap();
        assert_eq!(read.held.as_deref(), Some("call Dr. Brown"));
        assert!(read.turkish.contains(HELD) && read.free);
        assert_eq!(items("milk, eggs and bread"), ["milk", "eggs", "bread"]);
        assert_eq!(items("call mum and dad"), ["call mum and dad"]);
    }

    #[test]
    fn an_answer_is_one_only_alone() {
        for (text, meant) in [
            ("Yes please", Some("evet")),
            ("no", Some("hayır")),
            ("the second one", Some("ikinci")),
            ("never mind", Some("vazgeç")),
            ("tomorrow at five", Some("yarın 5'te")),
            ("yes I saw him yesterday", None),
            ("no man is an island", None),
        ] {
            assert_eq!(answer(text).as_deref(), meant, "{text}");
        }
    }

    #[test]
    fn what_may_go_on_is_not_whole() {
        for text in [
            "turn off the lights",
            "what time is it",
            "yes",
            "lights off",
        ] {
            assert!(whole_sentence(text), "{text}");
        }
        for text in [
            "play Bohemian",
            "wake me up at seven",
            "set the volume to 20",
            "turn on the",
            "hello there",
        ] {
            assert!(!whole_sentence(text), "{text}");
        }
    }

    #[test]
    fn a_code_said_in_english_is_a_secret() {
        for text in [
            "my code is 4721",
            "the door code is four seven two one",
            "4721 is my pin",
            "remember that my passcode is blue sky",
            "my bank login is anna",
        ] {
            assert!(secret(text), "{text}");
        }
        for text in [
            "I write code every day",
            "the key is under the mat",
            "remind me at 5",
            "pass me the salt",
        ] {
            assert!(!secret(text), "{text}");
        }
    }

    #[test]
    fn a_near_miss_is_only_a_question() {
        let first = |text: &str| guesses(text).first().map(|g| g.turkish.clone());
        assert_eq!(
            first("pose the music please").as_deref(),
            Some("müziği duraklat")
        );
        assert_eq!(first("he paused the music"), None);
        // "On" and "off" are two letters apart and never swapped.
        for guess in guesses("turn on the flights") {
            assert!(!guess.turkish.contains("kapat"), "{guess:?}");
        }
    }
}
