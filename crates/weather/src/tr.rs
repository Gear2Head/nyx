//! The Turkish side: what a sentence asks about the weather, and the line that answers it.

use nyx_intent::{fold, normalize};

use crate::{Day, Forecast, Place};

/// Said instead of a forecast when [`When::Other`] is asked.
pub const TOO_FAR: &str = "Şimdilik yalnızca bugünün ve yarının havasını söyleyebilirim.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Also when no day is named.
    Today,
    Tomorrow,
    /// A day outside the forecast: [`TOO_FAR`] is the answer, with no need to fetch.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub day: When,
    /// The city as said, without its suffix; `None` means the user's own place.
    pub city: Option<String>,
}

const MAX_SENTENCE: usize = 200;
const MAX_CITY_WORDS: usize = 4;

// Folded words; one list each, parted by spaces.

/// The weather itself.
const TOPICS: &str = "hava havalar havasi firtina yagmur yagmurlu yagis yagisli";
/// A form of "yağmak"; with these alone the rest of the sentence says what falls.
const FALLS: &str = "yagacak yagiyor yagar";
const UMBRELLA: &str = "semsiye semsiyeye semsiyemi";
const OUTSIDE: &str = "disari disarisi disarida disarda";
/// About the weather only together with a day, a city or "dışarısı".
const FEELS: &str = "derece soguk sicak serin kar";
const REPORTS: &str = "durumu durumunu tahmini tahminini raporu raporunu";
/// Makes a question or a request of it; "hava çok güzel" is only talk.
const QUESTIONS: &str = "nasil kac nedir kadar durumda mi mu misin miyim sicakligi";
const TODAY: &str = "bugun bugunku simdi aksam aksama gece sabah";
const TOMORROW: &str = "yarin yarinki";
const OTHER_DAYS: &str = "\
    yarindan obur ertesi dun dunku hafta haftaya haftanin haftalik haftasonu gunluk \
    pazartesi sali carsamba persembe cuma cumaya cumartesi pazar pazara ocak subat mart \
    nisan mayis haziran temmuz agustos eylul ekim kasim aralik";
const NUMBERS: &str = "iki uc dort bes alti yedi on";
const FILLERS: &str = "\
    hey nyx peki acaba lutfen bana bize bir bi soyle soyler goster bak bakar su an anda anki \
    bu ne var olacak olur gun gunu gunun sonu sonra ogle oglen ogleden saat icin cok guzel \
    kotu acik kapali gunesli bulutlu ruzgarli ruzgar karli sisli dolu lazim gerek gerekir \
    gerekli alayim alsam almali burada buralarda burda merhaba selam gunaydin iyi aksamlar \
    geceler gunler tamam";
/// Common places of a home or a day that are no city: "evde hava nasıl".
const NOT_CITIES: &str = "\
    ev evim evimiz oda odam salon mutfak banyo balkon bahce iceri ic dis araba arabam arac \
    firin klima buzdolabi bilgisayar ekran telefon okul is ofis oyun film sehir koy deniz \
    dag plaj yol sokak nere ora ara temiz islemci motor lastik icer yukari asagi yakin aslin \
    etraf taraf bolge ilce mahalle sahil yazlik genel gelecek youtube spotify netflix twitch \
    radyo televizyon tv kanal liste";
/// The provinces, then well-known towns whose names are no ordinary words ("bodrum" is also a
/// basement, so it is not here). Known in any case and with or without an apostrophe.
const PLACES: &str = "\
    Adana Adıyaman Afyonkarahisar Ağrı Aksaray Amasya Ankara Antalya Ardahan Artvin Aydın \
    Balıkesir Bartın Batman Bayburt Bilecik Bingöl Bitlis Bolu Burdur Bursa Çanakkale Çankırı \
    Çorum Denizli Diyarbakır Düzce Edirne Elazığ Erzincan Erzurum Eskişehir Gaziantep Giresun \
    Gümüşhane Hakkari Hatay Iğdır Isparta İstanbul İzmir Kahramanmaraş Karabük Karaman Kars \
    Kastamonu Kayseri Kırıkkale Kırklareli Kırşehir Kilis Kocaeli Konya Kütahya Malatya Manisa \
    Mardin Mersin Muğla Muş Nevşehir Niğde Ordu Osmaniye Rize Sakarya Samsun Siirt Sinop Sivas \
    Şanlıurfa Şırnak Tekirdağ Tokat Trabzon Tunceli Uşak Van Yalova Yozgat Zonguldak \
    Adapazarı Alanya Antakya Ayvalık Beşiktaş Çorlu Datça Didim Fethiye Gebze İskenderun İzmit \
    Kadıköy Kuşadası Manavgat Marmaris Tarsus Üsküdar";
/// What people call some of them, folded, and the name to ask for.
const SHORT_NAMES: [(&str, &str); 4] = [
    ("afyon", "Afyonkarahisar"),
    ("antep", "Gaziantep"),
    ("maras", "Kahramanmaraş"),
    ("urfa", "Şanlıurfa"),
];
/// First words of foreign cities that are no Turkish words: "New York'ta" may begin a sentence.
const FIRST_WORDS: &str = "new san los las sao santa saint rio buenos kuala tel abu hong cape";
/// Case suffixes after an apostrophe that can mark the place asked about, folded.
const CASES: &str = "\
    da de ta te nda nde daki deki taki teki ndaki ndeki a e ya ye na ne in un nin nun";
/// Those with which the user names a city without asking about it, "Ankara'dan" or "Ankara'yı".
const OTHER_CASES: &str = "dan den tan ten ndan nden i u yi yu ni nu";

const APOSTROPHES: [char; 3] = ['\'', '’', '‘'];

enum Word<'a> {
    /// Folded, from the lists above.
    Known(String),
    /// One of [`PLACES`].
    Place(String),
    Name(Name<'a>),
}

/// A word this does not know: part of a city's name, or an ordinary one.
struct Name<'a> {
    /// Without its suffix after an apostrophe.
    text: &'a str,
    /// A case suffix after an apostrophe ends the name here.
    marked: bool,
    /// The word without the locative suffix it seems to end in: "bodrumda", but also "Kanada".
    base: Option<String>,
    /// Written with a capital that the start of a sentence does not explain.
    capital: bool,
}

/// What `sentence` asks about the weather. `None` when it is no weather question, or holds a
/// word this does not know: a wrong guess would take the sentence from whoever understands it.
/// Give it the sentence as heard: the apostrophe and the capital of a city's name matter.
///
/// The city leaves the computer, so no ordinary word may pass for one. [`PLACES`] always count;
/// any other word only when it is written as a name, by an apostrophe before its suffix or a
/// capital inside the sentence. "güncel hava durumu" is why that form alone proves nothing. An
/// ordinary place ("bende", "günün sonunda") is passed over and means the user's own city.
/// shortcut: a town outside the list, heard without capital and apostrophe, is passed over too;
/// add it to [`PLACES`] once it is missed.
/// shortcut: one day and one city a question, and no clock: "sabah" asked at night still means
/// today; split the question, or pass the hour in, once people miss it.
pub fn ask(sentence: &str) -> Option<Ask> {
    if sentence.len() > MAX_SENTENCE {
        return None;
    }
    let words = words(sentence);
    let has = |list: &str| {
        words
            .iter()
            .any(|w| matches!(w, Word::Known(w) if listed(list, w)))
    };
    let weather =
        has(TOPICS) || has(FALLS) || has(UMBRELLA) || has(OUTSIDE) && (has(FEELS) || has("nasil"));
    let city = city(&words, weather)?;
    let topic =
        weather || has(FEELS) && (city.is_some() || has(TODAY) || has(TOMORROW) || has(OTHER_DAYS));
    if !topic || !(has(QUESTIONS) || has(REPORTS) || sentence.trim_end().ends_with('?')) {
        return None;
    }
    // "3 gün sonra"
    let counted = words.windows(2).any(|pair| {
        matches!(pair, [Word::Known(n), Word::Known(gun)]
            if gun == "gun" && (number(n) || listed(NUMBERS, n)))
    });
    let day = if counted || has(OTHER_DAYS) {
        When::Other
    } else if has(TOMORROW) {
        When::Tomorrow
    } else {
        When::Today
    };
    Some(Ask { day, city })
}

/// Whether `sentence` names `city`: the whole name, alone or with a case suffix. One that is
/// not in [`PLACES`] must be written as a name there, as in [`ask`].
pub fn names(sentence: &str, city: &str) -> bool {
    let said: Vec<(String, bool)> = split(sentence)
        .map(|w| {
            let capital = !begins(sentence, w) && w.starts_with(char::is_uppercase);
            let written = capital || w.contains(APOSTROPHES);
            (fold(&w.replace(APOSTROPHES, "")), written)
        })
        .collect();
    let folded = fold(city);
    let parts: Vec<&str> = folded.split_whitespace().collect();
    let Some((last, before)) = parts.split_last() else {
        return false;
    };
    let listed_place = PLACES.split(' ').any(|name| name == city);
    let ends = |(word, written): &(String, bool)| {
        (listed_place || *written)
            && word
                .strip_prefix(last)
                .is_some_and(|s| s.is_empty() || listed(CASES, s) || listed(OTHER_CASES, s))
    };
    said.windows(parts.len())
        .any(|w| w.iter().zip(before).all(|(w, part)| w.0 == *part) && ends(&w[before.len()]))
        || said.iter().any(|w| place(&w.0).as_deref() == Some(city))
}

/// Whether `word`, a part of `sentence`, is the first of a sentence.
fn begins(sentence: &str, word: &str) -> bool {
    let before = &sentence[..word.as_ptr() as usize - sentence.as_ptr() as usize];
    let text = before.trim_end_matches(|c: char| !c.is_alphanumeric());
    text.is_empty() || before[text.len()..].contains(['.', '?', '!', '…', ':', '\n'])
}

fn number(word: &str) -> bool {
    word.bytes().all(|b| b.is_ascii_digit())
}

fn known(folded: &str) -> bool {
    number(folded)
        || [
            TOPICS, FALLS, UMBRELLA, OUTSIDE, FEELS, REPORTS, QUESTIONS, TODAY, TOMORROW,
            OTHER_DAYS, NUMBERS, FILLERS,
        ]
        .iter()
        .any(|list| listed(list, folded))
}

fn listed(list: &str, word: &str) -> bool {
    list.split(' ').any(|w| w == word)
}

/// The place a folded word names, alone or with a case suffix, however it goes with the name:
/// speech gets those wrong.
fn place(folded: &str) -> Option<String> {
    let is = |name: &str| {
        folded
            .strip_prefix(name)
            .is_some_and(|s| s.is_empty() || listed(CASES, s))
    };
    PLACES
        .split(' ')
        .find(|name| is(&fold(name)))
        .or_else(|| {
            SHORT_NAMES
                .iter()
                .find(|(s, _)| is(s))
                .map(|(_, name)| *name)
        })
        .map(str::to_owned)
}

fn split(sentence: &str) -> impl Iterator<Item = &str> {
    sentence
        .split(|c: char| {
            !(c.is_alphanumeric()
                || ('\u{300}'..='\u{36f}').contains(&c)
                || c == '-'
                || APOSTROPHES.contains(&c))
        })
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
}

fn words(sentence: &str) -> Vec<Word<'_>> {
    let mut words: Vec<Word> = Vec::new();
    // "Bende Hava Nasıl": where every word has a capital, it marks no name.
    let mut titled = false;
    let mut called = false;
    for raw in split(sentence) {
        // "Ankara da": speech sets the suffix apart.
        if listed("da de ta te nda nde", raw) {
            match words.last_mut() {
                Some(Word::Place(_)) => continue,
                Some(Word::Name(name)) if !name.marked && name.base.is_none() => {
                    name.base = Some(normalize(name.text));
                    continue;
                }
                _ => {}
            }
        }
        let capital = !called && !begins(sentence, raw) && raw.starts_with(char::is_uppercase);
        let word = word(raw, capital);
        // What follows her name begins the sentence.
        called = matches!(&word, Word::Known(w) if listed("hey nyx", w));
        titled |= capital && !called && matches!(word, Word::Known(_));
        words.push(word);
    }
    if titled {
        for word in &mut words {
            if let Word::Name(name) = word {
                name.capital = false;
            }
        }
    }
    words
}

fn word(raw: &str, capital: bool) -> Word<'_> {
    if let Some((text, suffix)) = raw.rsplit_once(APOSTROPHES) {
        let folded = fold(text);
        if known(&folded) {
            return Word::Known(folded);
        }
        let marked = listed(CASES, &fold(suffix));
        return match place(&folded) {
            Some(place) if marked => Word::Place(place),
            // "Bursa'dan" asks about no place; without a capital it is none here.
            _ => Word::Name(Name {
                text: if marked { text } else { raw },
                marked,
                base: None,
                capital: capital && marked,
            }),
        };
    }
    let low = normalize(raw);
    let folded = fold(raw);
    // Folded, "kâr" is snow and "su" is "şu"; money and water are not the weather.
    if known(&folded) && !["kâr", "su"].contains(&low.as_str()) {
        return Word::Known(folded);
    }
    if let Some(place) = place(&folded) {
        return Word::Place(place);
    }
    // Speech and quick typing leave the apostrophe out. Only the suffix the word really takes
    // is cut.
    let base = ["nda", "nde", "da", "de", "ta", "te"].iter().find_map(|s| {
        let base = low.strip_suffix(s)?;
        (base.chars().count() >= 2 && suffix(base) == *s).then(|| base.to_owned())
    });
    match base {
        Some(base) if known(&fold(&base)) => Word::Known(fold(&base)),
        base => Word::Name(Name {
            text: raw,
            marked: false,
            base,
            capital,
        }),
    }
}

/// "ısparta" is found only as "Isparta": the first letter goes up the Turkish way.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some('i') => format!("İ{}", chars.as_str()),
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The one city of the sentence; the outer `None` when a word is neither a city nor, in a
/// sentence that is about the `weather` for sure, an ordinary place to pass over.
fn city(words: &[Word], weather: bool) -> Option<Option<String>> {
    let mut city = None;
    let mut rest = words;
    while let [word, after @ ..] = rest {
        rest = after;
        let found = match word {
            Word::Known(_) => continue,
            Word::Place(place) => place.clone(),
            Word::Name(name) => {
                let ordinary = !name.marked && !name.capital && name.base.is_some();
                if ordinary && weather && !name.common() {
                    continue;
                }
                let (found, after) = written(name, after)?;
                rest = after;
                found
            }
        };
        // Two cities are two questions.
        if city.replace(found).is_some() {
            return None;
        }
    }
    Some(city)
}

/// The city written as a name from `first` on, and the words after it.
fn written<'w, 'a>(
    first: &'w Name<'a>,
    mut after: &'w [Word<'a>],
) -> Option<(String, &'w [Word<'a>])> {
    let mut name = first;
    let mut parts: Vec<String> = Vec::new();
    loop {
        if name.common() || parts.len() >= MAX_CITY_WORDS {
            return None;
        }
        // "Bodrum hava durumu" and "Bodrum için" go without a suffix, so "Kanada" stays whole.
        let led = match after {
            [Word::Known(w), ..] if w == "icin" => true,
            [Word::Known(w), Word::Known(next), ..] => w == "hava" && listed(REPORTS, next),
            _ => false,
        };
        if name.marked || led && name.capital {
            parts.push(capitalized(name.text));
            break;
        }
        // "Gökçeada" has no suffix, and what is left of "Moda" is no name.
        let vowel = |c: char| "aeıioöuü".contains(c);
        let cut = name
            .base
            .as_deref()
            .filter(|base| base.chars().count() >= 3 && !base.chars().rev().take(2).all(vowel));
        if let Some(base) = cut.filter(|_| name.capital) {
            parts.push(capitalized(base));
            break;
        }
        if !name.capital && !listed(FIRST_WORDS, &fold(name.text)) {
            return None;
        }
        parts.push(capitalized(name.text));
        let [Word::Name(next), rest @ ..] = after else {
            return None;
        };
        (name, after) = (next, rest);
    }
    Some((parts.join(" "), after))
}

impl Name<'_> {
    fn common(&self) -> bool {
        [Some(self.text), self.base.as_deref()]
            .into_iter()
            .flatten()
            .map(fold)
            .any(|w| w.starts_with("hava") || listed(NOT_CITIES, &w))
    }
}

/// "Ankara'da", "Muş'ta", "Kocaeli'nde".
pub fn locative(name: &str) -> String {
    format!("{name}'{}", suffix(&normalize(name)))
}

/// The locative suffix of a lowercase name: vowel harmony, a hard "t" after a voiceless
/// consonant, and an "n" after a compound whose last word already has a possessive ending.
/// shortcut: names are read as spelled, so a foreign one said otherwise (Los Angeles) may get
/// the wrong vowel; add exceptions if one is asked often.
fn suffix(low: &str) -> &'static str {
    const COMPOUNDS: &[&str] = &[
        "kocaeli",
        "kırklareli",
        "tunceli",
        "rumeli",
        "oğlu",
        "adası",
        "başı",
        "pazarı",
        "burnu",
        "önü",
        "kapısı",
        "dağı",
    ];
    let back = low
        .chars()
        .rev()
        .find_map(|c| match c {
            'a' | 'ı' | 'o' | 'u' | 'â' | 'á' | 'à' | 'ã' | 'å' | 'ó' | 'ô' | 'õ' | 'ú' | 'û' => {
                Some(true)
            }
            'e' | 'i' | 'ö' | 'ü' | 'é' | 'è' | 'ê' | 'í' | 'î' | 'ä' | 'ø' => Some(false),
            _ => None,
        })
        .unwrap_or(true);
    let hard = low.ends_with(['f', 's', 't', 'k', 'ç', 'ş', 'h', 'p', 'x']);
    let buffer = COMPOUNDS.iter().any(|c| low.ends_with(c));
    match (buffer, hard, back) {
        (true, _, true) => "nda",
        (true, _, false) => "nde",
        (_, true, true) => "ta",
        (_, true, false) => "te",
        (_, false, true) => "da",
        (_, false, false) => "de",
    }
}

/// Below this chance, in percent, nothing is expected.
const UNLIKELY: u8 = 20;
const LIKELY: u8 = 50;
/// A "feels like" this many degrees off is worth a word.
const FELT: i32 = 3;
/// Wind worth a word, in km/h.
const STRONG: i32 = 40;

/// The spoken answer for `day` at `place`.
pub fn say(place: &Place, day: When, forecast: &Forecast) -> String {
    let at = locative(&place.name);
    let now = forecast.now;
    let (d, code, head) = match day {
        When::Other => return TOO_FAR.into(),
        When::Today => {
            let mut head = if forecast.stale {
                format!("{at} {}", degrees(now.temp))
            } else {
                format!("{at} şu an {}", degrees(now.temp))
            };
            if (now.feels - now.temp).abs() >= FELT {
                head += &format!(", hissedilen {}", signed(now.feels));
            }
            if let Some(sky) = sky(now.code) {
                head += &format!(", {sky}");
            }
            (&forecast.today, now.code, format!("{head}. Bugün en çok"))
        }
        When::Tomorrow => {
            let tomorrow = &forecast.tomorrow;
            let head = match sky(tomorrow.code) {
                Some(sky) => format!("{at} yarın hava {sky}. En çok"),
                None => format!("{at} yarın en çok"),
            };
            (tomorrow, tomorrow.code, head)
        }
    };
    let mut line = format!("{head} {}, en az {}", signed(d.max), signed(d.min));
    if let Some(rain) = expected(d, falls(code).is_some()) {
        line += &format!("; {rain}");
    }
    line.push('.');
    if d.wind >= STRONG {
        line += &format!(" Rüzgar saatte {} kilometreyi bulabilir.", d.wind);
    }
    let chance = d.rain.map_or(0, |r| r.chance);
    let wet = day == When::Today && falls(now.code) == Some("yağmur");
    let cold = day == When::Tomorrow || now.temp <= 3;
    if cold
        && ([code, d.code]
            .iter()
            .any(|c| matches!(c, 56 | 57 | 66 | 67))
            || d.min <= 0 && chance >= LIKELY)
    {
        line += " Yollar buzlu olabilir, dikkat et.";
    } else if wet || falls(d.code) == Some("yağmur") && chance >= LIKELY {
        line += " Şemsiyeni al.";
    }
    if forecast.stale {
        format!("Güncel veriye ulaşamadım. Son bilgiye göre {line}")
    } else {
        line
    }
}

/// `wet`: the line already says that it rains, so "none expected" would deny it.
fn expected(day: &Day, wet: bool) -> Option<String> {
    let rain = day.rain?;
    if rain.chance < UNLIKELY {
        return (!wet).then(|| "yağış beklenmiyor".into());
    }
    let what = falls(day.code).unwrap_or("yağış");
    Some(format!(
        "{} {what} olasılığı yüzde {}",
        rain.part, rain.chance
    ))
}

/// A minus sign is easily lost in speech.
fn signed(value: i32) -> String {
    if value < 0 {
        format!("eksi {}", -value)
    } else {
        value.to_string()
    }
}

fn degrees(value: i32) -> String {
    format!("{} derece", signed(value))
}

/// What falls from the sky with this WMO code.
fn falls(code: u8) -> Option<&'static str> {
    match code {
        51..=67 | 80..=82 | 95..=99 => Some("yağmur"),
        71..=77 | 85 | 86 => Some("kar"),
        _ => None,
    }
}

/// The WMO code in the words of a Turkish forecast; `None` for one that is not in the table.
fn sky(code: u8) -> Option<&'static str> {
    Some(match code {
        0 => "açık",
        1 => "az bulutlu",
        2 => "parçalı bulutlu",
        3 => "çok bulutlu",
        45 | 48 => "sisli",
        51 | 53 | 55 => "çisentili",
        56 | 57 | 66 | 67 => "dondurucu yağmurlu",
        61 => "hafif yağmurlu",
        63 => "yağmurlu",
        65 => "kuvvetli yağmurlu",
        71 | 77 => "hafif kar yağışlı",
        73 => "kar yağışlı",
        75 => "yoğun kar yağışlı",
        80 | 81 => "sağanak yağışlı",
        82 => "kuvvetli sağanak yağışlı",
        85 | 86 => "kar sağanaklı",
        95 | 97 => "gök gürültülü sağanak yağışlı",
        96 | 99 => "gök gürültülü ve dolu yağışlı",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Now, Rain};

    fn asked(sentence: &str) -> Option<(When, Option<String>)> {
        ask(sentence).map(|a| (a.day, a.city))
    }

    #[test]
    fn weather_questions_give_their_day_and_city() {
        use When::{Other, Today, Tomorrow};
        for (sentence, day, city) in [
            ("yarın hava nasıl", Tomorrow, ""),
            ("bugün yağmur yağacak mı", Today, ""),
            ("hava kaç derece", Today, ""),
            ("Bursa'da hava nasıl", Today, "Bursa"),
            ("Bursa’da hava nasıl?", Today, "Bursa"),
            (
                "Hey Nyx, yarın İzmir'de yağmur yağacak mı?",
                Tomorrow,
                "İzmir",
            ),
            ("bursada yarın hava nasıl olacak", Tomorrow, "Bursa"),
            ("ıspartada hava nasıl", Today, "Isparta"),
            ("istanbulda kar yağıyor mu", Today, "İstanbul"),
            ("mersinde hava sıcak mı", Today, "Mersin"),
            ("kocaelinde hava nasıl", Today, "Kocaeli"),
            ("Kocaeli'nde hava nasıl", Today, "Kocaeli"),
            ("New York'ta hava kaç derece", Today, "New York"),
            ("Bursa'nın havası nasıl", Today, "Bursa"),
            ("İstanbul'un hava durumunu söyle", Today, "İstanbul"),
            ("ankara hava durumu", Today, "Ankara"),
            ("Ankara için hava durumu nedir", Today, "Ankara"),
            ("Ankara'da kaç derece", Today, "Ankara"),
            ("hava durumu", Today, ""),
            ("Günaydın, hava nasıl?", Today, ""),
            ("şu an dışarısı kaç derece", Today, ""),
            ("dışarısı soğuk mu", Today, ""),
            ("bu akşam yağmur var mı", Today, ""),
            ("yarın sabah 8'de kar yağacak mı", Tomorrow, ""),
            ("şemsiye alayım mı", Today, ""),
            ("yarın sıcak mı", Tomorrow, ""),
            ("cumartesi hava nasıl", Other, ""),
            ("öbür gün Ankara'da hava nasıl", Other, "Ankara"),
            ("3 gün sonra hava nasıl olacak", Other, ""),
            ("üç gün sonra hava nasıl olacak", Other, ""),
            ("bu hafta sonu yağmur yağacak mı", Other, ""),
            ("dün hava kaç derece", Other, ""),
            ("15 Ocak'ta kar yağacak mı", Other, ""),
        ] {
            let city = (!city.is_empty()).then(|| city.to_string());
            assert_eq!(asked(sentence), Some((day, city)), "{sentence}");
        }
    }

    #[test]
    fn other_sentences_are_left_alone() {
        for sentence in [
            "",
            "?",
            "havalı bir şarkı çal",
            "hava atma",
            "hava atıyor mu",
            "hava çok güzel",
            "yağmur yağıyor",
            "yağmur sesi aç",
            "yağmur şarkısını çal",
            "havaalanı nerede",
            "havaalanında hava nasıl",
            "hava filtresi nasıl değiştirilir",
            "hava durumu penceresini kapat",
            "kaç derece",
            "fırın kaç derece",
            "fırında kaç derece",
            "işlemcide kaç derece",
            "ekran kartında bugün kaç derece",
            "klimayı 22 dereceye ayarla",
            "evde hava nasıl",
            "nerede yağmur yağıyor",
            "abi hava nasıl",
            "yazın hava nasıl",
            "genelde hava nasıl",
            "yakında hava nasıl olacak",
            "bugün nasıl",
            "bugün nasılsın",
            "dışarıda mı",
            "bugün kâr var mı",
            "bugün su sıcak mı",
            "ışığı aç",
            "saat kaç",
            "Ankara'da mı İzmir'de mi hava güzel",
            "Bursa'dan hava nasıl",
        ] {
            assert_eq!(asked(sentence), None, "{sentence}");
        }
        let long = format!("hava nasıl {}", "bugün ".repeat(100));
        assert_eq!(asked(&long), None);
    }

    #[test]
    fn every_province_is_known_however_it_is_said() {
        let provinces: Vec<&str> = PLACES.split(' ').take(81).collect();
        assert_eq!((provinces[0], provinces[80]), ("Adana", "Zonguldak"));
        for name in PLACES.split(' ') {
            let (low, cased) = (normalize(name), locative(name));
            let (_, suffix) = cased.rsplit_once('\'').unwrap();
            for sentence in [
                format!("{name} hava durumu"),
                format!("{low} hava durumu"),
                format!("{name} hava nasıl"),
                format!("{cased} hava nasıl"),
                format!("{low}'{suffix} hava nasıl"),
                format!("{low}{suffix} hava nasıl"),
                format!("{low} {suffix} hava nasıl"),
                format!("{} hava nasıl", fold(name)),
            ] {
                let city = Some(name.to_owned());
                assert_eq!(asked(&sentence), Some((When::Today, city)), "{sentence}");
            }
            assert_eq!(
                asked(&format!("yarın {low} hava nasıl")),
                Some((When::Tomorrow, Some(name.to_owned())))
            );
        }
    }

    #[test]
    fn an_ordinary_word_is_never_a_city() {
        for word in [
            "bende",
            "sende",
            "bizde",
            "sizde",
            "şurada",
            "oralarda",
            "yanımda",
            "annemde",
            "şu sırada",
            "yurtta",
            "arkada",
            "bodrumda",
            "günün sonunda",
            "sabah saatlerinde",
        ] {
            for sentence in [
                format!("{word} hava nasıl"),
                format!("{} hava nasıl", capitalized(word)),
                format!("Hey Nyx, {} hava nasıl", capitalized(word)),
                format!("{} Hava Nasıl", capitalized(word)),
                format!("{word} yağmur yağacak mı"),
                format!("{word} hava durumu"),
            ] {
                assert_eq!(asked(&sentence), Some((When::Today, None)), "{sentence}");
            }
            let city = Some("Ankara".to_owned());
            assert_eq!(
                asked(&format!("Ankara'da {word} hava nasıl")),
                Some((When::Today, city)),
                "{word}"
            );
        }
        for sentence in [
            "gelecekte hava nasıl",
            "güncel hava durumu",
            "Güncel hava durumu",
            "Merhaba. Güncel hava durumu",
            "abi hava durumu",
            "annemin Bursa'da hava nasıl",
            "Eski Bodrum'da hava nasıl",
            "çorbada bugün sıcak mı",
            "youtubeda yağmur var mı",
            "yarın Bursa'dan hava durumu",
        ] {
            assert_eq!(asked(sentence), None, "{sentence}");
        }
    }

    #[test]
    fn other_towns_count_when_written_as_names() {
        for (sentence, city) in [
            ("Alanya'da hava nasıl", "Alanya"),
            ("Bodrum'da hava nasıl", "Bodrum"),
            ("bodrum'da hava nasıl", "Bodrum"),
            ("bugün Bodrum'da kaç derece", "Bodrum"),
            ("bugün Bodrumda hava nasıl", "Bodrum"),
            ("bugün Bodrum hava durumu nasıl", "Bodrum"),
            ("bugün Kanada hava durumu nasıl", "Kanada"),
            ("bugün Gökçeada için hava nasıl", "Gökçeada"),
            ("bugün New York hava durumu", "New York"),
            ("urfada hava nasıl", "Şanlıurfa"),
        ] {
            let city = Some(city.to_owned());
            assert_eq!(asked(sentence), Some((When::Today, city)), "{sentence}");
        }
        assert_eq!(asked("bugün Moda hava nasıl"), None);
        assert_eq!(asked("bugün Gökçeada hava nasıl"), None);
    }

    #[test]
    fn a_city_is_named_only_whole() {
        for (sentence, city) in [
            ("Ankara'da yağmur yağarsa", "Ankara"),
            ("ankarada", "Ankara"),
            ("ankaradan çıkınca", "Ankara"),
            ("Bodrum'dan çıkınca", "Bodrum"),
            ("Ankara'dan çıkınca", "Ankara"),
            ("new york'ta hava nasılsa", "New York"),
            ("urfa'da hava", "Şanlıurfa"),
        ] {
            assert!(names(sentence, city), "{sentence}");
        }
        for (sentence, city) in [
            ("anlat bana", "An"),
            ("anlat bana", "Anla"),
            ("Ankara'da yağmur", "Ank"),
            ("annemde yağmur yağarsa", "Annem"),
            ("Annemde yağmur yağarsa", "Annem"),
            ("new york'ta hava", "York New"),
            ("new york'ta hava", "New Yo"),
            ("ankara", ""),
            ("ankara", "東京"),
        ] {
            assert!(!names(sentence, city), "{sentence}: {city}");
        }
    }

    #[test]
    fn no_known_command_is_taken_for_the_weather() {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../intent/data/phrases.tr.json")).unwrap();
        let spoken: serde_json::Value = serde_json::from_str(include_str!(
            "../../intent/testdata/test_utterances.tr.json"
        ))
        .unwrap();
        let phrases = table.as_array().unwrap().iter();
        let phrases = phrases.flat_map(|entry| entry["phrases"].as_array().unwrap());
        let spoken = spoken.as_array().unwrap().iter();
        let spoken = spoken
            .filter(|entry| entry["intent"].is_string())
            .map(|entry| &entry["text"]);
        let mut seen = 0;
        for phrase in phrases.chain(spoken) {
            let phrase = phrase.as_str().unwrap();
            assert_eq!(asked(phrase), None, "{phrase}");
            seen += 1;
        }
        assert!(seen > 100, "{seen}");
    }

    #[test]
    fn city_names_take_the_right_suffix() {
        for right in [
            "Ankara'da",
            "İzmir'de",
            "İstanbul'da",
            "Muş'ta",
            "Sinop'ta",
            "Zonguldak'ta",
            "Gaziantep'te",
            "Kars'ta",
            "Elazığ'da",
            "Iğdır'da",
            "Giresun'da",
            "Artvin'de",
            "Denizli'de",
            "Eskişehir'de",
            "Hatay'da",
            "Tokat'ta",
            "Kırşehir'de",
            "Bitlis'te",
            "Kocaeli'nde",
            "Kırklareli'nde",
            "Tunceli'nde",
            "Beyoğlu'nda",
            "Kuşadası'nda",
            "Zeytinburnu'nda",
            "Eminönü'nde",
            "Develi'de",
            "Ağrı'da",
            "New York'ta",
            "Londra'da",
            "Paris'te",
            "Köln'de",
            "Malmö'de",
            "São Paulo'da",
            "Bogotá'da",
            "東京'da",
        ] {
            let name = right.rsplit_once('\'').unwrap().0;
            assert_eq!(locative(name), right);
        }
    }

    fn place(name: &str) -> Place {
        Place {
            name: name.into(),
            region: String::new(),
            country: String::new(),
            lat: 0.0,
            lon: 0.0,
        }
    }

    fn forecast() -> Forecast {
        let day = Day {
            min: 1,
            max: 9,
            wind: 10,
            code: 61,
            rain: Some(Rain {
                chance: 60,
                part: "akşam",
            }),
        };
        Forecast {
            now: Now {
                temp: 6,
                feels: 5,
                wind: 8,
                code: 2,
            },
            today: day,
            tomorrow: day,
            stale: false,
        }
    }

    fn says(change: impl FnOnce(&mut Forecast), day: When) -> String {
        let mut forecast = forecast();
        change(&mut forecast);
        say(&place("Ankara"), day, &forecast)
    }

    #[test]
    fn today_says_now_the_range_and_the_rain() {
        assert_eq!(
            says(|_| (), When::Today),
            "Ankara'da şu an 6 derece, parçalı bulutlu. Bugün en çok 9, en az 1; akşam yağmur \
             olasılığı yüzde 60. Şemsiyeni al."
        );
        assert_eq!(
            says(
                |f| {
                    f.now = Now {
                        temp: -5,
                        feels: -11,
                        wind: 45,
                        code: 44,
                    };
                    f.today = Day {
                        min: -7,
                        max: -2,
                        wind: 45,
                        code: 3,
                        rain: None,
                    };
                },
                When::Today
            ),
            "Ankara'da şu an eksi 5 derece, hissedilen eksi 11. Bugün en çok eksi 2, en az eksi \
             7. Rüzgar saatte 45 kilometreyi bulabilir."
        );
    }

    #[test]
    fn tomorrow_says_its_sky_and_a_hint_only_when_it_matters() {
        let rain = |chance| {
            Some(Rain {
                chance,
                part: "sabah",
            })
        };
        assert_eq!(
            says(
                |f| f.tomorrow = Day {
                    min: 12,
                    max: 20,
                    wind: 5,
                    code: 0,
                    rain: rain(5)
                },
                When::Tomorrow
            ),
            "Ankara'da yarın hava açık. En çok 20, en az 12; yağış beklenmiyor."
        );
        assert_eq!(
            says(
                |f| f.tomorrow = Day {
                    min: -3,
                    max: 1,
                    wind: 5,
                    code: 73,
                    rain: rain(80)
                },
                When::Tomorrow
            ),
            "Ankara'da yarın hava kar yağışlı. En çok 1, en az eksi 3; sabah kar olasılığı \
             yüzde 80. Yollar buzlu olabilir, dikkat et."
        );
        assert_eq!(says(|_| (), When::Other), TOO_FAR);
    }

    #[test]
    fn rain_now_is_never_denied() {
        let line = says(
            |f| {
                f.now.code = 61;
                f.today.rain = Some(Rain {
                    chance: 3,
                    part: "gün boyu",
                });
            },
            When::Today,
        );
        assert_eq!(
            line,
            "Ankara'da şu an 6 derece, hafif yağmurlu. Bugün en çok 9, en az 1. Şemsiyeni al."
        );
    }

    #[test]
    fn a_night_frost_long_past_gives_no_ice_warning() {
        let line = says(|f| f.today.min = -2, When::Today);
        assert!(line.ends_with("Şemsiyeni al."), "{line}");
    }

    #[test]
    fn a_stale_answer_says_so_and_claims_no_now() {
        let line = says(|f| f.stale = true, When::Today);
        assert!(
            line.starts_with(
                "Güncel veriye ulaşamadım. Son bilgiye göre Ankara'da 6 derece, parçalı bulutlu."
            ),
            "{line}"
        );
    }
}
