//! Tells an English sentence that is clearly unfinished, so the listen waits for the rest of it:
//! "turn on the", "set the volume to", "remind me to". English ends on what is named, so what it
//! cannot end on is an article, a joining word, or a word that needs a thing after it.

const OPEN: &[&str] = &[
    "a",
    "an",
    "the",
    "my",
    "your",
    "our",
    "this",
    "and",
    "or",
    "but",
    "to",
    "for",
    "from",
    "with",
    "at",
    "by",
    "of",
    "about",
    "because",
    "if",
    "when",
    "while",
    "until",
    "than",
    "into",
    "open",
    "play",
    "search",
    "set",
    "make",
    "remind",
    "called",
    "named",
    "percent of",
    "some",
];
/// These end a sentence although one of [`OPEN`] stands last.
const WHOLE: &[&str] = &[
    "play",
    "what is this",
    "what song is this",
    "who sings this",
    "who is this",
    "undo this",
    "forget this",
    "what are you waiting for",
    "translate this",
    "what are you up to",
    "fix this",
    "what is it about",
    "explain this",
    "read this",
    "stop this",
    "cancel this",
    "what is it for",
    "what is that for",
    "who is it by",
    "who is this by",
    "where are you from",
];

/// Whether `text` breaks off in the middle of what it says.
pub fn unfinished(text: &str) -> bool {
    if text.trim_end().ends_with('?') {
        return false;
    }
    let Some(said) = crate::tokens::tokens(text) else {
        return false;
    };
    let line: Vec<&str> = said.iter().map(|t| t.word.as_str()).collect();
    let line = line.join(" ");
    if WHOLE.contains(&line.as_str()) {
        return false;
    }
    said.last()
        .is_some_and(|last| OPEN.contains(&last.word.as_str()))
}

#[cfg(test)]
mod tests {
    use super::unfinished;

    #[test]
    fn a_sentence_that_waits_for_a_thing_is_unfinished() {
        for text in [
            "turn on the",
            "Set the volume to",
            "remind me to",
            "remind me to call my",
            "turn off the lights and",
            "play some",
            "what is the weather in the",
            "open",
        ] {
            assert!(unfinished(text), "{text}");
        }
    }

    #[test]
    fn a_whole_one_is_not() {
        for text in [
            "",
            "turn on the lights",
            "play",
            "what song is this",
            "what are you waiting for",
            "set the volume to 20",
            "what is this for?",
            "skip this one",
        ] {
            assert!(!unfinished(text), "{text}");
        }
    }
}
