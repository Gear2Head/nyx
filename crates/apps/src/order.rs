//! Which sentences may open an installed program: only "<ad> aç", "başlat" or "çalıştır", and
//! "oynat" for a game.

/// The longest sentence looked at, in characters, and the most words of a name.
const MAX_SAID: usize = 120;
const MAX_WORDS: usize = 9;

const OPENS: &[&str] = &[
    "ac",
    "acsana",
    "acin",
    "acalim",
    "baslat",
    "baslatsana",
    "calistir",
    "calistirsana",
    "oynat",
];
/// Verbs before "mısın".
const ASKED: &[&str] = &[
    "acar",
    "acabilir",
    "baslatir",
    "baslatabilir",
    "calistirir",
    "calistirabilir",
    "oynatir",
];
/// Words around an order that name nothing.
const FILLER: &[&str] = &[
    "lutfen",
    "hadi",
    "bana",
    "simdi",
    "nyx",
    "hey",
    "bilgisayarda",
];
/// What a name is said to be: "Rocket League oyununu aç".
const KINDS: &[&str] = &[
    "oyununu",
    "oyunu",
    "programini",
    "programi",
    "uygulamasini",
    "uygulamayi",
];

/// An order to open something by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    /// The words of the name, folded, without the case ending after an apostrophe.
    pub(crate) name: String,
    /// "oynat" is said of games alone.
    pub(crate) game: bool,
}

/// The order `text` is, if it is nothing more than one.
pub fn order(text: &str) -> Option<Order> {
    // "Spotify'açi" hides its verb, as for a site.
    if text.chars().count() > MAX_SAID || nyx_intent::glued(text) {
        return None;
    }
    let said = nyx_intent::fold(&spelled(text));
    let mut words: Vec<&str> = said.split_whitespace().collect();
    let around = |word: &&str| FILLER.contains(word);
    while words.pop_if(|word| around(word)).is_some() {}
    // Whisper may write the last word twice ("aç, aç").
    while words.len() > 2 && words[words.len() - 1] == words[words.len() - 2] {
        words.pop();
    }
    let asked = words.pop_if(|word| *word == "misin").is_some();
    let verb = words.pop()?;
    if !(if asked { ASKED } else { OPENS }).contains(&verb) {
        return None;
    }
    words.pop_if(|word| KINDS.contains(word));
    let from = words.iter().take_while(|word| around(word)).count();
    let name = &words[from..];
    (1..=MAX_WORDS).contains(&name.len()).then(|| Order {
        name: name.join(" "),
        game: verb.starts_with("oynat"),
    })
}

/// `text` with the signs a name is told apart by as words, and those nobody says left out.
pub(crate) fn spelled(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '™' | '®' | '©'))
        .flat_map(|c| {
            if c == '+' { " plus " } else { "" }
                .chars()
                .chain((c != '+').then_some(c))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bare_order_names_something_to_open() {
        let name = |text: &str| order(text).map(|order| order.name);
        for (text, want) in [
            ("Rocket League aç", "rocket league"),
            ("Rocket League'i aç.", "rocket league"),
            ("Blender'ı başlat", "blender"),
            ("Blender'ı başlatır mısın?", "blender"),
            ("Lütfen Blender'ı açar mısın", "blender"),
            ("Blender aç, aç.", "blender"),
            ("Nyx, Blender'ı çalıştır lütfen", "blender"),
            ("Rocket League oyununu başlat", "rocket league"),
            ("GIMP programını aç", "gimp"),
            ("Baldur's Gate 3'ü aç", "baldurs gate 3"),
            ("Notepad++ aç", "notepad plus plus"),
            ("Portal 2 oynat", "portal 2"),
        ] {
            assert_eq!(name(text).as_deref(), Some(want), "{text}");
        }
        assert!(order("Portal 2 oynat").unwrap().game);
        for text in [
            "aç",
            "lütfen aç",
            "oyunu aç",
            "uygulamayı aç",
            "Blender'ı kapat",
            "Blender'ı açma",
            "Blender açık mı",
            "Blender açıldı",
            "Blender'ı aç dedi",
            "Blender mısın",
            "Blender",
            "Blender'açi",
            "",
            &format!("{} aç", "a".repeat(MAX_SAID)),
            "a b c d e f g h i j k aç",
        ] {
            assert_eq!(order(text), None, "{text}");
        }
    }
}
