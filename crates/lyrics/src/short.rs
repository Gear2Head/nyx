/// What a store adds to a song's name, in brackets or after a dash; folded to lower case. Each has
/// to begin the added part or end it, as in "feat. Sıla" and "2011 Remaster".
const ADDED: [&str; 23] = [
    "feat",
    "feat.",
    "ft",
    "ft.",
    "featuring",
    "with",
    "remaster",
    "remastered",
    "live",
    "canlı",
    "acoustic",
    "akustik",
    "mono",
    "stereo",
    "version",
    "versiyon",
    "edit",
    "mix",
    "official",
    "lyrics",
    "lyric",
    "video",
    "audio",
];

/// A song's name without what a store adds to it: "Creep (Acoustic) - Remastered 2011" is "Creep".
/// A name that is part of the song stays, as in "(I Can't Get No) Satisfaction".
pub fn short_title(title: &str) -> &str {
    let mut short = title.trim();
    while let Some(less) = cut(short).filter(|less| !less.is_empty()) {
        short = less;
    }
    short
}

fn cut(title: &str) -> Option<&str> {
    let bracketed = [('(', ')'), ('[', ']')].iter().find_map(|&(open, close)| {
        let at = title.strip_suffix(close)?.rfind(open)?;
        Some((at, &title[at + 1..title.len() - 1]))
    });
    let (at, part) = bracketed.or_else(|| {
        let at = title.rfind(" - ")?;
        Some((at, &title[at + 3..]))
    })?;
    let part = part.to_lowercase();
    let words: Vec<&str> = part.split_whitespace().collect();
    let year = |word: &&str| word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit());
    let named = |word: Option<&&str>| word.is_some_and(|word| ADDED.contains(word));
    let last = words.iter().rfind(|word| !year(word));
    (named(words.first()) || named(last)).then(|| title[..at].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_a_store_adds_is_cut() {
        for (title, short) in [
            ("Creep (Acoustic) - Remastered 2011", "Creep"),
            ("Bohemian Rhapsody - 2011 Remaster", "Bohemian Rhapsody"),
            ("Kill Bill (feat. Doja Cat) [Official Video]", "Kill Bill"),
            ("Yalan - Canlı", "Yalan"),
            ("One Dance (with Wizkid)", "One Dance"),
            ("Blue Monday - Single Version", "Blue Monday"),
            // Part of the song's own name.
            (
                "(I Can't Get No) Satisfaction",
                "(I Can't Get No) Satisfaction",
            ),
            (
                "Escape (The Piña Colada Song)",
                "Escape (The Piña Colada Song)",
            ),
            ("Song 2 - Part II", "Song 2 - Part II"),
            ("Live", "Live"),
            ("(Live)", "(Live)"),
            ("  ", ""),
            (")(", ")("),
        ] {
            assert_eq!(short_title(title), short, "{title}");
        }
    }
}
