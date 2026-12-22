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
    etraf taraf bolge ilce mahalle sahil yazlik genel";
/// Case suffixes after an apostrophe that can mark the place asked about, folded.
const CASES: &str = "\
    da de ta te nda nde daki deki taki teki ndaki ndeki a e ya ye na ne in un nin nun";

const APOSTROPHES: [char; 3] = ['\'', '’', '‘'];

enum Word {
    /// Folded, from the lists above.
    Known(String),
    /// Part of a city name; `marked` when a suffix ends the name here.
    Name { text: String, marked: bool },
}

/// What `sentence` asks about the weather. `None` when it is no weather question, or holds a
/// word this does not know: a wrong guess would take the sentence from whoever understands it.
/// Give it the sentence as heard: capitals do not matter, the apostrophe of a city name does.
/// shortcut: one day and one city a question, and no clock: "sabah" asked at night still means
/// today; split the question, or pass the hour in, once people miss it.
pub fn ask(sentence: &str) -> Option<Ask> {
    if sentence.len() > MAX_SENTENCE {
        return None;
    }
    let words: Vec<Word> = sentence
        .split(|c: char| {
            !(c.is_alphanumeric()
                || ('\u{300}'..='\u{36f}').contains(&c)
                || c == '-'
                || APOSTROPHES.contains(&c))
        })
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(word)
        .collect();
    let has = |list: &str| {
        words
            .iter()
            .any(|w| matches!(w, Word::Known(w) if listed(list, w)))
    };
    let city = city(&words)?;

    let topic = has(TOPICS)
        || has(FALLS)
        || has(UMBRELLA)
        || has(OUTSIDE) && (has(FEELS) || has("nasil"))
        || has(FEELS)
            && (city.is_some() && sentence.contains(APOSTROPHES)
                || has(TODAY)
                || has(TOMORROW)
                || has(OTHER_DAYS));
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

fn word(raw: &str) -> Word {
    let name = |text: &str, marked| Word::Name {
        text: capitalized(text),
        marked,
    };
    if let Some((base, suffix)) = raw.rsplit_once(APOSTROPHES) {
        let folded = fold(base);
        return if known(&folded) {
            Word::Known(folded)
        } else if listed(CASES, &fold(suffix)) {
            name(base, true)
        } else {
            name(raw, false)
        };
    }
    let low = normalize(raw);
    let folded = fold(raw);
    // Folded, "kâr" is snow and "su" is "şu"; money and water are not the weather.
    if known(&folded) && !["kâr", "su"].contains(&low.as_str()) {
        return Word::Known(folded);
    }
    // Speech and quick typing leave the apostrophe out: "bursada", "kocaelinde". Only the
    // suffix the name really takes is cut, so "moda" stays whole.
    let base = ["nda", "nde", "da", "de", "ta", "te"].iter().find_map(|s| {
        let base = low.strip_suffix(s)?;
        (base.chars().count() >= 2 && suffix(base) == *s).then_some(base)
    });
    match base {
        Some(base) if known(&fold(base)) => Word::Known(fold(base)),
        Some(base) => name(base, true),
        None => name(raw, false),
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

/// The one city of the sentence; the outer `None` when the unknown words are no city.
fn city(words: &[Word]) -> Option<Option<String>> {
    let is_name = |w: &Word| matches!(w, Word::Name { .. });
    let Some(first) = words.iter().position(is_name) else {
        return Some(None);
    };
    let run: Vec<(&str, bool)> = words[first..]
        .iter()
        .map_while(|w| match w {
            Word::Name { text, marked } => Some((text.as_str(), *marked)),
            Word::Known(_) => None,
        })
        .collect();
    let rest = &words[first + run.len()..];
    // "Ankara hava durumu" and "Ankara için" go without a suffix. Before a bare "hava" any
    // word may stand, such as a greeting.
    let led = match rest {
        [Word::Known(w), ..] if w == "icin" => true,
        [Word::Known(w), Word::Known(next), ..] => w == "hava" && listed(REPORTS, next),
        _ => false,
    };
    let (last, before) = run.split_last()?;
    let text = run.iter().map(|w| w.0).collect::<Vec<_>>().join(" ");
    let common = |w: &&str| {
        let folded = fold(w);
        folded.starts_with("hava") || listed(NOT_CITIES, &folded)
    };
    (!rest.iter().any(is_name)
        && run.len() <= MAX_CITY_WORDS
        && (last.1 || led && !text.contains(APOSTROPHES))
        && !before.iter().any(|w| w.1)
        && !run.iter().any(|w| common(&w.0)))
    .then_some(Some(text))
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
