//! The Turkish side: what a sentence asks about the weather, and the line that answers it.

use nyx_calc::Named;
use nyx_intent::{fold, normalize};

use crate::{Day, Forecast, Place};

/// Said instead of a forecast when [`When::Other`] is asked.
pub const TOO_FAR: &str =
    "Bunu söyleyemem; bugünden en fazla 7 gün sonrasını, gün adıyla sorabilirsin.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Also when no day is named.
    Today,
    Tomorrow,
    /// So many days from today, 2 to [`MAX_AHEAD`].
    In(u8),
    /// The next day of this name, Monday as 0; today's name is today.
    Weekday(u8),
    /// "haftaya cuma": the day of this name in the week that begins on the next Monday.
    NextWeek(u8),
    /// A date or a holiday; [`say`] knows how far it is and may answer [`TOO_FAR`].
    On(Named),
    Weekend,
    /// The seven days from today.
    Week,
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
/// The furthest day answered, counted from today.
pub(crate) const MAX_AHEAD: usize = 7;
/// Monday first, as said, folded and "towards" it.
const WEEKDAYS: [(&str, &str, &str); 7] = [
    ("pazartesi", "pazartesi", "pazartesiye"),
    ("salı", "sali", "saliya"),
    ("çarşamba", "carsamba", "carsambaya"),
    ("perşembe", "persembe", "persembeye"),
    ("cuma", "cuma", "cumaya"),
    ("cumartesi", "cumartesi", "cumartesiye"),
    ("pazar", "pazar", "pazara"),
];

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
    yarindan obur ertesi dun dunku hafta haftaya haftanin haftalik haftasonu haftasonunda gunluk \
    pazartesi sali carsamba persembe cuma cumaya cumartesi pazar pazara ocak subat mart \
    nisan mayis haziran temmuz agustos eylul ekim kasim aralik pazartesiye saliya carsambaya \
    persembeye cumartesiye";
/// Past days, further weeks and dates.
const OUT_OF_REACH: &str = "\
    dun dunku ertesi haftaya gunluk ocak subat mart nisan mayis haziran temmuz agustos eylul \
    ekim kasim aralik";
/// Days and seasons said without which one, so none is guessed: "bayramda", "tatilde".
const VAGUE: &str = "\
    bayramda bayraminda bayramlarda tatilde tatilinde tatilimde tatilimizde ramazanda kandilde \
    somestrde somestirde baharda ilkbaharda sonbaharda";
/// The day before a holiday, which is none of the days known.
const EVES: &str = "arifede arefede arifesinde arefesinde";
/// From one on; "bir" alone counts nothing.
const NUMBERS: &str = "iki uc dort bes alti yedi sekiz dokuz on";
/// What may follow one of the [`TENS`].
const UNITS: &str = "bir iki uc dort bes alti yedi sekiz dokuz";
/// What another number may follow, as in "on iki".
const TENS: &str = "on yirmi otuz kirk elli altmis yetmis seksen doksan";
/// Before "10.12'de", with the names of near days, these make a clock of it.
const CLOCK: &str = "saat gun gunu sonra ogle oglen ogleden";
const FILLERS: &str = "\
    hey nyx peki acaba lutfen bana bize bir bi soyle soyler goster bak bakar su an anda anki \
    bu ne var olacak olur gun gunu gunun sonu sonunda sonra ogle oglen ogleden saat icin cok guzel \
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
/// The provinces, then well-known towns and districts whose names are no ordinary words, so "kaş"
/// and "çeşme" count only when written as names. "bodrum" is also a basement, but a question
/// about the weather means the town. Known in any case and with or without an apostrophe.
const PLACES: &str = "\
    Adana Adıyaman Afyonkarahisar Ağrı Aksaray Amasya Ankara Antalya Ardahan Artvin Aydın \
    Balıkesir Bartın Batman Bayburt Bilecik Bingöl Bitlis Bolu Burdur Bursa Çanakkale Çankırı \
    Çorum Denizli Diyarbakır Düzce Edirne Elazığ Erzincan Erzurum Eskişehir Gaziantep Giresun \
    Gümüşhane Hakkari Hatay Iğdır Isparta İstanbul İzmir Kahramanmaraş Karabük Karaman Kars \
    Kastamonu Kayseri Kırıkkale Kırklareli Kırşehir Kilis Kocaeli Konya Kütahya Malatya Manisa \
    Mardin Mersin Muğla Muş Nevşehir Niğde Ordu Osmaniye Rize Sakarya Samsun Siirt Sinop Sivas \
    Şanlıurfa Şırnak Tekirdağ Tokat Trabzon Tunceli Uşak Van Yalova Yozgat Zonguldak \
    Adapazarı Alanya Antakya Ayvalık Beşiktaş Çorlu Datça Didim Fethiye Gebze İskenderun İzmit \
    Kadıköy Kuşadası Manavgat Marmaris Tarsus Üsküdar Amasra Anamur Ataşehir Bakırköy Bandırma \
    Belek Beylikdüzü Beyoğlu Bodrum Bornova Bozcaada Büyükçekmece Dalaman Edremit Esenyurt \
    Finike Foça Göcek İnegöl Karşıyaka Köyceğiz Maltepe Mudanya Ölüdeniz Pamukkale Pendik \
    Safranbolu Sapanca Sarıyer Silifke Silivri Turgutreis Urla Ümraniye Ürgüp Yalıkavak";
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

/// "yirmi dokuz aralık iki bin yirmi altı"
const MAX_DATE_WORDS: usize = 7;

const APOSTROPHES: [char; 3] = ['\'', '’', '‘'];

enum Word<'a> {
    /// Folded, from the lists above.
    Known(String),
    /// One of [`PLACES`].
    Place(String),
    /// "29 Aralık'ta", "29.12'de", "yılbaşında": all the words of it. `None` when another day is
    /// reckoned from it, as in "yılbaşından sonra".
    Date(Option<Named>),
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
    let dated = words.iter().any(|w| matches!(w, Word::Date(_)))
        || [TODAY, TOMORROW, OTHER_DAYS, VAGUE, EVES]
            .into_iter()
            .any(has);
    let topic = weather || has(FEELS) && (city.is_some() || dated);
    if !topic || !(has(QUESTIONS) || has(REPORTS) || sentence.trim_end().ends_with('?')) {
        return None;
    }
    let day = day(&words);
    Some(Ask { day, city })
}

/// The day or days the sentence asks about.
fn day(words: &[Word]) -> When {
    let said: Vec<&str> = words
        .iter()
        .map(|w| match w {
            Word::Known(w) => w.as_str(),
            _ => "",
        })
        .collect();
    let has = |list: &str| said.iter().any(|w| !w.is_empty() && listed(list, w));
    let next = |i: usize| said.get(i + 1).copied().unwrap_or_default();
    let mut dates = (words.iter().enumerate()).filter_map(|(i, w)| match w {
        Word::Date(date) => Some((i, *date)),
        _ => None,
    });
    if let Some((i, date)) = dates.next() {
        // "bayramın 2. günü" is not its first.
        let counted = said.windows(2).any(|w| {
            let count = !w[0].is_empty() && (number(w[0]) || listed(NUMBERS, w[0]));
            count && ["gun", "gunu", "gunde"].contains(&w[1])
        });
        // Not the days up to it, the day before or after it, a later month's or a second one.
        let alone = next(i) != "kadar"
            && !counted
            && !has(EVES)
            && !has("ertesi")
            && !(i > 0 && said[i - 1] == "obur")
            && dates.all(|(_, other)| other == date);
        return date.filter(|_| alone).map_or(When::Other, When::On);
    }
    let weekday = |word: &str| {
        WEEKDAYS
            .iter()
            .position(|(_, name, to)| word == *name || word == *to)
    };
    if let Some(i) = said.iter().position(|w| *w == "haftaya")
        && let Some(day) = weekday(next(i))
        && next(i + 1) != "kadar"
        && said.iter().filter(|w| weekday(w).is_some()).count() == 1
    {
        return When::NextWeek(day as u8);
    }
    // "öbür cuma" is the one after the next, never within the forecast.
    let after_next = said.windows(2).any(|w| {
        w[0] == "obur" && (weekday(w[1]).is_some() || listed("haftasonu haftasonunda", w[1]))
    });
    let weeks_on = said.windows(2).any(|w| w == ["hafta", "sonra"]);
    if has(OUT_OF_REACH) || has("obur") && has("hafta") || after_next || weeks_on {
        return When::Other;
    }
    // "3 gün sonra"
    for (i, n) in said.iter().enumerate() {
        // "on iki" and all the others of two words are beyond the forecast.
        if next(i) == "gun" && i > 0 && listed(TENS, said[i - 1]) && listed(UNITS, n) {
            return When::Other;
        }
        let count = match NUMBERS.split(' ').position(|w| w == *n) {
            Some(at) => at + 2,
            None if *n == "bir" && next(i + 1) == "sonra" => 1,
            None if listed(TENS, n) => usize::MAX,
            None if number(n) && !n.is_empty() => n.parse().unwrap_or(usize::MAX),
            None => continue,
        };
        if next(i) != "gun" {
            continue;
        }
        return match count {
            1 if next(i + 1) == "sonra" => When::Tomorrow,
            2..=MAX_AHEAD if next(i + 1) == "sonra" => When::In(count as u8),
            _ => When::Other,
        };
    }
    if has(TOMORROW) {
        return When::Tomorrow;
    }
    if has("obur") || has("yarindan") && has("sonra") {
        return When::In(2);
    }
    let mut days = Vec::new();
    for (i, word) in said.iter().enumerate() {
        if let Some(found) = weekday(word) {
            // "cumaya kadar" is all the days up to it.
            if next(i) == "kadar" {
                return When::Week;
            }
            if !days.contains(&found) {
                days.push(found);
            }
        }
    }
    days.sort_unstable();
    let weekend = has("haftasonu haftasonunda")
        || said
            .windows(2)
            .any(|w| ["hafta", "haftanin"].contains(&w[0]) && ["sonu", "sonunda"].contains(&w[1]));
    match days[..] {
        [day] => When::Weekday(day as u8),
        [5, 6] => When::Weekend,
        [] if weekend => When::Weekend,
        [] if has("hafta haftanin haftalik") => When::Week,
        [] if has("yarindan") || has(VAGUE) || has(EVES) => When::Other,
        [] => When::Today,
        _ => When::Week,
    }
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
            OTHER_DAYS, VAGUE, EVES, NUMBERS, TENS, FILLERS,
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

/// The digits `word` begins with.
fn digits(word: &str) -> &str {
    let end = word.find(|c: char| !c.is_ascii_digit());
    &word[..end.unwrap_or(word.len())]
}

/// The day of the calendar that `words` begin with, parts of `sentence` that follow `before`, and
/// how many of them it takes; see [`Word::Date`].
fn date(sentence: &str, before: &[&str], words: &[&str]) -> Option<(Option<Named>, usize)> {
    let said = || {
        let most = words.len().min(MAX_DATE_WORDS);
        (1..=most).rev().find_map(|n| {
            let (last, first) = words[..n].split_last()?;
            let day = |last: &str| nyx_calc::day(&[first, &[last]].concat().join(" "));
            // "2026'da" is the year.
            let year = Some(digits(last)).filter(|year| !year.is_empty());
            Some((Some(day(last).or_else(|| day(year?))?), n))
        })
    };
    // "saat 8'inde" is a clock.
    let clock = before.last().is_some_and(|w| fold(w) == "saat");
    let (date, taken) = numeric(sentence, before, words).or_else(|| said().filter(|_| !clock))?;
    // "yılbaşından sonra" is another day.
    let last = words[taken - 1].to_lowercase();
    let from = ["dan", "den", "tan", "ten"]
        .iter()
        .any(|s| last.ends_with(s));
    Some((date.filter(|_| !from), taken))
}

/// "29.12'de", "29/12/2026": [`date`] for one in digits. An impossible one is a day too, so that
/// it is refused; a clock ("9.30'da") and a decimal are none.
fn numeric(sentence: &str, before: &[&str], words: &[&str]) -> Option<(Option<Named>, usize)> {
    let start = |word: &str| word.as_ptr() as usize - sentence.as_ptr() as usize;
    // The sign between two parts written tight.
    let sign = |i: usize| {
        let (word, next) = (*words.get(i)?, *words.get(i + 1)?);
        let sign = &sentence[start(word) + word.len()..start(next)];
        (number(word) && !digits(next).is_empty() && [".", "/"].contains(&sign)).then_some(sign)
    };
    let dot = sign(0)? == ".";
    let year = sign(1).map(|_| digits(words[2]));
    let taken = if year.is_some() { 3 } else { 2 };
    let after = |i: usize| words.get(taken + i).map(|w| fold(w)).unwrap_or_default();
    match (after(0).as_str(), after(1).as_str()) {
        ("derece", _) | ("saat", "sonra") => return None,
        ("gun", "sonra") => return Some((None, taken)),
        _ => {}
    }
    let (day, month) = (words[0], digits(words[1]));
    // Too long a number is no day either.
    let value = |digits: &str| digits.parse::<u32>().unwrap_or(0);
    let (hour, minute) = (value(day), value(month));
    let clock = hour < 24 && minute < 60 || (hour, minute) == (24, 0);
    if dot && year.is_none() && month.len() == 2 && clock {
        let near = |word: &&str| {
            let word = fold(word);
            [TODAY, TOMORROW, OTHER_DAYS, CLOCK]
                .iter()
                .any(|list| listed(list, &word))
        };
        if hour == 0 || !(1..=12).contains(&minute) || before.iter().any(near) {
            return None;
        }
    }
    let year = year.map(|year| match year.len() {
        2 => 2000 + value(year) as i32,
        _ => year.parse().unwrap_or(0),
    });
    Some((Some(Named::on(hour, minute, year)), taken))
}

fn words(sentence: &str) -> Vec<Word<'_>> {
    let mut words: Vec<Word> = Vec::new();
    // "Bende Hava Nasıl": where every word has a capital, it marks no name.
    let mut titled = false;
    let mut called = false;
    let raws: Vec<&str> = split(sentence).collect();
    let mut at = 0;
    while let Some(&raw) = raws.get(at) {
        if let Some((date, taken)) = date(sentence, &raws[..at], &raws[at..]) {
            words.push(Word::Date(date));
            called = false;
            at += taken;
            continue;
        }
        at += 1;
        // "Ankara da": speech sets the suffix apart.
        if listed("da de ta te nda nde", raw) {
            match words.last_mut() {
                Some(Word::Place(_) | Word::Date(_)) => continue,
                Some(Word::Name(name)) if !name.marked && name.base.is_none() => {
                    name.base = Some(normalize(name.text));
                    continue;
                }
                _ => {}
            }
        }
        let capital = !called && !begins(sentence, raw) && raw.starts_with(char::is_uppercase);
        let reckoned = raws.get(at).is_some_and(|next| fold(next) == "sonra");
        let word = word(raw, capital, reckoned);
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

/// `reckoned`: "sonra" follows, so a day "from" which it is said is not the one asked about.
fn word(raw: &str, capital: bool, reckoned: bool) -> Word<'_> {
    if let Some((text, suffix)) = raw.rsplit_once(APOSTROPHES) {
        let folded = fold(text);
        // "Yarın'dan sonra" is the day after it, "Cuma'dan sonra" one not told.
        if reckoned && listed("dan den tan ten ndan nden", &fold(suffix)) {
            let joined = format!("{folded}{}", fold(suffix));
            if known(&joined) {
                return Word::Known(joined);
            }
            if folded == "bugun" || listed(OTHER_DAYS, &folded) {
                return Word::Date(None);
            }
        }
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
    // Not "Muş'a" and "Kilis'e", which are written so.
    let ordinary = ["musa", "kilise"].contains(&low.as_str());
    if let Some(place) = place(&folded).filter(|_| !ordinary) {
        return Word::Place(place);
    }
    // Speech and quick typing leave the apostrophe out. Only the suffix the word really takes
    // is cut.
    let base = ["nda", "nde", "da", "de", "ta", "te"].iter().find_map(|s| {
        let base = low.strip_suffix(s)?;
        (base.chars().count() >= 2 && suffix(base) == *s).then(|| base.to_owned())
    });
    match base {
        // "pazarda" is at the market, not on Sunday.
        Some(base) if base == "pazar" => Word::Known(folded),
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
            Word::Known(_) | Word::Date(_) => continue,
            // "bodrum katında" is the basement.
            Word::Place(place)
                if place == "Bodrum"
                    && matches!(after, [Word::Name(next), ..] if fold(next.text).starts_with("kat")) =>
            {
                continue;
            }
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
        "düzü",
        "şehri",
        "ereğlisi",
        "akdağmadeni",
        "pazaryeri",
        "sultanhanı",
        "osmaneli",
        "oğuzeli",
        "yavuzeli",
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

/// The spoken answer for `day` at `place`; `None` when the forecast lacks that day.
pub fn say(place: &Place, day: When, forecast: &Forecast) -> Option<String> {
    let at = locative(&place.name);
    // 1970 began on a Thursday; Monday is 0.
    let today = (forecast.date + 3).rem_euclid(7) as usize;
    let within = |ahead: i64| usize::try_from(ahead).ok().filter(|n| *n <= MAX_AHEAD);
    let line = match day {
        When::NextWeek(d) => match within(7 - today as i64 + i64::from(d)) {
            Some(ahead) => one(&at, ahead, today, forecast)?,
            None => return Some(TOO_FAR.into()),
        },
        When::On(date) => match date.ahead(forecast.date).and_then(within) {
            Some(ahead) => one(&at, ahead, today, forecast)?,
            None => return Some(TOO_FAR.into()),
        },
        When::Other => return Some(TOO_FAR.into()),
        When::Today => one(&at, 0, today, forecast)?,
        When::Tomorrow => one(&at, 1, today, forecast)?,
        When::In(n) => one(&at, n.into(), today, forecast)?,
        When::Weekday(d) => one(&at, (usize::from(d) + 7 - today) % 7, today, forecast)?,
        When::Weekend => weekend(&at, today, forecast)?,
        When::Week => week(&at, today, forecast),
    };
    Some(if forecast.stale {
        format!("Güncel veriye ulaşamadım. Son bilgiye göre {line}")
    } else {
        line
    })
}

fn day_at(forecast: &Forecast, ahead: usize) -> Option<Day> {
    match ahead {
        0 => Some(forecast.today),
        1 => Some(forecast.tomorrow),
        _ => *forecast.later.get(ahead - 2)?,
    }
}

/// The day `ahead` days from `today`, a day of the week.
fn one(at: &str, ahead: usize, today: usize, forecast: &Forecast) -> Option<String> {
    let now = forecast.now;
    let day = day_at(forecast, ahead)?;
    let (code, head) = if ahead == 0 {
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
        (now.code, format!("{head}. Bugün en çok"))
    } else {
        let name = if ahead == 1 {
            "yarın".to_owned()
        } else {
            format!("{} günü", WEEKDAYS[(today + ahead) % 7].0)
        };
        let head = match sky(day.code) {
            Some(sky) => format!("{at} {name} hava {sky}. En çok"),
            None => format!("{at} {name} en çok"),
        };
        (day.code, head)
    };
    let mut line = format!("{head} {}, en az {}", signed(day.max), signed(day.min));
    if let Some(rain) = expected(&day, falls(code).is_some()) {
        line += &format!("; {rain}");
    }
    line.push('.');
    if day.wind >= STRONG {
        line += &format!(" Rüzgar saatte {} kilometreyi bulabilir.", day.wind);
    }
    let chance = day.rain.map_or(0, |r| r.chance);
    let wet = ahead == 0 && falls(now.code) == Some("yağmur");
    let cold = ahead > 0 || now.temp <= 3;
    if cold
        && ([code, day.code]
            .iter()
            .any(|c| matches!(c, 56 | 57 | 66 | 67))
            || day.min <= 0 && chance >= LIKELY)
    {
        line += " Yollar buzlu olabilir, dikkat et.";
    } else if wet || falls(day.code) == Some("yağmur") && chance >= LIKELY {
        line += " Şemsiyeni al.";
    }
    Some(line)
}

/// Saturday and Sunday, or what is left of them.
fn weekend(at: &str, today: usize, forecast: &Forecast) -> Option<String> {
    let ahead = if today == 6 {
        0..=0
    } else {
        5 - today..=6 - today
    };
    let mut parts = Vec::new();
    for ahead in ahead {
        let day = day_at(forecast, ahead)?;
        let name = WEEKDAYS[(today + ahead) % 7].0;
        let mut part = match sky(day.code) {
            Some(sky) => format!("{name} {sky}, "),
            None => format!("{name} "),
        };
        part += &format!("en çok {}, en az {}", signed(day.max), signed(day.min));
        if let Some(rain) = day.rain.filter(|r| r.chance >= LIKELY) {
            let what = falls(day.code).unwrap_or("yağış");
            part += &format!(", {what} olasılığı yüzde {}", rain.chance);
        }
        parts.push(part);
    }
    Some(format!("{at} {}.", parts.join("; ")))
}

/// Seven days in one sentence: the range, and which of them are wet.
fn week(at: &str, today: usize, forecast: &Forecast) -> String {
    let days: Vec<(usize, Day)> = (0..MAX_AHEAD)
        .filter_map(|ahead| Some((ahead, day_at(forecast, ahead)?)))
        .collect();
    // Today and tomorrow are always there.
    let max = days
        .iter()
        .map(|d| d.1.max)
        .max()
        .unwrap_or(forecast.today.max);
    let min = days
        .iter()
        .map(|d| d.1.min)
        .min()
        .unwrap_or(forecast.today.min);
    let wet: Vec<&str> = days
        .iter()
        .filter(|(_, d)| falls(d.code).is_some() || d.rain.is_some_and(|r| r.chance >= LIKELY))
        .map(|(ahead, _)| WEEKDAYS[(today + ahead) % 7].0)
        .collect();
    let rain = match wet.split_last() {
        None => "yağış beklenmiyor".to_owned(),
        Some((one, [])) => format!("yağış beklenen gün {one}"),
        Some((last, most)) => format!("yağış beklenen günler {} ve {last}", most.join(", ")),
    };
    let missing = if days.len() < MAX_AHEAD {
        "Bazı günlerin tahmini yok. "
    } else {
        ""
    };
    format!(
        "{missing}{at} önümüzdeki 7 günde en çok {}, en az {}; {rain}.",
        signed(max),
        signed(min)
    )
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
        use When::{In, NextWeek, On, Other, Today, Tomorrow, Week, Weekday, Weekend};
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
            ("cumartesi hava nasıl", Weekday(5), ""),
            ("cuma hava nasıl", Weekday(4), ""),
            ("cumaya yağmur var mı", Weekday(4), ""),
            ("Pazartesi günü Bursa'da hava nasıl", Weekday(0), "Bursa"),
            ("cumartesi pazar hava nasıl", Weekend, ""),
            ("cumaya kadar yağmur var mı", Week, ""),
            ("öbür gün Ankara'da hava nasıl", In(2), "Ankara"),
            ("yarından sonra hava nasıl", In(2), ""),
            ("3 gün sonra hava nasıl olacak", In(3), ""),
            ("üç gün sonra hava nasıl olacak", In(3), ""),
            ("bir gün sonra hava nasıl", Tomorrow, ""),
            ("7 gün sonra hava nasıl", In(7), ""),
            ("8 gün sonra hava nasıl", Other, ""),
            ("on gün sonra hava nasıl", Other, ""),
            ("bu hafta sonu yağmur yağacak mı", Weekend, ""),
            ("haftasonu hava nasıl", Weekend, ""),
            ("bu hafta hava nasıl", Week, ""),
            ("haftalık hava durumu", Week, ""),
            ("haftaya cuma hava nasıl", NextWeek(4), ""),
            ("yarın cuma, hava nasıl", Tomorrow, ""),
            ("2 hafta sonra hava nasıl", Other, ""),
            ("öbür cuma hava nasıl", Other, ""),
            ("öbür salı günü hava nasıl", Other, ""),
            ("öbür haftasonu hava nasıl", Other, ""),
            ("öbür gün cuma, hava nasıl", In(2), ""),
            ("Cuma'dan sonra hava nasıl", Other, ""),
            ("Pazartesi'nden sonra yağmur var mı", Other, ""),
            ("Bugün'den sonra hava nasıl", Other, ""),
            ("Yarın'dan sonra hava nasıl", In(2), ""),
            ("Akşam'dan sonra yağmur var mı", Today, ""),
            ("Cuma'ya kadar yağmur var mı", Week, ""),
            ("Cuma'dan Pazar'a kadar hava nasıl", Week, ""),
            ("Cuma'dan pazara kadar yağmur var mı", Week, ""),
            ("Pazartesi'den Cuma'ya kadar hava nasıl", Week, ""),
            ("Pazartesi'den Cuma'ya hava nasıl", Week, ""),
            ("Bugün'den Cuma'ya kadar yağmur var mı", Week, ""),
            ("yarın hava Bugün'den sıcak mı", Tomorrow, ""),
            ("yarın Bugün'den soğuk mu", Tomorrow, ""),
            ("Cumartesi hava Cuma'dan sıcak mı", Week, ""),
            ("bugün hava Yarın'dan sıcak mı", Tomorrow, ""),
            ("Yarın'dan hava nasıl", Tomorrow, ""),
            ("bir hafta sonra yağmur var mı", Other, ""),
            ("hafta sonunda yağmur var mı", Weekend, ""),
            ("haftasonunda hava nasıl", Weekend, ""),
            ("haftanın sonu hava nasıl", Weekend, ""),
            ("pazarda hava nasıl", Today, ""),
            ("dün hava kaç derece", Other, ""),
            (
                "15 Ocak'ta kar yağacak mı",
                On(nyx_calc::day("15 Ocak").unwrap()),
                "",
            ),
            ("ocakta kar yağacak mı", Other, ""),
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
            "musa hava nasıl",
            "kilise hava nasıl",
            "yazın hava nasıl",
            "genelde hava nasıl",
            "yakında hava nasıl olacak",
            "bugün nasıl",
            "bugün nasılsın",
            "cuma günü ne var",
            "pazara gidelim mi",
            "bu hafta nasılsın",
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
            ("bodrumda hava nasıl", "Bodrum"),
            ("Kaş'ta hava nasıl", "Kaş"),
            ("bugün Çeşme'de hava nasıl", "Çeşme"),
            ("sarıyerde hava nasıl", "Sarıyer"),
        ] {
            let city = Some(city.to_owned());
            assert_eq!(asked(sentence), Some((When::Today, city)), "{sentence}");
        }
        // Without capital or apostrophe these are a fountain and an eyebrow.
        for ordinary in ["çeşmede su sıcak mı", "kaşta kar var mı"] {
            assert_eq!(asked(ordinary).and_then(|a| a.1), None, "{ordinary}");
        }
        assert_eq!(asked("bodrumu topla"), None);
        assert_eq!(
            asked("bodrum katında hava nasıl"),
            Some((When::Today, None))
        );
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
            "Beylikdüzü'nde",
            "Beşikdüzü'nde",
            "Suşehri'nde",
            "Marmaraereğlisi'nde",
            "Akdağmadeni'nde",
            "Pazaryeri'nde",
            "Sultanhanı'nda",
            "Osmaneli'nde",
            "Oğuzeli'nde",
            "Yavuzeli'nde",
            "Karadeniz Ereğli'de",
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
            // Wednesday, 23 December 2026.
            date: 20_810,
            later: [Some(day); 6],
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
        say(&place("Ankara"), day, &forecast).unwrap()
    }

    #[test]
    fn later_days_are_named_and_a_week_is_one_sentence() {
        assert_eq!(
            says(|_| (), When::Weekday(4)),
            "Ankara'da cuma günü hava hafif yağmurlu. En çok 9, en az 1; akşam yağmur \
             olasılığı yüzde 60. Şemsiyeni al."
        );
        assert_eq!(says(|_| (), When::In(2)), says(|_| (), When::Weekday(4)));
        // Today is a Wednesday.
        assert_eq!(says(|_| (), When::Weekday(2)), says(|_| (), When::Today));
        assert_eq!(says(|_| (), When::Weekday(3)), says(|_| (), When::Tomorrow));
        let tuesday = says(|_| (), When::Weekday(1));
        assert!(tuesday.contains("salı günü"), "{tuesday}");
        assert_eq!(
            says(|_| (), When::Weekend),
            "Ankara'da cumartesi hafif yağmurlu, en çok 9, en az 1, yağmur olasılığı yüzde 60; \
             pazar hafif yağmurlu, en çok 9, en az 1, yağmur olasılığı yüzde 60."
        );
        let sunday = says(|f| f.date += 4, When::Weekend);
        assert!(sunday.starts_with("Ankara'da pazar "), "{sunday}");
        assert!(!sunday.contains("cumartesi"), "{sunday}");
        let dry = |f: &mut Forecast| {
            let day = Day {
                min: -2,
                max: 12,
                wind: 5,
                code: 0,
                rain: None,
            };
            (f.today, f.tomorrow, f.later) = (day, day, [Some(day); 6]);
        };
        assert_eq!(
            says(dry, When::Week),
            "Ankara'da önümüzdeki 7 günde en çok 12, en az eksi 2; yağış beklenmiyor."
        );
        let gap = says(
            |f| {
                dry(f);
                f.later[0] = None;
                f.later[1] = Some(forecast().today);
            },
            When::Week,
        );
        assert_eq!(
            gap,
            "Bazı günlerin tahmini yok. Ankara'da önümüzdeki 7 günde en çok 12, en az eksi 2; \
             yağış beklenen gün cumartesi."
        );
        let mut missing = forecast();
        missing.later = [None; 6];
        let place = place("Ankara");
        assert_eq!(say(&place, When::In(3), &missing), None);
        assert_eq!(say(&place, When::Weekend, &missing), None);
    }

    #[test]
    fn a_named_day_is_told_when_it_is_near_and_else_refused() {
        // Days since 1970: Wednesday, 23 December 2026, and some later ones.
        let (wednesday, friday, sunday) = (20_810, 20_812, 20_814);
        let (new_year, may) = (20_819, 20_948);
        for (sentence, date, told) in [
            ("yılbaşında hava nasıl", wednesday, TOO_FAR),
            ("29 aralıkta hava nasıl", wednesday, "salı günü"),
            ("29 Aralık'ta hava nasıl?", wednesday, "salı günü"),
            ("29 Aralık'taki hava nasıl", wednesday, "salı günü"),
            ("29 aralık da hava nasıl", wednesday, "salı günü"),
            ("29 Aralık Salı günü hava nasıl", wednesday, "salı günü"),
            ("yirmi dokuz aralıkta hava nasıl", wednesday, "salı günü"),
            ("29 Aralık 2026'da hava nasıl", wednesday, "salı günü"),
            ("29 aralıkta soğuk mu", wednesday, "salı günü"),
            ("29 aralıkta ne kadar soğuk", wednesday, "salı günü"),
            ("24 aralıkta hava nasıl", wednesday, "yarın"),
            ("23 aralıkta hava nasıl", wednesday, "şu an"),
            ("30 aralıkta hava nasıl", wednesday, "çarşamba günü"),
            ("31 aralıkta hava nasıl", wednesday, TOO_FAR),
            ("22 aralıkta hava nasıl", wednesday, TOO_FAR),
            ("29 Aralık 2028'de hava nasıl", wednesday, TOO_FAR),
            ("29 Aralık 2025'te hava nasıl", wednesday, TOO_FAR),
            ("31 nisanda hava nasıl", wednesday, TOO_FAR),
            ("15 Ocak'ta kar yağacak mı", wednesday, TOO_FAR),
            ("29 aralık 30 aralık hava nasıl", wednesday, TOO_FAR),
            ("29 Aralık'tan sonra hava nasıl", wednesday, TOO_FAR),
            ("29 Aralık'a kadar hava nasıl", wednesday, TOO_FAR),
            ("yılbaşında hava nasıl", friday, "cuma günü"),
            ("yılbaşında kar var mı", friday, "cuma günü"),
            ("Yılbaşı'nda hava nasıl", friday, "cuma günü"),
            ("bugün yılbaşında hava nasıl", friday, "cuma günü"),
            ("yeni yılda hava nasıl", friday, "cuma günü"),
            ("yılbaşında hava nasıl", new_year, "şu an"),
            ("yılbaşı arifesinde hava nasıl", friday, TOO_FAR),
            ("yılbaşından sonra hava nasıl", friday, TOO_FAR),
            ("Kurban Bayramı'nda hava nasıl", wednesday, TOO_FAR),
            ("Kurban Bayramı'nda hava nasıl", may, "pazar günü"),
            ("yarın Kurban Bayramı'nda hava nasıl", may, "pazar günü"),
            ("bayramda hava nasıl", may, TOO_FAR),
            ("bayramda hava nasıl", wednesday, TOO_FAR),
            ("bugün bayramda hava nasıl", wednesday, TOO_FAR),
            ("bayramda soğuk mu", wednesday, TOO_FAR),
            ("tatilde hava nasıl", wednesday, TOO_FAR),
            ("ramazanda hava nasıl", wednesday, TOO_FAR),
            ("yarın tatilde hava nasıl", wednesday, "yarın"),
            ("haftaya salı hava nasıl", wednesday, "salı günü"),
            ("haftaya cuma hava nasıl", wednesday, TOO_FAR),
            ("haftaya cuma hava nasıl", sunday, "cuma günü"),
            ("haftaya cumaya kadar hava nasıl", sunday, TOO_FAR),
            ("haftaya cuma cumartesi hava nasıl", sunday, TOO_FAR),
        ] {
            let ask = ask(sentence).expect(sentence);
            assert_eq!(ask.city, None, "{sentence}");
            let line = says(|f| f.date = date, ask.day);
            assert!(line.contains(told), "{sentence}: {line}");
        }
        let ask = ask("Bugün Bursa'da 29 Aralık'ta hava nasıl").unwrap();
        assert_eq!(ask.city.as_deref(), Some("Bursa"));
        assert_eq!(asked("yılbaşında ne yapalım"), None);
    }

    #[test]
    fn a_count_of_two_words_is_not_cut_to_its_last() {
        for sentence in [
            "on iki gün sonra hava nasıl",
            "on bir gün sonra hava nasıl",
            "yirmi gün sonra hava nasıl",
            "yirmi bir gün sonra hava nasıl",
            "otuz üç gün sonra yağmur var mı",
            "2.5 gün sonra hava nasıl",
        ] {
            assert_eq!(asked(sentence), Some((When::Other, None)), "{sentence}");
        }
        let three = Some((When::In(3), None));
        assert_eq!(asked("saat 8'de 3 gün sonra hava nasıl"), three);
    }

    #[test]
    fn a_day_in_numbers_is_told_when_it_is_near_and_else_refused() {
        // Wednesday, 23 December 2026, and Saturday, 30 January 2027.
        let (wednesday, january) = (20_810, 20_848);
        for (sentence, date, told) in [
            ("29.12'de hava nasıl", wednesday, "salı günü"),
            ("29/12'de hava nasıl", wednesday, "salı günü"),
            ("29/12 hava nasıl", wednesday, "salı günü"),
            ("29.12.2026'da hava nasıl", wednesday, "salı günü"),
            ("29.12.26 hava nasıl", wednesday, "salı günü"),
            ("bugün 29.12 hava durumu", wednesday, "salı günü"),
            ("bugün 24.12 hava durumu", wednesday, "yarın"),
            ("29.12 Salı saat 8'de hava nasıl", wednesday, "salı günü"),
            ("29.12.2027'de hava nasıl", wednesday, TOO_FAR),
            ("2026.12.29'da hava nasıl", wednesday, TOO_FAR),
            ("31.12'de hava nasıl", wednesday, TOO_FAR),
            ("10.12'de hava nasıl", wednesday, TOO_FAR),
            ("29.12'den sonra hava nasıl", wednesday, TOO_FAR),
            ("31.02'de hava nasıl", wednesday, TOO_FAR),
            ("31/2'de hava nasıl", wednesday, TOO_FAR),
            ("29.13'te hava nasıl", wednesday, TOO_FAR),
            ("5.2'de hava nasıl", january, "cuma günü"),
            ("05.02'de hava nasıl", january, "cuma günü"),
            // A clock, and what is no day at all.
            ("9.30'da hava nasıl", wednesday, "şu an"),
            ("24.00'te hava nasıl", wednesday, "şu an"),
            ("saat 05.02'de hava nasıl", january, "şu an"),
            ("bugün 05.02'de hava nasıl", january, "şu an"),
            ("yarın 05.02'de hava nasıl", january, "yarın"),
            ("10:30'da hava nasıl", wednesday, "şu an"),
            ("hava 12.5 derece mi", wednesday, "şu an"),
            ("1.5 saat sonra hava nasıl", wednesday, "şu an"),
            ("29'unda hava nasıl", wednesday, "salı günü"),
            ("29unda hava nasıl", wednesday, "salı günü"),
            ("yirmi dokuzunda hava nasıl", wednesday, "salı günü"),
            ("ayın 29'unda hava nasıl", wednesday, "salı günü"),
            ("bu ayın 29'unda hava nasıl", wednesday, "salı günü"),
            ("Ayın yirmi dokuzunda hava nasıl", wednesday, "salı günü"),
            ("aralığın 29'unda hava nasıl", wednesday, "salı günü"),
            ("Aralık'ın 29'unda hava nasıl", wednesday, "salı günü"),
            ("aralık ayının 29'unda hava nasıl", wednesday, "salı günü"),
            ("ayın 23'ünde hava nasıl", wednesday, "şu an"),
            ("ayın 22'sinde hava nasıl", wednesday, TOO_FAR),
            ("öbür ayın 29'unda hava nasıl", wednesday, TOO_FAR),
            ("29'undan sonra hava nasıl", wednesday, TOO_FAR),
            ("ayın 29'una kadar hava nasıl", wednesday, TOO_FAR),
            ("ocağın 29'unda hava nasıl", wednesday, TOO_FAR),
            ("35'inde hava nasıl", wednesday, TOO_FAR),
            ("şubatın 31'inde hava nasıl", january, TOO_FAR),
            ("ayın 3'ünde hava nasıl", january, "çarşamba günü"),
            // February has none.
            ("ayın 30'unda hava nasıl", january + 1, TOO_FAR),
            ("29 Aralık'ın ertesi günü hava nasıl", wednesday, TOO_FAR),
            // A day counted from a named one is not that one.
            ("Kurban Bayramı'nın 2. günü hava nasıl", 20_948, TOO_FAR),
            ("yılbaşı 3. günü hava nasıl", wednesday, TOO_FAR),
            // A clock or a share is no day of the month.
            ("saat 5'i 10 geçe hava nasıl", wednesday, "şu an"),
            ("saat 8'inde hava nasıl", wednesday, "şu an"),
        ] {
            let ask = ask(sentence).expect(sentence);
            assert_eq!(ask.city, None, "{sentence}");
            let line = says(|f| f.date = date, ask.day);
            assert!(line.contains(told), "{sentence}: {line}");
        }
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
