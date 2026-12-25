//! Goals that are one fixed command, done without the model: "aşağı kaydır", "sayfayı yenile",
//! "Kaydet'e tıkla", "Not Defteri'ni aç". A goal must match as a whole; whatever is left over or
//! open to doubt is the model's. Pure logic; the run finds the place and does the step.

use crate::apps::plain;

/// Wheel notches of a plain, a small and a large scroll.
const SCROLL: i32 = 5;
const LITTLE: i32 = 2;
const MUCH: i32 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Wheel notches in the window in front, positive up.
    Scroll(i32),
    /// A key for a browser or Explorer in front.
    Key(&'static str),
    /// A click on the one control of this name, in the form of [`plain`].
    Click {
        name: String,
        /// Said to be a button.
        button: bool,
    },
    /// An app by name, for [`crate::apps`].
    Open(String),
}

/// The keys of a browser or Explorer, by all that may be said for each.
const KEYS: &[(&str, &[&str])] = &[
    (
        "pagedown",
        &["sayfa asagi", "bir sayfa asagi", "bir sayfa asagi in"],
    ),
    (
        "pageup",
        &["sayfa yukari", "bir sayfa yukari", "bir sayfa yukari cik"],
    ),
    (
        "ctrl+tab",
        &[
            "sonraki sekme",
            "sonraki sekmeye gec",
            "siradaki sekmeye gec",
        ],
    ),
    ("ctrl+shift+tab", &["onceki sekme", "onceki sekmeye gec"]),
    (
        "alt+left",
        &[
            "geri",
            "geri git",
            "geri don",
            "onceki sayfa",
            "onceki sayfaya don",
        ],
    ),
    ("alt+right", &["ileri", "ileri git", "sonraki sayfaya git"]),
    ("f5", &["yenile", "sayfayi yenile"]),
];

pub fn parse(goal: &str) -> Option<Command> {
    let goal = goal
        .trim()
        .trim_end_matches(|c: char| c.is_whitespace() || ".!,;".contains(c));
    let whole = plain(goal);
    if let Some((key, _)) = KEYS.iter().find(|(_, said)| said.contains(&whole.as_str())) {
        return Some(Command::Key(key));
    }
    let words: Vec<&str> = whole.split(' ').collect();
    if let Some(notches) = scroll(&words) {
        return Some(Command::Scroll(notches));
    }
    let (rest, verb) = goal.rsplit_once(char::is_whitespace)?;
    let rest = rest.trim_end();
    match plain(verb).as_str() {
        "tikla" => button(rest).or_else(|| {
            let name = plain(without(rest, &["e", "a", "ye", "ya", "ne", "na"])?);
            (!name.is_empty()).then_some(Command::Click {
                name,
                button: false,
            })
        }),
        "bas" => button(rest),
        "ac" => {
            let name = if rest.contains(APOSTROPHES) {
                without(rest, &["i", "u", "yi", "yu", "ni", "nu"])?
            } else {
                rest
            };
            crate::apps::check(name).ok().map(Command::Open)
        }
        _ => None,
    }
}

const APOSTROPHES: [char; 2] = ['\'', '’'];

/// "Kaydet düğmesi(ne)": the button's name.
fn button(said: &str) -> Option<Command> {
    let (name, noun) = said.rsplit_once(char::is_whitespace)?;
    let name = plain(name);
    (["dugmesine", "butonuna"].contains(&plain(noun).as_str()) && !name.is_empty())
        .then_some(Command::Click { name, button: true })
}

/// `said` without its ending after an apostrophe, which must be one of `endings`.
fn without<'a>(said: &'a str, endings: &[&str]) -> Option<&'a str> {
    let (name, ending) = said.rsplit_once(APOSTROPHES)?;
    endings.contains(&plain(ending).as_str()).then_some(name)
}

/// "(sayfayı) (biraz) aşağı kaydır": the notches, when nothing else is said.
fn scroll(words: &[&str]) -> Option<i32> {
    let (verb, mut rest) = words.split_last()?;
    if !["kaydir", "in", "cik"].contains(verb) {
        return None;
    }
    if let [object, more @ ..] = rest
        && ["sayfayi", "ekrani", "sayfada"].contains(object)
    {
        rest = more;
    }
    let (many, direction) = match rest {
        [direction] => (SCROLL, direction),
        ["biraz" | "az", direction] => (LITTLE, direction),
        ["cok", direction] => (MUCH, direction),
        _ => return None,
    };
    match *direction {
        "asagi" | "asagiya" => Some(-many),
        "yukari" | "yukariya" => Some(many),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(name: &str, button: bool) -> Option<Command> {
        Some(Command::Click {
            name: name.into(),
            button,
        })
    }

    #[test]
    fn fixed_commands_are_known() {
        for (goal, notches) in [
            ("aşağı kaydır", -SCROLL),
            ("Sayfayı aşağı kaydır.", -SCROLL),
            ("biraz yukarı in", LITTLE),
            ("çok aşağıya in", -MUCH),
            ("ekranı biraz yukarı kaydır", LITTLE),
        ] {
            assert_eq!(parse(goal), Some(Command::Scroll(notches)), "{goal}");
        }
        for (goal, key) in [
            ("sayfa aşağı", "pagedown"),
            ("Sonraki sekmeye geç", "ctrl+tab"),
            ("önceki sekme", "ctrl+shift+tab"),
            ("geri git", "alt+left"),
            ("ileri git", "alt+right"),
            ("sayfayı yenile", "f5"),
        ] {
            assert_eq!(parse(goal), Some(Command::Key(key)), "{goal}");
        }
        for (key, _) in KEYS {
            assert!(crate::action::combo_of(key).is_ok(), "{key}");
        }
        assert_eq!(parse("Kaydet'e tıkla"), click("kaydet", false));
        assert_eq!(
            parse("Farklı Kaydet’e tıkla!"),
            click("farkli kaydet", false)
        );
        assert_eq!(parse("Kaydet düğmesine bas"), click("kaydet", true));
        assert_eq!(parse("\"İptal\" butonuna tıkla"), click("iptal", true));
        for goal in ["Not Defteri'ni aç", "Not Defteri aç"] {
            assert_eq!(parse(goal), Some(Command::Open("Not Defteri".into())));
        }
    }

    #[test]
    fn anything_more_or_unclear_is_the_model_s() {
        for goal in [
            "",
            "aç",
            "tıkla",
            "'e tıkla",
            "düğmesine bas",
            "Kaydet'e tıkla ve merhaba yaz",
            "Kaydet'e iki kez tıkla",
            "Kaydet düğmesine sağ tıkla",
            "Kaydet düğmesine tıklama",
            "Kaydete tıkla",
            "Enter'a bas",
            "en aşağı in",
            "aşağı yukarı kaydır",
            "aşağı kaydır ve oku",
            "sağa kaydır",
            "Chrome'da yeni sekme aç",
            "Spotify'dan müzik aç",
            "C:\\cmd.exe aç",
            "sekmeyi kapat",
        ] {
            assert_eq!(parse(goal), None, "{goal}");
        }
        // These match no control or app as a whole, so they are the model's too.
        assert_eq!(
            parse("merhaba yaz ve Kaydet'e tıkla"),
            click("merhaba yaz ve kaydet", false)
        );
    }
}
