//! An English sentence as its words: lower case, without marks, short forms written out, and what
//! speech recognition writes in several ways written in one.

/// A word as it is compared, and as it was said.
#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub word: String,
    /// Empty for a word that stands only in a short form: the "is" of "what's".
    pub raw: String,
}

/// More words than any order has; a longer sentence is no order.
pub const MAX_WORDS: usize = 80;

/// The short forms that matter, written out.
const SHORT: &[(&str, &[&str])] = &[
    ("what's", &["what", "is"]),
    ("whats", &["what", "is"]),
    ("how's", &["how", "is"]),
    ("hows", &["how", "is"]),
    ("who's", &["who", "is"]),
    ("whos", &["who", "is"]),
    ("where's", &["where", "is"]),
    ("when's", &["when", "is"]),
    ("it's", &["it", "is"]),
    ("that's", &["that", "is"]),
    ("there's", &["there", "is"]),
    ("let's", &["let", "us"]),
    ("i'm", &["i", "am"]),
    ("i'd", &["i", "would"]),
    ("i'll", &["i", "will"]),
    ("i've", &["i", "have"]),
    ("don't", &["do", "not"]),
    ("dont", &["do", "not"]),
    ("doesn't", &["does", "not"]),
    ("didn't", &["did", "not"]),
    ("didnt", &["did", "not"]),
    ("isn't", &["is", "not"]),
    ("aren't", &["are", "not"]),
    ("won't", &["will", "not"]),
    ("can't", &["can", "not"]),
    ("cannot", &["can", "not"]),
    ("couldn't", &["could", "not"]),
    ("shouldn't", &["should", "not"]),
    ("o'clock", &["oclock"]),
    ("p.m", &["pm"]),
    ("a.m", &["am"]),
    ("wi-fi", &["wifi"]),
    ("e-mail", &["email"]),
    ("to-do", &["todo"]),
    ("&", &["and"]),
    ("colour", &["color"]),
    ("colours", &["colors"]),
    ("grey", &["gray"]),
    ("favourite", &["favorite"]),
    ("summarise", &["summarize"]),
    ("centimetres", &["centimeters"]),
    ("kilometres", &["kilometers"]),
    ("metres", &["meters"]),
    ("millimetres", &["millimeters"]),
    ("litres", &["liters"]),
    ("per-cent", &["percent"]),
];

/// Two words that are one.
const JOINED: &[(&str, &str, &str)] = &[
    ("wi", "fi", "wifi"),
    ("why", "fi", "wifi"),
    ("wife", "i", "wifi"),
    ("wife", "eye", "wifi"),
    ("blue", "tooth", "bluetooth"),
    ("you", "tube", "youtube"),
    ("note", "pad", "notepad"),
    ("what", "app", "whatsapp"),
    ("whats", "app", "whatsapp"),
    ("this", "cord", "discord"),
    ("disc", "cord", "discord"),
    ("spot", "ify", "spotify"),
    ("screen", "shot", "screenshot"),
    ("per", "cent", "percent"),
    ("to", "do", "todo"),
    ("head", "phones", "headphones"),
    ("head", "set", "headset"),
    ("play", "list", "playlist"),
    ("o", "clock", "oclock"),
    ("p", "m", "pm"),
    ("a", "m", "am"),
    ("week", "end", "weekend"),
    ("vs", "code", "vscode"),
];

const SIGNS: &[(char, &str)] = &[
    ('$', "dollars"),
    ('€', "euros"),
    ('£', "pounds"),
    ('₺', "lira"),
    ('¥', "yen"),
];

/// The words of `text`; `None` for one that is too long, or has none.
pub fn tokens(text: &str) -> Option<Vec<Token>> {
    let mut out: Vec<Token> = Vec::new();
    for raw in text.split_whitespace() {
        if out.len() > MAX_WORDS {
            return None;
        }
        push(raw, &mut out);
    }
    let mut at = 0;
    while at + 1 < out.len() {
        let pair = (out[at].word.as_str(), out[at + 1].word.as_str());
        // "Add milk to do list" has no such word, but "I have to do it" does.
        let list =
            pair != ("to", "do") || out.get(at + 2).is_some_and(|t| t.word.starts_with("list"));
        let one = JOINED.iter().find(|(a, b, _)| (*a, *b) == pair);
        if let Some((_, _, one)) = one.filter(|_| list) {
            let next = out.remove(at + 1);
            let raw = format!("{} {}", out[at].raw, next.raw);
            out[at] = Token {
                word: (*one).to_owned(),
                raw: raw.trim().to_owned(),
            };
        }
        at += 1;
    }
    (!out.is_empty() && out.len() <= MAX_WORDS).then_some(out)
}

fn push(raw: &str, out: &mut Vec<Token>) {
    let word: String = raw
        .chars()
        .map(|c| if c == '’' || c == '‘' { '\'' } else { c })
        .flat_map(char::to_lowercase)
        .collect();
    let word = word.trim_matches(|c: char| !c.is_alphanumeric() && !"+-*/×÷=%$€£₺¥°&²".contains(c));
    if word.is_empty() || word == "-" && out.is_empty() {
        return;
    }
    let mut add = |words: &[&str]| {
        for (n, word) in words.iter().enumerate() {
            out.push(Token {
                word: (*word).to_owned(),
                raw: if n == 0 {
                    raw.to_owned()
                } else {
                    String::new()
                },
            });
        }
    };
    if let Some((_, long)) = SHORT.iter().find(|(short, _)| *short == word) {
        return add(long);
    }
    // "$100", "100$"
    for (sign, name) in SIGNS {
        if let Some(rest) = word.strip_prefix(*sign).or(word.strip_suffix(*sign))
            && is_number(rest)
        {
            return add(&[rest, name]);
        }
    }
    let digits = word.find(|c: char| !c.is_ascii_digit() && !".,:".contains(c));
    if let Some(at) = digits.filter(|&at| at > 0 && is_number(&word[..at])) {
        let (number, rest) = word.split_at(at);
        match rest {
            "%" => return add(&[number, "percent"]),
            "st" | "nd" | "rd" | "th" => return add(&[&format!("{number}th")]),
            // "10-minute", "5pm", "5km", "70°f"
            _ if rest
                .trim_start_matches(['-', '°'])
                .chars()
                .all(char::is_alphabetic)
                && rest.len() > 1 =>
            {
                return add(&[number, rest.trim_start_matches(['-', '°'])]);
            }
            _ => {}
        }
    }
    // "12*7", "10+5"
    if word.starts_with(|c: char| c.is_ascii_digit())
        && word.contains(['+', '*', '/', '×', '÷'])
        && word
            .chars()
            .all(|c| c.is_ascii_digit() || "+-*/×÷=.,".contains(c))
    {
        let mut parts: Vec<String> = vec![String::new()];
        for c in word.chars() {
            if "+-*/×÷=".contains(c) {
                parts.extend([c.to_string(), String::new()]);
            } else if let Some(last) = parts.last_mut() {
                last.push(c);
            }
        }
        let parts: Vec<&str> = parts
            .iter()
            .map(String::as_str)
            .filter(|p| !p.is_empty())
            .collect();
        return add(&parts);
    }
    add(&[word]);
}

/// "10", "1,500.50", "5:30"
fn is_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
        && word.ends_with(|c: char| c.is_ascii_digit())
        && word
            .chars()
            .all(|c| c.is_ascii_digit() || ".,:".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> String {
        let words = tokens(text).unwrap_or_default();
        words
            .iter()
            .map(|t| t.word.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn what_is_written_in_several_ways_becomes_one() {
        for (text, one) in [
            ("What’s the time?", "what is the time"),
            ("Turn on the Wi-Fi.", "turn on the wifi"),
            ("open you tube", "open youtube"),
            ("set it to 50%", "set it to 50 percent"),
            ("at 5 p.m.", "at 5 pm"),
            ("at 5pm", "at 5 pm"),
            ("$100 in euros", "100 dollars in euros"),
            ("12*7 = ?", "12 * 7 ="),
            ("a 10-minute timer", "a 10 minute timer"),
            ("March 3rd", "march 3th"),
            ("on my to do list", "on my todo list"),
            ("I have to do it", "i have to do it"),
            ("1,500.50 dollars", "1,500.50 dollars"),
            ("70°F", "70 f"),
        ] {
            assert_eq!(words(text), one, "{text}");
        }
    }

    #[test]
    fn a_word_keeps_how_it_was_said() {
        let said = tokens("Play “Bohemian Rhapsody”, please.").unwrap();
        assert_eq!(said[1].raw, "“Bohemian");
        assert!(tokens("").is_none() && tokens(" … ").is_none());
        assert!(tokens(&"a ".repeat(200)).is_none());
    }
}
