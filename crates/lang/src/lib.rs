//! The language Nyx is spoken to in and answers in. It stands below every other crate, so the
//! hub and the crates that read sentences share one type. What a sentence is to be translated
//! into is another thing: `nyx_talk::Language`.
//!
//! A third language is a variant here with its place in [`Language::ALL`], its tag and its name;
//! the compiler then points at each `match` that has to know it.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A language Nyx understands and speaks, in the order of the choice in Ayarlar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Language {
    /// The default, as every settings file without a language is from when there was no other.
    #[default]
    Turkish,
    English,
}

impl Language {
    pub const ALL: [Language; 2] = [Language::Turkish, Language::English];

    /// Its ISO 639-1 code: how it is kept, and what whisper and the bundled translations call it.
    pub const fn tag(self) -> &'static str {
        match self {
            Language::Turkish => "tr",
            Language::English => "en",
        }
    }

    /// Its name in itself.
    pub const fn name(self) -> &'static str {
        match self {
            Language::Turkish => "Türkçe",
            Language::English => "English",
        }
    }

    /// The language of `tag`, which is one of [`Language::tag`] or a longer name that starts with
    /// it, as Windows writes them: "tr-TR", "en_US".
    pub fn from_tag(tag: &str) -> Option<Self> {
        let first = tag.split(['-', '_']).next().unwrap_or_default();
        Self::ALL
            .into_iter()
            .find(|language| language.tag().eq_ignore_ascii_case(first))
    }

    /// The language for someone new whose Windows is shown in the language named `tag`: that one,
    /// or English when Nyx does not speak it.
    pub fn of_system(tag: &str) -> Self {
        Self::from_tag(tag).unwrap_or(Language::English)
    }

    /// Its place in [`Language::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&l| l == self).unwrap_or(0)
    }
}

impl Serialize for Language {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.tag())
    }
}

/// What a value of any shape may be.
#[derive(Deserialize)]
#[serde(untagged)]
enum Kept {
    Tag(String),
    Other(serde::de::IgnoredAny),
}

/// Anything unknown is the default, so a hand-edited value never costs the choices beside it.
impl<'de> Deserialize<'de> for Language {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match Kept::deserialize(d)? {
            Kept::Tag(tag) => Self::from_tag(&tag).unwrap_or_default(),
            Kept::Other(_) => Self::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_user_gets_the_language_of_windows_or_english() {
        for tag in ["tr-TR", "tr", "TR-tr", "tr_CY"] {
            assert_eq!(Language::of_system(tag), Language::Turkish, "{tag}");
        }
        for tag in ["en-US", "en-GB", "de-DE", "ar-SA", "trv-TW", "", "-", "x"] {
            assert_eq!(Language::of_system(tag), Language::English, "{tag:?}");
        }
    }

    #[test]
    fn every_language_is_kept_by_its_tag_and_found_again() {
        for (at, language) in Language::ALL.into_iter().enumerate() {
            let json = serde_json::to_string(&language).unwrap();
            assert_eq!(json, format!("\"{}\"", language.tag()));
            assert_eq!(serde_json::from_str::<Language>(&json).unwrap(), language);
            assert_eq!(language.index(), at);
        }
    }

    #[test]
    fn an_unknown_value_is_turkish() {
        for json in [
            "\"de\"",
            "\"\"",
            "5",
            "null",
            "[\"en\"]",
            "{\"a\":1}",
            "true",
        ] {
            let read: Language = serde_json::from_str(json).unwrap();
            assert_eq!(read, Language::Turkish, "{json}");
        }
    }
}
