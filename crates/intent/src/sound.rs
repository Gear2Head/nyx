//! Puts right the names speech to text writes by ear: "bülü tutaç" is "Bluetooth aç". A stretch of
//! up to three words is compared, sound by sound, with the names Nyx knows; the caller keeps a
//! repair only when a rule then takes the whole sentence.

use crate::text;

/// Foreign names as the rules write them, all apps and radios, and how they sound to a Turkish speller.
pub(crate) const NAMES: &[(&str, &[&str])] = &[
    ("bluetooth", &["blutut", "bluetooth"]),
    ("wifi", &["vifi"]),
    ("spotify", &["spotifay", "spotify"]),
    ("youtube", &["yutub", "yutüp", "youtube"]),
    (
        "epic games",
        &["epik geyms", "epic games", "epik geym", "epic game"],
    ),
    ("epic", &["epik", "epic"]),
    ("steam", &["stim", "steam"]),
    ("discord", &["diskord"]),
    ("chrome", &["krom", "chrome"]),
    ("whatsapp", &["vatsap", "votsap", "whatsapp"]),
    ("telegram", &["telegram"]),
    ("lychnos", &["lihnos", "lüknos", "liknos"]),
    ("firefox", &["fayrfoks", "firefox"]),
    ("visual studio code", &["vijual studyo kod"]),
];
/// Words of the light, looked for only as they stand here.
const LIGHT: &[&str] = &["parlaklığı", "parlaklığını"];
const LIGHTS: &str = "ışıkları";
/// A lone word after an app's name that is "aç" misheard ("Epic Games Match").
const OPENS: &[&str] = &[
    "arch", "art", "at", "ac", "aş", "act", "chart", "match", "watch", "touch", "ach", "hatch",
];
/// Endings a name may carry; the second group asks for the place ("spotify'da").
const CASE: &[&str] = &["", "ı", "i", "u", "a", "e", "yi", "yu", "ya", "ye"];
const PLACE: &[&str] = &["da", "de", "ta", "te", "dan", "den", "tan", "ten"];
const WINDOW: usize = 3;
/// Shorter names are too easily something else.
const MIN_SOUNDS: usize = 4;
/// How far a repair may be from what was heard, a sound: surely meant, and worth a question.
const SURE: f32 = 0.15;
const MAYBE: f32 = 0.2;
/// A name of few sounds forgives one slip of the voice ("fifi") and no more.
const SHORT: f32 = 0.1;
/// Beside a colour and "yap" only the light is missing, but only a question may say so.
const PAINTED: f32 = 0.3;
const MAX_REPAIRS: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub struct Repair {
    pub text: String,
    /// Close enough to run; otherwise it is only worth a question.
    pub sure: bool,
}

/// The word as sounds: what Turkish and English spell differently comes out alike.
pub(crate) fn sounds(word: &str) -> Vec<char> {
    let mut s = text::tr_lower(word);
    for (from, to) in [
        ("tch", "ç"),
        ("ch", "ç"),
        ("sh", "ş"),
        ("ph", "f"),
        ("ck", "k"),
        ("x", "ks"),
        ("w", "v"),
        ("q", "k"),
        ("ğ", ""),
    ] {
        s = s.replace(from, to);
    }
    let mut out: Vec<char> = Vec::with_capacity(s.len());
    for c in s.chars().filter(|c| c.is_alphanumeric()) {
        if out.last() != Some(&c) {
            out.push(c);
        }
    }
    out
}

fn vowel(c: char) -> bool {
    "aeıioöuüâîû".contains(c)
}

/// What hearing `b` for `a` costs.
fn swap(a: char, b: char) -> f32 {
    const NEAR: &[&str] = &["ıi", "uü", "oö", "uo", "üö", "ae", "ıa", "ie", "ıu"];
    const ALIKE: &[&str] = &[
        "pb", "td", "kg", "kh", "gh", "fv", "sz", "sş", "zj", "çc", "cj", "çş", "mn", "lr",
    ];
    let paired = |pairs: &[&str]| pairs.iter().any(|p| p.contains(a) && p.contains(b));
    match (vowel(a), vowel(b)) {
        _ if a == b => 0.0,
        _ if soft(a) && soft(b) => 0.5,
        (true, true) if paired(NEAR) => 0.25,
        (true, true) => 0.5,
        (false, false) if paired(ALIKE) => 0.35,
        (false, false) => 1.0,
        _ => 1.5,
    }
}

/// Often heard where none was said, and for one another.
fn soft(c: char) -> bool {
    "hyv".contains(c)
}

fn extra(c: char) -> f32 {
    if vowel(c) || soft(c) { 0.5 } else { 1.0 }
}

/// How far `name` is from every beginning of `heard`: `costs[n]` for its first `n` sounds. With
/// `anywhere` it is from the nearest stretch that ends there.
fn costs(name: &[char], heard: &[char], anywhere: bool) -> Vec<f32> {
    let mut row = vec![0.0; heard.len() + 1];
    if !anywhere {
        for (j, c) in heard.iter().enumerate() {
            row[j + 1] = row[j] + extra(*c);
        }
    }
    for a in name {
        let mut diagonal = row[0];
        row[0] += extra(*a);
        for (j, b) in heard.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + swap(*a, *b))
                .min(above + extra(*a))
                .min(row[j] + extra(*b));
            diagonal = above;
        }
    }
    row
}

/// How a heard word may have lost sounds against the one that was said.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cut {
    No,
    /// Its beginning: the listen began too late.
    Start,
    /// Its end: the listen ended too soon.
    End,
}

/// Whether `heard` may be `said`, each a word's sounds, with a slip or two or the part that `cut`
/// allows missing.
pub(crate) fn same_word(heard: &[char], said: &[char], cut: Cut) -> bool {
    /// The most a sound of `heard` may be off: for a whole word, and for a part, which fits more.
    const WHOLE: f32 = 0.15;
    const PART: f32 = 0.1;
    let near = |cost: f32, far: f32| cost <= far * heard.len() as f32;
    let whole = costs(heard, said, false);
    if whole.last().is_some_and(|cost| near(*cost, WHOLE)) {
        return true;
    }
    match cut {
        Cut::No => false,
        Cut::End => whole.iter().any(|cost| near(*cost, PART)),
        Cut::Start => {
            let back = |word: &[char]| word.iter().rev().copied().collect::<Vec<_>>();
            let costs = costs(&back(heard), &back(said), false);
            costs.iter().any(|cost| near(*cost, PART))
        }
    }
}

/// A heard sentence made ready to be compared with many: what each sound costs against it is
/// worked out once, as [`swap`] is too slow for every pair of every sentence.
pub(crate) struct Heard {
    sounds: Vec<char>,
    extras: Vec<f32>,
    /// A list and no map: there are about thirty sounds, and hashing each one cost more than this.
    swaps: Vec<(char, f32, Vec<f32>)>,
    row: Vec<f32>,
}

impl Heard {
    pub(crate) fn new(sounds: Vec<char>) -> Self {
        Self {
            extras: sounds.iter().map(|c| extra(*c)).collect(),
            sounds,
            swaps: Vec::new(),
            row: Vec::new(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.sounds.len()
    }

    /// Whether some stretch of the sentence is within `far` a sound of `name`. Where the sentence
    /// begins, the name may have lost its first sound as well ("ece" for "gece").
    pub(crate) fn holds(&self, name: &[char], far: f32) -> bool {
        let near = |cost: &f32| *cost <= far * name.len() as f32;
        costs(name, &self.sounds, true).iter().any(near)
            || name
                .get(1..)
                .is_some_and(|rest| costs(rest, &self.sounds, false).iter().any(near))
    }

    /// How far the sentence is from `said` as a whole, when its beginning or end may be missing:
    /// either costs `cut` once, however much of it was lost.
    pub(crate) fn lost_ends(&mut self, said: &[char], cut: f32) -> f32 {
        let row = &mut self.row;
        row.clear();
        row.push(0.0);
        for cost in &self.extras {
            row.push(row[row.len() - 1] + cost);
        }
        let mut best = row[self.sounds.len()] + cut;
        for (i, &a) in said.iter().enumerate() {
            let at = self.swaps.iter().position(|s| s.0 == a).unwrap_or_else(|| {
                let costs = self.sounds.iter().map(|b| swap(a, *b)).collect();
                self.swaps.push((a, extra(a), costs));
                self.swaps.len() - 1
            });
            let (_, lost, swaps) = &self.swaps[at];
            let mut diagonal = row[0];
            row[0] = (row[0] + *lost).min(cut);
            // No index and no `f32::min`: their checks doubled the time of this loop.
            let less = |a: f32, b: f32| if a < b { a } else { b };
            let mut left = row[0];
            for ((cell, swapped), added) in row[1..].iter_mut().zip(swaps).zip(&self.extras) {
                let above = *cell;
                left = less(less(diagonal + swapped, above + *lost), left + added);
                *cell = left;
                diagonal = above;
            }
            let tail = if i + 1 == said.len() { 0.0 } else { cut };
            best = best.min(row[self.sounds.len()] + tail);
        }
        best
    }
}

/// A name or what was heard for one, as sounds, to tell how far they are apart.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Voiced(Vec<Vec<char>>);

impl Voiced {
    /// What speech to text wrote.
    pub fn heard(text: &str) -> Self {
        Self(vec![sounds(text)])
    }

    /// A name, which a Turkish speller may write as it stands or as English says it ("rokit lig").
    pub fn name(text: &str) -> Self {
        let written = sounds(text);
        let folded = text::fold(text);
        let spoken: String = folded.split(' ').map(spoken).collect();
        let spoken = sounds(&spoken);
        if spoken == written {
            Self(vec![written])
        } else {
            Self(vec![written, spoken])
        }
    }

    /// The sounds of it as it is written.
    pub fn len(&self) -> usize {
        self.0.first().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How far `heard` is from this name, a sound of the name; `None` when it is much too short or
    /// long for it, which costs no comparison.
    pub fn far(&self, heard: &Self) -> Option<f32> {
        let heard = heard.0.first()?;
        self.0
            .iter()
            .filter(|name| !name.is_empty() && name.len().abs_diff(heard.len()) * 3 <= name.len())
            .filter_map(|name| Some(costs(name, heard, false).last()? / name.len() as f32))
            .min_by(f32::total_cmp)
    }
}

/// A folded English word as a Turkish speller writes it by ear, by its commonest spellings:
/// "league" is "lig" and "strike" "strayk". Another word only gets a form nobody says.
fn spoken(word: &str) -> String {
    let mut s = word.to_owned();
    for (end, by) in [("gue", "g"), ("que", "k")] {
        if let Some(stem) = s.strip_suffix(end) {
            s = format!("{stem}{by}");
        }
    }
    s = s.replace("igh", "ay");
    // "game", "strike", "code": the last "e" is silent and tells how the vowel before it sounds.
    if let [
        start @ ..,
        vowel @ (b'a' | b'i' | b'o' | b'u'),
        consonant,
        b'e',
    ] = s.as_bytes()
        && !start.is_empty()
        && consonant.is_ascii_alphabetic()
        && !b"aeiouwy".contains(consonant)
    {
        let long = match vowel {
            b'a' => "ey",
            b'i' => "ay",
            b'o' => "o",
            _ => "u",
        };
        s = format!(
            "{}{long}{}",
            &s[..s.len() - 3],
            &s[s.len() - 2..s.len() - 1]
        );
    }
    for (from, to) in [
        ("ee", "i"),
        ("ea", "i"),
        ("oo", "u"),
        ("ou", "au"),
        ("ai", "ey"),
        ("qu", "kv"),
        ("th", "t"),
        ("wh", "v"),
        ("ce", "se"),
        ("ci", "si"),
        ("cy", "say"),
        ("ch", "ç"),
        ("c", "k"),
        // Last, as a Turkish "c" is the sound of an English "j".
        ("j", "c"),
    ] {
        s = s.replace(from, to);
    }
    s
}

/// What is left of a stretch after the name: a case ending and a run-on "aç"; `None` for more.
fn ending(rest: &[char]) -> Option<(&'static str, bool)> {
    let rest: String = rest.iter().collect();
    let (rest, opens) = match rest.strip_suffix("aç") {
        Some(rest) => (rest, true),
        None => (rest.as_str(), false),
    };
    if CASE.contains(&rest) {
        Some(("", opens))
    } else if PLACE.contains(&rest) && !opens {
        Some(("'da", false))
    } else {
        None
    }
}

/// Whether a name's glued ending `tail` still says what was meant: the verb whole at its end, and
/// before it nothing, a case ending or a sound of the voice. "daç" may be "da" and a lost word, and
/// "'da aç" lacks what to open there.
fn clear(tail: &str) -> bool {
    let (rest, opens) = match (tail.strip_suffix("aç"), tail.strip_suffix("çal")) {
        (Some(rest), _) => (rest, true),
        (_, Some(rest)) => (rest, false),
        _ => return false,
    };
    rest.chars().all(|c| vowel(c) || soft(c))
        || (text::is_cased(&format!("x'{rest}"))
            && !(opens && PLACE.iter().any(|place| rest.ends_with(place))))
}

/// `input` with one misheard name put right, likeliest first. `names` are the user's scenes;
/// `known` tells the words a rule may already mean, which are left alone.
pub fn repairs(input: &str, names: &[String], known: impl Fn(&str) -> bool) -> Vec<Repair> {
    let words: Vec<String> = text::said(input).into_iter().map(|w| w.0).collect();
    let n = words.len();
    if n == 0 || n > crate::MAX_TOKENS {
        return Vec::new();
    }
    let forms: Vec<(&str, Vec<char>)> = NAMES
        .iter()
        .flat_map(|(name, spoken)| spoken.iter().map(|s| (*name, sounds(s))))
        .chain(names.iter().map(|n| (n.as_str(), sounds(n))))
        .filter(|(_, form)| form.len() >= MIN_SOUNDS)
        .collect();
    let mut found: Vec<(f32, Repair)> = Vec::new();
    let (last, before) = (&words[n - 1], words[..n - 1].join(" "));
    let glued = last
        .split_once('\'')
        .filter(|_| !text::is_cased(last))
        .filter(|(_, tail)| !clear(tail));
    let unclear = glued.is_some();
    let mut keep = |distance: f32, limit: (f32, f32), parts: [&str; 3]| {
        let text = parts.join(" ").trim().to_owned();
        if distance <= limit.1 && text != words.join(" ") {
            let sure = distance <= limit.0 && !unclear;
            found.push((distance, Repair { text, sure }));
        }
    };
    // "Cem Adrianaç" has its verb run on, and "şal" at the end is "çal"; a rule must take the rest.
    if last == "şal" {
        keep(SURE, (SURE, SURE), [&before, "çal", ""]);
    } else if n > 1 {
        for verb in ["aç", "çal"] {
            if let Some(name) = last.strip_suffix(verb).filter(|w| w.chars().count() > 2) {
                keep(SURE, (SURE, SURE), [&before, name, verb]);
            }
        }
    }
    let whole: Vec<Vec<char>> = words.iter().map(|w| sounds(w)).collect();
    for from in 0..n {
        for to in from + 1..=n.min(from + WINDOW) {
            let opened = matches!(&words[to..], [last] if OPENS.contains(&last.as_str()));
            if !opened && words[from..to].iter().all(|w| known(w)) {
                continue;
            }
            let heard = whole[from..to].concat();
            let (before, after) = (words[..from].join(" "), &words[to..]);
            for (name, form) in &forms {
                let limit = if form.len() < 6 {
                    (SHORT, SHORT)
                } else {
                    (SURE, MAYBE)
                };
                for (used, cost) in costs(form, &heard, false).into_iter().enumerate() {
                    let Some((case, opens)) = ending(&heard[used..]) else {
                        continue;
                    };
                    let after = match after {
                        [] if opens => "aç".to_owned(),
                        _ if opens => continue,
                        _ if opened => "aç".to_owned(),
                        after => after.join(" "),
                    };
                    let name = format!("{name}{case}");
                    keep(cost / form.len() as f32, limit, [&before, &name, &after]);
                }
            }
        }
        // One word of the light, and nothing before it that would make it someone else's.
        if from == 0 && !known(&words[0]) {
            let after = &words[1..];
            let painted = matches!(after, [.., verb] if after.len() <= 3 && verb == "yap")
                && crate::color(&after[..after.len() - 1].join(" ")).is_some();
            // "ışıkları" sounds like many plurals ("kaşıkları aç"), so it is never sure.
            let lights = painted.then_some((LIGHTS, (0.0, PAINTED)));
            let nouns = LIGHT.iter().map(|name| (*name, (SURE, MAYBE)));
            for (name, limit) in nouns.chain(lights) {
                let form = sounds(name);
                let cost = costs(&form, &whole[0], false)[whole[0].len()] / form.len() as f32;
                keep(cost, limit, ["", name, &after.join(" ")]);
            }
        }
    }
    // "Spotify'açi": the verb is whole and only a vowel trails it, which reads in no other way.
    if let Some((name, tail)) = glued
        && let Some(trail) = tail.strip_prefix("aç")
        && trail.chars().count() == 1
        && trail.chars().all(vowel)
    {
        let text = format!("{before} {name} aç").trim().to_owned();
        found.push((0.0, Repair { text, sure: true }));
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<Repair> = Vec::new();
    for (_, repair) in found {
        if out.len() < MAX_REPAIRS && !out.iter().any(|r| r.text == repair.text) {
            out.push(repair);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_near_what_a_turkish_speller_hears() {
        let far = |heard: &str, name: &str| {
            let far = Voiced::name(name).far(&Voiced::heard(heard));
            far.unwrap_or(f32::INFINITY)
        };
        for (heard, name) in [
            ("rocket league", "Rocket League"),
            ("rokit lig", "Rocket League"),
            ("roket league", "Rocket League"),
            ("blendır", "Blender"),
            ("fortnayt", "Fortnite"),
            ("kauntır strayk", "Counter-Strike"),
            ("dip rok galaktik", "Deep Rock Galactic"),
            ("eldın ring", "ELDEN RING"),
            ("saybır pank", "Cyberpunk"),
        ] {
            assert!(far(heard, name) <= 0.15, "{heard}: {}", far(heard, name));
        }
        for (heard, name) in [
            ("kitap", "Blender"),
            ("perde", "Blender"),
            ("bilgisayar", "Cyberpunk"),
            ("roket", "Rocket League"),
            ("rocket league side swipe", "Rocket League"),
            ("", "Blender"),
            ("blender", ""),
        ] {
            assert!(far(heard, name) > 0.25, "{heard}: {}", far(heard, name));
        }
    }
}
