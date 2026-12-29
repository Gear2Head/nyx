//! Turkish time phrases: "yarın saat 10'da toplantıyı hatırlat" is a moment and "toplantıyı",
//! "hafta içi her sabah 7'de uyandır" a repeat rule. Words are compared folded (lower case, no
//! Turkish marks) and with their apostrophes taken out, as speech recognition writes "10'da",
//! "10da" and "10 da" alike. Each part of the time marks its words as taken; what is left is the
//! text.

use std::ops::Range;

use crate::{
    repeat::{Every, Repeat},
    time::{DAY, Wall, Zone, add_months, day_number, month_len, weekday},
};

/// The longest sentence read, in characters.
pub(crate) const MAX_SAID: usize = 500;
/// The furthest moment taken, in days: about ten years.
const MAX_AHEAD: i64 = 3660;
/// The hour of a day named with no hour.
const MORNING: i64 = 9 * 60;

/// A sentence that names a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    /// The moment, or a repeat's first.
    pub moment: i64,
    pub repeat: Option<Repeat>,
    /// The rest of the sentence, without words like "bana hatırlat"; empty when only a time was
    /// said.
    pub text: String,
    /// `moment` is only a pick: the hour was left open ("7'de", "cuma günü"), or "yarın" was said
    /// in the small hours, or a word about time was left over ("bugün değil yarın", "5'teki
    /// toplantıdan 1 saat sonra"), so another moment may be meant. Ask before keeping it. With no day named the pick is the next such
    /// hour to come; on a named day it is one in the waking hours (7 to 12, 13 to 18), or 09:00
    /// when no hour was said at all.
    pub guessed: bool,
    pub claim: Claim,
}

/// How sure it is that the sentence is a reminder at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// It asks for one: "hatırlat", "uyandır", "alarm kur", "haber ver".
    Asked,
    /// It only names a time ("cuma 14:30'da dişçi", but also "yarın hava nasıl"), so whatever
    /// else understands the sentence goes first.
    Named,
    /// It is only a delay ("yarım saat sonra çayı kapat"): when the rest is a command, the
    /// command timer's.
    Delay,
}

/// Why a sentence gives no moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Miss {
    /// No time, or one too vague ("biraz sonra"). Ask, put the answer after the sentence and
    /// parse both together.
    NoTime,
    /// It is over already.
    Past,
    /// No such time ("31 Haziran", "saat 25'te"), or more than ten years away.
    Impossible,
    /// A repeat or a set of days that cannot be kept ("iki saatte bir").
    Unsupported,
    /// It says not to remind.
    Negative,
    TooLong,
}

pub(crate) const MONTHS: [&str; 12] = [
    "ocak", "subat", "mart", "nisan", "mayis", "haziran", "temmuz", "agustos", "eylul", "ekim",
    "kasim", "aralik",
];
pub(crate) const WEEKDAYS: [&str; 7] = [
    "pazartesi",
    "sali",
    "carsamba",
    "persembe",
    "cuma",
    "cumartesi",
    "pazar",
];
/// "dord" is what "dört" is before a vowel.
const NUMBERS: &[(&str, i64)] = &[
    ("bir", 1),
    ("iki", 2),
    ("uc", 3),
    ("dort", 4),
    ("dord", 4),
    ("bes", 5),
    ("alti", 6),
    ("yedi", 7),
    ("sekiz", 8),
    ("dokuz", 9),
    ("on", 10),
    ("yirmi", 20),
    ("otuz", 30),
    ("kirk", 40),
    ("elli", 50),
    ("altmis", 60),
    ("yetmis", 70),
    ("seksen", 80),
    ("doksan", 90),
    ("yuz", 100),
];
const NEXT: &[&str] = &["gelecek", "onumuzdeki"];
/// Until this hour, "yarın" may well mean the day that has just begun.
const SMALL_HOURS: i64 = 4;
/// Refusals that are no reminder verb with "-me" alone.
const REFUSALS: &[&str] = &[
    "hatirlatmayin",
    "hatirlatmasana",
    "uyandirmayin",
    "uyandirmasana",
];
/// Asking for a reminder with the verb alone.
const REMIND: &[&str] = &[
    "hatirlat",
    "hatirlatir",
    "hatirlatirsin",
    "hatirlatin",
    "hatirlatsana",
    "hatirlativer",
    "hatirlatabilir",
    "hatirlatabilirsin",
    "hatirlatmani",
    "hatirlatmayi",
    "unutturma",
    "uyandir",
    "uyandirir",
    "uyandirirsin",
    "uyandirsana",
    "uyandiriver",
    "uyandirabilir",
];
/// Asking for one with a noun and one of [`SET`]: "alarm kur".
const ALARM: &[&str] = &[
    "alarm",
    "alarmi",
    "alarmimi",
    "hatirlatma",
    "hatirlatmasi",
    "hatirlatici",
    "hatirlaticisi",
    "uyandirma",
];
const SET: &[&str] = &[
    "kur",
    "kurar",
    "kursana",
    "kurabilir",
    "ekle",
    "ekler",
    "eklesene",
    "koy",
    "koyar",
    "olustur",
    "ayarla",
    "ayarlar",
    "yap",
    "yapar",
    "ver",
    "verir",
    "verirsin",
    "versene",
];
/// Said around the asking words.
const POLITE: &[&str] = &[
    "bana",
    "beni",
    "lutfen",
    "misin",
    "musun",
    "misiniz",
    "diye",
    "icin",
    "istiyorum",
    "unutma",
];
/// After an hour, and only there: "akşam 8 gibi".
const ABOUT: &[&str] = &["gibi", "civari", "civarinda", "sularinda", "olunca"];
/// After a time and part of it.
const TRAIL: &[&str] = &["icin", "kadar", "gunu", "itibaren", "baslayarak"];
/// After days that a repeat leaves out: "pazar hariç her gün".
const EXCEPT: &[&str] = &["haric", "haricinde", "disinda"];
/// Words that change the time wherever they stand; see [`Parser::left_over`].
const CHANGES: &[&str] = &["geçe", "kala", "degil", "haric", "haricinde", "disinda"];
/// Words for a day besides the weekdays and the months.
const DAYS: &[&str] = &[
    "bugun",
    "yarin",
    "hafta",
    "haftasonu",
    "haftaici",
    "sabah",
    "ogle",
    "oglen",
    "aksam",
    "gece",
    "dun",
    "dunku",
    "ertesi",
    "obur",
    "oburgun",
    "birazdan",
    "seneye",
    "ay",
    "ayin",
    "ayda",
    "obursu",
];
/// What may stand between the hours of a range: "16-17 arası".
const DASHES: &str = "-\u{2010}\u{2011}\u{2012}\u{2013}\u{2014}\u{2212}";
const ORDER: &[&str] = &[
    "once", "onceki", "onceden", "oncesi", "sonra", "sonraki", "sonrasi",
];
/// Other words that say when.
const TIMED: &[&str] = &[
    "gecen",
    "gelecek",
    "onumuzdeki",
    "saat",
    "saatte",
    "itibaren",
    "boyunca",
    "arasi",
    "arasinda",
    "yerine",
];
/// The endings of what belongs to the name before it: "25 Aralık partisini", "cuma raporunu".
const OF_NAME: &[&str] = &[
    "si", "su", "sini", "sunu", "sine", "suna", "ini", "unu", "ine", "una", "inin", "unun", "inde",
    "unda", "inden", "undan", "iyle", "uyla",
];
/// Words that make a day or a part of it before them a name: "cuma namazı", "akşam yemeği".
const NAMED: &[&str] = &["namaz", "yeme", "ezan", "haber", "kahvalt"];

/// The ending of a number or a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Case {
    Bare,
    /// "10'da"
    In,
    /// "10'a"
    To,
    /// "10'u"
    The,
    /// "10'dan"
    From,
    /// "15'inde"
    Of,
}

pub(crate) fn case(end: &str) -> Option<Case> {
    Some(match end {
        "" => Case::Bare,
        "da" | "de" | "ta" | "te" | "daki" | "deki" | "taki" | "teki" => Case::In,
        "a" | "e" | "ya" | "ye" => Case::To,
        "i" | "u" | "yi" | "yu" => Case::The,
        "dan" | "den" | "tan" | "ten" => Case::From,
        "inde" | "inda" | "unda" | "unde" | "sinde" | "sinda" | "ine" | "ina" | "una" | "une"
        | "sine" | "sina" | "si" => Case::Of,
        _ => return None,
    })
}

/// Whether `word` is the day or month `name` with any ending, and not a longer word: "cumadan",
/// not "cumartesi"; "salıya", not "Salih".
pub(crate) fn is_form(word: &str, name: &str) -> bool {
    const MORE: &[&str] = &[
        "ki", "ku", "in", "nin", "un", "nun", "lari", "leri", "leyin",
    ];
    word.strip_prefix(name)
        .is_some_and(|end| case(end).is_some() || MORE.contains(&end))
}

#[derive(Clone, Copy)]
enum Unit {
    Secs(i64),
    Days(i64),
    Months(i64),
}

fn unit(word: &str) -> Option<Unit> {
    Some(match word {
        "saniye" | "sn" => Unit::Secs(1),
        "dakika" | "dk" => Unit::Secs(60),
        "saat" => Unit::Secs(3600),
        "gun" => Unit::Days(1),
        "hafta" => Unit::Days(7),
        "ay" => Unit::Months(1),
        "yil" | "sene" => Unit::Months(12),
        _ => return None,
    })
}

/// An amount of time: "1 saat 30 dakika", "3 gün".
#[derive(Clone, Copy, Debug, Default)]
struct Span {
    months: i64,
    days: i64,
    secs: i64,
}

impl Span {
    /// The moment this much after `utc`, or before it with `sign` -1; days and months keep the
    /// time on the wall clock.
    fn from(self, utc: i64, sign: i64, zone: &Zone) -> i64 {
        if self.months == 0 && self.days == 0 {
            return utc + sign * self.secs;
        }
        let wall = zone.wall(utc);
        let day = add_months(wall.day(), sign * self.months) + sign * self.days;
        zone.utc(Wall::on(day, wall.0.rem_euclid(DAY))) + sign * self.secs
    }

    /// Whether it is short enough to reckon with at all; [`Parser::said`] has the last word.
    fn bounded(self) -> bool {
        self.months * 30 + self.days + self.secs / DAY <= MAX_AHEAD
    }
}

struct Num {
    value: i64,
    /// How many words it takes.
    len: usize,
    case: Case,
    /// How many digits it was written with; 0 for words.
    digits: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Morning,
    Noon,
    Afternoon,
    /// "akşamüstü", or an evening that has no small hours.
    Dusk,
    Evening,
    Night,
    Midnight,
}

/// The time on the clock, as said.
#[derive(Clone, Copy, Debug)]
struct Clock {
    hour: i64,
    /// Added to the hour; below zero for "kala".
    minutes: i64,
    /// Whether it may be before or after noon.
    open: bool,
}

#[derive(Clone, Copy, Debug)]
enum Day {
    Open,
    /// One certain day.
    On(i64),
    /// The next day that fits and still has the time to come.
    Next(Every),
}

struct Tok {
    word: String,
    /// The word of the sentence it is from: "14:30'da" is two tokens.
    at: usize,
    taken: bool,
}

struct Parser<'a> {
    raw: Vec<&'a str>,
    toks: Vec<Tok>,
    day: Day,
    repeat: bool,
    /// "yarın" was the word for the day.
    tomorrow: bool,
    /// The day is a pick, whatever the hour.
    unsure: bool,
    /// A day, a repeat or "in 3 days" was said.
    dated: bool,
    /// The last word of the day and the clock, once both were looked for and the clock was said.
    end: Option<usize>,
    /// The first word of the clock.
    clock_at: Option<usize>,
    /// Words from here on are not looked at.
    limit: usize,
}

/// Reads the time `text` names, seen from the moment `now` in `zone`. A sentence that cancels,
/// lists or asks about reminders is not told apart, so look for those first.
pub fn parse(text: &str, now: i64, zone: &Zone) -> Result<Said, Miss> {
    if text.chars().take(MAX_SAID + 1).count() > MAX_SAID {
        return Err(Miss::TooLong);
    }
    let mut p = Parser::new(text);
    let asked = p.asked()?;
    let today = zone.wall(now).day();
    let (delay, before) = p.spans()?;
    if let Some(span) = delay
        && span.secs != 0
    {
        // Any other time is not read, so "yarın 5'teki toplantıdan yarım saat sonra" is a guess.
        let claim = match (asked, span.days == 0 && span.months == 0) {
            (true, _) => Claim::Asked,
            (false, true) => Claim::Delay,
            (false, false) => Claim::Named,
        };
        return p.said(span.from(now, 1, zone), None, false, claim, asked, now);
    }
    p.days(today, delay.is_some())?;
    p.unsure |= p.tomorrow && zone.wall(now).clock().0 < SMALL_HOURS;
    // "cuma namazını" gives a day and stays in the text, so nothing is taken.
    let day = p
        .last_taken()
        .filter(|_| p.repeat || !p.open() || delay.is_some());
    p.dated = day.is_some();
    let clock = p.clock(asked)?;
    p.unsure |= day.is_some_and(|day| p.in_name(day));
    p.end = p.last_taken().filter(|_| clock.is_some());
    let part = p.part(clock);
    p.trail()?;
    let claim = if asked { Claim::Asked } else { Claim::Named };
    if let Some(span) = delay {
        if p.repeat {
            return Err(Miss::Unsupported);
        }
        let day = zone.wall(span.from(now, 1, zone)).day();
        p.day = match p.day {
            // "2 hafta sonra cuma"
            Day::Next(Every::Days(mask)) if span.months == 0 && span.days % 7 == 0 => {
                Day::On(monday(day) + i64::from(mask.trailing_zeros()))
            }
            Day::Open => Day::On(day),
            // "yarından 3 gün sonra"
            _ => {
                p.unsure = true;
                Day::On(day)
            }
        };
        if clock.is_none() && part.is_none() {
            // "3 gün sonra": the same time of day, on the minute.
            let moment = span.from(now - now.rem_euclid(60), 1, zone);
            return p.said(moment, None, true, claim, asked, now);
        }
    }
    // "22 Aralık'ta", said on 22 December, is not next year's.
    if let Day::Next(Every::Year(month, day)) = p.day
        && !p.repeat
        && zone.wall(now).date().1 == i64::from(month)
        && zone.wall(now).date().2 == i64::from(day)
    {
        p.day = Day::On(today);
    }
    let open_day = matches!(p.day, Day::Open);
    let is_today = matches!(p.day, Day::On(day) if day == today);
    if p.past(clock.is_some() || part.is_some() || !open_day) {
        return Err(Miss::Past);
    }
    if p.vague() {
        return Err(Miss::NoTime);
    }
    if clock.is_none() && part.is_none() && (open_day && !p.repeat || is_today) {
        return Err(Miss::NoTime);
    }
    let named = p.repeat || !(open_day || is_today);
    let (times, guessed) = times(clock, part, named);
    if p.repeat {
        if before.is_some() {
            return Err(Miss::Unsupported);
        }
        let (every, from) = match p.day {
            Day::Open => (Every::DAY, now),
            Day::Next(every) => (every, now),
            // "yarından itibaren her gün"
            Day::On(day) => (Every::DAY, now.max(zone.utc(Wall::on(day, 0)) - 1)),
        };
        let repeat = repeat(every, times[0])?;
        let first = repeat.next(from, zone).ok_or(Miss::Impossible)?;
        return p.said(first, Some(repeat), guessed, claim, asked, now);
    }
    let moment = times
        .iter()
        .filter_map(|time| p.first(*time, now, today, zone))
        .min();
    let Some(moment) = moment else {
        // "bugün" with a guessed hour that is over is a question, not a mistake.
        return Err(if clock.is_none() && guessed && is_today {
            Miss::NoTime
        } else if matches!(p.day, Day::Next(_)) {
            Miss::Impossible
        } else {
            Miss::Past
        });
    };
    let moment = before.map_or(moment, |span| span.from(moment, -1, zone));
    p.said(moment, None, guessed, claim, asked, now)
}

/// Whether `text` asks for a reminder, or says not to: a [`Miss`] of any other sentence says
/// nothing about it.
pub fn wants_reminder(text: &str) -> bool {
    Parser::new(text).asked() != Ok(false)
}

/// The first day of the week `day` is in.
fn monday(day: i64) -> i64 {
    day - weekday(day)
}

/// The minutes after midnight a clock and a part of the day mean, the choices when it is open
/// and no day is `named`, and whether they are a guess. A night's small hours are on the next
/// day, so they are 24:00 and more.
fn times(clock: Option<Clock>, part: Option<(Part, bool)>, named: bool) -> (Vec<i64>, bool) {
    let Some(clock) = clock else {
        let (time, guessed) = match part.map(|(part, _)| part) {
            None => (MORNING, true),
            Some(Part::Morning) => (8 * 60, true),
            Some(Part::Noon) => (12 * 60, false),
            Some(Part::Afternoon) => (15 * 60, true),
            Some(Part::Dusk | Part::Evening) => (19 * 60, true),
            Some(Part::Night) => (22 * 60, true),
            Some(Part::Midnight) => (24 * 60, false),
        };
        return (vec![time], guessed);
    };
    let h = clock.hour;
    let at = |hour: i64| hour * 60 + clock.minutes;
    let Some((part, near)) = part else {
        return match (clock.open, named) {
            (false, _) => (vec![at(h)], false),
            (true, false) => (vec![at(h % 12), at(h % 12 + 12)], true),
            (true, true) => (vec![at(if h < 7 { h + 12 } else { h })], true),
        };
    };
    let (hour, guessed) = match part {
        // "bugün gece 2'de", said after midnight, is still to come today.
        Part::Night | Part::Midnight if h <= 6 && !named => {
            return (vec![at(h), at(h + 24)], !near);
        }
        Part::Night | Part::Midnight => match h {
            0..=6 => (h + 24, true),
            7..=11 => (h + 12, false),
            12 => (24, false),
            _ => (h, false),
        },
        // The hours past midnight are the end of the evening, which said after midnight is still
        // this one.
        Part::Evening if near && h <= 3 => {
            let end = at(h + 24);
            let times = if named { vec![end] } else { vec![at(h), end] };
            return (times, h > 0);
        }
        _ if h == 0 || h > 12 => (h, false),
        Part::Morning => (h, false),
        Part::Noon => (if h < 6 { h + 12 } else { h }, false),
        Part::Afternoon => (if h < 12 { h + 12 } else { h }, false),
        Part::Dusk | Part::Evening => (h + 12, false),
    };
    (vec![at(hour)], guessed || !near)
}

/// The rule for `every` such day at `time` minutes, which may be on the day before or after.
fn repeat(every: Every, time: i64) -> Result<Repeat, Miss> {
    let every = match (every, time.div_euclid(24 * 60)) {
        (every, 0) => every,
        (Every::Days(mask), shift) => {
            let mask = u32::from(mask);
            let by = shift.rem_euclid(7) as u32;
            Every::Days(((mask << by | mask >> (7 - by)) & 0x7F) as u8)
        }
        _ => return Err(Miss::Unsupported),
    };
    let time = time.rem_euclid(24 * 60);
    Ok(Repeat {
        every,
        hour: (time / 60) as u8,
        minute: (time % 60) as u8,
    })
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let raw: Vec<&str> = text.split_whitespace().collect();
        let mut toks = Vec::new();
        for (at, word) in raw.iter().enumerate() {
            let joined = word.replace(['\'', '’', '‘', '`', '´'], "");
            for part in nyx_intent::normalize(&joined).split_whitespace() {
                // Folded, "geçe" is "gece": past the hour would read as night.
                let word = match part {
                    // "7'yi 10 geçeye alarm kur"
                    "geçe" | "geçeye" | "geçede" => "geçe".to_owned(),
                    "kalaya" | "kalada" => "kala".to_owned(),
                    _ => nyx_intent::fold(part),
                };
                toks.push(Tok {
                    word,
                    at,
                    taken: false,
                });
            }
        }
        Self {
            raw,
            toks,
            day: Day::Open,
            repeat: false,
            tomorrow: false,
            unsure: false,
            dated: false,
            end: None,
            clock_at: None,
            limit: usize::MAX,
        }
    }

    /// The word at `i`; empty past either end and for one already taken.
    fn w(&self, i: usize) -> &str {
        self.toks
            .get(i)
            .filter(|t| !t.taken && i < self.limit)
            .map_or("", |t| t.word.as_str())
    }

    fn taken(&self, i: usize) -> bool {
        self.toks.get(i).is_some_and(|t| t.taken)
    }

    fn take(&mut self, range: Range<usize>) {
        for tok in &mut self.toks[range] {
            tok.taken = true;
        }
    }

    /// Whether the token at `i` is written in one word with the one before it.
    fn joined(&self, i: usize) -> bool {
        i > 0
            && self
                .toks
                .get(i)
                .is_some_and(|t| t.at == self.toks[i - 1].at)
    }

    /// Whether one of `marks` stands before the number at `i` in its word, after another number:
    /// the ":" of "14:30".
    fn parted(&self, i: usize, marks: &str) -> bool {
        let runs = |text: &str| {
            let numbers = text.split(|c: char| !c.is_ascii_digit());
            numbers.filter(|n| !n.is_empty()).count()
        };
        let words = (0..i).rev().take_while(|j| self.joined(j + 1));
        let before: usize = words.map(|j| runs(&self.toks[j].word)).sum();
        let raw = self.raw[self.toks[i].at];
        let mut ends = raw.char_indices().filter(|(at, c)| {
            c.is_ascii_digit() && !raw[at + 1..].starts_with(|c: char| c.is_ascii_digit())
        });
        before
            .checked_sub(1)
            .and_then(|last| ends.nth(last))
            .and_then(|(at, _)| raw[at + 1..].chars().next())
            .is_some_and(|c| marks.contains(c))
    }

    /// Whether a dash stands before the number at `i`: "16-17", "16 - 17".
    fn dashed(&self, i: usize) -> bool {
        let (at, before) = (self.toks[i].at, self.toks[i - 1].at);
        let alone = |word: &str| word.chars().all(|c| DASHES.contains(c));
        self.parted(i, DASHES) || at == before + 2 && alone(self.raw[before + 1])
    }

    /// Whether the sentence asks for a reminder; an error when it says not to.
    fn asked(&self) -> Result<bool, Miss> {
        let has = |list: &[&str]| self.toks.iter().any(|t| list.contains(&t.word.as_str()));
        let last = |i: usize| i >= self.toks.len() || POLITE.contains(&self.w(i));
        let not = (0..self.toks.len()).any(|i| match self.w(i) {
            // "hatırlatma!" against "hatırlatma kur"
            "hatirlatma" | "uyandirma" => {
                last(i + 1) && !["icin", "bir"].contains(&self.w(i.wrapping_sub(1)))
            }
            "kurma" => has(ALARM),
            "verme" | "vermeyin" => last(i + 1) && self.w(i.wrapping_sub(1)) == "haber",
            "istemiyorum" => self.w(i.wrapping_sub(1)).starts_with("hatirlatma"),
            word => REFUSALS.contains(&word),
        });
        if not {
            return Err(Miss::Negative);
        }
        let news =
            (0..self.toks.len()).any(|i| self.w(i) == "haber" && self.w(i + 1).starts_with("ver"));
        Ok(has(REMIND) || news || (has(ALARM) && has(SET)))
    }

    /// Whether the sentence ends at `i`, or goes on with asking words.
    fn closing(&self, i: usize) -> bool {
        let w = self.w(i);
        i >= self.toks.len()
            || w == "haber"
            || [REMIND, ALARM, POLITE].iter().any(|list| list.contains(&w))
    }

    /// The whole number that starts at `i`: digits, or words as far as they add up ("yirmi
    /// beş", but "on otuz" is two).
    fn number(&self, i: usize) -> Option<Num> {
        // An ending written apart: "10 da", "15 inde".
        let apart = |i: usize| case(self.w(i)).filter(|c| matches!(c, Case::In | Case::Of));
        let word = self.w(i);
        let digits = word.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let mut num = Num {
                value: word.get(..digits.min(7))?.parse().ok()?,
                len: 1,
                case: case(&word[digits..])?,
                digits,
            };
            if num.value > 999_999 {
                return None;
            }
            if num.case == Case::Bare
                && let Some(case) = apart(i + 1)
            {
                num.case = case;
                num.len = 2;
            }
            return Some(num);
        }
        let (mut value, mut len, mut end) = (0, 0, Case::Bare);
        while end == Case::Bare {
            let word = self.w(i + len);
            let Some((n, case)) = NUMBERS
                .iter()
                .find_map(|(name, n)| Some((*n, case(word.strip_prefix(name)?)?)))
            else {
                break;
            };
            value = match n {
                100 if len == 0 => 100,
                100 if (2..10).contains(&value) => value * 100,
                10.. if n < 100 && value % 100 == 0 => value + n,
                ..10 if value % 10 == 0 => value + n,
                _ => break,
            };
            end = case;
            len += 1;
        }
        // Only after "saat", as "bir de" is mostly "also".
        if end == Case::Bare
            && len > 0
            && self.w(i.wrapping_sub(1)) == "saat"
            && let Some(case) = apart(i + len)
        {
            end = case;
            len += 1;
        }
        (len > 0).then_some(Num {
            value,
            len,
            case: end,
            digits: 0,
        })
    }

    /// The amount said with the unit at `at`, and where it starts.
    fn amount(&self, at: usize) -> Option<(Span, usize)> {
        let unit = unit(self.w(at))?;
        let before = at.checked_sub(1)?;
        let part = |of: i64| match unit {
            Unit::Secs(s) if s >= of => Some(Span {
                secs: s / of,
                ..Span::default()
            }),
            // "yarım gün" is no certain time.
            _ => None,
        };
        match self.w(before) {
            "yarim" => return Some((part(2)?, before)),
            // "üç çeyrek saat"
            "ceyrek" if before > 0 && ["uc", "3"].contains(&self.w(before - 1)) => {
                let secs = 3 * part(4)?.secs;
                return Some((
                    Span {
                        secs,
                        ..Span::default()
                    },
                    before - 1,
                ));
            }
            "ceyrek" => return Some((part(4)?, before)),
            _ => {}
        }
        let mut half = self.w(before) == "bucuk";
        let end = if half { before } else { at };
        let whole = |end: usize| {
            (end.saturating_sub(5)..end).find_map(|i| {
                let num = self.number(i)?;
                (i + num.len == end && num.case == Case::Bare).then_some((num, i))
            })
        };
        let (mut num, mut start) = whole(end)?;
        if self.joined(start) {
            // "1,5 saat"; any other fraction is not read, and "3-5 saat" is none.
            if half || num.value != 5 || num.digits != 1 || !self.parted(start, ",.") {
                return None;
            }
            half = true;
            (num, start) = whole(start)?;
        }
        let n = num.value;
        let mut span = Span::default();
        match unit {
            Unit::Secs(s) => span.secs = n * s + if half { s / 2 } else { 0 },
            Unit::Months(12) if half => span.months = n * 12 + 6,
            _ if half => return None,
            Unit::Days(d) => span.days = n * d,
            Unit::Months(m) => span.months = n * m,
        }
        Some((span, start))
    }

    /// Takes "N … sonra", and "N … önce" where it says how early to remind.
    fn spans(&mut self) -> Result<(Option<Span>, Option<Span>), Miss> {
        let (mut delay, mut before) = (None, None);
        for i in 1..self.toks.len() {
            let after = match self.w(i) {
                "sonra" | "sonraya" | "sonrasi" | "sonrasina" => true,
                "onceden" | "oncesinden" => false,
                "once" if self.closing(i + 1) => false,
                _ => continue,
            };
            let mut total = Span::default();
            let mut start = i;
            loop {
                let and = start < i && start > 1 && self.w(start - 1) == "ve";
                let at = start.checked_sub(1 + usize::from(and));
                let Some((span, from)) = at.and_then(|at| self.amount(at)) else {
                    break;
                };
                total.months += span.months;
                total.days += span.days;
                total.secs += span.secs;
                start = from;
            }
            if start == i {
                if unit(self.w(i - 1)).is_some() {
                    // "birkaç gün sonra"
                    return Err(Miss::NoTime);
                }
                continue;
            }
            if !total.bounded() {
                return Err(Miss::Impossible);
            }
            let slot = if after { &mut delay } else { &mut before };
            if slot.replace(total).is_some() {
                return Err(Miss::Unsupported);
            }
            // "bayramdan bir hafta sonra" is not reckoned from now.
            let from = self.w(start.wrapping_sub(1));
            self.unsure |= ["dan", "den", "tan", "ten"]
                .iter()
                .any(|end| from.ends_with(end))
                && !["andan", "simdiden", "bugunden", "yeniden", "birden"].contains(&from);
            self.take(start..i + 1);
        }
        Ok((delay, before))
    }

    /// Takes the day, or the days a repeat comes on. One said before the clock, or a delay in days
    /// that was `spanned`, is the day; what follows is most likely about something else.
    fn days(&mut self, today: i64, spanned: bool) -> Result<(), Miss> {
        self.limit = self.clock_from().unwrap_or(usize::MAX);
        let first = self.days_said(today);
        let whole = self.limit == usize::MAX;
        self.limit = usize::MAX;
        let said = self.repeat || !self.open();
        if whole || (first.is_err() && first != Err(Miss::NoTime)) || (said && first.is_err()) {
            return first;
        }
        if !said && !spanned {
            return self.days_said(today);
        }
        // "yarından itibaren 17'de her gün" and "cuma 17'de her hafta" still say a repeat, but
        // "yarın 17'de her gün içtiğim ilacı" may not.
        if !self.repeat && self.every_day().is_ok() && self.repeat {
            let end = self.last_taken().unwrap_or_default();
            let from = ["itibaren", "baslayarak"];
            let bound = self.toks.iter().any(|t| from.contains(&t.word.as_str()));
            self.unsure |= !bound && !self.ends(end + 1);
        }
        Ok(())
    }

    fn days_said(&mut self, today: i64) -> Result<(), Miss> {
        self.year_day()?;
        self.written_day(true)?;
        if self.open() {
            self.near_day(today);
        }
        self.month_day(today)?;
        self.week_part();
        self.weekdays(today)?;
        self.every_day()?;
        // "24.7" may be anything, so it is a day only when no other is said.
        if !self.repeat {
            self.written_day(false)?;
        }
        self.odd_repeat()
    }

    /// Where the time on the clock surely starts: "17'de", "14:30", "saat 5".
    fn clock_from(&self) -> Option<usize> {
        (0..self.toks.len()).find_map(|i| {
            if self.w(i) == "saat" && self.number(i + 1).is_some() {
                return Some(i);
            }
            let num = self.number(i).filter(|n| n.value <= 24)?;
            // The end of "25.12'de" is no clock.
            let first = |n: &Num| n.value <= 24;
            if self.joined(i) && !self.number(i - 1).is_some_and(|n| first(&n)) {
                return None;
            }
            let minutes = self.joined(i + 1)
                && self.number(i + 1).is_some_and(|m| m.digits == 2)
                && self.raw[self.toks[i].at].contains(':');
            (num.case == Case::In || minutes).then_some(i)
        })
    }

    fn last_taken(&self) -> Option<usize> {
        self.toks.iter().rposition(|t| t.taken)
    }

    /// Whether nothing but asking words follows from `i` on.
    fn ends(&self, i: usize) -> bool {
        (i..self.toks.len()).all(|i| self.closing(i) || SET.contains(&self.w(i)))
    }

    fn open(&self) -> bool {
        matches!(self.day, Day::Open)
    }

    /// The month named at `i`, and whether in the genitive ("Aralık'ın").
    fn month_at(&self, i: usize) -> Option<(i64, bool)> {
        // Before a vowel the k is a ğ: "aralığa".
        let word = self
            .w(i)
            .replace("aralig", "aralik")
            .replace("ocag", "ocak");
        MONTHS.iter().zip(1..).find_map(|(name, month)| {
            let end = word.strip_prefix(name)?;
            let of = end == "in" || end == "un";
            (of || case(end).is_some()).then_some((month, of))
        })
    }

    /// "25 Aralık'ta", "25 Aralık 2027 cuma günü", "Aralık'ın 25'inde", "mart ayının 5'i"
    fn year_day(&mut self) -> Result<(), Miss> {
        for i in 0..self.toks.len() {
            let (month, day, mut end) = if let Some((month, of)) = self.month_at(i) {
                let at = match self.w(i + 1) {
                    "ayinin" => i + 2,
                    _ if of => i + 1,
                    _ => continue,
                };
                let Some(num) = self.number(at) else {
                    continue;
                };
                (month, num.value, at + num.len)
            } else if let Some(num) = self.number(i).filter(|n| n.case == Case::Bare)
                && let Some((month, _)) = self.month_at(i + num.len)
            {
                (month, num.value, i + num.len + 1)
            } else {
                continue;
            };
            if !(1..=month_len(2024, month)).contains(&day) {
                return Err(Miss::Impossible);
            }
            self.day = Day::Next(Every::Year(month as u8, day as u8));
            if let Some(year) = self.number(end)
                && year.digits == 4
                && year.value >= 2000
            {
                let certain = day_number(year.value, month, day);
                self.day = Day::On(certain.ok_or(Miss::Impossible)?);
                end += year.len;
            }
            if let Some((_, len, _)) = self.weekday_at(end) {
                end += len;
            }
            self.take(i..end);
            return Ok(());
        }
        Ok(())
    }

    /// With the year `full`, "25.12.2026'da"; else "25/12", "25.12'de", and "5.12" when the
    /// sentence has a time besides. "18.2" is a version or an amount.
    fn written_day(&mut self, full: bool) -> Result<(), Miss> {
        if !self.open() {
            return Ok(());
        }
        for i in 0..self.toks.len() {
            let short = |n: &Num| n.len == 1 && (1..=2).contains(&n.digits);
            if self.joined(i) || !self.joined(i + 1) || self.w(i.wrapping_sub(1)) == "saat" {
                continue;
            }
            let (Some(day), Some(month)) = (
                self.number(i).filter(|n| short(n) && n.case == Case::Bare),
                self.number(i + 1).filter(|n| (1..=2).contains(&n.digits)),
            ) else {
                continue;
            };
            let mark = self.raw[self.toks[i].at]
                .trim_start_matches(|c: char| !c.is_ascii_digit())
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .chars()
                .next();
            if !matches!(mark, Some('.' | '/')) {
                continue;
            }
            let year = self.number(i + 2).filter(|_| self.joined(i + 2));
            let valid = (1..=12).contains(&month.value)
                && (1..=month_len(2024, month.value)).contains(&day.value);
            let long = year.as_ref().is_some_and(|y| y.digits == 4);
            if full != year.is_some() || !(valid || long) {
                continue;
            }
            let mut end = i + 1 + month.len;
            if let Some(year) = year {
                let year_said = match year.digits {
                    4 => year.value,
                    2 => 2000 + year.value,
                    _ => continue,
                };
                let certain = day_number(year_said, month.value, day.value);
                self.day = Day::On(certain.ok_or(Miss::Impossible)?);
                end = i + 2 + year.len;
            } else {
                let timed = (0..self.toks.len()).any(|j| {
                    self.toks[j].at != self.toks[i].at
                        && self.number(j).is_some_and(|n| {
                            n.case == Case::In || self.w(j.wrapping_sub(1)) == "saat"
                        })
                });
                if !(timed || day.value > 24) || !(month.digits == 2 || month.case == Case::In) {
                    continue;
                }
                self.day = Day::Next(Every::Year(month.value as u8, day.value as u8));
                // "1/2" may be a half, and "5.12" twelve past five.
                self.unsure |= mark == Some('/') || day.value <= 12 || month.digits == 1;
            }
            if let Some((_, len, _)) = self.weekday_at(end) {
                end += len;
            }
            self.take(i..end);
            return Ok(());
        }
        Ok(())
    }

    /// "ayın 15'inde", "her ayın 3'ü", "gelecek ayın 5'inde", "ay sonunda", "15'inde"
    fn month_day(&mut self, today: i64) -> Result<(), Miss> {
        if !self.open() {
            return Ok(());
        }
        for i in 0..self.toks.len() {
            let mut end = i + 1;
            let (day, last) = match self.w(i) {
                word @ ("ay" | "ayin") => {
                    let whole = word == "ayin";
                    let next = self.w(end);
                    let named = self.w(end + 1).starts_with("gun");
                    if ["sonu", "sonunda", "sonuna"].contains(&next) {
                        end += 1;
                        (31, true)
                    } else if ["basi", "basinda", "basina"].contains(&next) {
                        end += 1;
                        (1, false)
                    } else if whole && named && (next == "son" || next == "ilk") {
                        end += 2;
                        (if next == "son" { 31 } else { 1 }, next == "son")
                    } else if whole
                        && ["ilk", "son", "birinci", "ikinci", "ucuncu", "dorduncu"].contains(&next)
                        && WEEKDAYS.iter().any(|day| is_form(self.w(end + 1), day))
                    {
                        return Err(Miss::Unsupported);
                    } else if let Some(num) = self.number(end)
                        && (whole || num.case == Case::Of)
                        && num.case != Case::From
                    {
                        end += num.len;
                        (num.value, false)
                    } else {
                        continue;
                    }
                }
                _ => match self.number(i) {
                    // "2'sine" is two of them, and "sabahın 7'sinde" an hour.
                    Some(num)
                        if num.digits > 0
                            && num.case == Case::Of
                            && ["de", "da"]
                                .iter()
                                .any(|end| self.w(i + num.len - 1).ends_with(end))
                            && self.part_at(i.wrapping_sub(1)).is_none() =>
                    {
                        end = i + num.len;
                        (num.value, false)
                    }
                    _ => continue,
                },
            };
            if !(1..=31).contains(&day) {
                return Err(Miss::Impossible);
            }
            let head = self.w(i.wrapping_sub(1)).to_owned();
            let (year, month, _) = Wall::on(today, 0).date();
            let first = day_number(year, month, 1).unwrap_or(today);
            let within = |first: i64| {
                let (y, m, _) = Wall::on(first, 0).date();
                day_number(y, m, if last { month_len(y, m) } else { day }).ok_or(Miss::Impossible)
            };
            self.day = match head.as_str() {
                "her" => {
                    self.repeat = true;
                    Day::Next(Every::Month(day as u8))
                }
                "bu" => Day::On(within(first)?),
                head if NEXT.contains(&head) => Day::On(within(add_months(first, 1))?),
                _ if last => Day::On(within(first)?),
                _ => Day::Next(Every::Month(day as u8)),
            };
            let headed = head == "her" || head == "bu" || NEXT.contains(&head.as_str());
            self.take(i - usize::from(headed)..end);
            return Ok(());
        }
        Ok(())
    }

    /// "bugün", "yarın", "öbür gün", "haftaya cuma", "bu akşam"
    fn near_day(&mut self, today: i64) {
        for i in 0..self.toks.len() {
            let next = self.w(i + 1);
            let (mut day, mut end) = match self.w(i) {
                "bugun" => (today, i + 1),
                "bu" if next == "gun" => (today, i + 2),
                "bu" => match self.part_at(i + 1) {
                    // The night goes on past midnight, so the next such hour is the one.
                    Some((Part::Night | Part::Midnight, ..)) => {
                        self.take(i..i + 1);
                        return;
                    }
                    Some(_) => (today, i + 1),
                    None => continue,
                },
                "yarin" if next == "degil" && ["obur", "obursu"].contains(&self.w(i + 2)) => {
                    (today + 2, i + 4)
                }
                "yarin" | "yarina" => {
                    self.tomorrow = true;
                    (today + 1, i + 1)
                }
                "yarindan" if next == "itibaren" || next == "baslayarak" => (today + 1, i + 2),
                "yarindan" if next == "sonra" => (today + 2, i + 2),
                "yarindan" if next == "sonraki" => (today + 2, i + 3),
                // Not "öbürsü günkü sınavı".
                "obur" | "obursu" if next.starts_with("gun") && !next.starts_with("gunku") => {
                    (today + 2, i + 2)
                }
                "oburgun" => (today + 2, i + 1),
                "haftaya" => (today + 7, i + 1),
                word if NEXT.contains(&word) && next == "hafta" => (today + 7, i + 2),
                _ => continue,
            };
            if day == today + 7 {
                if self.w(end).starts_with("sonu") {
                    (day, end) = (monday(day) + 5, end + 1);
                } else if let Some((weekday, len, _)) = self.weekday_at(end) {
                    (day, end) = (monday(day) + weekday, end + len);
                } else if self.w(end) == "bugun" {
                    end += 1;
                }
            }
            self.day = Day::On(day);
            self.take(i..end.min(self.toks.len()));
            return;
        }
    }

    /// "hafta içi", "hafta sonu", "hafta sonları"
    fn week_part(&mut self) {
        for i in 0..self.toks.len() {
            let word = self.w(i);
            let (end, len) = match word.strip_prefix("hafta") {
                Some("") => (self.w(i + 1), 2),
                Some(end) => (end, 1),
                None => continue,
            };
            let head = self.w(i.wrapping_sub(1));
            let (mask, repeat) = match end {
                "ici" | "icleri" if head != "bu" => (0x1F, true),
                "sonu" | "sonunda" | "sonuna" => (0x60, head == "her"),
                "sonlari" | "sonlarinda" => (0x60, true),
                _ => continue,
            };
            if !self.open() {
                return;
            }
            let headed = head == "bu" || head == "her";
            let except = EXCEPT.contains(&self.w(i + len));
            self.day = Day::Next(Every::Days(if except { !mask & 0x7F } else { mask }));
            // Without a "her" it is not said that it comes again.
            self.unsure |= except && !self.toks.iter().any(|t| t.word.starts_with("her"));
            // One of its two days is only a pick.
            self.unsure |= mask == 0x60 && !repeat && !except;
            self.repeat |= repeat || except;
            self.take(i - usize::from(headed)..i + len + usize::from(except));
            return;
        }
    }

    /// The day of the week at `i`, how many words it takes and whether it is a plural.
    fn weekday_at(&self, i: usize) -> Option<(i64, usize, bool)> {
        let word = self.w(i);
        let (day, plural) = WEEKDAYS.iter().zip(0..).find_map(|(name, day)| {
            let end = word.strip_prefix(name)?;
            let plural = end == "lari" || end == "leri";
            (plural || ["", "a", "e", "ya", "ye"].contains(&end)).then_some((day, plural))
        })?;
        Some(match self.w(i + 1) {
            "gunu" | "gunune" | "gun" => (day, 2, false),
            "gunleri" => (day, 2, true),
            _ => (day, 1, plural),
        })
    }

    /// "cuma günü", "her pazartesi ve çarşamba", "cumaları"
    fn weekdays(&mut self, today: i64) -> Result<(), Miss> {
        if !self.open() {
            return Ok(());
        }
        for i in 0..self.toks.len() {
            // "geçen cuma" is over; see [`Self::past`].
            let head = self.w(i.wrapping_sub(1));
            if head == "gecen" {
                continue;
            }
            let (mut mask, mut count, mut plural, mut end) = (0u8, 0, false, i);
            while let Some((day, len, many)) =
                self.weekday_at(end + usize::from(count > 0 && self.w(end) == "ve"))
            {
                end += len + usize::from(count > 0 && self.w(end) == "ve");
                mask |= 1 << day;
                plural |= many;
                count += 1;
            }
            if count == 0 {
                continue;
            }
            // "her hafta cuma", "bu hafta cuma"
            let week = self.w(i.wrapping_sub(2));
            let weekly = head == "hafta" && (week == "her" || week == "bu");
            let except = EXCEPT.contains(&self.w(end));
            let repeat = plural || head == "her" || (weekly && week == "her") || except;
            if mask.count_ones() > 1 && !repeat {
                return Err(Miss::Unsupported);
            }
            let start = if weekly {
                i - 2
            } else if head == "her" || head == "bu" || NEXT.contains(&head) {
                i - 1
            } else {
                i
            };
            let next = NEXT.contains(&head);
            if except {
                (mask, end) = (!mask & 0x7F, end + 1);
                self.unsure |= !self.toks.iter().any(|t| t.word.starts_with("her"));
            }
            self.day = Day::Next(Every::Days(mask));
            self.repeat |= repeat;
            // "gelecek salı", said on a Tuesday, is not today.
            if !repeat && next && mask >> weekday(today) & 1 == 1 {
                self.day = Day::On(today + 7);
            }
            if !NAMED.iter().any(|n| self.w(end).starts_with(n)) {
                self.take(start..end);
            }
            return Ok(());
        }
        Ok(())
    }

    /// "her gün", "her sabah", and "her hafta", "her ay", "her yıl" with their day elsewhere.
    fn every_day(&mut self) -> Result<(), Miss> {
        for i in 0..self.toks.len() {
            let next = self.w(i + 1);
            let len = match self.w(i) {
                "hergun" => 1,
                "her" if next == "gun" => 2,
                "her" if self.part_at(i + 1).is_some() => 1,
                // "her 25 Aralık'ta"
                "her" if self.taken(i + 1) && !self.open() => 1,
                "her" => {
                    let fits = match next {
                        "hafta" => matches!(self.day, Day::Next(Every::Days(_))),
                        "ay" | "ayin" => matches!(self.day, Day::Next(Every::Month(_))),
                        "yil" | "sene" => matches!(self.day, Day::Next(Every::Year(..))),
                        "saat" | "dakika" | "saniye" | "yarim" => return Err(Miss::Unsupported),
                        _ if self.number(i + 1).is_some() => return Err(Miss::Unsupported),
                        // "her şeyi", "her zaman"
                        _ => continue,
                    };
                    if !fits {
                        return Err(Miss::NoTime);
                    }
                    2
                }
                _ => continue,
            };
            // "her gün cuma 18'de" says two things.
            let daily = self.w(i) == "hergun" || next == "gun";
            self.unsure |=
                daily && matches!(self.day, Day::Next(Every::Days(mask)) if mask.count_ones() == 1);
            self.repeat = true;
            self.take(i..i + len);
            return Ok(());
        }
        Ok(())
    }

    /// Refuses the repeats there is no rule for, which would read as a plain hour: "iki saatte
    /// bir", "günde üç kez", "gün aşırı", "sabah akşam".
    fn odd_repeat(&self) -> Result<(), Miss> {
        const PER: &[&str] = &[
            "saniyede", "dakikada", "saatte", "gunde", "haftada", "ayda", "yilda", "senede",
        ];
        let odd = (0..self.toks.len()).any(|i| {
            let word = self.w(i);
            (PER.contains(&word) && self.number(i + 1).is_some())
                || word == "gunasiri"
                || matches!(
                    (word, self.w(i + 1)),
                    ("gun", "asiri") | ("ikide", "bir") | ("sabah", "aksam")
                )
        });
        if odd { Err(Miss::Unsupported) } else { Ok(()) }
    }

    /// The part of the day at `i`, how many words it takes and whether it is a plural.
    fn part_at(&self, i: usize) -> Option<(Part, usize, bool)> {
        let next = self.w(i.wrapping_add(1));
        Some(match self.w(i) {
            "ogleden" if next == "sonra" => (Part::Afternoon, 2, false),
            "ogleden" if next == "once" => (Part::Morning, 2, false),
            "sabaha" if next == "karsi" => (Part::Morning, 2, false),
            "aksam" if next == "ustu" || next == "uzeri" => (Part::Dusk, 2, false),
            "aksamustu" | "aksamuzeri" => (Part::Dusk, 1, false),
            "gece" if next.starts_with("yaris") => (Part::Midnight, 2, false),
            "geceyarisi" | "geceyarisinda" => (Part::Midnight, 1, false),
            "sabah" | "sabaha" | "sabahi" | "sabahin" | "sabahleyin" => (Part::Morning, 1, false),
            "ogle" | "oglen" | "ogleyin" | "oglene" | "ogleye" => (Part::Noon, 1, false),
            "aksam" | "aksama" | "aksami" | "aksamin" | "aksamleyin" => (Part::Evening, 1, false),
            "gece" | "geceye" | "gecesi" | "gecenin" | "geceleyin" => (Part::Night, 1, false),
            "sabahlari" => (Part::Morning, 1, true),
            "oglenleri" => (Part::Noon, 1, true),
            "aksamlari" => (Part::Evening, 1, true),
            "geceleri" => (Part::Night, 1, true),
            _ => return None,
        })
    }

    /// Takes the time on the clock.
    fn clock(&mut self, asked: bool) -> Result<Option<Clock>, Miss> {
        for i in 0..self.toks.len() {
            if let Some((clock, range)) = self.past_or_to(i) {
                self.clock_at = Some(i);
                self.take(range);
                return Ok(Some(clock));
            }
        }
        // "10-15 arası kişiye" may be no time, so any other clock goes first.
        let mut ranged = None;
        for i in 0..self.toks.len() {
            let saat = self.w(i) == "saat";
            let at = i + usize::from(saat);
            // "saat yarımda" is half past twelve.
            if self.w(at) == "yarimda" {
                self.clock_at = Some(i);
                self.take(i..at + 1);
                return Ok(Some(Clock {
                    hour: 12,
                    minutes: 30,
                    open: true,
                }));
            }
            let Some(num) = self.number(at) else {
                continue;
            };
            // The end of "25:00'te" is no hour of its own.
            if self.joined(at) && self.number(at - 1).is_some() {
                continue;
            }
            let part = self.part_at(i.wrapping_sub(1)).is_some();
            let (mut end, mut last, mut minutes) = (at + num.len, num.case, 0);
            let (mut half, mut colon, mut dot) = (false, false, false);
            // "16-17 arası" is two hours, "8-30 arası" is one with its minutes.
            let second = self.number(end).filter(|m| {
                let hours = m.value <= 24 && m.case == Case::Bare && self.dashed(end);
                last == Case::Bare
                    && num.value <= 24
                    && hours
                    && self.w(end + m.len).starts_with("aras")
            });
            let range = second.is_some();
            if let Some(m) = second
                && !saat
            {
                // "toplantımı 16-17 arası hatırlat": only the asking follows it.
                if part || self.taken(i.wrapping_sub(1)) || self.ends(end + m.len + 1) {
                    ranged = ranged.or(Some((i, num.value, self.w(at).starts_with('0'))));
                }
                continue;
            }
            if last == Case::Bare && !range {
                let half_end = ["bucuk", "bucug"]
                    .iter()
                    .find_map(|b| case(self.w(end).strip_prefix(b)?));
                if let Some(case) = half_end {
                    (half, minutes, last) = (true, 30, case);
                    end += 1;
                } else if let Some(m) = self.number(end)
                    && m.value < 60
                    && m.case != Case::Of
                {
                    let joined = self.joined(end) && m.digits == 2;
                    // "saat dokuz otuz", "10 30'da", "16 05'te", but not "17 05 numaralı"
                    let name = self.w(end + m.len).starts_with("numara");
                    let apart = !self.joined(end)
                        && (m.value >= 10 || m.digits == 2 && !name)
                        && (saat || part || m.case == Case::In)
                        && (m.case != Case::Bare || unit(self.w(end + m.len)).is_none());
                    if joined || apart {
                        colon = joined && self.raw[self.toks[end].at].contains(':');
                        dot = joined && !colon;
                        // "15-20 kişi gelir"
                        self.unsure |= dot
                            && !saat
                            && m.value <= 24
                            && m.case == Case::Bare
                            && self.dashed(end)
                            && !self.closing(end + m.len);
                        (minutes, last) = (m.value, m.case);
                        end += m.len;
                    }
                }
            }
            // "3 saat 10 dakika çalış" names no time.
            if last == Case::Bare && unit(self.w(end)).is_some() {
                continue;
            }
            let near = self.taken(i.wrapping_sub(1));
            // "ona" is "to her" as well, and "birine" "to someone".
            let someone = self.w(at) == "birine";
            let to =
                last == Case::To && !someone && (num.digits > 0 || num.value != 10 || minutes > 0);
            // "yarın bir hatırlat": just remind.
            let closing = self.closing(end) && (num.digits > 0 || num.value > 1 || half);
            // "10'dan 12'ye kadar", "10 ile 12 arası"
            let until = match last {
                Case::From => self.number(end).is_some_and(|n| n.case == Case::To),
                _ => (part || near) && self.w(end) == "ile" && self.number(end + 1).is_some(),
            };
            let fits = saat
                || colon
                || until
                || last == Case::In
                || ABOUT.contains(&self.w(end))
                || (part && !someone && (half || matches!(last, Case::To | Case::Of) || closing))
                || (near && (half || dot || to || closing))
                || (asked && to);
            if !fits {
                continue;
            }
            if num.value > 24 {
                if saat && last != Case::Bare {
                    return Err(Miss::Impossible);
                }
                continue;
            }
            let zero = self.w(at).starts_with('0');
            // "15.10'da" may be a day in October.
            self.unsure |= dot && !saat && (1..=12).contains(&minutes);
            self.take(i..end);
            self.clock_at = Some(i);
            return Ok(Some(Clock {
                hour: num.value,
                minutes,
                open: (1..=12).contains(&num.value) && !zero,
            }));
        }
        let Some((i, hour, zero)) = ranged else {
            return Ok(None);
        };
        self.unsure = true;
        self.take(i..i + 1);
        self.clock_at = Some(i);
        Ok(Some(Clock {
            hour,
            minutes: 0,
            open: (1..=12).contains(&hour) && !zero,
        }))
    }

    /// "10'u çeyrek geçe", "yediye beş kala" at `i`.
    fn past_or_to(&self, i: usize) -> Option<(Clock, Range<usize>)> {
        let saat = self.w(i) == "saat";
        let at = i + usize::from(saat);
        let hour = self.number(at).filter(|n| (1..=24).contains(&n.value))?;
        let ended = matches!(hour.case, Case::To | Case::The);
        if !ended && (hour.case != Case::Bare || hour.digits == 0) {
            return None;
        }
        let mut end = at + hour.len;
        let minutes = if self.w(end) == "ceyrek" {
            end += 1;
            15
        } else {
            let num = self
                .number(end)
                .filter(|n| n.case == Case::Bare && (1..60).contains(&n.value))?;
            end += num.len;
            num.value
        };
        end += usize::from(self.w(end) == "dakika");
        let minutes = match self.w(end) {
            "geçe" => minutes,
            // Written without its mark.
            "gece" | "geceye" | "gecede" if hour.case == Case::The => minutes,
            "kala" => -minutes,
            _ => return None,
        };
        let clock = Clock {
            hour: hour.value,
            minutes,
            open: hour.value <= 12,
        };
        Some((clock, i..end + 1))
    }

    /// Takes the part of the day that goes with the time, and says whether it stands next to it.
    /// One that stands elsewhere is most likely a name ("akşam yemeğini 7'de hatırlat"): it
    /// still tells which 7, but stays in the text.
    fn part(&mut self, clock: Option<Clock>) -> Option<(Part, bool)> {
        let parts: Vec<_> = (0..self.toks.len())
            .filter_map(|i| {
                self.part_at(i)
                    .map(|(part, len, many)| (i, part, len, many))
            })
            // "yarın 17:00'de akşam yemeğini": the evening is no part of the time.
            .filter(|(i, _, len, _)| {
                !(self.dated && self.end.is_some_and(|end| *i > end)) || self.ends(i + len)
            })
            .collect();
        let near = |i: usize, len: usize| self.taken(i.wrapping_sub(1)) || self.taken(i + len);
        let &(i, part, len, many) = parts
            .iter()
            .find(|(i, _, len, _)| near(*i, *len))
            .or(parts.first())?;
        let near = near(i, len);
        self.repeat |= many;
        let name = NAMED.iter().any(|n| self.w(i + len).starts_with(n));
        // "akşam 1'de" is past midnight, but "1'de akşam yemeğini" and "akşam için 3'te" are not,
        // nor is a day of the month that would become the next one.
        let before = self.clock_at == Some(i + len) || clock.is_some_and(|c| c.hour == 0);
        let dated = matches!(self.day, Day::Next(Every::Month(_) | Every::Year(..)));
        let late = !name && before && !(self.repeat && dated);
        let part = if part == Part::Evening && !late {
            Part::Dusk
        } else {
            part
        };
        let near = near || clock.is_none();
        if near && !name {
            self.take(i..i + len);
        }
        Some((part, near))
    }

    /// Takes the small words that follow a time.
    fn trail(&mut self) -> Result<(), Miss> {
        for i in 0..self.toks.len() {
            let after = self.taken(i.wrapping_sub(1));
            let word = self.w(i);
            // "cumaya kadar her gün", "cumadan itibaren her gün": a repeat has no such bounds.
            // "10'dan 12'ye kadar" and "gelene kadar" are the text.
            let day = word == "kadar" && self.until_day(i);
            let until = word == "kadar" && after || day && self.ends(i + 1);
            let bound = word == "itibaren" || word == "boyunca" || until;
            if self.repeat && bound {
                return Err(Miss::Unsupported);
            }
            // "saat sabahın 5'inde"
            let ahead = word == "saat" && self.taken(i + 1);
            if ahead || (after && (TRAIL.contains(&word) || ABOUT.contains(&word))) {
                self.take(i..i + 1);
                continue;
            }
            let and = match word {
                "ve" | "veya" | "yada" => 1,
                "ya" if self.w(i + 1) == "da" => 2,
                _ => 0,
            };
            // "her gün 16'da cumaya kadar ilaç"
            self.unsure |= self.repeat && day;
            if and == 0 {
                continue;
            }
            // "9'da ve 21'de", "9'da veya 10'da"
            if after && self.number(i + and).is_some_and(|n| n.case == Case::In) {
                return Err(Miss::Unsupported);
            }
            // "her gün 9 ve 21'de", but not "salon 3 ve 16'da"
            let hour = |at: &usize| {
                let hour = |n: Num| n.case == Case::Bare && n.value <= 24 && at + n.len == i;
                self.number(*at).is_some_and(hour)
            };
            if self.clock_at == Some(i + and)
                && let Some(at) = (0..i).find(hour)
            {
                let first = at == 0 || self.taken(at - 1);
                if first && self.repeat {
                    return Err(Miss::Unsupported);
                }
                // "ilacı 9 ve 21'de", "9, 15 ve 21'de"; and a dose lost from "her gün ilaç 9 ve
                // 21'de" is worse than a question about "salon 3".
                self.unsure |= first
                    || self.repeat
                    || self.w(at - 1).ends_with(['i', 'u'])
                    || self.number(at - 1).is_some();
            }
        }
        Ok(())
    }

    /// Whether the "kadar" at `i` follows a day that is said after the clock: "cumaya kadar",
    /// "1 Mart'a kadar", "ay sonuna kadar", "ayın 15'ine kadar".
    fn until_day(&self, i: usize) -> bool {
        let named = |at: usize| self.weekday_at(at).is_some() || self.month_at(at).is_some();
        self.clock_at.is_some_and(|clock| {
            (i.saturating_sub(2).max(clock + 1)..i).any(named)
                || i > clock + 1 && ["sonuna", "basina"].contains(&self.w(i - 1))
                || (clock + 1..i).any(|at| {
                    let day = |n: Num| at + 1 + n.len == i && matches!(n.case, Case::To | Case::Of);
                    self.w(at) == "ayin" && self.number(at + 1).is_some_and(day)
                })
        })
    }

    /// Whether the time is one gone by: "dün", "geçen cuma saat 9'da". With another time in the
    /// sentence, "dün aldığım ilacı 8'de hatırlat" is not.
    fn past(&self, timed: bool) -> bool {
        (0..self.toks.len()).any(|i| {
            let len = match self.w(i) {
                "dun" => 1,
                "gecen" if unit(self.w(i + 1)).is_some() || self.weekday_at(i + 1).is_some() => 2,
                _ => return false,
            };
            !timed || self.taken(i + len)
        })
    }

    /// Whether words are left that change the time in a way that was not read: "geçe" or "kala"
    /// without its hour, "seneye", "gelecek ay", "3 gün içinde", "ertesi gün".
    fn vague(&self) -> bool {
        (0..self.toks.len()).any(|i| {
            if self.in_text(i) && !["geçe", "kala"].contains(&self.w(i)) {
                return false;
            }
            let next = self.w(i + 1);
            match self.w(i) {
                "geçe" | "kala" | "seneye" | "ertesi" => true,
                word if NEXT.contains(&word) => {
                    ["ay", "ayda", "yil", "yilda", "sene", "senede"].contains(&next)
                }
                word => {
                    unit(word).is_some()
                        && next == "icinde"
                        && self.number(i.wrapping_sub(1)).is_some()
                }
            }
        })
    }

    /// Whether the word at `i` comes after both the day and the clock and more follows it, so that
    /// it is about what to remind of: "yarın 17:00'de pazar alışverişini hatırlat".
    fn in_text(&self, i: usize) -> bool {
        let next = i + 1 + usize::from(self.w(i + 1).starts_with("gun"));
        self.dated && self.end.is_some_and(|end| i > end) && !self.ends(next)
    }

    /// Whether the day that ends at `day` may only be the name of something: "25 Aralık
    /// partisini", or, once the clock was said, "17:00'de 25 Aralık parti hazırlığını".
    fn in_name(&self, day: usize) -> bool {
        const PARTS: &[&str] = &["haftasonu", "haftaici", "sonu", "basi", "ici"];
        let (last, next) = (&self.toks[day], self.w(day + 1));
        let bare = [&WEEKDAYS[..], &MONTHS, PARTS]
            .iter()
            .any(|names| names.contains(&last.word.as_str()))
            || last.word.bytes().all(|b| b.is_ascii_digit());
        let belongs = next.len() > 4
            && !["bun", "sun", "gun"].iter().any(|w| next.starts_with(w))
            && OF_NAME.iter().any(|end| next.ends_with(end));
        let after = self.clock_at.is_some_and(|clock| clock < day);
        // "17'de yarın için bavul hazırlamayı" may well be today.
        if after && next == "icin" {
            return true;
        }
        let clock = after && !self.ends(day + 1);
        !self.repeat && bare && !next.is_empty() && (belongs || clock)
    }

    /// Whether "yılbaşında", "yıl sonu" or "haftabaşı" at `i` is the day meant, and not only part
    /// of a name as in "yılbaşı hediyelerini".
    fn far_day(&self, i: usize) -> bool {
        const LONG: &[&str] = &["yil", "yilin", "sene", "senenin"];
        const ONE: &[&str] = &["yilson", "yilbas", "ayson", "aybas", "haftabas"];
        let edge = |word: &str| word.starts_with("sonu") || word.starts_with("basi");
        let last = if LONG.contains(&self.w(i)) && edge(self.w(i + 1)) {
            i + 1
        } else if ONE.iter().any(|name| self.w(i).starts_with(name)) {
            i
        } else {
            return false;
        };
        let Some(clock) = self.clock_at else {
            return false;
        };
        let after = i > clock;
        let on = !after && self.w(last).ends_with("nda");
        !self.dated && (on || !after && self.taken(last + 1) || after && self.ends(last + 1))
    }

    /// Whether a word about a day, a time or a "not" is left that nothing was made of, so that
    /// another moment may be meant than the one found. After the day and the clock most such
    /// words belong to the text; after the clock alone, those that name no day.
    fn left_over(&self) -> bool {
        (0..self.toks.len()).any(|i| {
            let word = self.w(i);
            let after = self.end.is_some_and(|end| i > end) && !self.ends(i + 1);
            let day = [&WEEKDAYS[..], &MONTHS, DAYS]
                .iter()
                .any(|names| names.iter().any(|name| is_form(word, name)));
            if CHANGES.contains(&word) {
                return true;
            }
            if word == "her" {
                let next = self.w(i + 1);
                return unit(next).is_some()
                    || self.part_at(i + 1).is_some()
                    || self.weekday_at(i + 1).is_some();
            }
            if day {
                // "öbürsü günkü sınavı" tells which one.
                let told = word.starts_with("obur") && self.w(i + 1).starts_with("gunku");
                return !told && !self.in_text(i);
            }
            // "yarın toplantı var bu akşam 8'de"
            if word == "bu" {
                let next = self.toks.get(i + 1).filter(|t| t.taken);
                let parts = ["sabah", "ogle", "aksam", "gece"];
                return next.is_some_and(|t| parts.iter().any(|part| t.word.starts_with(part)));
            }
            if self.far_day(i) {
                return true;
            }
            if ORDER.contains(&word) {
                // "17:00'den sonra"
                return !after || self.end.is_some_and(|end| i == end + 1);
            }
            if TIMED.contains(&word) {
                return !after;
            }
            let Some(num) = self.number(i) else {
                return false;
            };
            let digits = num.digits > 0;
            // "1 saat", but not "bir gün", nor "ona" and "onu".
            let clear = digits || (2..=24).contains(&num.value) && num.value != 10;
            let cased =
                matches!(num.case, Case::From | Case::To) || digits && num.case != Case::Bare;
            // "12.01", "14:30", but not "1,5".
            let split = digits
                && self.joined(i + 1)
                && self.w(i + 1).starts_with(|c: char| c.is_ascii_digit())
                && !self.raw[self.toks[i].at].contains(',');
            // Another time on the clock is never only text, but "18.2'de" is.
            let clock = clear && num.case == Case::In && !self.joined(i)
                || split && self.raw[self.toks[i].at].contains(':');
            clock || !after && (split || clear && (cased || unit(self.w(i + num.len)).is_some()))
        })
    }

    /// The first moment after `now` on the day said, `time` minutes after its midnight.
    fn first(&self, time: i64, now: i64, today: i64, zone: &Zone) -> Option<i64> {
        let at = |day: i64| zone.utc(Wall::on(day, time * 60));
        let every = match self.day {
            Day::On(day) => return Some(at(day)).filter(|t| *t > now),
            Day::Open => Every::DAY,
            Day::Next(every) => every,
        };
        // A time past midnight belongs to the day before.
        let mut day = today - 1;
        loop {
            day = every.day_from(day, false)?;
            if at(day) > now {
                return Some(at(day));
            }
            day += 1;
        }
    }

    fn said(
        self,
        moment: i64,
        repeat: Option<Repeat>,
        guessed: bool,
        claim: Claim,
        asked: bool,
        now: i64,
    ) -> Result<Said, Miss> {
        if moment <= now {
            return Err(Miss::Past);
        }
        if moment - now > MAX_AHEAD * DAY {
            return Err(Miss::Impossible);
        }
        Ok(Said {
            moment,
            repeat,
            text: self.text(asked),
            guessed: guessed || self.unsure || self.left_over(),
            claim,
        })
    }

    /// The words no time took, without the asking words at either end.
    fn text(&self, asked: bool) -> String {
        let mut left: Vec<(usize, &str)> = Vec::new();
        for (i, tok) in self.toks.iter().enumerate() {
            if !tok.taken && left.last().is_none_or(|(at, _)| *at != tok.at) {
                left.push((tok.at, self.w(i)));
            }
        }
        let (mut start, mut end) = (0, left.len());
        let (mut woken, mut alarm) = (false, false);
        while asked && start < end {
            let pair = end - start > 1;
            let (first, last) = (left[start].1, left[end - 1].1);
            let set = |noun: &str, verb: &str| {
                pair && SET.contains(&verb) && (ALARM.contains(&noun) || noun == "haber")
            };
            woken |= first.starts_with("uyandir") || last.starts_with("uyandir");
            if set(left[end.saturating_sub(2).max(start)].1, last) {
                alarm |= left[end - 2].1.starts_with("alarm");
                end -= 2;
            } else if set(first, left[(start + 1).min(end - 1)].1) {
                alarm |= first.starts_with("alarm");
                start += 2;
            } else if REMIND.contains(&last) || POLITE.contains(&last) {
                end -= 1;
            } else if REMIND.contains(&first) || POLITE.contains(&first) {
                start += 1;
            } else {
                break;
            }
        }
        let text = left[start..end]
            .iter()
            .map(|(at, _)| self.raw[*at])
            .collect::<Vec<_>>()
            .join(" ");
        let text = text.trim_matches(|c: char| ",.;:!?…-".contains(c) || c.is_whitespace());
        match (text.is_empty(), woken, alarm) {
            (true, true, _) => "uyanma vakti".to_owned(),
            (true, _, true) => "alarm".to_owned(),
            _ => text.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::tests::{berlin, istanbul, wall};

    /// Tuesday, 22 December 2026, 15:00.
    const NOW: (i64, i64, i64, i64, i64) = (2026, 12, 22, 15, 0);
    type At = (i64, i64, i64, i64, i64);

    fn said(text: &str, now: At) -> Result<Said, Miss> {
        let zone = istanbul();
        parse(
            text,
            zone.utc(wall(now.0, now.1, now.2, now.3, now.4)),
            &zone,
        )
    }

    fn check(now: At, cases: &[(&str, At, &str)]) {
        let zone = istanbul();
        for (text, at, rest) in cases {
            let found = said(text, now).map(|s| {
                let w = zone.wall(s.moment);
                let ((y, m, d), (h, min, _)) = (w.date(), w.clock());
                ((y, m, d, h, min), s.text)
            });
            assert_eq!(found, Ok((*at, (*rest).to_owned())), "{text:?}");
        }
    }

    #[test]
    fn someone_is_no_hour() {
        for (text, at, rest) in [
            (
                "yarın sabah birine mesaj atmayı hatırlat",
                (2026, 12, 23, 8, 0),
                "birine mesaj atmayı",
            ),
            (
                "yarın akşam birine yemek götürmeyi hatırlat",
                (2026, 12, 23, 19, 0),
                "birine yemek götürmeyi",
            ),
        ] {
            check(NOW, &[(text, at, rest)]);
            assert!(said(text, NOW).unwrap().guessed, "{text}");
        }
        // The hour itself keeps being one.
        check(
            NOW,
            &[("yarın gece bire film", (2026, 12, 24, 1, 0), "film")],
        );
    }

    #[test]
    fn today_s_small_hours_are_still_to_come_after_midnight() {
        let film = |now, at| check(now, &[("bugün gece 2'de film", at, "film")]);
        film((2026, 12, 23, 0, 30), (2026, 12, 23, 2, 0));
        film(NOW, (2026, 12, 23, 2, 0));
        film((2026, 12, 23, 2, 30), (2026, 12, 24, 2, 0));
    }

    #[test]
    fn telling_not_to_let_know_sets_nothing() {
        for text in [
            "yarın 10'da haber verme",
            "yarın 10'da toplantı için haber vermeyin lütfen",
        ] {
            assert_eq!(said(text, NOW).err(), Some(Miss::Negative), "{text}");
        }
        check(
            NOW,
            &[
                (
                    "yarın 10'da Ali'ye haber vermeyi hatırlat",
                    (2026, 12, 23, 10, 0),
                    "Ali'ye haber vermeyi",
                ),
                (
                    "yarın 10'da toplantıyı haber ver",
                    (2026, 12, 23, 10, 0),
                    "toplantıyı",
                ),
            ],
        );
    }

    /// What becomes of a sentence said on Wednesday, 23 December 2026, at 14:00.
    #[test]
    fn what_is_set_asked_and_refused() {
        let now = (2026, 12, 23, 14, 0);
        let zone = istanbul();
        // Set without a question: the day, the hour and what is to be done.
        let (today, tomorrow, friday) = ((12, 23), (12, 24), (12, 25));
        for (text, day, hour, rest) in [
            (
                "yarın 17:00'de akşam yemeğini hatırlat",
                tomorrow,
                17,
                "akşam yemeğini",
            ),
            (
                "yarın 17:00'de pazar alışverişini hatırlat",
                tomorrow,
                17,
                "pazar alışverişini",
            ),
            (
                "yarın 17:00'de cuma namazını hatırlat",
                tomorrow,
                17,
                "cuma namazını",
            ),
            (
                "yarın 17:00'de Salı'yı aramayı hatırlat",
                tomorrow,
                17,
                "Salı'yı aramayı",
            ),
            (
                "yarın 17:00'de Ocak faturasını hatırlat",
                tomorrow,
                17,
                "Ocak faturasını",
            ),
            (
                "yarın 17:00'de gelecek planlarını hatırlat",
                tomorrow,
                17,
                "gelecek planlarını",
            ),
            (
                "yarın 17:00'de gelecek ay planını hatırlat",
                tomorrow,
                17,
                "gelecek ay planını",
            ),
            (
                "yarın 17:00'de 3'e bölmeyi hatırlat",
                tomorrow,
                17,
                "3'e bölmeyi",
            ),
            (
                "yarın 17:00'de yemekten sonra ilaç hatırlat",
                tomorrow,
                17,
                "yemekten sonra ilaç",
            ),
            (
                "yarın 17:00'de toplantıdan önce aramayı hatırlat",
                tomorrow,
                17,
                "toplantıdan önce aramayı",
            ),
            (
                "yarın sabah 9'da sabah sporunu hatırlat",
                tomorrow,
                9,
                "sabah sporunu",
            ),
            (
                "yarın 17:00'de sabah sporunu hatırlat",
                tomorrow,
                17,
                "sabah sporunu",
            ),
            (
                "yarın 17:00'de 25 Aralık partisini hatırlat",
                tomorrow,
                17,
                "25 Aralık partisini",
            ),
            (
                "yarın 17:00'de 1 saat koşmayı hatırlat",
                tomorrow,
                17,
                "1 saat koşmayı",
            ),
            (
                "yarın saat 17'de 1.5 litre süt almayı hatırlat",
                tomorrow,
                17,
                "1.5 litre süt almayı",
            ),
            (
                "yarın 17:00'de 1,5 litre su almayı hatırlat",
                tomorrow,
                17,
                "1,5 litre su almayı",
            ),
            (
                "yarın 17:00'de Salih'i aramayı hatırlat",
                tomorrow,
                17,
                "Salih'i aramayı",
            ),
            (
                "yarın 17:00'de annemin doğum gününü hatırlat",
                tomorrow,
                17,
                "annemin doğum gününü",
            ),
            (
                "yarın 17:00'de onu 3 kişilik masaya almayı hatırlat",
                tomorrow,
                17,
                "onu 3 kişilik masaya almayı",
            ),
            (
                "saat 17'de iOS 18.2 güncellemesini hatırlat",
                today,
                17,
                "iOS 18.2 güncellemesini",
            ),
            (
                "17'de 15.6 inç laptopu almayı hatırlat",
                today,
                17,
                "15.6 inç laptopu almayı",
            ),
            ("17'de 3'e bölmeyi hatırlat", today, 17, "3'e bölmeyi"),
            ("17'de yarın hatırlat", tomorrow, 17, ""),
            (
                "Yarın için saat 17'de bavulu hatırlat",
                tomorrow,
                17,
                "bavulu",
            ),
            (
                "17'de yarın annemi aramayı hatırlat",
                tomorrow,
                17,
                "annemi aramayı",
            ),
            ("17:00'de cuma günü hatırlat", friday, 17, ""),
            (
                "17:00'de 25 Aralık'ta partiyi hatırlat",
                friday,
                17,
                "partiyi",
            ),
            ("25 Aralık 17:00'de partiyi hatırlat", friday, 17, "partiyi"),
            (
                "25 Aralık 17:00'de partisini hatırlat",
                friday,
                17,
                "partisini",
            ),
            (
                "25 Aralık günü 17:00'de partiyi hatırlat",
                friday,
                17,
                "partiyi",
            ),
            (
                "25.12'de saat 17'de partiyi hatırlat",
                friday,
                17,
                "partiyi",
            ),
            (
                "25.12.2026 cuma 17'de partiyi hatırlat",
                friday,
                17,
                "partiyi",
            ),
            (
                "cuma annemi 17:00'de aramayı hatırlat",
                friday,
                17,
                "annemi aramayı",
            ),
        ] {
            let found = said(text, now).unwrap_or_else(|e| panic!("{text:?} {e:?}"));
            let w = zone.wall(found.moment);
            let ((_, month, date), (h, m, _)) = (w.date(), w.clock());
            assert_eq!(((month, date), h, m), (day, hour, 0), "{text:?}");
            assert_eq!(
                (found.text.as_str(), found.guessed),
                (rest, false),
                "{text:?}"
            );
            assert_eq!(found.repeat, None, "{text:?}");
        }
        for (text, mask) in [
            ("her gün 17'de 24.7 siparişini hatırlat", 0x7F),
            ("her cuma 17'de pazar alışverişini hatırlat", 1 << 4),
            ("her cuma toplantısını 17'de hatırlat", 1 << 4),
            ("cuma 17'de her hafta hatırlat", 1 << 4),
            ("yarından itibaren 17'de her gün ilacı hatırlat", 0x7F),
        ] {
            let found = said(text, now).unwrap_or_else(|e| panic!("{text:?} {e:?}"));
            let every = found.repeat.map(|r| (r.every, r.hour));
            assert_eq!(every, Some((Every::Days(mask), 17)), "{text:?}");
            assert!(!found.guessed, "{text:?}");
        }
        // Asked about: a word may mean another moment.
        for text in [
            "yarın 10'daki toplantıdan 1 saat sonra hatırlat",
            "yarın 1 saat sonra hatırlat",
            "her gün 1 saat sonra hatırlat",
            "cuma günü yemekten 10 dakika sonra hatırlat",
            "yemekten 10 dakika sonra hatırlat",
            "akşam 8'de 10 dakika sonra çıkacağımı hatırlat",
            "yarın 3 gün sonra 15'te hatırlat",
            "bayramdan bir hafta sonra 17'de hatırlat",
            "bugün değil yarın saat 17'de hatırlat",
            "pazartesi değil salı 17'de hatırlat",
            "yarın saat 15'te değil 16'da hatırlat",
            "yarın 17:00'de değil hatırlat",
            "cumadan sonra 17:00'de hatırlat",
            "15 ocaktan önce saat 17'de hatırlat",
            "15 ocaktan sonra saat 17'de hatırlat",
            "yarın toplantıdan önce 17'de aramayı hatırlat",
            "yarın 17:00'den sonra hatırlat",
            "yarın 17:00'den önce aramayı hatırlat",
            "yarın saat 15'te olan toplantıyı 14'te hatırlat",
            "cuma raporunu yarın 17:00'de hatırlat",
            "yarın 17:00'de cuma hatırlat",
            "yarın 17:00'de cuma günü hatırlat",
            "15'te, 21'de hatırlat",
            "25-12 saat 22'de hatırlat",
            "1/2 saat 17'de hatırlat",
            "5.12 saat 17'de hatırlat",
            "5.1 saat 17'de hatırlat",
            "15.10'da hatırlat",
            "pazar hariç saat 18'de hatırlat",
            "her gün cuma 18'de hatırlat",
            "yarın 17'de her gün içtiğim ilacı hatırlat",
            // The day may only be the name of what it is about.
            "17:00'de 25 Aralık partisini hatırlat",
            "17:00'de 25 Aralık parti hazırlığını hatırlat",
            "17:00'de 25 Aralık 2026 toplantısını hatırlat",
            "17:00'de 25.12 faturasını hatırlat",
            "17:00'de cuma toplantısını hatırlat",
            "17:00'de pazar alışverişini hatırlat",
            "17'de yarın için bavul hazırlamayı hatırlat",
            "17'de cuma günü için bavul hazırlamayı hatırlat",
            "17:00'de cuma namazını hatırlat",
            "bu hafta sonu 15'te hatırlat",
            "17:00'de Ocak faturasını hatırlat",
            "17'de haftasonu planını hatırlat",
            "17'de hafta sonu planını hatırlat",
            "17'de ay sonu raporunu hatırlat",
            "25 Aralık partisini 17:00'de hatırlat",
            "cuma toplantısını 17:00'de hatırlat",
        ] {
            let found = said(text, now);
            assert!(
                found.as_ref().is_ok_and(|s| s.guessed),
                "{text:?} {found:?}"
            );
        }
        for (text, miss) in [
            ("ayın son cuması 15'te hatırlat", Miss::Unsupported),
            ("31.02.2027 saat 15'te hatırlat", Miss::Impossible),
            ("bugün 13:00'te hatırlat", Miss::Past),
            ("yarın 17:00'de hatırlatma", Miss::Negative),
        ] {
            assert_eq!(said(text, now), Err(miss), "{text:?}");
        }
        // A delay is its own whole time, and what else is said is the text.
        let tea = said("yarım saat sonra çayı kapatmayı hatırlat", now).unwrap();
        assert!(!tea.guessed);
    }

    #[test]
    fn days_left_out_and_dates_in_numbers() {
        let now = (2026, 12, 23, 14, 0);
        for (text, mask) in [
            ("pazar hariç her gün saat 18'de hatırlat", 0x3F),
            ("her gün pazar günü hariç 18'de hatırlat", 0x3F),
            ("cumartesi ve pazar hariç her gün 18'de hatırlat", 0x1F),
            ("hafta sonu hariç her gün 18'de hatırlat", 0x1F),
            ("hafta sonları hariç her akşam 6'da hatırlat", 0x1F),
        ] {
            let found = said(text, now).unwrap();
            let want = Repeat {
                every: Every::Days(mask),
                hour: 18,
                minute: 0,
            };
            assert_eq!(
                (found.repeat, found.guessed),
                (Some(want), false),
                "{text:?}"
            );
            assert_eq!(found.text, "", "{text:?}");
        }
        check(
            now,
            &[
                (
                    "12.01.2027 saat 15:00'te hatırlat",
                    (2027, 1, 12, 15, 0),
                    "",
                ),
                ("25.12 saat 22'de hatırlat", (2026, 12, 25, 22, 0), ""),
                ("25/12 saat 22'de hatırlat", (2026, 12, 25, 22, 0), ""),
                (
                    "25.12.2026'da saat 13'te ağacı hatırlat",
                    (2026, 12, 25, 13, 0),
                    "ağacı",
                ),
                ("5.12 saat 17'de hatırlat", (2027, 12, 5, 17, 0), ""),
                ("yarın 14.30'da hatırlat", (2026, 12, 24, 14, 30), ""),
            ],
        );
        assert!(
            !said("12.01.2027 saat 15:00'te hatırlat", now)
                .unwrap()
                .guessed
        );
        assert!(!said("25.12 saat 22'de hatırlat", now).unwrap().guessed);
    }

    #[test]
    fn the_sentences_of_the_brief() {
        check(
            NOW,
            &[
                (
                    "yarın saat 10'da toplantıyı hatırlat",
                    (2026, 12, 23, 10, 0),
                    "toplantıyı",
                ),
                (
                    "akşam 7 buçukta ilacımı hatırlat",
                    (2026, 12, 22, 19, 30),
                    "ilacımı",
                ),
                ("cuma günü 14:30'da dişçi", (2026, 12, 25, 14, 30), "dişçi"),
                ("her gün sabah 8'de su iç", (2026, 12, 23, 8, 0), "su iç"),
                (
                    "hafta içi her sabah 7'de uyandır",
                    (2026, 12, 23, 7, 0),
                    "uyanma vakti",
                ),
                ("3 gün sonra saat 9'da", (2026, 12, 25, 9, 0), ""),
                ("ayın 15'inde kira", (2027, 1, 15, 9, 0), "kira"),
                ("25 Aralık'ta", (2026, 12, 25, 9, 0), ""),
                (
                    "yarım saat sonra çayı kapat",
                    (2026, 12, 22, 15, 30),
                    "çayı kapat",
                ),
                ("öğlen", (2026, 12, 23, 12, 0), ""),
                ("gece yarısı", (2026, 12, 23, 0, 0), ""),
                ("on buçukta", (2026, 12, 22, 22, 30), ""),
            ],
        );
    }

    #[test]
    fn hours_and_minutes() {
        check(
            NOW,
            &[
                ("yarın 10'u çeyrek geçe ara", (2026, 12, 23, 10, 15), "ara"),
                ("yarın onu yirmi geçe ara", (2026, 12, 23, 10, 20), "ara"),
                ("yarın onu yirmi gece ara", (2026, 12, 23, 10, 20), "ara"),
                ("yarın 10u 5 geçe ara", (2026, 12, 23, 10, 5), "ara"),
                (
                    "yarın sabah dokuza çeyrek kala ara",
                    (2026, 12, 23, 8, 45),
                    "ara",
                ),
                (
                    "akşam 7'ye 10 dakika kala ara",
                    (2026, 12, 22, 18, 50),
                    "ara",
                ),
                (
                    "yarın öğlen bire on kala ara",
                    (2026, 12, 23, 12, 50),
                    "ara",
                ),
                ("gece 12'ye beş kala ara", (2026, 12, 22, 23, 55), "ara"),
                ("gece bire beş kala ara", (2026, 12, 23, 0, 55), "ara"),
                ("yarın saat dokuz otuzda ara", (2026, 12, 23, 9, 30), "ara"),
                (
                    "yarın saat dokuz kırk beşte ara",
                    (2026, 12, 23, 9, 45),
                    "ara",
                ),
                ("yarın on on beşte ara", (2026, 12, 23, 10, 15), "ara"),
                ("yarın on beşte ara", (2026, 12, 23, 15, 0), "ara"),
                ("yarın yirmi üçte ara", (2026, 12, 23, 23, 0), "ara"),
                ("yarın on bir buçukta ara", (2026, 12, 23, 11, 30), "ara"),
                ("yarın 14 30'da ara", (2026, 12, 23, 14, 30), "ara"),
                ("yarın 14.30'da ara", (2026, 12, 23, 14, 30), "ara"),
                (
                    "yarın 1430 kişi ara saat 9'da",
                    (2026, 12, 23, 9, 0),
                    "1430 kişi ara",
                ),
                ("yarın 14:30 ara", (2026, 12, 23, 14, 30), "ara"),
                ("yarın 09:05'te ara", (2026, 12, 23, 9, 5), "ara"),
                ("saat 00:30'da ara", (2026, 12, 23, 0, 30), "ara"),
                ("saat 24'te ara", (2026, 12, 23, 0, 0), "ara"),
                ("saat yarımda ara", (2026, 12, 23, 0, 30), "ara"),
                ("yarın saat yarımda ara", (2026, 12, 23, 12, 30), "ara"),
                ("yarın saat 10 gibi ara", (2026, 12, 23, 10, 0), "ara"),
                ("akşam 8 gibi ara", (2026, 12, 22, 20, 0), "ara"),
                ("yarın saat sabahın 5'inde ara", (2026, 12, 23, 5, 0), "ara"),
                ("saat akşam sekizde ara", (2026, 12, 22, 20, 0), "ara"),
                (
                    "yarın 10'dan 12'ye kadar toplantı",
                    (2026, 12, 23, 10, 0),
                    "12'ye kadar toplantı",
                ),
                (
                    "yarın 10 ile 12 arası toplantı",
                    (2026, 12, 23, 10, 0),
                    "ile 12 arası toplantı",
                ),
                ("yarın ona mesaj at", (2026, 12, 23, 9, 0), "ona mesaj at"),
                (
                    "yarın ona mesaj atmayı hatırlat",
                    (2026, 12, 23, 9, 0),
                    "ona mesaj atmayı",
                ),
                ("yarın 5 ekmek al", (2026, 12, 23, 9, 0), "5 ekmek al"),
                (
                    "yarın 2'sine mesaj at",
                    (2026, 12, 23, 9, 0),
                    "2'sine mesaj at",
                ),
                ("yarın sekiz hatırlat", (2026, 12, 23, 8, 0), ""),
                ("yarın bir hatırlat", (2026, 12, 23, 9, 0), "bir"),
                ("saat 16'da ara", (2026, 12, 22, 16, 0), "ara"),
                ("saat 14'te ara", (2026, 12, 23, 14, 0), "ara"),
            ],
        );
    }

    #[test]
    fn speech_recognition_habits() {
        check(
            NOW,
            &[
                (
                    "YARIN SAAT 10'DA IŞIKLARI DEĞİŞTİR",
                    (2026, 12, 23, 10, 0),
                    "IŞIKLARI DEĞİŞTİR",
                ),
                (
                    "yarın saat 10da toplantıyı hatırlat",
                    (2026, 12, 23, 10, 0),
                    "toplantıyı",
                ),
                (
                    "yarın saat 10 da toplantıyı hatırlat",
                    (2026, 12, 23, 10, 0),
                    "toplantıyı",
                ),
                (
                    "yarın saat on da toplantıyı hatırlat",
                    (2026, 12, 23, 10, 0),
                    "toplantıyı",
                ),
                (
                    "Yarın saat 10’da, toplantıyı hatırlat.",
                    (2026, 12, 23, 10, 0),
                    "toplantıyı",
                ),
                (
                    "yarin saat onda toplantiyi hatirlat",
                    (2026, 12, 23, 10, 0),
                    "toplantiyi",
                ),
                ("ayın 15 inde kira", (2027, 1, 15, 9, 0), "kira"),
                ("ayın on beşinde kira", (2027, 1, 15, 9, 0), "kira"),
                ("yirmi beş aralıkta parti", (2026, 12, 25, 9, 0), "parti"),
                ("25 aralıkta parti", (2026, 12, 25, 9, 0), "parti"),
                (
                    "Cumartesi günü saat 11'de Işık'ı ara",
                    (2026, 12, 26, 11, 0),
                    "Işık'ı ara",
                ),
                ("hergün sabah sekizde su iç", (2026, 12, 23, 8, 0), "su iç"),
                (
                    "haftaiçi her sabah yedide uyandır",
                    (2026, 12, 23, 7, 0),
                    "uyanma vakti",
                ),
            ],
        );
    }

    #[test]
    fn days() {
        check(
            NOW,
            &[
                ("bugün saat 18'de spor", (2026, 12, 22, 18, 0), "spor"),
                ("öbür gün saat 11'de spor", (2026, 12, 24, 11, 0), "spor"),
                (
                    "yarın değil öbür gün saat 11'de spor",
                    (2026, 12, 24, 11, 0),
                    "spor",
                ),
                (
                    "yarından sonra saat 11'de spor",
                    (2026, 12, 24, 11, 0),
                    "spor",
                ),
                ("salı 16:00'da spor", (2026, 12, 22, 16, 0), "spor"),
                ("salı 14:00'te spor", (2026, 12, 29, 14, 0), "spor"),
                ("pazara 11'de spor", (2026, 12, 27, 11, 0), "spor"),
                ("haftaya cuma 14:30'da spor", (2027, 1, 1, 14, 30), "spor"),
                ("haftaya saat 11'de spor", (2026, 12, 29, 11, 0), "spor"),
                (
                    "gelecek hafta pazartesi günü 11'de spor",
                    (2026, 12, 28, 11, 0),
                    "spor",
                ),
                ("önümüzdeki cuma 11'de spor", (2026, 12, 25, 11, 0), "spor"),
                ("bu hafta cuma 11'de spor", (2026, 12, 25, 11, 0), "spor"),
                (
                    "2 hafta sonra cuma günü 11'de spor",
                    (2027, 1, 8, 11, 0),
                    "spor",
                ),
                ("hafta sonu 11'de spor", (2026, 12, 26, 11, 0), "spor"),
                ("gelecek hafta sonu 11'de spor", (2027, 1, 2, 11, 0), "spor"),
                ("ayın 31'inde 11'de spor", (2026, 12, 31, 11, 0), "spor"),
                ("ay sonunda 11'de spor", (2026, 12, 31, 11, 0), "spor"),
                ("ayın 22'sinde 11'de spor", (2027, 1, 22, 11, 0), "spor"),
                ("ayın 22'sinde 16:00'da spor", (2026, 12, 22, 16, 0), "spor"),
                (
                    "gelecek ayın 5'inde 11'de spor",
                    (2027, 1, 5, 11, 0),
                    "spor",
                ),
                ("bu ayın 24'ünde 11'de spor", (2026, 12, 24, 11, 0), "spor"),
                ("1 ocakta 11'de spor", (2027, 1, 1, 11, 0), "spor"),
                ("20 Aralık'ta 11'de spor", (2027, 12, 20, 11, 0), "spor"),
                (
                    "25 Aralık 2027 cumartesi günü 11'de spor",
                    (2027, 12, 25, 11, 0),
                    "spor",
                ),
                ("25 Aralığa 11'de spor", (2026, 12, 25, 11, 0), "spor"),
                (
                    "Aralık'ın 25'inde 11'de spor",
                    (2026, 12, 25, 11, 0),
                    "spor",
                ),
                ("aralığın 25'inde 11'de spor", (2026, 12, 25, 11, 0), "spor"),
                ("mart ayının 5'inde 11'de spor", (2027, 3, 5, 11, 0), "spor"),
                ("29 Şubat'ta 11'de spor", (2028, 2, 29, 11, 0), "spor"),
                (
                    "cuma namazını 13'te hatırlat",
                    (2026, 12, 25, 13, 0),
                    "cuma namazını",
                ),
                (
                    "yarın cuma namazını 13'te hatırlat",
                    (2026, 12, 23, 13, 0),
                    "cuma namazını",
                ),
                (
                    "yarınki toplantıyı 18'de hatırlat",
                    (2026, 12, 22, 18, 0),
                    "yarınki toplantıyı",
                ),
            ],
        );
        // The 31st is not in November, so a day for one time waits for it.
        check(
            (2026, 11, 2, 9, 0),
            &[("ayın 31'inde kira", (2026, 12, 31, 9, 0), "kira")],
        );
        // Over the year's end, and to a leap day.
        check(
            (2027, 12, 31, 23, 30),
            &[
                ("yarın 9'da ara", (2028, 1, 1, 9, 0), "ara"),
                ("bir saat sonra ara", (2028, 1, 1, 0, 30), "ara"),
                ("2 ay sonra 9'da ara", (2028, 2, 29, 9, 0), "ara"),
            ],
        );
        check(
            (2028, 2, 28, 12, 0),
            &[("yarın 9'da ara", (2028, 2, 29, 9, 0), "ara")],
        );
    }

    #[test]
    fn parts_of_the_day() {
        check(
            NOW,
            &[
                ("bu akşam 8'de film", (2026, 12, 22, 20, 0), "film"),
                ("akşama film", (2026, 12, 22, 19, 0), "film"),
                ("akşam film", (2026, 12, 22, 19, 0), "film"),
                ("yarın akşam film", (2026, 12, 23, 19, 0), "film"),
                ("cuma akşamı saat 8'de film", (2026, 12, 25, 20, 0), "film"),
                (
                    "yarın öğleden sonra 3'te film",
                    (2026, 12, 23, 15, 0),
                    "film",
                ),
                ("yarın öğlen 1'de film", (2026, 12, 23, 13, 0), "film"),
                ("yarın öğlen film", (2026, 12, 23, 12, 0), "film"),
                ("yarın akşam üstü 5'te film", (2026, 12, 23, 17, 0), "film"),
                ("sabahın 7'sinde film", (2026, 12, 23, 7, 0), "film"),
                ("sabaha karşı 4'te film", (2026, 12, 23, 4, 0), "film"),
                ("gece 11'de film", (2026, 12, 22, 23, 0), "film"),
                ("gece 2'de film", (2026, 12, 23, 2, 0), "film"),
                ("gece 12'de film", (2026, 12, 23, 0, 0), "film"),
                ("bu gece 2'de film", (2026, 12, 23, 2, 0), "film"),
                ("yarın gece 2'de film", (2026, 12, 24, 2, 0), "film"),
                ("yarın gece yarısı film", (2026, 12, 24, 0, 0), "film"),
                ("akşam 19:45'te film", (2026, 12, 22, 19, 45), "film"),
                (
                    "7'de akşam yemeğini hatırlat",
                    (2026, 12, 22, 19, 0),
                    "akşam yemeğini",
                ),
                (
                    "akşam yemeğini 7'de hatırlat",
                    (2026, 12, 22, 19, 0),
                    "akşam yemeğini",
                ),
                (
                    "yarın 19:00'da akşam yemeği",
                    (2026, 12, 23, 19, 0),
                    "akşam yemeği",
                ),
            ],
        );
        // After midnight "gece 2'de" is still tonight.
        check(
            (2026, 12, 23, 0, 30),
            &[
                ("gece 2'de film", (2026, 12, 23, 2, 0), "film"),
                ("bu gece 2'de film", (2026, 12, 23, 2, 0), "film"),
            ],
        );
    }

    #[test]
    fn what_is_unsure_is_asked_about() {
        // Said after midnight, "yarın" may be the day just begun.
        for (hour, unsure) in [(1, true), (15, false)] {
            let found = said("yarın saat 22'de ara", (2026, 12, 23, hour, 0)).unwrap();
            assert_eq!(found.guessed, unsure);
        }
        // "gelecek salı", said on a Tuesday, is not today.
        check(
            NOW,
            &[
                ("gelecek salı 16:00'da spor", (2026, 12, 29, 16, 0), "spor"),
                (
                    "önümüzdeki salı 14:00'te spor",
                    (2026, 12, 29, 14, 0),
                    "spor",
                ),
                ("haftaya salı 16:00'da spor", (2026, 12, 29, 16, 0), "spor"),
            ],
        );
        for text in [
            "seneye 5 Mart'ta vergi",
            "gelecek yıl 5 Mart'ta vergi",
            "gelecek ay 10'da vergi",
            "3 gün içinde saat 9'da vergi",
            "ertesi gün saat 9'da vergi",
        ] {
            assert_eq!(said(text, NOW), Err(Miss::NoTime), "{text:?}");
        }
        assert_eq!(
            said("yarın 9'da veya 10'da ara", NOW),
            Err(Miss::Unsupported)
        );
        for text in [
            "yarın 9'da hatırlatmayın",
            "yarın 9'da hatırlatmanı istemiyorum",
            "yarın 9'da uyandırmasana",
        ] {
            assert_eq!(said(text, NOW), Err(Miss::Negative), "{text:?}");
        }
    }

    #[test]
    fn a_part_of_the_time_is_never_dropped_unsaid() {
        check(
            NOW,
            &[
                // The end of an evening is after midnight.
                ("yarın akşam 00:30'da film", (2026, 12, 24, 0, 30), "film"),
                ("cuma akşamı 00:00'da film", (2026, 12, 26, 0, 0), "film"),
                ("bu akşam 00:30'da film", (2026, 12, 23, 0, 30), "film"),
                ("akşam 1'de film", (2026, 12, 23, 1, 0), "film"),
                (
                    "akşam yemeğini yarın 00:30'da hatırlat",
                    (2026, 12, 23, 0, 30),
                    "akşam yemeğini",
                ),
                ("akşam 4'te film", (2026, 12, 22, 16, 0), "film"),
                // "kala" and "geçe" with the ending "alarm kur" asks for.
                (
                    "yarın sabah 7'ye çeyrek kalaya alarm kur",
                    (2026, 12, 23, 6, 45),
                    "alarm",
                ),
                (
                    "yarın sabah yediyi on geçeye alarm kur",
                    (2026, 12, 23, 7, 10),
                    "alarm",
                ),
                (
                    "yarın sabah yediyi on geceye alarm kur",
                    (2026, 12, 23, 7, 10),
                    "alarm",
                ),
                ("öbürsü gün 16'da ara", (2026, 12, 24, 16, 0), "ara"),
                (
                    "yarın değil öbürsü gün 16'da ara",
                    (2026, 12, 24, 16, 0),
                    "ara",
                ),
                ("16 00'da ara", (2026, 12, 22, 16, 0), "ara"),
                ("yarın 16 05'te ara", (2026, 12, 23, 16, 5), "ara"),
                (
                    "yarın 16-17 arası toplantıyı hatırlat",
                    (2026, 12, 23, 16, 0),
                    "16-17 arası toplantıyı",
                ),
                (
                    "yarın akşam 8-10 arası toplantıyı hatırlat",
                    (2026, 12, 23, 20, 0),
                    "8-10 arası toplantıyı",
                ),
                (
                    "10 yıl sonra pasaportu yenile",
                    (2036, 12, 22, 15, 0),
                    "pasaportu yenile",
                ),
                (
                    "üç çeyrek saat sonra fırına bak",
                    (2026, 12, 22, 15, 45),
                    "fırına bak",
                ),
            ],
        );
        for text in [
            "akşam 1'de film",
            "yarın toplantı var bu akşam 8'de hatırlat",
            "yılbaşında 16'da hatırlat",
            "yıl sonunda 16'da hatırlat",
            "haftabaşı 16'da hatırlat",
            "aybaşında 16'da hatırlat",
        ] {
            assert!(said(text, NOW).unwrap().guessed, "{text:?}");
        }
        for (text, miss) in [
            ("25:00'te ara", Miss::NoTime),
            ("3-5 saat sonra ara", Miss::NoTime),
            ("her gün 9 ve 21'de ilaç", Miss::Unsupported),
            ("her gün 16'da cumaya kadar hatırlat", Miss::Unsupported),
            ("her gün 16'da ayın 15'ine kadar", Miss::Unsupported),
            (
                "her gün 16'da ayın on beşine kadar hatırlat",
                Miss::Unsupported,
            ),
        ] {
            assert_eq!(said(text, NOW), Err(miss), "{text:?}");
        }
    }

    #[test]
    fn what_was_clear_stays_unasked() {
        let tomorrow = |h, m| (2026, 12, 23, h, m);
        let today = |h, m| (2026, 12, 22, h, m);
        for (text, at) in [
            // A dash before minutes is no range.
            ("yarın saat 14-30'da ara", tomorrow(14, 30)),
            ("yarın sabah 8-30'da ara", tomorrow(8, 30)),
            ("saat 16/45'te ara", today(16, 45)),
            ("her gün saat 14-30'da ara", tomorrow(14, 30)),
            ("yarın 14-30 toplantıyı hatırlat", tomorrow(14, 30)),
            ("yarın saat 16-17 arası ara, toplantı", tomorrow(16, 0)),
            ("yarın saat:16-17 arası toplantı", tomorrow(16, 0)),
            ("akşamüstü 3'te ara", tomorrow(15, 0)),
            ("akşam üzeri 3'te ara", tomorrow(15, 0)),
            ("her akşamüstü 3'te ara", tomorrow(15, 0)),
            ("yarın akşam için 3'te et al", tomorrow(15, 0)),
            ("salon 3 ve 16'da toplantı", today(16, 0)),
            ("Beşiktaş 3 ve 16'da maç", today(16, 0)),
            ("her ayın 5'inde akşam 00:30'da ara", (2027, 1, 5, 0, 30)),
            ("her 25 Aralık akşam 00:30'da ara", (2026, 12, 25, 0, 30)),
            ("evlilik yıl dönümünü yarın 16'da hatırlat", tomorrow(16, 0)),
            ("yeni yıl mesajını yarın 16'da hatırlat", tomorrow(16, 0)),
            ("yılbaşı hediyelerini yarın 16'da hatırlat", tomorrow(16, 0)),
            ("yılbaşı hediyelerini 16'da hatırlat", today(16, 0)),
            ("yıl sonu raporunu 16'da hatırlat", today(16, 0)),
            ("saat 17 05 numaralı odayı hatırlat", today(17, 0)),
            ("yaklaşık-1,5 saat sonra ara", today(16, 30)),
            (
                "1 saat sonra yılbaşında yapılacakları hatırlat",
                today(16, 0),
            ),
            ("yarın 16 05'te yıl dönümünü hatırlat", tomorrow(16, 5)),
            ("her akşam 10'dan 12'ye kadar hatırlat", today(22, 0)),
            ("bu 25 Aralık'ta 16'da ara", (2026, 12, 25, 16, 0)),
            ("16'da öbürsü günkü sınavı hatırlat", today(16, 0)),
            ("öbürsü günkü sınavı yarın 16'da hatırlat", tomorrow(16, 0)),
            ("her gün 16'da gelene kadar hatırlat", today(16, 0)),
            ("yarın saat 16 05 toplantı hatırlat", tomorrow(16, 5)),
        ] {
            let zone = istanbul();
            let found = said(text, NOW).unwrap_or_else(|e| panic!("{text:?} {e:?}"));
            let at = wall(at.0, at.1, at.2, at.3, at.4);
            assert_eq!(
                (zone.wall(found.moment), found.guessed),
                (at, false),
                "{text:?}"
            );
        }
        // After midnight the evening is still the one that ends.
        for text in ["bu akşam 00:45'te ara", "bugün akşam 00:45'te ara"] {
            check((2026, 12, 23, 0, 30), &[(text, tomorrow(0, 45), "ara")]);
        }
    }

    #[test]
    fn what_may_be_another_time_is_asked_about() {
        for (text, hour) in [
            ("yarın 16-17 arası toplantıyı hatırlat", 16),
            ("yarın toplantımı 16-17 arası hatırlat", 16),
            ("yarın 16 - 17 arası toplantıyı hatırlat", 16),
            ("yarın 16\u{2014}17 arası toplantıyı hatırlat", 16),
            ("her akşam 20-30 arası sayfa oku", 19),
            ("her sabah 20-30 arası şınav çek", 8),
            ("yarın 10-15 arası kişiye mesaj at", 10),
            ("yarın 10-15 arası kişiye 19:00'da mesaj at", 19),
            ("yarın 15-20 kişi gelir hatırlat", 15),
            ("yarın 5 ve 17'de ara", 17),
            ("öbürsü 16'da ara", 16),
            ("sene sonunda 16'da ara", 16),
            ("sene başında 16'da ara", 16),
            ("16'da yılbaşında hatırlat", 16),
            ("her gün 16'da cumaya kadar ilaç hatırlat", 16),
            ("her gün 16'da 1 Mart'a kadar ilaç hatırlat", 16),
            ("her gün 16'da 5 Ocak 2027'ye kadar ilaç hatırlat", 16),
            ("her gün 16'da cuma gününe kadar ilaç hatırlat", 16),
            ("her gün 16'da ay sonuna kadar ilaç hatırlat", 16),
            ("her gün 16'da ayın 15'ine kadar ilaç hatırlat", 16),
            ("her pazartesi 16'da hazirana kadar ilaç hatırlat", 16),
            ("her gün ilacı 9 ve 21'de hatırlat", 21),
            ("her gün ilaç 9 ve 21'de ara", 21),
            ("yarın annemi 15 ve 17'de ara", 17),
            ("her gün 9, 15 ve 21'de ilaç", 21),
        ] {
            let found = said(text, NOW).unwrap_or_else(|e| panic!("{text:?} {e:?}"));
            let (h, m, _) = istanbul().wall(found.moment).clock();
            assert_eq!((h, found.guessed), (hour, true), "{text:?} {m}");
        }
        assert_eq!(
            said("yarın 9'da ya da 10'da ara", NOW),
            Err(Miss::Unsupported)
        );
    }

    #[test]
    fn delays_and_how_early() {
        check(
            NOW,
            &[
                (
                    "10 dakika sonra fırına bak",
                    (2026, 12, 22, 15, 10),
                    "fırına bak",
                ),
                (
                    "fırına bak on dakika sonra",
                    (2026, 12, 22, 15, 10),
                    "fırına bak",
                ),
                (
                    "bir buçuk saat sonra fırına bak",
                    (2026, 12, 22, 16, 30),
                    "fırına bak",
                ),
                (
                    "1,5 saat sonra fırına bak",
                    (2026, 12, 22, 16, 30),
                    "fırına bak",
                ),
                (
                    "çeyrek saat sonra fırına bak",
                    (2026, 12, 22, 15, 15),
                    "fırına bak",
                ),
                (
                    "1 saat 30 dakika sonra fırına bak",
                    (2026, 12, 22, 16, 30),
                    "fırına bak",
                ),
                (
                    "1 saat ve 30 dakika sonra fırına bak",
                    (2026, 12, 22, 16, 30),
                    "fırına bak",
                ),
                (
                    "yüz yirmi dakika sonra fırına bak",
                    (2026, 12, 22, 17, 0),
                    "fırına bak",
                ),
                (
                    "iki yüz elli dakika sonra fırına bak",
                    (2026, 12, 22, 19, 10),
                    "fırına bak",
                ),
                (
                    "1 gün 2 saat sonra fırına bak",
                    (2026, 12, 23, 17, 0),
                    "fırına bak",
                ),
                (
                    "3 gün sonra fırına bak",
                    (2026, 12, 25, 15, 0),
                    "fırına bak",
                ),
                (
                    "bir hafta sonra fırına bak",
                    (2026, 12, 29, 15, 0),
                    "fırına bak",
                ),
                (
                    "iki ay sonra akşam fırına bak",
                    (2027, 2, 22, 19, 0),
                    "fırına bak",
                ),
                (
                    "yarım saat sonra 5'teki toplantıyı hatırlat",
                    (2026, 12, 22, 15, 30),
                    "5'teki toplantıyı",
                ),
                (
                    "yarın 10'daki toplantıyı 15 dakika önce hatırlat",
                    (2026, 12, 23, 9, 45),
                    "toplantıyı",
                ),
                (
                    "yarın 10'daki toplantıyı yarım saat öncesinden hatırlat",
                    (2026, 12, 23, 9, 30),
                    "toplantıyı",
                ),
                (
                    "ayın 15'inde kirayı bir gün önce hatırlat",
                    (2027, 1, 14, 9, 0),
                    "kirayı",
                ),
                (
                    "iki gün önce aldığım ilacı yarın 9'da hatırlat",
                    (2026, 12, 23, 9, 0),
                    "iki gün önce aldığım ilacı",
                ),
            ],
        );
    }

    #[test]
    fn an_open_hour_is_the_next_to_come_and_says_so() {
        for (now, text, at, guessed) in [
            ((2026, 12, 22, 5, 0), "7'de ara", (2026, 12, 22, 7, 0), true),
            (
                (2026, 12, 22, 7, 0),
                "7'de ara",
                (2026, 12, 22, 19, 0),
                true,
            ),
            (
                (2026, 12, 22, 15, 0),
                "7'de ara",
                (2026, 12, 22, 19, 0),
                true,
            ),
            (
                (2026, 12, 22, 20, 0),
                "yedide ara",
                (2026, 12, 23, 7, 0),
                true,
            ),
            (
                (2026, 12, 22, 15, 0),
                "12'de ara",
                (2026, 12, 23, 0, 0),
                true,
            ),
            (
                (2026, 12, 22, 9, 0),
                "12'de ara",
                (2026, 12, 22, 12, 0),
                true,
            ),
            (
                (2026, 12, 22, 15, 0),
                "bugün 7'de ara",
                (2026, 12, 22, 19, 0),
                true,
            ),
            // A named day is in the waking hours.
            (
                (2026, 12, 22, 15, 0),
                "yarın 3'te ara",
                (2026, 12, 23, 15, 0),
                true,
            ),
            (
                (2026, 12, 22, 15, 0),
                "yarın 7'de ara",
                (2026, 12, 23, 7, 0),
                true,
            ),
            (
                (2026, 12, 22, 15, 0),
                "yarın ara",
                (2026, 12, 23, 9, 0),
                true,
            ),
            (
                (2026, 12, 22, 15, 0),
                "akşam 7'de ara",
                (2026, 12, 22, 19, 0),
                false,
            ),
            (
                (2026, 12, 22, 15, 0),
                "07:00'de ara",
                (2026, 12, 23, 7, 0),
                false,
            ),
            (
                (2026, 12, 22, 15, 0),
                "19'da ara",
                (2026, 12, 22, 19, 0),
                false,
            ),
            (
                (2026, 12, 22, 15, 0),
                "yarın öğlen ara",
                (2026, 12, 23, 12, 0),
                false,
            ),
            (
                (2026, 12, 22, 15, 0),
                "10 dakika sonra ara",
                (2026, 12, 22, 15, 10),
                false,
            ),
        ] {
            check(now, &[(text, at, "ara")]);
            assert_eq!(
                said(text, now).unwrap().guessed,
                guessed,
                "{text:?} {now:?}"
            );
        }
    }

    #[test]
    fn repeats() {
        let zone = istanbul();
        let rule = |every, hour, minute| Repeat {
            every,
            hour,
            minute,
        };
        for (text, repeat, first, rest) in [
            (
                "her gün sabah 8'de su iç",
                rule(Every::DAY, 8, 0),
                (2026, 12, 23, 8, 0),
                "su iç",
            ),
            (
                "her gün 3'te su iç",
                rule(Every::DAY, 15, 0),
                (2026, 12, 23, 15, 0),
                "su iç",
            ),
            (
                "her gün su iç",
                rule(Every::DAY, 9, 0),
                (2026, 12, 23, 9, 0),
                "su iç",
            ),
            (
                "her akşam 9'da su iç",
                rule(Every::DAY, 21, 0),
                (2026, 12, 22, 21, 0),
                "su iç",
            ),
            (
                "akşamları 9'da su iç",
                rule(Every::DAY, 21, 0),
                (2026, 12, 22, 21, 0),
                "su iç",
            ),
            (
                "her gece 12'de su iç",
                rule(Every::DAY, 0, 0),
                (2026, 12, 23, 0, 0),
                "su iç",
            ),
            (
                "her gece yarısı su iç",
                rule(Every::DAY, 0, 0),
                (2026, 12, 23, 0, 0),
                "su iç",
            ),
            (
                "hafta içi her sabah 7'de su iç",
                rule(Every::Days(0x1F), 7, 0),
                (2026, 12, 23, 7, 0),
                "su iç",
            ),
            (
                "hafta sonları saat 10'da su iç",
                rule(Every::Days(0x60), 10, 0),
                (2026, 12, 26, 10, 0),
                "su iç",
            ),
            (
                "her hafta sonu saat 10'da su iç",
                rule(Every::Days(0x60), 10, 0),
                (2026, 12, 26, 10, 0),
                "su iç",
            ),
            (
                "her cuma 18:30'da su iç",
                rule(Every::Days(1 << 4), 18, 30),
                (2026, 12, 25, 18, 30),
                "su iç",
            ),
            (
                "cumaları 18:30'da su iç",
                rule(Every::Days(1 << 4), 18, 30),
                (2026, 12, 25, 18, 30),
                "su iç",
            ),
            (
                "her hafta cuma günü 18:30'da su iç",
                rule(Every::Days(1 << 4), 18, 30),
                (2026, 12, 25, 18, 30),
                "su iç",
            ),
            (
                "her pazartesi, çarşamba ve cuma 18:30'da su iç",
                rule(Every::Days(0b10101), 18, 30),
                (2026, 12, 23, 18, 30),
                "su iç",
            ),
            (
                "salı ve perşembe günleri 18:30'da su iç",
                rule(Every::Days(0b1010), 18, 30),
                (2026, 12, 22, 18, 30),
                "su iç",
            ),
            // Friday's night at one is Saturday.
            (
                "her cuma gecesi 1'de su iç",
                rule(Every::Days(1 << 5), 1, 0),
                (2026, 12, 26, 1, 0),
                "su iç",
            ),
            (
                "her pazar gecesi 1'de su iç",
                rule(Every::Days(1), 1, 0),
                (2026, 12, 28, 1, 0),
                "su iç",
            ),
            (
                "her ayın 15'inde kira",
                rule(Every::Month(15), 9, 0),
                (2027, 1, 15, 9, 0),
                "kira",
            ),
            (
                "her ay 15'inde saat 10'da kira",
                rule(Every::Month(15), 10, 0),
                (2027, 1, 15, 10, 0),
                "kira",
            ),
            (
                "her ayın son günü kira",
                rule(Every::Month(31), 9, 0),
                (2026, 12, 31, 9, 0),
                "kira",
            ),
            (
                "her yıl 25 Aralık'ta parti",
                rule(Every::Year(12, 25), 9, 0),
                (2026, 12, 25, 9, 0),
                "parti",
            ),
            (
                "her 1 Ocak'ta saat 10'da parti",
                rule(Every::Year(1, 1), 10, 0),
                (2027, 1, 1, 10, 0),
                "parti",
            ),
            (
                "yarından itibaren her gün 16:00'da su iç",
                rule(Every::DAY, 16, 0),
                (2026, 12, 23, 16, 0),
                "su iç",
            ),
            (
                "her gün 9'a çeyrek kala su iç",
                rule(Every::DAY, 8, 45),
                (2026, 12, 23, 8, 45),
                "su iç",
            ),
        ] {
            let found = said(text, NOW).unwrap_or_else(|e| panic!("{text:?}: {e:?}"));
            assert_eq!(found.repeat, Some(repeat), "{text:?}");
            let first = wall(first.0, first.1, first.2, first.3, first.4);
            assert_eq!(zone.wall(found.moment), first, "{text:?}");
            assert_eq!(found.text, rest, "{text:?}");
        }
    }

    #[test]
    fn what_gives_no_moment_says_why() {
        use Miss::*;
        for (text, miss) in [
            ("", NoTime),
            ("...", NoTime),
            ("toplantıyı hatırlat", NoTime),
            ("bana su içmeyi hatırlat", NoTime),
            ("bugün annemi aramayı hatırlat", NoTime),
            ("bugün 22 Aralık", NoTime),
            ("ona mesaj atmayı hatırlat", NoTime),
            ("20 yarım saniye sonra kapat", NoTime),
            ("bu sabah annemi ara", NoTime),
            ("biraz sonra ara", NoTime),
            ("birkaç gün sonra saat 9'da ara", NoTime),
            ("sonra ara", NoTime),
            ("bir de ekmek al", NoTime),
            ("3 saat 10 dakika çalış", NoTime),
            ("toplantıdan 10 dakika önce hatırlat", NoTime),
            ("çeyrek geçe ara", NoTime),
            ("her hafta su iç", NoTime),
            ("her ay kira", NoTime),
            ("herkese her şeyi anlat", NoTime),
            ("bugün 14:30'da ara", Past),
            ("bugün sabah 9'da ara", Past),
            ("bu akşam 14:00'te ara", Past),
            ("dün saat 9'da ara", Past),
            ("geçen cuma ara", Past),
            ("geçen cuma saat 9'da ara", Past),
            ("bu ayın 5'inde ara", Past),
            ("22 Aralık'ta 14:00'te ara", Past),
            ("20 Aralık 2026'da ara", Past),
            ("31 Haziran'da ara", Impossible),
            ("30 Şubat'ta ara", Impossible),
            ("29 Şubat 2027'de ara", Impossible),
            ("ayın 32'sinde ara", Impossible),
            ("Şubat'ın 30'unda ara", Impossible),
            ("saat 25'te ara", Impossible),
            ("25 Aralık 2090'da ara", Impossible),
            ("11 yıl sonra ara", Impossible),
            ("999999 yıl sonra ara", Impossible),
            ("999999 saat sonra ara", Impossible),
            ("iki saatte bir su iç", Unsupported),
            ("her iki saatte bir su iç", Unsupported),
            ("her saat başı su iç", Unsupported),
            ("günde üç kez ilaç", Unsupported),
            ("iki günde bir saat 9'da ilaç", Unsupported),
            ("gün aşırı 9'da ilaç", Unsupported),
            ("ikide bir su iç", Unsupported),
            ("3 gün sonra her gün 9'da ilaç", Unsupported),
            ("sabah akşam ilaç", Unsupported),
            ("her gün 9'da ve 21'de ilaç", Unsupported),
            ("ayın ilk pazartesi günü toplantı", Unsupported),
            ("cumaya kadar her gün 9'da ilaç", Unsupported),
            ("bir hafta boyunca her gün 9'da ilaç", Unsupported),
            ("cumartesi pazar 9'da ilaç", Unsupported),
            ("yarın 10'da toplantıyı hatırlatma", Negative),
            ("yarın 7'ye alarm kurma", Negative),
        ] {
            assert_eq!(said(text, NOW), Err(miss), "{text:?}");
        }
        let long = "yarın saat 10'da ".repeat(100);
        assert_eq!(said(&long, NOW), Err(TooLong));
        // "dün" as part of what to remember is no time.
        assert_eq!(
            said("dün aldığım ilacı akşam 8'de hatırlat", NOW)
                .unwrap()
                .text,
            "dün aldığım ilacı"
        );
    }

    #[test]
    fn asking_words_go_and_the_claim_tells_whose_sentence_it_is() {
        for (text, claim, rest) in [
            (
                "yarın 10'da bana toplantıyı hatırlatır mısın",
                Claim::Asked,
                "toplantıyı",
            ),
            (
                "bana yarın 10'da toplantı var diye hatırlat lütfen",
                Claim::Asked,
                "toplantı var",
            ),
            (
                "hatırlat bana yarın 10'da toplantı var",
                Claim::Asked,
                "toplantı var",
            ),
            (
                "yarın 10'a toplantı için hatırlatıcı kur",
                Claim::Asked,
                "toplantı",
            ),
            ("yarın sabah 7'ye alarm kur", Claim::Asked, "alarm"),
            (
                "yarın 10'a toplantı hatırlatıcısı kur",
                Claim::Asked,
                "toplantı",
            ),
            (
                "yarın 10'a fatura hatırlatması ekle",
                Claim::Asked,
                "fatura",
            ),
            ("alarmı yarın 7'ye kur", Claim::Asked, "alarm"),
            ("yarın 7'de beni uyandır", Claim::Asked, "uyanma vakti"),
            ("10 dakika sonra haber ver", Claim::Asked, ""),
            (
                "10 dakika sonra ışıkları kapatmayı hatırlat",
                Claim::Asked,
                "ışıkları kapatmayı",
            ),
            ("yarın 10'da masayı kur", Claim::Named, "masayı kur"),
            ("yarın hava nasıl", Claim::Named, "hava nasıl"),
            ("3 gün sonra ışıkları kapat", Claim::Named, "ışıkları kapat"),
            // The command timer's own sentences.
            (
                "ışıkları 20 saniye sonra kapat",
                Claim::Delay,
                "ışıkları kapat",
            ),
            (
                "10 dakika sonra müziği durdur",
                Claim::Delay,
                "müziği durdur",
            ),
            (
                "1 saat 30 dakika sonra ışıkları kapat",
                Claim::Delay,
                "ışıkları kapat",
            ),
        ] {
            let found = said(text, NOW).unwrap_or_else(|e| panic!("{text:?}: {e:?}"));
            assert_eq!(
                (found.claim, found.text.as_str()),
                (claim, rest),
                "{text:?}"
            );
        }
    }

    #[test]
    fn daylight_saving_changes_move_no_wall_clock_time() {
        let zone = berlin();
        // The clocks go forward in the night of 28 March 2027.
        let now = zone.utc(wall(2027, 3, 27, 20, 0));
        for (text, at) in [
            ("yarın sabah 8'de ara", wall(2027, 3, 28, 8, 0)),
            ("yarın sabah 02:30'da ara", wall(2027, 3, 28, 3, 30)),
            ("bir gün sonra ara", wall(2027, 3, 28, 20, 0)),
            // Real hours pass.
            ("12 saat sonra ara", wall(2027, 3, 28, 9, 0)),
        ] {
            let found = parse(text, now, &zone).unwrap();
            assert_eq!(zone.wall(found.moment), at, "{text:?}");
        }
    }

    #[test]
    fn no_mix_of_words_panics() {
        const WORDS: &[&str] = &[
            "yarın",
            "her",
            "ayın",
            "15'inde",
            "saat",
            "10'da",
            "on",
            "buçukta",
            "gece",
            "yarısı",
            "sonra",
            "önce",
            "3",
            "gün",
            "hafta",
            "sonu",
            "cuma",
            "25",
            "Aralık",
            "2027'de",
            "geçe",
            "kala",
            "çeyrek",
            "onu",
            "hatırlat",
            "alarm",
            "kur",
            "bu",
            "ve",
            "14:30",
            "999999",
            "yüz",
            "yarım",
            "'",
            "da",
            "sabahın",
            "geçen",
            "%",
            "1,5",
            "haber",
        ];
        let zone = istanbul();
        let now = zone.utc(wall(2026, 12, 31, 23, 59));
        let mut seed = 7u64;
        for _ in 0..5_000 {
            let mut text = String::new();
            for _ in 0..seed % 9 {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                text.push_str(WORDS[(seed >> 33) as usize % WORDS.len()]);
                text.push(' ');
            }
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            if let Ok(found) = parse(&text, now, &zone) {
                assert!(found.moment > now, "{text:?}");
                assert!(found.repeat.is_none_or(|r| r.valid()), "{text:?}");
            }
        }
    }
}
