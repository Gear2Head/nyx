//! Orders tied to a moment or an event Nyx cannot wait for: "yarın ışıkları kapat", "7'de müziği
//! aç", "Discord kapanınca ışığı kıs". The rules skip words they do not know, so such an order would
//! run at once; what this finds is refused with a reason instead. "10 dakika sonra" is not among
//! them, as [`crate::timer`] keeps it, and what [`crate::wait`] can see happen it takes before.

use nyx_intent::fold;

use crate::command::Action;

pub const LATER: &str = "Bunu o zamana kuramıyorum. «10 dakika sonra» gibi bir süre söyle.";
pub const UPON: &str = "Bir şey olunca yapmayı bilmiyorum, o yüzden şimdi de yapmadım.";

/// A longer sentence is no order.
const MAX_WORDS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tie {
    /// "yarın", "akşam", "7'de", "yemekten sonra".
    Moment,
    /// "kapanınca", "bittiğinde", "gelirse".
    Event,
}

impl Tie {
    pub fn refusal(self) -> &'static str {
        match self {
            Self::Moment => LATER,
            Self::Event => UPON,
        }
    }
}

/// What a sentence hangs on.
#[derive(Clone, Debug, PartialEq)]
pub struct Tied {
    pub tie: Tie,
    /// The words that say when, folded.
    marks: Vec<String>,
    /// The order without them, and for an event without what comes before it.
    pub rest: String,
    /// A clock or a stretch of time, which is no name of a song or a scene.
    clear: bool,
}

/// What `text` waits for, if anything.
pub fn tied(text: &str) -> Option<Tied> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() > MAX_WORDS {
        return None;
    }
    let folded: Vec<String> = words.iter().map(|w| fold(w)).collect();
    let last = (0..words.len()).rev();
    if let Some((at, many)) = last.filter_map(|at| Some((at, event(&folded, at)?))).next() {
        let to = at + many;
        let rest = if to < words.len() {
            &words[to..]
        } else {
            &words[..at]
        };
        return Some(Tied {
            tie: Tie::Event,
            marks: vec![folded[at].clone()],
            rest: rest.join(" "),
            clear: false,
        });
    }
    let mut gone = vec![false; words.len()];
    let mut clear = false;
    for at in 0..words.len() {
        if let Some((from, to, sure)) = moment(&words, &folded, at) {
            gone[from..to].fill(true);
            clear |= sure;
        }
    }
    if !gone.contains(&true) {
        return None;
    }
    let (marks, rest): (Vec<usize>, Vec<usize>) = (0..words.len()).partition(|&at| gone[at]);
    Some(Tied {
        tie: Tie::Moment,
        marks: marks.into_iter().map(|at| folded[at].clone()).collect(),
        rest: rest
            .into_iter()
            .map(|at| words[at])
            .collect::<Vec<_>>()
            .join(" "),
        clear,
    })
}

/// Why `action`, which a model made of `text`, must not run now; `None` when nothing speaks
/// against it. The models know no "later" either.
pub fn refuses(text: &str, action: &Action) -> Option<&'static str> {
    if !waits(action) {
        return None;
    }
    let tied = tied(text)?;
    (!tied.named_by(action, "")).then(|| tied.tie.refusal())
}

/// Whether `action` does something that would be wrong now and right later.
pub fn waits(action: &Action) -> bool {
    !matches!(
        action,
        Action::Stop
            | Action::Time
            | Action::Weather(_)
            | Action::Calc(_)
            | Action::CancelTimers
            | Action::Later(..)
    )
}

impl Tied {
    /// Whether the words that seemed to say when are part of a name the action holds ("Yarın Olmasın",
    /// a scene called "Akşam"); `also` is such a name the action has only the id of.
    pub fn named_by(&self, action: &Action, also: &str) -> bool {
        use crate::paths::Wish;
        let held = match action {
            Action::Search(_, title) | Action::Playlist(title) => title.as_str(),
            Action::Site(url) => url.as_str(),
            Action::Path(Wish::Open(said, _) | Wish::Create { said, .. }) => said.as_str(),
            _ => "",
        };
        let held = format!("{} {}", fold(held), fold(also));
        !self.clear && self.marks.iter().any(|mark| held.contains(mark.as_str()))
    }
}

/// How many words from `at` on say what has to happen first, if they do.
pub(crate) fn event(words: &[String], at: usize) -> Option<usize> {
    const NO: &[&str] = &[
        "boyunca",
        "dusunce",
        "yeterince",
        "ilkince",
        "olursa",
        "olmazsa",
    ];
    /// "kapanınca", "kapandığında", "kapattığımda", "kapanırsa", "kapandıysa".
    const ENDS: &[&str] = &[
        "inca",
        "ince",
        "unca",
        "unce",
        "diginda",
        "diginde",
        "dugunda",
        "dugunde",
        "tiginda",
        "tiginde",
        "tugunda",
        "tugunde",
        "digimda",
        "digimde",
        "dugumda",
        "dugumde",
        "tigimda",
        "tigimde",
        "tugumda",
        "tugumde",
        "digimizda",
        "digimizde",
        "dugumuzda",
        "dugumuzde",
        "tigimizda",
        "tigimizde",
        "tugumuzda",
        "tugumuzde",
        "irsa",
        "irse",
        "ursa",
        "urse",
        "arsa",
        "erse",
        "mazsa",
        "mezse",
        "yorsa",
        "diysa",
        "diyse",
        "duysa",
        "duyse",
        "tiysa",
        "tiyse",
    ];
    const AFTER: &[&str] = &[
        "diktan", "dikten", "duktan", "dukten", "tiktan", "tikten", "tuktan", "tukten",
    ];
    let word = words[at].as_str();
    let next = words.get(at + 1).map_or("", String::as_str);
    let ends = |ends: &[&str]| ends.iter().any(|end| word.ends_with(end));
    let noun = ["sandig", "yastig"].iter().any(|n| word.starts_with(n));
    if word.len() < 6 || noun || NO.contains(&word) {
        return None;
    }
    // "kapandığı zaman"
    let that = ends(&["digi", "dugu", "tigi", "tugu"])
        && ["zaman", "an", "anda", "gibi", "gun", "sirada"].contains(&next);
    if that {
        return Some(2);
    }
    // The "10 dakika sonra" of "bittikten 10 dakika sonra" is split off before.
    if ends(AFTER) {
        return Some(1 + usize::from(next == "sonra"));
    }
    // "kapanır kapanmaz"
    let at_once = ends(&["maz", "mez"])
        && at > 0
        && words[at - 1].ends_with('r')
        && words[at - 1].get(..3) == word.get(..3);
    (ends(ENDS) || at_once).then_some(1)
}

/// The words around `at` that say when: from, to (after the last) and whether they can only say
/// that.
fn moment(words: &[&str], folded: &[String], at: usize) -> Option<(usize, usize, bool)> {
    let word = folded[at].as_str();
    let before = |n: usize| at.checked_sub(n).map_or("", |i| folded[i].as_str());
    let after = folded.get(at + 1).map_or("", String::as_str);
    let from_every = |from: usize| from - usize::from(from > 0 && folded[from - 1] == "her");
    // Now, only until then: "akşama kadar müzik çal".
    if after == "kadar" || after == "dek" {
        return None;
    }
    if word == "birazdan" {
        return Some((at, at + 1, true));
    }
    if word == "sonra" {
        return later(folded, at).map(|from| (from, at + 1, true));
    }
    // "yatmadan önce"; "bundan önce" points back.
    if word == "once" && before(1).len() > 5 && from_that(before(1)) {
        return Some((at - 1, at + 1, true));
    }
    // "10 dakikaya", "yarım saate"
    if ["dakikaya", "saniyeye", "saate"].contains(&word) && counts(before(1)) {
        let mut from = at;
        while from > 0 && counts(&folded[from - 1]) {
            from -= 1;
        }
        return Some((from, at + 1, true));
    }
    if let Some(from) = clock(words, folded, at) {
        return Some((from_every(from), at + 1, true));
    }
    const DAYS: &[&str] = &[
        "pazartesi",
        "sali",
        "carsamba",
        "persembe",
        "cuma",
        "cumartesi",
        "pazar",
    ];
    if DAYS.contains(&word) {
        let to = at + 1 + usize::from(after == "gunu" || after == "gunleri");
        return Some((from_every(at), to, false));
    }
    if ["yarin", "haftaya", "ertesi"].contains(&word)
        || before(1) == "her" && ["gun", "saat", "hafta", "dakika"].contains(&word)
    {
        return Some((from_every(at), at + 1, false));
    }
    if !part_of_day(before(1), word, after) {
        return None;
    }
    let to = at + 1 + usize::from(after == "vakti" || after == "saatlerinde");
    Some((from_every(at), to, false))
}

/// "akşam", "sabahleyin", unless it only describes what comes next ("gece lambası", "akşam yemeği"),
/// greets or is over.
fn part_of_day(before: &str, word: &str, after: &str) -> bool {
    const PARTS: &[&str] = &[
        "sabah",
        "sabaha",
        "sabahleyin",
        "sabahlari",
        "ogle",
        "ogleyin",
        "oglen",
        "oglene",
        "ikindi",
        "ikindiyin",
        "aksam",
        "aksama",
        "aksamleyin",
        "aksamlari",
        "aksamustu",
        "gece",
        "geceleyin",
        "geceleri",
        "gunduz",
        "gunduzleri",
        "gunduzun",
    ];
    const DESCRIBED: &[&str] = &[
        "lamba", "led", "mod", "sahne", "tema", "yemeg", "yemek", "kahvalt", "kahve", "haber",
        "gazete", "program", "sarki", "liste", "ol", "gibi", "icin", "renk", "rengi",
    ];
    // "gece ışığını aç" is a night light, "akşam ışığı kapat" is the light tonight.
    let night_light = word == "gece" && after.starts_with("isigi");
    PARTS.contains(&word)
        && !["iyi", "hayirli", "tum", "butun", "dun", "gec"].contains(&before)
        && !DESCRIBED.iter().any(|noun| after.starts_with(noun))
        && !night_light
}

/// Where the clock time that ends at `at` begins: "7'de", "saat 22.30'da", "yedi buçukta", "yediye
/// çeyrek kala".
fn clock(words: &[&str], folded: &[String], at: usize) -> Option<usize> {
    const HOURS: &[&str] = &[
        "birde", "ikide", "ucte", "dortte", "beste", "altida", "yedide", "sekizde", "dokuzda",
        "onda",
    ];
    let before = |n: usize| at.checked_sub(n).map_or("", |i| folded[i].as_str());
    let word = folded[at].as_str();
    let from = |from: usize| from - usize::from(from > 0 && folded[from - 1] == "saat");
    if before(1) == "yuzde" || kept_level(folded, at) {
        return None;
    }
    let lower = words[at].to_lowercase();
    let digits = lower
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != ':')
        .unwrap_or(lower.len());
    let (time, ending) = lower.split_at(digits);
    let ending = ending.trim_matches(|c: char| !c.is_alphanumeric());
    let at_it = |ending: &str| ["de", "da", "te", "ta"].contains(&ending);
    if hour(time) && at_it(ending) {
        return Some(from(at));
    }
    // "7 de", as whisper may write it.
    if at_it(word) && hour(before(1)) && before(2) != "yuzde" {
        return Some(from(at - 1));
    }
    if word == "bucukta" && counts(before(1)) {
        let ten = usize::from(before(2) == "on");
        return Some(from(at - 1 - ten));
    }
    if HOURS.contains(&word) && (before(1) == "saat" || before(2) == "saat" && before(1) == "on") {
        return Some(from(at - usize::from(before(1) == "on")));
    }
    // "yediye çeyrek kala", "yediyi on geçe"
    if ["kala", "gece"].contains(&word) && (before(1) == "ceyrek" || counts(before(1))) && at >= 2 {
        return Some(from(at - 2));
    }
    None
}

/// "sesi 10'da bırak", "parlaklığı 20'de tut": a level, while "müziği 10'da bırak" is a time.
fn kept_level(folded: &[String], at: usize) -> bool {
    let kept = ["birak", "tut", "sabitle", "kalsin"];
    let levels = ["ses", "volum", "parlak", "isig", "isik"];
    let after = folded.get(at + 1);
    after.is_some_and(|word| kept.contains(&word.as_str()))
        && !folded[..at].iter().any(|word| word == "saat")
        && folded[..at]
            .iter()
            .any(|word| levels.iter().any(|level| word.starts_with(level)))
}

/// "7", "22.30", "07:05".
fn hour(time: &str) -> bool {
    let (hours, minutes) = time.split_once(['.', ':']).unwrap_or((time, "00"));
    let number =
        |part: &str, most: u8| part.len() <= 2 && part.parse::<u8>().is_ok_and(|n| n <= most);
    number(hours, 24) && minutes.len() == 2 && number(minutes, 59)
}

/// Where what "sonra" at `at` closes begins: "biraz sonra", "birkaç dakika sonra", "yemekten sonra".
/// Alone it only joins two orders, and "bundan sonra" is no moment.
fn later(folded: &[String], at: usize) -> Option<usize> {
    let before = at.checked_sub(1).map(|i| folded[i].as_str())?;
    if ["biraz", "az"].contains(&before) {
        return Some(at - 1);
    }
    let unit = ["saniye", "dakika", "saat", "gun", "hafta", "ay", "sn", "dk"].contains(&before);
    if unit && at >= 2 && counts(&folded[at - 2]) {
        let mut from = at - 1;
        while from > 0 && counts(&folded[from - 1]) {
            from -= 1;
        }
        return Some(from);
    }
    (before.len() > 5 && from_that(before) || before == "isten").then(|| at - 1)
}

/// "yemekten", but not "bundan" or "ondan".
fn from_that(word: &str) -> bool {
    ["dan", "den", "tan", "ten"]
        .iter()
        .any(|end| word.ends_with(end))
        && ![
            "bundan",
            "ondan",
            "sundan",
            "bunlardan",
            "onlardan",
            "neden",
            "zaten",
        ]
        .contains(&word)
}

/// A number or a word in its place before a unit of time.
fn counts(word: &str) -> bool {
    const WORDS: &[&str] = &[
        "bir", "iki", "uc", "dort", "bes", "alti", "yedi", "sekiz", "dokuz", "on", "yirmi", "otuz",
        "kirk", "elli", "yarim", "bucuk", "birkac", "kac", "bikac",
    ];
    WORDS.contains(&word)
        || !word.is_empty() && word.len() <= 3 && word.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Site;

    #[test]
    fn a_moment_is_found_and_taken_out() {
        for (text, rest) in [
            ("birazdan müziği durdur", "müziği durdur"),
            ("sabah 7'de müziği aç", "müziği aç"),
            ("gece 12'de müziği durdur", "müziği durdur"),
            ("saat 22.30'da ışıkları kapat", "ışıkları kapat"),
            ("Saat 7 de müziği aç.", "müziği aç."),
            ("10'da ışıkları kapat", "ışıkları kapat"),
            ("yedi buçukta ışığı yak", "ışığı yak"),
            ("saat on birde sesi kıs", "sesi kıs"),
            ("yediye çeyrek kala ışığı aç", "ışığı aç"),
            ("yarın ışıkları kapat", "ışıkları kapat"),
            ("biraz sonra ekranı karart", "ekranı karart"),
            ("birkaç dakika sonra oyun modunu aç", "oyun modunu aç"),
            ("akşam bluetooth'u aç", "bluetooth'u aç"),
            ("ışıkları akşam kapat", "ışıkları kapat"),
            ("haftaya wifi'yi aç", "wifi'yi aç"),
            ("her sabah ışıkları aç", "ışıkları aç"),
            ("müziği 10'da bırak", "müziği bırak"),
            ("sesi saat 10'da bırak", "sesi bırak"),
            ("akşam sesi 10'da tut", "sesi 10'da tut"),
            ("pazar günü müziği aç", "müziği aç"),
            ("yemekten sonra müziği aç", "müziği aç"),
            ("yatmadan önce ışığı kapat", "ışığı kapat"),
            ("10 dakikaya ışığı kapat", "ışığı kapat"),
        ] {
            let found = tied(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(
                (found.tie, found.rest.as_str()),
                (Tie::Moment, rest),
                "{text}"
            );
        }
    }

    #[test]
    fn an_event_is_found_and_what_follows_it_is_the_order() {
        for (text, rest) in [
            ("Discord kapanınca ışığı kıs", "ışığı kıs"),
            ("uyuyunca müziği durdur", "müziği durdur"),
            ("indirme bittiğinde ışığı yeşil yap", "ışığı yeşil yap"),
            ("oyun kapandığı zaman müziği aç", "müziği aç"),
            ("film bittikten sonra ışığı aç", "ışığı aç"),
            ("annem gelirse müziği kapat", "müziği kapat"),
            ("oyun kapanır kapanmaz ışığı aç", "ışığı aç"),
            ("ışığı kıs Discord kapanınca", "ışığı kıs Discord"),
            ("kapıyı kapattığımda ışığı aç", "ışığı aç"),
            ("eve döndüğümüzde müziği aç", "müziği aç"),
        ] {
            let found = tied(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(
                (found.tie, found.rest.as_str()),
                (Tie::Event, rest),
                "{text}"
            );
        }
    }

    #[test]
    fn what_only_looks_like_a_moment_or_an_event_is_none() {
        for text in [
            "ışıkları kapat",
            "gece modunu aç",
            "gece ışığını aç",
            "sabah sahnesini aç",
            "iyi geceler",
            "iyi akşamlar",
            "sesi 10'a getir",
            "sesi yüzde 10'da bırak",
            "sesi 10'da bırak",
            "parlaklığı 20'de tut",
            "ışığın parlaklığı 20 de kalsın",
            "müziği durdur sonra ışığı kapat",
            "bundan sonra sesi kıs",
            "ondan sonraki şarkıyı çal",
            "akşama kadar müzik çal",
            "uyuyuncaya kadar müzik çal",
            "Bursa hava durumu",
            "zahmet olmazsa ışığı aç",
            "mümkün olursa ışığı aç",
            "sesi biraz kıs",
            "bir önceki şarkı",
            "ay ışığında çal",
        ] {
            assert_eq!(tied(text), None, "{text}");
        }
    }

    #[test]
    fn no_command_the_table_knows_waits_for_anything() {
        #[derive(serde::Deserialize)]
        struct Row {
            text: String,
            intent: Option<String>,
        }
        #[derive(serde::Deserialize)]
        struct Entry {
            phrases: Vec<String>,
        }
        let rows = include_str!("../../intent/testdata/test_utterances.tr.json");
        let rows: Vec<Row> = serde_json::from_str(rows).unwrap();
        let table = include_str!("../../intent/data/phrases.tr.json");
        let table: Vec<Entry> = serde_json::from_str(table).unwrap();
        let said = rows.into_iter().filter(|r| r.intent.is_some());
        let held: Vec<(String, Tied)> = (said.map(|r| r.text))
            .chain(table.into_iter().flat_map(|e| e.phrases))
            .filter_map(|text| Some((text.clone(), tied(&text)?)))
            .collect();
        assert!(held.is_empty(), "{held:#?}");
    }

    #[test]
    fn a_title_that_holds_the_word_is_a_title_but_a_clock_never_is() {
        let song = |title: &str| Action::Search(Site::Spotify, title.into());
        assert_eq!(refuses("Yarın Olmasın çal", &song("Yarın Olmasın")), None);
        assert_eq!(refuses("Sen Gelince çal", &song("sen gelince")), None);
        assert_eq!(refuses("yarın Tarkan çal", &song("Tarkan")), Some(LATER));
        assert_eq!(
            refuses("7'de Tarkan çal", &song("7'de Tarkan")),
            Some(LATER)
        );
        assert_eq!(
            refuses("Discord kapanınca ışığı kapat", &Action::Power(false)),
            Some(UPON)
        );
        assert_eq!(refuses("akşam 7'de saat kaç", &Action::Time), None);
    }
}
