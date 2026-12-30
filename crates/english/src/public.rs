//! Which English questions are about the world at large and may be asked outside this PC. It is a
//! list of what may go, not of what may not: a sentence that is in no form known here, or has a
//! word that may be somebody's name where that would tell something of them, stays.

use std::{collections::HashSet, sync::LazyLock};

use crate::tokens;

/// The words that name nobody and nothing of the user's own.
static PLAIN: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    include_str!("../data/plain.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .flat_map(str::split_whitespace)
        .collect()
});

/// More words than such a question has.
const MAX_WORDS: usize = 16;

/// Whoever says one of these speaks of somebody, or of something at hand.
const PERSONAL: &[&str] = &[
    "i",
    "me",
    "my",
    "mine",
    "myself",
    "we",
    "us",
    "our",
    "ours",
    "ourselves",
    "you",
    "your",
    "yours",
    "he",
    "him",
    "his",
    "himself",
    "she",
    "her",
    "hers",
    "herself",
    "they",
    "them",
    "their",
    "theirs",
    "someone",
    "somebody",
    "anyone",
    "anybody",
    "everyone",
    "everybody",
    "nobody",
    "this",
    "that",
    "these",
    "those",
    "here",
    "im",
    "ive",
    "id",
];

/// People in somebody's life, and what is theirs alone.
const PRIVATE: &[&str] = &[
    // People.
    "mother",
    "mom",
    "mum",
    "mommy",
    "mama",
    "father",
    "dad",
    "daddy",
    "papa",
    "parent",
    "parents",
    "brother",
    "brothers",
    "sister",
    "sisters",
    "sibling",
    "siblings",
    "son",
    "sons",
    "daughter",
    "daughters",
    "child",
    "kid",
    "kids",
    "baby",
    "babies",
    "wife",
    "husband",
    "spouse",
    "partner",
    "girlfriend",
    "boyfriend",
    "fiance",
    "fiancee",
    "ex",
    "aunt",
    "uncle",
    "cousin",
    "cousins",
    "niece",
    "nephew",
    "grandma",
    "grandmother",
    "grandpa",
    "grandfather",
    "family",
    "relatives",
    "friend",
    "friends",
    "neighbor",
    "neighbors",
    "neighbour",
    "neighbours",
    "roommate",
    "flatmate",
    "boss",
    "manager",
    "colleague",
    "colleagues",
    "coworker",
    "coworkers",
    "teacher",
    "student",
    "students",
    "classmate",
    "doctor",
    "dentist",
    "nurse",
    "lawyer",
    "therapist",
    "psychologist",
    "landlord",
    "tenant",
    "client",
    "clients",
    "customer",
    "customers",
    "guy",
    "guys",
    "man",
    "woman",
    "girl",
    "boy",
    "lady",
    "person",
    "people",
    "guest",
    "guests",
    "visitor",
    "crush",
    "lover",
    "mr",
    "mrs",
    "ms",
    "miss",
    // Health.
    "sick",
    "ill",
    "illness",
    "disease",
    "cancer",
    "tumor",
    "diabetes",
    "depression",
    "depressed",
    "anxiety",
    "autism",
    "adhd",
    "hiv",
    "aids",
    "std",
    "pregnant",
    "pregnancy",
    "abortion",
    "miscarriage",
    "period",
    "surgery",
    "operation",
    "hospital",
    "clinic",
    "medicine",
    "medication",
    "medications",
    "pill",
    "pills",
    "drug",
    "drugs",
    "dose",
    "diagnosis",
    "diagnosed",
    "symptom",
    "symptoms",
    "pain",
    "hurt",
    "hurts",
    "injury",
    "injured",
    "therapy",
    "suicide",
    "suicidal",
    "died",
    "dead",
    "dying",
    "death",
    "funeral",
    "disabled",
    "disability",
    "addicted",
    "addiction",
    "alcoholic",
    "drunk",
    "overdose",
    "allergic",
    "allergy",
    "infection",
    "infected",
    // Love, trouble, belief.
    "sex",
    "sexual",
    "sexy",
    "naked",
    "nude",
    "porn",
    "gay",
    "lesbian",
    "bisexual",
    "transgender",
    "trans",
    "affair",
    "cheating",
    "cheated",
    "divorce",
    "divorced",
    "married",
    "marriage",
    "wedding",
    "engaged",
    "dating",
    "relationship",
    "love",
    "loves",
    "loved",
    "hate",
    "hates",
    "abuse",
    "abused",
    "rape",
    "raped",
    "murder",
    "murdered",
    "killed",
    "arrested",
    "jail",
    "prison",
    "police",
    "crime",
    "criminal",
    "stole",
    "stolen",
    "sued",
    "lawsuit",
    "court",
    "fired",
    "quit",
    "resigned",
    "fight",
    "fighting",
    "argument",
    "angry",
    "upset",
    "sad",
    "lonely",
    "crying",
    "jealous",
    "afraid",
    "scared",
    "voted",
    "vote",
    "muslim",
    "christian",
    "jewish",
    "atheist",
    "immigrant",
    "refugee",
    // Money.
    "salary",
    "wage",
    "wages",
    "income",
    "rent",
    "mortgage",
    "loan",
    "loans",
    "debt",
    "debts",
    "credit",
    "bill",
    "bills",
    "bank",
    "account",
    "accounts",
    "balance",
    "iban",
    "savings",
    "invoice",
    "tax",
    "taxes",
    "bankrupt",
    "owe",
    "owes",
    "paid",
    "insurance",
    // How somebody is.
    "worth",
    "okay",
    "alive",
    "gone",
    "single",
    "broke",
    "fat",
    "ugly",
    "tired",
    "worried",
    "guilty",
    "innocent",
    "homeless",
    "unemployed",
    // Papers, keys and the day.
    "password",
    "passwords",
    "passcode",
    "pin",
    "code",
    "codes",
    "key",
    "keys",
    "login",
    "username",
    "address",
    "email",
    "emails",
    "mail",
    "message",
    "messages",
    "text",
    "texts",
    "chat",
    "contact",
    "contacts",
    "passport",
    "license",
    "ssn",
    "social",
    "secret",
    "secrets",
    "private",
    "diary",
    "note",
    "notes",
    "file",
    "files",
    "folder",
    "document",
    "documents",
    "report",
    "project",
    "projects",
    "contract",
    "deadline",
    "meeting",
    "meetings",
    "appointment",
    "appointments",
    "calendar",
    "schedule",
    "agenda",
    "plan",
    "plans",
    "reminder",
    "reminders",
    "todo",
    "birthday",
    "birthdays",
    "anniversary",
    "party",
    "date",
    "exam",
    "exams",
    "grade",
    "grades",
    "homework",
    "class",
    "school",
    "job",
    "office",
    "interview",
    "home",
    "house",
    "apartment",
    "flat",
    "room",
    "bedroom",
    "bathroom",
    "kitchen",
    "garage",
    "garden",
    "door",
    "window",
    "fridge",
    "car",
    "wallet",
    "bag",
    "luggage",
    "tonight",
    "license",
    "born",
    "named",
    "name",
];

/// What is only somebody's after "the": "the computer", "the dog", "the phone".
const AT_HAND: &[&str] = &[
    "computer",
    "pc",
    "laptop",
    "phone",
    "screen",
    "camera",
    "printer",
    "battery",
    "server",
    "tv",
    "television",
    "dog",
    "cat",
    "team",
    "plane",
    "train",
    "story",
    "problem",
    "reason",
    "result",
    "results",
    "game",
    "match",
    "photo",
    "book",
    "song",
    "movie",
    "film",
    "light",
    "lights",
    "music",
    "score",
    "gold",
    "ring",
    "number",
    "total",
    "machine",
    "program",
    "website",
    "way",
    "milk",
    "coffee",
    "tea",
    "food",
    "recipe",
];

/// Words in "-ing" that are things; any other is what somebody does.
const THINGS: &[&str] = &[
    "learning",
    "engineering",
    "computing",
    "programming",
    "marketing",
    "processing",
    "building",
    "warming",
    "painting",
    "meaning",
    "morning",
    "evening",
    "spring",
    "string",
    "ring",
    "king",
    "wing",
    "lightning",
    "being",
    "mining",
    "farming",
    "fishing",
    "during",
];

/// How somebody or something is just now, which "who is" is not asked about the world with.
const NOW: &[&str] = &[
    "late",
    "early",
    "available",
    "there",
    "next",
    "absent",
    "missing",
    "back",
    "away",
    "out",
    "ready",
    "right",
    "wrong",
    "first",
    "last",
    "online",
    "awake",
    "asleep",
    "free",
    "busy",
    "new",
    "old",
];

const ASK: &[&str] = &[
    "what", "who", "when", "where", "why", "how", "which", "explain", "define", "compare",
];
const BE: &[&str] = &["is", "are", "was", "were"];
/// What a person of the world is asked for by: "who wrote Hamlet".
const MAKERS: &[&str] = &[
    "invented",
    "discovered",
    "wrote",
    "painted",
    "composed",
    "directed",
    "founded",
    "built",
    "created",
    "designed",
    "sang",
    "sings",
    "produced",
    "conquered",
];
/// A question that ends in one of these is about what somebody is up to.
const OPEN_ENDS: &[&str] = &[
    "to", "up", "about", "like", "for", "at", "with", "of", "from", "on", "in", "do", "say",
    "want", "think", "need", "mean",
];

/// Whether `text` surely only asks something about the world, so it says nothing of the user or of
/// anybody they know.
pub fn public(text: &str) -> bool {
    // A phone or an account has more digits than a year.
    if text.chars().filter(char::is_ascii_digit).count() > 4 {
        return false;
    }
    // An address, a link, a path.
    if text.contains(['@', '/', '\\', '_', '=', '#']) || crate::secret(text) {
        return false;
    }
    let Some(said) = tokens::tokens(text) else {
        return false;
    };
    let words: Vec<&str> = said.iter().map(|t| t.word.as_str()).collect();
    let words = polite(&words);
    if words.len() < 2 || words.len() > MAX_WORDS {
        return false;
    }
    let owned = |w: &str| w.contains('\'') || w.contains('’');
    if words
        .iter()
        .any(|w| PERSONAL.contains(w) || PRIVATE.contains(w) || owned(w))
    {
        return false;
    }
    if words.windows(2).any(|w| w == ["at", "work"]) {
        return false;
    }
    // "The third number" and "the small black camera" as well, but not "the speed of light"; "the
    // battery of a car" is none, but nothing here can tell.
    let at_hand = |at: usize| {
        let thing = words[at + 1..].iter().take_while(|w| !BETWEEN.contains(w));
        words[at] == "the" && thing.into_iter().any(|w| AT_HAND.contains(w))
    };
    if (0..words.len()).any(at_hand) {
        return false;
    }
    // "Who ate the pizza" is asked at home, "who wrote" of the world.
    if words[0] == "who" && !BE.contains(&words[1]) && !MAKERS.contains(&words[1]) {
        return false;
    }
    // As recognition and people write names; the first word is large anyway.
    let name = said.iter().skip(1).any(|t| {
        let word = t.word.as_str();
        let known = PLAIN.contains(word) || ASK.contains(&word) || word == "nyx";
        t.raw.starts_with(char::is_uppercase) && !known
    });
    if name && words[0] != "who" {
        return false;
    }
    let does = |w: &&str| w.ends_with("ing") && !THINGS.contains(w);
    if !ASK.contains(&words[0]) || words.iter().any(does) {
        return false;
    }
    words.iter().all(|w| PLAIN.contains(w) || ASK.contains(w)) && !vague(words) || names(words)
}

/// Whether `words` is one of the forms in which a word nobody knows may stand: what it is called
/// is all it tells.
fn names(words: &[&str]) -> bool {
    let thing = |rest: &[&str]| {
        !rest.is_empty()
            && rest.len() <= 7
            && !rest.last().is_some_and(|w| OPEN_ENDS.contains(w))
            && !rest.iter().any(|w| NOW.contains(w))
    };
    match words {
        // "What does ubiquitous mean", "how does a turbocharger work".
        ["what", "does" | "do", rest @ .., "mean"] => thing(rest) && rest.len() <= 3,
        ["how", "does", "a" | "an", rest @ .., "work"] => thing(rest) && rest.len() <= 3,
        ["who", be, rest @ ..] if BE.contains(be) => thing(rest) && one_thing(rest),
        ["who", made, rest @ ..] if MAKERS.contains(made) => thing(rest) && one_thing(rest),
        // "What is Selin wearing" ends in what somebody does, and is out by then.
        ["what", be, rest @ ..] if BE.contains(be) => thing(rest) && one_thing(rest),
        ["define", rest @ ..] | ["explain", rest @ ..] => thing(rest) && one_thing(rest),
        _ => false,
    }
}

/// What ties somebody to a place or a thing.
const BETWEEN: &[&str] = &[
    "at", "in", "on", "with", "by", "from", "to", "for", "about", "near", "behind", "under",
    "over", "and", "or", "not", "so", "as", "than", "of",
];

/// What is asked of a thing that has a name of its own: "the meaning of serendipity".
const FACTS: &[&str] = &[
    "meaning",
    "definition",
    "capital",
    "population",
    "currency",
    "language",
    "formula",
    "history",
    "origin",
    "purpose",
    "opposite",
    "plural",
    "president",
    "flag",
    "synonym",
    "area",
    "author",
    "director",
    "composer",
];

/// Whether `rest` names one thing: unknown words alone, one unknown word among few, or one of
/// [`FACTS`]. "The budget" and "the Selin matter" are known to the user, not to the world, and
/// "why Mehmet left" is no thing.
fn one_thing(rest: &[&str]) -> bool {
    let unknown = |w: &&&str| !PLAIN.contains(**w);
    if rest.iter().any(|w| ASK.contains(w)) {
        return false;
    }
    if let ["the", rest @ ..] = rest {
        return matches!(rest, [head, "of", ..] if FACTS.contains(head));
    }
    // "A gift for Elif" tells of somebody.
    if rest.iter().any(|w| BETWEEN.contains(w)) {
        return false;
    }
    let count = rest.iter().filter(unknown).count();
    // "Quantum entanglement" is a thing, "Selin worth" tells of somebody.
    let kind_first =
        count == 1 && rest.len() <= 3 && rest.last().is_some_and(|w| !PLAIN.contains(*w));
    matches!(rest[0], "a" | "an") && rest.len() <= 4 || count == rest.len() || kind_first
}

/// Whether plain words still ask about something at hand: "where is it", "what is on", "who won".
fn vague(words: &[&str]) -> bool {
    const EMPTY: &[&str] = &[
        "is",
        "are",
        "was",
        "were",
        "do",
        "does",
        "did",
        "can",
        "could",
        "will",
        "would",
        "should",
        "it",
        "its",
        "there",
        "one",
        "the",
        "a",
        "an",
        "of",
        "in",
        "on",
        "at",
        "to",
        "for",
        "from",
        "with",
        "about",
        "how",
        "what",
        "who",
        "when",
        "where",
        "why",
        "which",
        "much",
        "many",
        "more",
        "next",
        "last",
        "first",
        "time",
        "today",
        "tomorrow",
        "yesterday",
        "now",
        "new",
        "all",
        "some",
        "any",
        "other",
        "another",
        "same",
        "only",
        "also",
        "very",
        "so",
        "too",
        "then",
        "else",
        "happen",
        "happens",
        "happened",
        "work",
        "works",
        "go",
        "goes",
        "went",
        "come",
        "comes",
        "came",
        "get",
        "gets",
        "make",
        "makes",
        "made",
        "take",
        "takes",
        "took",
        "give",
        "gives",
        "gave",
        "start",
        "starts",
        "started",
        "end",
        "ends",
        "ended",
        "stop",
        "stops",
        "open",
        "opens",
        "close",
        "closes",
        "cost",
        "costs",
        "price",
        "problem",
        "reason",
        "way",
        "good",
        "bad",
        "best",
        "better",
        "long",
        "far",
        "big",
        "late",
        "early",
        "wrong",
        "right",
        "eat",
        "drink",
        "sleep",
        "cook",
        "lost",
        "won",
        "used",
        "use",
        "called",
        "be",
        "been",
        "has",
        "have",
        "had",
        "not",
        "no",
        "and",
        "or",
        "morning",
        "night",
        "evening",
        "noon",
        "day",
        "week",
        "weekend",
        "hour",
        "hours",
        "minute",
        "minutes",
        "left",
    ];
    words.iter().all(|w| EMPTY.contains(w)) || words.contains(&"it")
}

/// `words` without her name and what only wraps the question.
fn polite<'a, 'b>(words: &'a [&'b str]) -> &'a [&'b str] {
    const WRAPS: &[&[&str]] = &[
        &["hey"],
        &["nyx"],
        &["please"],
        &["ok"],
        &["okay"],
        &["so"],
        &["and"],
        &["can", "you", "tell", "me"],
        &["could", "you", "tell", "me"],
        &["tell", "me"],
        &["can", "you", "please", "tell", "me"],
        &["do", "you", "know"],
        &["can", "you"],
        &["could", "you"],
        &["i", "wonder"],
    ];
    let mut words = words;
    while let Some(rest) = WRAPS.iter().find_map(|wrap| words.strip_prefix(*wrap)) {
        words = rest;
    }
    words.strip_suffix(&["please"]).unwrap_or(words)
}
