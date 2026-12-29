//! From what was said to an entry of the index. The words before "içindeki" name folders above
//! the entry, the rest its name; Turkish endings, a missing extension and dropped letters are
//! forgiven, in that order of trust. Entries that fit equally well are all answered.

use std::cmp::Ordering;

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
};

use crate::{
    Hit,
    heard::klasor,
    index::{Entry, Finder, words},
    target, text,
};

/// The most candidates named in a question.
const MAX_CHOICES: usize = 3;
/// The longest reference read, in words.
const MAX_WORDS: usize = 16;
/// A dropped-letters match must reach this share of the score of the words themselves.
const MIN_FUZZY: u32 = 75;
/// Matches this close to the best, in percent of its score, count as equal to it.
const CLOSE: u32 = 90;
/// How well a name fits: dropped letters, the name without its extension with other endings or
/// as said, and the same for the whole name.
const FUZZY: u8 = 1;
pub(crate) const STEM_LOOSE: u8 = 2;
const FULL_LOOSE: u8 = 3;
const STEM: u8 = 4;
const FULL: u8 = 5;

/// What kind of entry is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Any,
    File,
    /// A file [`crate::read`] takes.
    Text,
    Folder,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    Nothing,
    One(Hit),
    /// The best few of several that fit, or one that only fits loosely.
    Unsure(Vec<Hit>),
}

/// Where a new entry goes and what it is called.
#[derive(Debug, PartialEq, Eq)]
pub struct New {
    pub place: Found,
    pub name: String,
}

/// "içindeki", "altına", "klasöründe": the words before it name a folder.
pub(crate) fn inside(word: &str) -> bool {
    [
        "icind",
        "icine",
        "altind",
        "altina",
        "klasorund",
        "klasorune",
    ]
    .iter()
    .any(|m| word.starts_with(m))
}

/// Words that only say what kind of thing is meant.
pub(crate) fn filler(word: &str) -> bool {
    word.starts_with("dosya") || word.starts_with("klasor") || word == "nokta"
}

/// Case endings a spoken name may add to the one on disk.
const ENDINGS: &[&str] = &[
    "i", "u", "yi", "yu", "ni", "nu", "e", "a", "ye", "ya", "ne", "na", "in", "un", "nin", "nun",
    "de", "da", "te", "ta", "nde", "nda", "deki", "daki", "teki", "taki", "ndeki", "ndaki", "den",
    "dan", "ten", "tan", "im", "um", "imi", "umu", "imde", "umde", "imdeki", "umdeki",
];

/// Whether `ending` is a case ending, also after a possessive one: "ini" is "i" and "ni".
pub(crate) fn ends(ending: &str) -> bool {
    let owned = ["si", "su", "i", "u"]
        .iter()
        .find_map(|own| ending.strip_prefix(own));
    ending.is_empty()
        || ENDINGS.contains(&ending)
        || owned.is_some_and(|rest| rest.is_empty() || ENDINGS.contains(&rest))
}

/// What `said` asks for without the words that only say its kind, for telling it was not found.
pub fn subject(said: &str) -> String {
    let kept: Vec<&str> = said
        .split_whitespace()
        .filter(|w| {
            let w = nyx_intent::fold(w);
            !filler(&w) && klasor(&w).is_none()
        })
        .collect();
    if kept.is_empty() {
        said.to_owned()
    } else {
        kept.join(" ")
    }
}

/// Whether `said` is `name` with at most a case ending.
pub(crate) fn close(said: &str, name: &str) -> bool {
    said == name
        || said
            .strip_prefix(name)
            .is_some_and(|rest| name.len() >= 2 && ENDINGS.contains(&rest))
        // A softened consonant: "günlüğü" is "günlük".
        || (name.len() >= 4 && nyx_intent::key(said) == nyx_intent::key(name))
}

fn all(said: &[String], name: &[String], fits: impl Fn(&str, &str) -> bool) -> bool {
    !said.is_empty() && said.len() == name.len() && said.iter().zip(name).all(|(s, n)| fits(s, n))
}

/// The dropped-letters matcher for one name.
struct Fuzzy {
    pattern: Pattern,
    matcher: Matcher,
    least: u32,
    buffer: Vec<char>,
}

impl Fuzzy {
    /// None for a name too short to forgive anything.
    fn new(said: &[String]) -> Option<Self> {
        let words: Vec<String> = said
            .iter()
            .map(|word| {
                let key = nyx_intent::key(word);
                // The key drops an ending, and too much of a short word.
                if key.len() >= 4 { key } else { word.clone() }
            })
            .collect();
        let text = words.join(" ");
        if text.len() < 3 {
            return None;
        }
        let pattern = Pattern::new(
            &text,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        let mut fuzzy = Self {
            pattern,
            matcher: Matcher::new(Config::DEFAULT),
            least: 0,
            buffer: Vec::new(),
        };
        fuzzy.least = fuzzy.score(&text)? * MIN_FUZZY / 100;
        Some(fuzzy)
    }

    fn score(&mut self, name: &str) -> Option<u32> {
        let name = Utf32Str::new(name, &mut self.buffer);
        self.pattern
            .score(name, &mut self.matcher)
            .filter(|score| *score >= self.least)
    }
}

impl Finder {
    /// The entry `said` names, such as "src içindeki dashboard css".
    pub fn find(&self, said: &str, want: Want) -> Found {
        self.ranked(said, want).1
    }

    /// The file `said` names, for reading it: a text file, or another one that fits better, which
    /// [`crate::read`] refuses with the reason. One that only fits loosely is asked about. Unless
    /// it is `sure` that a file is meant, only a text file really called so is found.
    pub fn find_text(&self, said: &str, sure: bool) -> Found {
        let (tier, found) = self.named_text(said, sure);
        // "rapor word dosyasını", where no name really has the word in it.
        let words = words(said);
        let word = words
            .windows(2)
            .rposition(|pair| pair[0] == "word" && pair[1].starts_with("dosya"));
        let Some(at) = word.filter(|_| tier <= FUZZY) else {
            return found;
        };
        let of = |kind: &str| {
            let mut words = words.clone();
            words[at] = kind.to_owned();
            self.named_text(&words.join(" "), sure)
        };
        let ((new_tier, new), (old_tier, old)) = (of("docx"), of("doc"));
        if new_tier.max(old_tier) <= tier {
            return found;
        }
        match new_tier.cmp(&old_tier) {
            Ordering::Greater => new,
            Ordering::Less => old,
            Ordering::Equal => {
                let hits = |found| match found {
                    Found::Nothing => Vec::new(),
                    Found::One(hit) => vec![hit],
                    Found::Unsure(hits) => hits,
                };
                let mut both = hits(new);
                for hit in hits(old) {
                    if !both.contains(&hit) {
                        both.push(hit);
                    }
                }
                both.truncate(MAX_CHOICES);
                Found::Unsure(both)
            }
        }
    }

    /// The file for [`Finder::find_text`] with `said` as it is, and how well it fits.
    fn named_text(&self, said: &str, sure: bool) -> (u8, Found) {
        let (tier, found) = self.ranked(said, Want::Text);
        if !sure {
            return if tier >= STEM_LOOSE {
                (tier, found)
            } else {
                (0, Found::Nothing)
            };
        }
        let (best, other) = self.ranked(said, Want::File);
        let found = match (best, if best > tier { other } else { found }) {
            (FUZZY, _) if tier == 0 => Found::Nothing,
            (FUZZY, Found::One(hit)) => Found::Unsure(vec![hit]),
            (_, Found::Unsure(mut hits)) if best > tier => Found::One(hits.swap_remove(0)),
            (_, found) => found,
        };
        let none = found == Found::Nothing;
        (if none { 0 } else { best }, found)
    }

    /// [`Finder::find`] and how well its answer fits, 0 for none.
    pub(crate) fn ranked(&self, said: &str, want: Want) -> (u8, Found) {
        let mut said = words(said);
        said.truncate(MAX_WORDS);
        let plain = self.split(&said, want);
        let mended: Vec<String> = said
            .iter()
            .map(|w| klasor(w).map_or_else(|| w.clone(), |(fixed, _)| fixed))
            .collect();
        // "Projects klasörünü" is the folder, though a file was asked for.
        let folder = want == Want::File
            && mended
                .last()
                .is_some_and(|w| w.starts_with("klasor") && !inside(w));
        // A name that is really there wins over mending what was heard.
        if plain.0 >= STEM_LOOSE || (mended == said && !folder) {
            return plain;
        }
        let other = self.split(&mended, if folder { Want::Folder } else { want });
        if other.0 > 0 { other } else { plain }
    }

    fn split(&self, said: &[String], want: Want) -> (u8, Found) {
        // "masaüstündeki rapor" says "inside" with an ending alone.
        let split = said.iter().rposition(|w| inside(w)).or_else(|| {
            said.iter().rposition(|w| {
                w.len() > 5
                    && ["deki", "daki", "teki", "taki"]
                        .iter()
                        .any(|e| w.ends_with(e))
            })
        });
        let (above, name) = match split {
            Some(at) if at + 1 < said.len() => said.split_at(at + 1),
            _ => (&[][..], said),
        };
        let keep = |part: &[String]| -> Vec<String> {
            part.iter()
                .filter(|w| !filler(w) && !inside(w))
                .cloned()
                .collect()
        };
        let (above, name) = (keep(above), keep(name));
        // "dosyalar klasörünü": every word may only say what is meant, unless something is called so.
        if above.is_empty()
            && name.is_empty()
            && let Some((_, named)) = said.split_last()
            && !named.is_empty()
        {
            let found = self.search(&[], named, want);
            return if found.0 >= STEM_LOOSE {
                found
            } else {
                (0, Found::Nothing)
            };
        }
        // "nyx src klasörü" and "src/app.css" name folders without saying so; how well the name
        // fits decides, and between equals the longer name.
        let splits = if above.is_empty() { name.len() } else { 1 };
        let mut best = (0, Found::Nothing);
        for at in 0..splits {
            let above = if at == 0 { &above } else { &name[..at] };
            let found = self.search(above, &name[at..], want);
            if found.0 > best.0 {
                best = found;
            }
        }
        best
    }

    /// Where the new entry `said` describes goes: "masaüstünde raporlar", "src içinde notlar md".
    /// Without a place it is the only chosen folder, or a question which one.
    pub fn place(&self, said: &str, folder: bool) -> New {
        let said: Vec<&str> = said.split_whitespace().take(MAX_WORDS).collect();
        let folded: Vec<String> = said
            .iter()
            .map(|w| nyx_intent::fold(w))
            .map(|w| klasor(&w).map_or(w, |(fixed, _)| fixed))
            .collect();
        let marked = folded.iter().rposition(|w| inside(w));
        let (above, name) = match marked {
            Some(at) => (&said[..at], &said[at + 1..]),
            // Only a chosen folder may be named by an ending alone; "bodrumda parti" is a name.
            None if said.len() > 1 && self.names_root(&folded[0]) => said.split_at(1),
            None => (&[][..], said.as_slice()),
        };
        let place = if marked.is_some() || !above.is_empty() {
            match self.find(&above.join(" "), Want::Folder) {
                // Something is made there, so a loose match is asked about.
                Found::One(hit) if !self.sure(&above.join(" "), &hit) => Found::Unsure(vec![hit]),
                found => found,
            }
        } else {
            let mut tops: Vec<Hit> = self
                .entries
                .iter()
                .filter(|e| e.parent.is_none())
                .map(|e| self.hit(e))
                .collect();
            tops.truncate(MAX_CHOICES);
            match tops.len() {
                0 => Found::Nothing,
                1 => Found::One(tops.remove(0)),
                _ => Found::Unsure(tops),
            }
        };
        New {
            place,
            name: new_name(name, folder),
        }
    }

    /// Whether `word` is a chosen folder's name as it is.
    pub(crate) fn is_root(&self, word: &str) -> bool {
        self.entries
            .iter()
            .filter(|e| e.parent.is_none())
            .any(|e| e.words.join(" ") == word || e.alias.as_deref() == Some(word))
    }

    /// Whether `word` is a chosen folder's name with a case ending.
    pub(crate) fn names_root(&self, word: &str) -> bool {
        self.entries.iter().filter(|e| e.parent.is_none()).any(|e| {
            let name = e.words.join(" ");
            let ends = |name: &str| word != name && close(word, name);
            ends(&name) || e.alias.as_deref().is_some_and(ends)
        })
    }

    /// Whether `said` ends in the name of `hit`, not only in letters of it.
    fn sure(&self, said: &str, hit: &Hit) -> bool {
        let said: Vec<String> = words(said).into_iter().filter(|w| !filler(w)).collect();
        self.entries
            .iter()
            .find(|e| self.roots[e.root] == hit.root && e.rel == hit.rel)
            .is_some_and(|e| {
                let from = said.len().saturating_sub(e.words.len());
                all(&said[from..], &e.words, close)
                    || matches!((&e.alias, said.last()), (Some(a), Some(s)) if close(s, a))
            })
    }

    pub(crate) fn hit(&self, entry: &Entry) -> Hit {
        Hit {
            root: self.roots[entry.root].clone(),
            rel: entry.rel.clone(),
        }
    }

    /// The folders `entry` lies in, the nearest first.
    fn above<'a>(&'a self, entry: &'a Entry) -> impl Iterator<Item = &'a Entry> {
        std::iter::successors(entry.parent.map(|p| &self.entries[p]), |e| {
            e.parent.map(|p| &self.entries[p])
        })
    }

    /// The entries that fit best and how well they do, 0 for none.
    fn search(&self, above: &[String], name: &[String], want: Want) -> (u8, Found) {
        let mut fuzzy = Fuzzy::new(name);
        let names = |e: &Entry, word: &str| {
            e.words.iter().any(|w| close(word, w))
                || e.alias.as_deref().is_some_and(|a| close(word, a))
        };
        let mut hits: Vec<(u8, u32, &Entry)> = self
            .entries
            .iter()
            .filter(|e| match want {
                Want::Any => true,
                Want::File => !e.folder,
                Want::Text => !e.folder && text::readable(e.rel.as_ref()),
                Want::Folder => e.folder,
            })
            .filter(|e| {
                above
                    .iter()
                    .all(|word| self.above(e).any(|folder| names(folder, word)))
            })
            .filter_map(|e| rank(e, name, &mut fuzzy).map(|(tier, score)| (tier, score, e)))
            .collect();
        // The best fit first, then the one nearest to its chosen folder.
        hits.sort_by_key(|(tier, score, e)| {
            (
                std::cmp::Reverse((*tier, *score)),
                e.rel.matches('\\').count(),
                e.rel.len(),
            )
        });
        let Some(&(tier, score, _)) = hits.first() else {
            return (0, Found::Nothing);
        };
        hits.retain(|(t, s, _)| *t == tier && s * 100 >= score * CLOSE);
        // "nyx içindeki src" is the one right in nyx, not one deeper down.
        if let Some(last) = above.last() {
            let mut direct = hits.iter().filter(|(.., e)| {
                self.above(e)
                    .next()
                    .is_some_and(|folder| names(folder, last))
            });
            if let (Some((.., only)), None) = (direct.next(), direct.next()) {
                return (tier, Found::One(self.hit(only)));
            }
        }
        let found = match hits.as_slice() {
            [(.., only)] => Found::One(self.hit(only)),
            many => Found::Unsure(
                many.iter()
                    .take(MAX_CHOICES)
                    .map(|(.., e)| self.hit(e))
                    .collect(),
            ),
        };
        (tier, found)
    }
}

/// How well `entry` fits `name`: its tier, and the score among dropped-letters matches.
fn rank(entry: &Entry, name: &[String], fuzzy: &mut Option<Fuzzy>) -> Option<(u8, u32)> {
    let equal = |a: &str, b: &str| a == b;
    let stem = &entry.words[..entry.stem.min(entry.words.len())];
    let full = !entry.folder && stem.len() < entry.words.len();
    if full && all(name, &entry.words, equal) {
        return Some((FULL, 0));
    }
    let alias = |fits: fn(&str, &str) -> bool| match (&entry.alias, name) {
        (Some(alias), [word]) => fits(word, alias),
        _ => false,
    };
    if all(name, stem, equal) || alias(|a, b| a == b) {
        return Some((STEM, 0));
    }
    if full && all(name, &entry.words, close) {
        return Some((FULL_LOOSE, 0));
    }
    if all(name, stem, close) || alias(close) {
        return Some((STEM_LOOSE, 0));
    }
    let score = fuzzy.as_mut()?.score(&entry.words.join(" "))?;
    Some((FUZZY, score))
}

/// The new entry's name out of the words that say it: "yeni", "adında" and the like are not
/// part of it. Empty when only those were said.
fn new_name(said: &[&str], folder: bool) -> String {
    let mut said = said;
    let is = |word: &str, list: &[&str]| list.contains(&nyx_intent::fold(word).as_str());
    while let [first, rest @ ..] = said
        && is(first, &["yeni", "bir", "bos", "adi", "ismi"])
    {
        said = rest;
    }
    while let [rest @ .., last] = said
        && is(
            last,
            &["adinda", "adli", "isimli", "isminde", "diye", "bir", "yeni"],
        )
    {
        said = rest;
    }
    if said.is_empty() {
        return String::new();
    }
    // "notlar nokta md"
    let text = said.join(" ").replace(" nokta ", ".");
    if folder {
        text
    } else {
        target::file_name(&text.split(' ').collect::<Vec<_>>())
    }
}

/// Which of `hits` the answer to the question names: by its place in the list, by a word only
/// it has in its path, or by a plain yes when there is one.
pub fn pick(answer: &str, hits: &[Hit]) -> Option<usize> {
    let said = words(answer);
    let has = |list: &[&str]| said.iter().any(|w| list.contains(&w.as_str()));
    if has(&["hayir", "hicbiri", "degil"]) {
        return None;
    }
    if hits.len() == 1 && has(&["evet", "olur", "tamam", "aynen", "dogru"]) {
        return Some(0);
    }
    let places: [&[&str]; MAX_CHOICES] = [
        &[
            "birinci",
            "birincisi",
            "birinciyi",
            "ilk",
            "ilki",
            "ilkini",
            "1",
        ],
        &["ikinci", "ikincisi", "ikinciyi", "2"],
        &["ucuncu", "ucuncusu", "ucuncuyu", "3"],
    ];
    let mut placed = (0..hits.len().min(MAX_CHOICES)).filter(|n| has(places[*n]));
    if let (Some(only), None) = (placed.next(), placed.next()) {
        return Some(only);
    }
    let fits: Vec<usize> = hits
        .iter()
        .map(|hit| {
            let mut path = words(&hit.label().replace('\\', " "));
            let alias = hit
                .rel
                .is_empty()
                .then(|| crate::index::alias(&hit.label()))
                .flatten();
            path.extend(alias.map(str::to_owned));
            said.iter()
                .filter(|s| path.iter().any(|p| close(s, p)))
                .count()
        })
        .collect();
    let best = *fits.iter().max()?;
    let mut top = (0..hits.len()).filter(|n| fits[*n] == best);
    match (top.next(), top.next()) {
        (Some(only), None) if best > 0 => Some(only),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Temp;

    fn found(finder: &Finder, said: &str, want: Want) -> Vec<String> {
        match finder.find(said, want) {
            Found::Nothing => vec!["-".into()],
            Found::One(hit) => vec![hit.rel],
            Found::Unsure(hits) => {
                let mut rels = vec!["?".to_owned()];
                rels.extend(hits.into_iter().map(|h| h.rel));
                rels
            }
        }
    }

    #[test]
    fn spoken_references_find_their_entry() {
        let temp = Temp::new("resolve");
        let root = temp.root(
            "Desktop",
            &[
                "nyx/src/dashboard.css",
                "nyx/src/dashboard.css.map",
                "nyx/src/dashboard.tsx",
                "nyx/deep/more/src/",
                "nyx/web/index.html",
                "Bütçe Raporu.xlsx",
                "günlük.txt",
                "notlar.txt",
                "not.md",
            ],
        );
        let finder = Finder::new(&[root]);
        let any = |said: &str| found(&finder, said, Want::Any);
        let css = [r"nyx\src\dashboard.css"];
        assert_eq!(any("src içindeki dashboard css"), css);
        assert_eq!(any("src klasöründeki dashboard.css dosyasını"), css);
        assert_eq!(any("nyx'in içindeki dashboard nokta css"), css);
        assert_eq!(any("src/dashboard.css"), css);
        assert_eq!(any("masaüstündeki dashboard css"), css);
        assert_eq!(
            any("dashbord css"),
            ["?", css[0], r"nyx\src\dashboard.css.map"]
        );
        assert_eq!(any("bütçe raporunu"), ["Bütçe Raporu.xlsx"]);
        assert_eq!(any("günlüğü"), ["günlük.txt"]);
        assert_eq!(
            any("notlar"),
            ["notlar.txt"],
            "as said beats a dropped ending"
        );
        assert_eq!(any("masaüstünü"), [""]);
        assert_eq!(
            found(&finder, "nyx içindeki web", Want::Folder),
            [r"nyx\web"]
        );
        assert_eq!(found(&finder, "nyx src", Want::Folder), [r"nyx\src"]);
        // A place that is not there is not ignored.
        assert_eq!(any("belgeler içindeki notlar"), ["-"]);
        for none in ["", "içindeki", "yokböylebirşey", "...", "nokta"] {
            assert_eq!(any(none), ["-"], "{none:?}");
        }
        assert_eq!(found(&finder, "dashboard css", Want::Folder), ["-"]);
    }

    #[test]
    fn a_word_file_is_found_by_that_word_unless_a_name_has_it() {
        let temp = Temp::new("word");
        let root = temp.root(
            "kök",
            &[
                "rapor.txt",
                "rapor.docx",
                "eski.doc",
                "iki.doc",
                "iki.docx",
                "bütçe.txt",
                "word dersi.txt",
                "eski word.txt",
            ],
        );
        let finder = Finder::new(std::slice::from_ref(&root));
        let hit = |rel: &str| Hit {
            root: root.clone(),
            rel: rel.into(),
        };
        for (said, found) in [
            ("rapor word dosyasını", Found::One(hit("rapor.docx"))),
            (
                "iki word dosyasını",
                Found::Unsure(vec![hit("iki.docx"), hit("iki.doc")]),
            ),
            ("bütçe word dosyasını", Found::Nothing),
            ("word dersi dosyasını", Found::One(hit("word dersi.txt"))),
            ("eski word dosyasını", Found::One(hit("eski word.txt"))),
        ] {
            assert_eq!(finder.find_text(said, true), found, "{said}");
        }
    }

    #[test]
    fn a_word_file_really_called_so_wins_over_a_loose_one() {
        for (n, files) in [
            ["rapor.doc", "rapor taslak.docx"],
            ["rapor.docx", "rapor taslak.doc"],
            ["rapor.docx", "rapor world.txt"],
        ]
        .iter()
        .enumerate()
        {
            let temp = Temp::new(&format!("word-loose-{n}"));
            let root = temp.root("kök", files);
            let finder = Finder::new(std::slice::from_ref(&root));
            let hit = |rel: &str| Hit {
                root: root.clone(),
                rel: rel.into(),
            };
            let find = |said| finder.find_text(said, true);
            assert_eq!(
                find("rapor word dosyasını"),
                Found::One(hit(files[0])),
                "{files:?}"
            );
        }
        // Only loose ones are asked about, also one alone.
        let temp = Temp::new("word-only-loose");
        let root = temp.root("kök", &["rapor taslak.docx"]);
        let finder = Finder::new(&[root]);
        let found = finder.find_text("rapor word dosyasını", true);
        assert!(matches!(found, Found::Unsure(hits) if hits.len() == 1));
    }

    #[test]
    fn a_document_is_found_however_speech_recognition_ends_its_kind() {
        let temp = Temp::new("spoken-kind");
        let root = temp.root("kök", &["rapor.txt", "rapor.pdf", "rapor.docx"]);
        let finder = Finder::new(std::slice::from_ref(&root));
        for (said, rel) in [
            ("rapor pdfini", "rapor.pdf"),
            ("rapor pdf ini", "rapor.pdf"),
            ("rapor pdfi", "rapor.pdf"),
            ("rapor pdf i", "rapor.pdf"),
            ("rapor pdfinde", "rapor.pdf"),
            ("rapor docxini", "rapor.docx"),
            ("rapor word belgesini", "rapor.docx"),
            ("rapor word belgesinde", "rapor.docx"),
        ] {
            let mended = crate::spoken_kind(said).unwrap();
            let hit = Hit {
                root: root.clone(),
                rel: rel.into(),
            };
            assert_eq!(finder.find_text(&mended, true), Found::One(hit), "{said}");
        }
    }

    #[test]
    fn an_entry_called_like_the_words_for_one_is_found() {
        let temp = Temp::new("fillers");
        let root = temp.root("Desktop", &["Dosyalar/", "İçindekiler.txt", "rapor.txt"]);
        let finder = Finder::new(&[root]);
        assert_eq!(
            found(&finder, "dosyalar klasörünü", Want::Folder),
            ["Dosyalar"]
        );
        assert_eq!(
            found(&finder, "içindekiler dosyasını", Want::File),
            ["İçindekiler.txt"]
        );
        for none in ["dosyayı", "klasör dosyasını", "bu klasördeki dosyayı"] {
            assert_eq!(found(&finder, none, Want::Any), ["-"], "{none}");
        }
    }

    #[test]
    fn equal_fits_are_asked_about() {
        let temp = Temp::new("ambiguous");
        let root = temp.root(
            "kök",
            &[
                "a/mod.rs",
                "b/mod.rs",
                "c/mod.rs",
                "d/mod.rs",
                "src/dashboard.css",
                "src/dashboard.tsx",
                "nyx/src/",
                "nyx/x/src/",
            ],
        );
        let finder = Finder::new(&[root]);
        assert_eq!(found(&finder, "mod rs", Want::Any).len(), 1 + MAX_CHOICES);
        assert_eq!(
            found(&finder, "dashboard", Want::Any),
            ["?", r"src\dashboard.css", r"src\dashboard.tsx"]
        );
        assert_eq!(
            found(&finder, "b içindeki mod rs", Want::Any),
            [r"b\mod.rs"]
        );
        assert_eq!(found(&finder, "src klasörünü", Want::Folder)[0], "?");
        assert_eq!(
            found(&finder, "nyx içindeki src", Want::Folder),
            [r"nyx\src"],
            "the one right inside"
        );
    }

    #[test]
    fn a_new_entry_gets_a_place_and_a_name() {
        let temp = Temp::new("place");
        let desk = temp.root("Desktop", &["nyx/src/"]);
        let docs = temp.root("Documents", &[]);
        let both = Finder::new(&[desk.clone(), docs.clone()]);
        let at = |root: &std::path::Path, rel: &str| {
            Found::One(Hit {
                root: root.to_owned(),
                rel: rel.into(),
            })
        };
        let new = |said: &str, folder| {
            let New { place, name } = both.place(said, folder);
            (place, name)
        };
        assert_eq!(
            new("masaüstünde raporlar", true),
            (at(&desk, ""), "raporlar".into())
        );
        assert_eq!(
            new("belgelere yeni plan md", false),
            (at(&docs, ""), "plan.md".into())
        );
        assert_eq!(
            new("src içinde yeni bileşenler adında", true),
            (at(&desk, r"nyx\src"), "bileşenler".into())
        );
        assert_eq!(new("src içine notlar nokta md", false).1, "notlar.md");
        assert_eq!(
            new("masaüstünde yeni", true),
            (at(&desk, ""), String::new())
        );
        assert_eq!(new("yokki içinde a", true).0, Found::Nothing);
        // No place, or one that is only like it, is a question.
        assert!(
            matches!(new("bodrumda parti", true), (Found::Unsure(h), n) if h.len() == 2 && n == "bodrumda parti")
        );
        let near = temp.root("kök", &["projelerim/"]);
        let one = Finder::new(std::slice::from_ref(&near));
        assert!(
            matches!(one.place("prjlerim içinde a", true).place, Found::Unsure(h) if h.len() == 1)
        );
        assert_eq!(one.place("a", true).place, at(&near, ""));
        assert_eq!(Finder::new(&[]).place("a", true).place, Found::Nothing);
    }

    #[test]
    fn an_answer_picks_one_candidate_or_none() {
        let hit = |rel: &str| Hit {
            root: r"C:\Users\x\Desktop".into(),
            rel: rel.into(),
        };
        let two = [hit(r"web\dashboard.css"), hit(r"src\dashboard.tsx")];
        assert_eq!(pick("ikincisi", &two), Some(1));
        assert_eq!(pick("İlkini aç", &two), Some(0));
        assert_eq!(pick("css olan", &two), Some(0));
        assert_eq!(pick("src'deki", &two), Some(1));
        for unclear in [
            "dashboard",
            "üçüncü",
            "evet",
            "birinci ya da ikinci",
            "hayır",
            "",
        ] {
            assert_eq!(pick(unclear, &two), None, "{unclear}");
        }
        assert_eq!(pick("evet", &two[..1]), Some(0));
        assert_eq!(pick("hayır", &two[..1]), None);
        assert_eq!(pick("masaüstü", &[hit(""), hit("web")]), Some(0));
        assert_eq!(pick("evet", &[]), None);
    }
}
