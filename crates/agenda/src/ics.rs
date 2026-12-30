//! A reader for iCalendar (.ics) text. The text comes from outside: its size and the number of
//! events are capped, nothing in it is run or followed, and what cannot be read is skipped and
//! counted. Titles and places stay untrusted data for whoever shows or speaks them.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read},
    path::Path,
};

use crate::join::link;
use crate::time::{DAY, Wall, Zone, day_number, weekday};

/// The largest text read, in bytes.
pub const MAX_ICS: usize = 10 << 20;
/// The most events kept of one calendar; the rest count as skipped.
pub const MAX_EVENTS: usize = 10_000;
/// The most events one question gives, whatever is asked.
const MAX_FOUND: usize = 200;
/// The longest range one question covers, in days.
const MAX_RANGE: i64 = 366;
/// The longest event that may repeat, in days; a longer one is junk and would overlap itself.
const MAX_REPEATED: i64 = 31;
/// The longest `DURATION` taken, in days.
const MAX_LENGTH: i64 = 3660;
/// The most different zone names looked up, and the longest one, in bytes.
const MAX_NAMES: usize = 64;
const MAX_NAME: usize = 100;
/// The most repetitions counted one by one in all of a calendar; see [`Rule::steady`].
const MAX_COUNTED: i64 = 100_000;
/// A title or place is cut to this many characters.
const MAX_TEXT: usize = 200;

/// The furthest moment a question is taken to mean, either way.
const FAR: i64 = 100_000_000_000;

/// Places in the list of zones.
const LOCAL: usize = 0;
const UTC: usize = 1;

/// The text is larger than [`MAX_ICS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooBig;

/// One event at one time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub summary: String,
    pub location: String,
    pub start: i64,
    /// Not part of the event; the same as `start` for one that takes no time.
    pub end: i64,
    /// From one local midnight to another.
    pub all_day: bool,
    /// The file names a zone nobody knows, so its times were taken as local ones and may be off.
    pub zone_unknown: bool,
    /// Where it is held online: `https`, on a host of Meet, Zoom, Teams or Webex.
    pub link: Option<String>,
}

/// The events of one calendar file.
#[derive(Clone, Debug)]
pub struct Calendar {
    entries: Vec<Entry>,
    /// The zones the entries are in, first [`LOCAL`] and [`UTC`].
    zones: Vec<Zone>,
    /// Events left out: broken ones, ones with a repeat rule this does not know, and those over
    /// [`MAX_EVENTS`].
    pub skipped: usize,
}

#[derive(Clone, Debug)]
struct Entry {
    summary: String,
    location: String,
    link: Option<String>,
    start: Wall,
    zone: usize,
    zone_unknown: bool,
    all_day: bool,
    /// In days for an all-day event, else in seconds.
    length: i64,
    rule: Option<Rule>,
    /// Starts that are left out.
    except: HashSet<i64>,
    /// Days that are left out whole.
    except_days: HashSet<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Clone, Copy, Debug)]
enum Until {
    Moment(i64),
    Day(i64),
}

#[derive(Clone, Copy, Debug)]
struct Rule {
    freq: Freq,
    interval: i64,
    count: Option<i64>,
    until: Option<Until>,
    /// Bit 0 = Monday; only for a weekly rule.
    days: u8,
    week_start: i64,
}

/// A date, or a date and time.
#[derive(Clone, Copy, Debug)]
struct Stamp {
    wall: Wall,
    /// Only a date was given.
    date: bool,
    /// An index into the zones.
    zone: usize,
    unknown: bool,
}

/// The lines of one event that matter, not yet understood.
#[derive(Default)]
struct Draft {
    summary: String,
    location: String,
    /// In a field for it or in the place, else in the description.
    link: Option<String>,
    described: Option<String>,
    uid: String,
    start: Option<Stamp>,
    end: Option<Stamp>,
    /// Given instead of an end: whole days, then seconds.
    duration: Option<(i64, i64)>,
    rule: Option<String>,
    except: Vec<Stamp>,
    /// The start of the one repetition this event stands in for.
    replaces: Option<Stamp>,
    cancelled: bool,
    broken: bool,
}

impl Calendar {
    /// Reads the file at `path`, never more of it than [`MAX_ICS`]. One that is too big, or is
    /// not a whole calendar (empty, cut off, something else), is an [`io::ErrorKind::InvalidData`]
    /// error and not a calendar with no events. Blocks, so not on the UI thread.
    pub fn read(path: &Path, local: &Zone) -> io::Result<Self> {
        let bad = |why| io::Error::new(io::ErrorKind::InvalidData, why);
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_ICS as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_ICS {
            return Err(bad("calendar file too big"));
        }
        // shortcut: a letter folded in the middle of its bytes shows as a mark; unfold the bytes
        // if a calendar in use does that.
        let text = String::from_utf8_lossy(&bytes);
        let has = |wanted: &str| text.lines().any(|l| l.trim().eq_ignore_ascii_case(wanted));
        let begun = text.trim_start_matches('\u{feff}').trim_start();
        let begins = begun
            .get(..15)
            .is_some_and(|s| s.eq_ignore_ascii_case("BEGIN:VCALENDAR"));
        if !begins || !has("END:VCALENDAR") {
            return Err(bad("not a whole calendar"));
        }
        Self::parse(&text, local).map_err(|TooBig| bad("calendar file too big"))
    }

    /// Reads `text`; times without a zone, and in one nobody knows, are taken in `local`. A big
    /// file takes a while, so not on the UI thread.
    pub fn parse(text: &str, local: &Zone) -> Result<Self, TooBig> {
        if text.len() > MAX_ICS {
            return Err(TooBig);
        }
        let mut reader = Reader {
            zones: vec![local.clone(), Zone::UTC],
            names: HashMap::new(),
            counted: 0,
        };
        let (mut entries, mut skipped) = (Vec::new(), 0);
        // A changed repetition is an event of its own, and the series must leave it out.
        let mut series: HashMap<String, usize> = HashMap::new();
        let mut changed: Vec<(String, Stamp)> = Vec::new();
        let mut draft: Option<Draft> = None;
        // How deep in parts of an event, such as its alarm, the line is.
        let mut inner = 0usize;
        for line in unfold(text) {
            let Some(line) = Line::new(&line) else {
                continue;
            };
            let part = line.value.trim();
            if line.name.eq_ignore_ascii_case("BEGIN") {
                if part.eq_ignore_ascii_case("VEVENT") {
                    // One that never ended is broken.
                    skipped += usize::from(draft.replace(Draft::default()).is_some());
                    inner = 0;
                } else {
                    inner += 1;
                }
            } else if line.name.eq_ignore_ascii_case("END") {
                if !part.eq_ignore_ascii_case("VEVENT") {
                    inner = inner.saturating_sub(1);
                } else if let Some(draft) = draft.take() {
                    if let Some(stamp) = draft.replaces
                        && !draft.uid.is_empty()
                    {
                        changed.push((draft.uid.clone(), stamp));
                    }
                    if draft.cancelled {
                        continue;
                    }
                    let uid = draft.uid.clone();
                    match reader.entry(draft) {
                        Some(entry) if entries.len() < MAX_EVENTS => {
                            if entry.rule.is_some() && !uid.is_empty() {
                                series.insert(uid, entries.len());
                            }
                            entries.push(entry);
                        }
                        _ => skipped += 1,
                    }
                }
            } else if inner == 0
                && let Some(draft) = &mut draft
            {
                reader.line(draft, &line);
            }
        }
        skipped += usize::from(draft.is_some());
        for (uid, stamp) in changed {
            if let Some(entry) = series.get(&uid).and_then(|at| entries.get_mut(*at)) {
                reader.leave_out(entry, stamp);
            }
        }
        Ok(Self {
            entries,
            zones: reader.zones,
            skipped,
        })
    }

    /// The events that take place at any time in `from..to`, soonest first, at most 200 of them
    /// and over at most a year.
    pub fn between(&self, from: i64, to: i64) -> Vec<Event> {
        // Far beyond any year a file can name, and small enough to reckon with.
        let (from, to) = (from.clamp(-FAR, FAR), to.clamp(-FAR, FAR));
        let to = to.min(from.saturating_add(MAX_RANGE * DAY));
        let mut found: Vec<(i64, i64, usize)> = Vec::new();
        if from >= to {
            return Vec::new();
        }
        // Many events share few days, and asking Windows for each would take long.
        let mut steady: HashMap<(usize, i64), Option<i64>> = HashMap::new();
        for (index, entry) in self.entries.iter().enumerate() {
            let zone = &self.zones[entry.zone];
            let mut utc = |wall: Wall| {
                let offset = steady
                    .entry((entry.zone, wall.day()))
                    .or_insert_with(|| zone.steady(wall.day()));
                offset.map_or_else(|| zone.utc(wall), |offset| wall.0 - offset)
            };
            entry.times(&mut utc, from, to, |start, end| {
                found.push((start, end, index));
            });
            // Only the soonest count, so the rest need not pile up.
            if found.len() > 4 * MAX_FOUND {
                found.sort_unstable();
                found.truncate(MAX_FOUND);
            }
        }
        found.sort_unstable();
        found.truncate(MAX_FOUND);
        found
            .into_iter()
            .map(|(start, end, index)| {
                let entry = &self.entries[index];
                Event {
                    summary: entry.summary.clone(),
                    location: entry.location.clone(),
                    start,
                    end,
                    all_day: entry.all_day,
                    zone_unknown: entry.zone_unknown,
                    link: entry.link.clone(),
                }
            })
            .collect()
    }
}

impl Entry {
    /// Calls `found` with the start and end of each time this takes place in `from..to`; `utc`
    /// gives the moment of a time in its zone.
    fn times(
        &self,
        utc: &mut impl FnMut(Wall) -> i64,
        from: i64,
        to: i64,
        mut found: impl FnMut(i64, i64),
    ) {
        let time = self.start.0.rem_euclid(DAY);
        let (last_day, last) = match self.rule.and_then(|rule| rule.until) {
            None => (i64::MAX, i64::MAX),
            Some(Until::Day(day)) => (day, i64::MAX),
            Some(Until::Moment(moment)) => (i64::MAX, moment),
        };
        let mut at = |day: i64| {
            let start = utc(Wall::on(day, time));
            let end = if self.all_day {
                utc(Wall::on(day + self.length, 0))
            } else {
                start + self.length
            };
            let within =
                start < to && start <= last && (end > from || (start == end && start >= from));
            if within && !self.except.contains(&start) && !self.except_days.contains(&day) {
                found(start, end);
            }
        };
        // The days that can matter, one more at either end as no zone is a day off.
        let days = if self.all_day {
            self.length
        } else {
            self.length / DAY + 1
        };
        let (from_day, to_day) = (from.div_euclid(DAY) - 1 - days, to.div_euclid(DAY) + 1);
        let first = self.start.day();
        let Some(rule) = self.rule else {
            if (from_day..=to_day).contains(&first) {
                at(first);
            }
            return;
        };
        let mut period = rule.period(first);
        let mut left = rule.count.unwrap_or(i64::MAX);
        // The periods before the range need no look, but a count goes on in them.
        let skip = (rule.period(from_day) - period) / rule.interval;
        if skip > 0 {
            let begun = rule.days_in(period, self.start).filter(|d| *d >= first);
            let per_period = match rule.freq {
                Freq::Daily => Some(1),
                Freq::Weekly => Some(i64::from(rule.days.count_ones())),
                Freq::Monthly | Freq::Yearly => rule.steady(self.start).then_some(1),
            };
            if let Some(per_period) = per_period {
                left -= begun.count() as i64 + (skip - 1) * per_period;
            }
            if per_period.is_some() || rule.count.is_none() {
                period += skip * rule.interval;
            }
        }
        while rule.first_day(period) <= to_day {
            for day in rule.days_in(period, self.start).filter(|d| *d >= first) {
                if day > last_day || left <= 0 {
                    return;
                }
                left -= 1;
                if (from_day..=to_day).contains(&day) {
                    at(day);
                }
            }
            period += rule.interval;
        }
    }
}

impl Rule {
    /// Whether every month or year has the day of `start`; if not, they are gone through one by
    /// one to count.
    fn steady(&self, start: Wall) -> bool {
        start.date().2 <= 28
    }

    /// The number of the day, week, month or year `day` is in.
    fn period(&self, day: i64) -> i64 {
        let (year, month, _) = Wall::on(day, 0).date();
        match self.freq {
            Freq::Daily => day,
            Freq::Weekly => (day - (self.week_start - 3)).div_euclid(7),
            Freq::Monthly => year * 12 + month - 1,
            Freq::Yearly => year,
        }
    }

    fn first_day(&self, period: i64) -> i64 {
        let of = |year, month| day_number(year, month, 1).unwrap_or(i64::MAX);
        match self.freq {
            Freq::Daily => period,
            Freq::Weekly => period * 7 + self.week_start - 3,
            Freq::Monthly => of(period.div_euclid(12), period.rem_euclid(12) + 1),
            Freq::Yearly => of(period, 1),
        }
    }

    /// The days of the rule in a period, for an event that starts at `start`. A month without
    /// the day has none, as iCalendar wants it.
    fn days_in(&self, period: i64, start: Wall) -> impl Iterator<Item = i64> + use<> {
        let first = self.first_day(period);
        let (_, month, day) = start.date();
        let (mask, days) = match self.freq {
            Freq::Daily => (0x7F, first..first + 1),
            Freq::Weekly => (self.days, first..first + 7),
            Freq::Monthly | Freq::Yearly => {
                let (year, own, _) = Wall::on(first, 0).date();
                let month = if self.freq == Freq::Yearly {
                    month
                } else {
                    own
                };
                let day = day_number(year, month, day);
                (0x7F, day.map_or(0..0, |day| day..day + 1))
            }
        };
        days.filter(move |day| mask >> weekday(*day) & 1 == 1)
    }
}

/// One content line: `NAME;PARAM=VALUE:value`.
struct Line<'a> {
    name: &'a str,
    params: &'a str,
    value: &'a str,
}

impl<'a> Line<'a> {
    fn new(line: &'a str) -> Option<Self> {
        let mut quoted = false;
        let colon = line.find(|c: char| {
            quoted ^= c == '"';
            c == ':' && !quoted
        })?;
        let (head, value) = (&line[..colon], &line[colon + 1..]);
        let (name, params) = head.split_once(';').unwrap_or((head, ""));
        Some(Self {
            name: name.trim(),
            params,
            value,
        })
    }

    fn param(&self, name: &str) -> Option<&'a str> {
        let mut quoted = false;
        self.params
            .split(move |c: char| {
                quoted ^= c == '"';
                c == ';' && !quoted
            })
            .filter_map(|p| p.split_once('='))
            .find(|(n, _)| n.trim().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().trim_matches('"'))
    }
}

/// The content lines of `text`: one that starts with a space or tab goes on the line before.
fn unfold(text: &str) -> impl Iterator<Item = String> {
    let mut lines = text.lines().peekable();
    std::iter::from_fn(move || {
        let mut line = lines.next()?.to_owned();
        while let Some(more) = lines.next_if(|l| l.starts_with([' ', '\t'])) {
            line.push_str(&more[1..]);
        }
        Some(line)
    })
}

/// The date or time `value` in the zone its line names.
fn in_zone(value: &str, zone: Option<Option<usize>>) -> Option<Stamp> {
    let mut stamp = stamp(value)?;
    if stamp.zone == LOCAL
        && !stamp.date
        && let Some(zone) = zone
    {
        stamp.zone = zone.unwrap_or(LOCAL);
        stamp.unknown = zone.is_none();
    }
    Some(stamp)
}

struct Reader {
    zones: Vec<Zone>,
    /// The zone names met, with their place in `zones`; `None` for one nobody knows.
    names: HashMap<String, Option<usize>>,
    /// The repetitions that have to be counted one by one so far.
    counted: i64,
}

impl Reader {
    fn line(&mut self, draft: &mut Draft, line: &Line<'_>) {
        match line.name.to_ascii_uppercase().as_str() {
            "SUMMARY" => draft.summary = text(line.value),
            "LOCATION" => {
                draft.location = text(line.value);
                draft.link = draft.link.take().or_else(|| link(&plain(line.value)));
            }
            "URL"
            | "CONFERENCE"
            | "X-GOOGLE-CONFERENCE"
            | "X-MICROSOFT-SKYPETEAMSMEETINGURL"
            | "X-MICROSOFT-ONLINEMEETINGCONFLINK" => {
                draft.link = draft.link.take().or_else(|| link(line.value));
            }
            "DESCRIPTION" => draft.described = link(&plain(line.value)),
            "UID" => draft.uid = line.value.trim().to_owned(),
            "STATUS" => draft.cancelled = line.value.trim().eq_ignore_ascii_case("CANCELLED"),
            "DTSTART" => {
                draft.start = self.stamp(line, line.value);
                draft.broken |= draft.start.is_none();
            }
            "DTEND" => {
                draft.end = self.stamp(line, line.value);
                draft.broken |= draft.end.is_none();
            }
            "RECURRENCE-ID" => {
                draft.replaces = self.stamp(line, line.value);
                draft.broken |= draft.replaces.is_none();
            }
            "EXDATE" => {
                // Once for the line, as there may be very many of either.
                let zone = self.line_zone(line);
                for value in line.value.split(',') {
                    let stamp = in_zone(value, zone);
                    draft.broken |= stamp.is_none();
                    draft.except.extend(stamp);
                }
            }
            "RRULE" => {
                // Two rules at once are none this knows.
                draft.broken |= draft.rule.replace(line.value.trim().to_owned()).is_some();
            }
            // More dates by hand, or an old exception rule: the times would be wrong.
            "RDATE" | "EXRULE" => draft.broken = true,
            "DURATION" => {
                draft.duration = duration(line.value);
                draft.broken |= draft.duration.is_none();
            }
            _ => {}
        }
    }

    fn stamp(&mut self, line: &Line<'_>, value: &str) -> Option<Stamp> {
        in_zone(value, self.line_zone(line))
    }

    /// The zone a line names; `Some(None)` for one nobody knows.
    fn line_zone(&mut self, line: &Line<'_>) -> Option<Option<usize>> {
        line.param("TZID").map(|name| self.zone(name))
    }

    fn zone(&mut self, name: &str) -> Option<usize> {
        if name.len() > MAX_NAME {
            return None;
        }
        if let Some(known) = self.names.get(name) {
            return *known;
        }
        if self.names.len() >= MAX_NAMES {
            return None;
        }
        let known = Zone::named(name).map(|zone| {
            self.zones.push(zone);
            self.zones.len() - 1
        });
        self.names.insert(name.to_owned(), known);
        known
    }

    /// The moment of a stamp.
    fn moment(&self, stamp: Stamp) -> i64 {
        self.zones[stamp.zone].utc(stamp.wall)
    }

    /// The event a draft describes; `None` when it is broken or repeats in a way not known.
    fn entry(&mut self, draft: Draft) -> Option<Entry> {
        if draft.broken {
            return None;
        }
        let start = draft.start?;
        let length = match draft.end {
            // Both at once says two things.
            Some(_) if draft.duration.is_some() => return None,
            None if draft.duration.is_some() => {
                let (days, secs) = draft.duration?;
                if start.date {
                    // A whole day has no hours to add.
                    (secs == 0).then_some(days.max(1))?
                } else {
                    // Days keep the clock time over a daylight saving change, hours do not.
                    let later = Wall(start.wall.0 + days * DAY);
                    self.moment(Stamp {
                        wall: later,
                        ..start
                    }) + secs
                        - self.moment(start)
                }
            }
            None => i64::from(start.date),
            Some(end) if start.date != end.date => return None,
            // An end on or before the start is one some programs write for a single day.
            Some(end) if start.date => (end.wall.day() - start.wall.day()).max(1),
            Some(end) => (self.moment(end) - self.moment(start)).max(0),
        };
        let rule = match &draft.rule {
            None => None,
            Some(rule) => {
                let days = if start.date { length } else { length / DAY };
                if days > MAX_REPEATED {
                    return None;
                }
                let rule = self.rule(rule, start)?;
                if matches!(rule.freq, Freq::Monthly | Freq::Yearly)
                    && !rule.steady(start.wall)
                    && let Some(count) = rule.count
                {
                    self.counted += count;
                    if self.counted > MAX_COUNTED {
                        self.counted -= count;
                        return None;
                    }
                }
                Some(rule)
            }
        };
        let mut entry = Entry {
            summary: draft.summary,
            location: draft.location,
            link: draft.link.or(draft.described),
            start: start.wall,
            zone: start.zone,
            zone_unknown: start.unknown || draft.end.is_some_and(|end| end.unknown),
            all_day: start.date,
            length,
            rule,
            except: HashSet::new(),
            except_days: HashSet::new(),
        };
        for stamp in draft.except {
            self.leave_out(&mut entry, stamp);
        }
        Some(entry)
    }

    fn leave_out(&self, entry: &mut Entry, stamp: Stamp) {
        if stamp.date {
            entry.except_days.insert(stamp.wall.day());
        } else {
            entry.except.insert(self.moment(stamp));
        }
    }

    /// Reads a repeat rule for an event that starts at `start`; `None` for one with a part this
    /// does not know, so that no wrong time is ever given.
    fn rule(&self, text: &str, start: Stamp) -> Option<Rule> {
        let (_, month, day) = start.wall.date();
        let mut freq = None;
        let mut by_day = None;
        let (mut by_month, mut by_month_day) = (false, false);
        let mut rule = Rule {
            freq: Freq::Daily,
            interval: 1,
            count: None,
            until: None,
            days: 0,
            week_start: 0,
        };
        for part in text.split(';').filter(|p| !p.trim().is_empty()) {
            let (name, value) = part.split_once('=')?;
            let value = value.trim().to_ascii_uppercase();
            match name.trim().to_ascii_uppercase().as_str() {
                "FREQ" => {
                    freq = Some(match value.as_str() {
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        "YEARLY" => Freq::Yearly,
                        _ => return None,
                    });
                }
                "INTERVAL" => rule.interval = value.parse::<u16>().ok()?.into(),
                "COUNT" => rule.count = Some(value.parse::<u32>().ok()?.into()),
                "UNTIL" => {
                    // Without a Z it is in the event's own zone.
                    let until = stamp(&value)?;
                    let zone = &self.zones[start.zone];
                    rule.until = Some(match (until.date || start.date, until.zone) {
                        (true, UTC) => Until::Day(zone.wall(until.wall.0).day()),
                        (true, _) => Until::Day(until.wall.day()),
                        (false, UTC) => Until::Moment(until.wall.0),
                        (false, _) => Until::Moment(zone.utc(until.wall)),
                    });
                }
                "WKST" => rule.week_start = day_code(&value)?,
                "BYDAY" => {
                    let mut mask = 0;
                    for day in value.split(',') {
                        // "2TU", the second Tuesday, is not known.
                        mask |= 1 << day_code(day.trim())?;
                    }
                    by_day = Some(mask);
                }
                // Many programs write the start's own month and day once more.
                "BYMONTHDAY" if value.parse() == Ok(day) => by_month_day = true,
                "BYMONTH" if value.parse() == Ok(month) => by_month = true,
                _ => return None,
            }
        }
        rule.freq = freq?;
        let fits = match rule.freq {
            Freq::Daily => by_day.is_none() && !by_month && !by_month_day,
            Freq::Weekly => !by_month && !by_month_day,
            Freq::Monthly => by_day.is_none() && !by_month,
            Freq::Yearly => by_day.is_none() && (by_month || !by_month_day),
        };
        rule.days = by_day.unwrap_or(1 << start.wall.weekday());
        (fits && rule.interval > 0 && rule.count != Some(0)).then_some(rule)
    }
}

/// `20261225`, `20261225T100000` or `20261225T100000Z`
fn stamp(value: &str) -> Option<Stamp> {
    let value = value.trim();
    let number = |range: std::ops::Range<usize>| {
        let digits = value.get(range)?;
        let plain = digits.bytes().all(|b| b.is_ascii_digit());
        digits.parse::<i64>().ok().filter(|_| plain)
    };
    let (year, month, day) = (number(0..4)?, number(4..6)?, number(6..8)?);
    // Windows reckons with no earlier year; some birthdays are in 1604.
    if !(1601..=2400).contains(&year) {
        return None;
    }
    if value.len() == 8 {
        return Some(Stamp {
            wall: Wall::on(day_number(year, month, day)?, 0),
            date: true,
            zone: LOCAL,
            unknown: false,
        });
    }
    let zone = match value.get(15..)? {
        "" => LOCAL,
        "Z" | "z" => UTC,
        _ => return None,
    };
    if !matches!(value.as_bytes()[8], b'T' | b't') {
        return None;
    }
    // A leap second is the one before it.
    let second = number(13..15)?.min(59);
    Some(Stamp {
        wall: Wall::new(year, month, day, number(9..11)?, number(11..13)?, second)?,
        date: false,
        zone,
        unknown: false,
    })
}

/// `P2W` or `P1DT2H30M` as whole days and seconds; `None` for one that is negative, broken or
/// longer than [`MAX_LENGTH`] days.
fn duration(value: &str) -> Option<(i64, i64)> {
    let value = value.trim().to_ascii_uppercase();
    let rest = value
        .strip_prefix('+')
        .unwrap_or(&value)
        .strip_prefix('P')?;
    let (date, time) = match rest.split_once('T') {
        Some((_, "")) => return None,
        Some((date, time)) => (date, time),
        None => (rest, ""),
    };
    let sum = |mut part: &str, units: &[(char, i64)]| {
        let mut total = 0i64;
        while !part.is_empty() {
            let digits = part.bytes().take_while(u8::is_ascii_digit).count();
            let unit = part[digits..].chars().next()?;
            let (_, size) = units.iter().find(|(u, _)| *u == unit)?;
            let n = i64::from(part[..digits].parse::<u32>().ok()?);
            total = total.checked_add(n.checked_mul(*size)?)?;
            part = &part[digits + 1..];
        }
        Some(total)
    };
    let days = sum(date, &[('W', 7), ('D', 1)])?;
    let secs = sum(time, &[('H', 3600), ('M', 60), ('S', 1)])?;
    (!rest.is_empty() && days <= MAX_LENGTH && secs <= MAX_LENGTH * DAY).then_some((days, secs))
}

/// 0 = Monday
fn day_code(code: &str) -> Option<i64> {
    let days = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
    (0..).zip(days).find(|(_, d)| *d == code).map(|(i, _)| i)
}

/// A text value without its escapes, on one line and cut to [`MAX_TEXT`].
fn text(value: &str) -> String {
    let line = plain(value);
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(MAX_TEXT).collect()
}

/// A text value without its escapes.
fn plain(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        let c = match c {
            '\\' => match chars.next() {
                Some('n' | 'N') | None => ' ',
                Some(c) => c,
            },
            c => c,
        };
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::tests::{berlin, istanbul, wall};

    fn calendar(events: &str) -> Calendar {
        let text = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n");
        Calendar::parse(&text, &istanbul()).unwrap()
    }

    fn event(lines: &str) -> String {
        format!(
            "BEGIN:VEVENT\r\n{}\r\nEND:VEVENT\r\n",
            lines.replace('\n', "\r\n")
        )
    }

    /// The starts of all events from 2026 on, in Istanbul, as "2026-12-25 10:00".
    fn starts(calendar: &Calendar, days: i64) -> Vec<String> {
        let zone = istanbul();
        let from = zone.utc(wall(2026, 1, 1, 0, 0));
        calendar
            .between(from, from + days * DAY)
            .iter()
            .map(|e| {
                let at = zone.wall(e.start);
                let ((y, m, d), (h, min, _)) = (at.date(), at.clock());
                format!("{y}-{m:02}-{d:02} {h:02}:{min:02}")
            })
            .collect()
    }

    fn rule(start: &str, rule: &str, days: i64) -> Vec<String> {
        let c = calendar(&event(&format!("SUMMARY:x\n{start}\nRRULE:{rule}")));
        assert_eq!((c.skipped, c.entries.len()), (0, 1), "{rule}");
        starts(&c, days)
    }

    #[test]
    fn a_hostile_file_costs_no_time() {
        let began = std::time::Instant::now();
        let dates = vec!["20270101T000000"; 4000].join(",");
        for params in [
            format!("TZID={}", "a".repeat(1_000_000)),
            format!("X={}", ";".repeat(1_000_000)),
        ] {
            let c = calendar(&event(&format!(
                "DTSTART:20270101T100000\nEXDATE;{params}:{dates}"
            )));
            assert_eq!((c.skipped, c.entries.len()), (0, 1));
        }
        for (start, kept) in [("16010101", MAX_EVENTS), ("16010131", 0)] {
            let one = event(&format!(
                "DTSTART:{start}T100000\nRRULE:FREQ=MONTHLY;COUNT=4000000000"
            ));
            let c = calendar(&one.repeat(MAX_EVENTS));
            assert_eq!(c.entries.len(), kept, "{start}");
            assert_eq!(c.skipped, MAX_EVENTS - kept, "{start}");
            let times = |c: &Calendar| {
                let began = std::time::Instant::now();
                (starts(c, 366).len(), began.elapsed())
            };
            let (found, counted) = times(&c);
            assert_eq!(found, if kept > 0 { MAX_FOUND } else { 0 });
            // The centuries before are reckoned, not gone through: that takes 50 to 100 times as
            // long as the same rule without a count.
            let plain = calendar(&one.replace(";COUNT=4000000000", "").repeat(MAX_EVENTS));
            let (_, plain) = times(&plain);
            assert!(counted < plain * 20, "{counted:?}, {plain:?} without");
        }
        // Minutes before; the bound is only wide enough for a busy computer.
        assert!(began.elapsed().as_secs() < 60, "{:?}", began.elapsed());
    }

    #[test]
    fn a_count_is_the_same_reckoned_or_gone_through() {
        // The last of 24 is in December 2026 for both; the 31st is not in every month.
        let steady = rule("DTSTART:20250115T100000", "FREQ=MONTHLY;COUNT=24", 720);
        assert_eq!(steady.len(), 12);
        assert_eq!(steady[11], "2026-12-15 10:00");
        let odd = rule("DTSTART:20250131T100000", "FREQ=MONTHLY;COUNT=14", 720);
        assert_eq!(odd.len(), 7);
        assert_eq!(odd[6], "2026-12-31 10:00");
    }

    #[test]
    fn one_event_with_its_text_place_and_times() {
        let zone = istanbul();
        let c = calendar(&event(
            "UID:1\nSUMMARY;LANGUAGE=tr:Toplantı\\, proje\\; plan \\\\ not\\nikinci\n satır \n \
             devamı\nLOCATION:Oda 3\nDTSTART;TZID=\"Europe/Istanbul\":20261225T100000\n\
             DTEND;TZID=Europe/Istanbul:20261225T113000\nDESCRIPTION:uzun",
        ));
        let from = zone.utc(wall(2026, 12, 25, 0, 0));
        let found = c.between(from, from + DAY);
        assert_eq!(
            found,
            [Event {
                summary: "Toplantı, proje; plan \\ not ikincisatır devamı".into(),
                location: "Oda 3".into(),
                start: from + 10 * 3600,
                end: from + 11 * 3600 + 1800,
                all_day: false,
                zone_unknown: false,
                link: None,
            }]
        );
        // The end is not part of either.
        assert!(c.between(from + 11 * 3600 + 1800, from + DAY).is_empty());
        assert!(c.between(from, from + 10 * 3600).is_empty());
        assert_eq!(c.between(from + 11 * 3600, from + 12 * 3600).len(), 1);
        assert!(c.between(from + DAY, from).is_empty());
    }

    #[test]
    fn the_link_of_an_online_meeting() {
        let of = |lines: &str| {
            let c = calendar(&event(&format!(
                "SUMMARY:x\nDTSTART:20261225T070000Z\n{lines}"
            )));
            c.entries[0].link.clone()
        };
        let zoom = Some("https://zoom.us/j/1?pwd=a".to_owned());
        for lines in [
            "LOCATION:https://zoom.us/j/1?pwd=a",
            "URL:https://zoom.us/j/1?pwd=a",
            // A line break right after it, and a folded line within it.
            "DESCRIPTION:Merhaba\\,\\nhttps://zoom.\n us/j/1?pwd=a\\nŞifre 5",
            // The field for it goes before what somebody wrote.
            "DESCRIPTION:https://meet.google.com/abc-defg-hij\nLOCATION:https://zoom.us/j/1?pwd=a",
            "X-GOOGLE-CONFERENCE:https://zoom.us/j/1?pwd=a\nLOCATION:https://zoom.us/j/2",
        ] {
            assert_eq!(of(lines), zoom, "{lines}");
        }
        assert_eq!(of("LOCATION:https://zoom.us.example.com/j/1"), None);
        // An alarm's text is not the event's.
        assert_eq!(
            of("BEGIN:VALARM\nDESCRIPTION:https://zoom.us/j/1\nEND:VALARM"),
            None
        );
    }

    #[test]
    fn times_in_each_kind_of_zone() {
        for (line, at, unknown) in [
            ("DTSTART:20261225T070000Z", "2026-12-25 10:00", false),
            ("DTSTART:20261225T100000", "2026-12-25 10:00", false),
            (
                "DTSTART;TZID=Turkey Standard Time:20261225T100000",
                "2026-12-25 10:00",
                false,
            ),
            (
                "DTSTART;TZID=Europe/Berlin:20261225T100000",
                "2026-12-25 12:00",
                false,
            ),
            (
                "DTSTART;TZID=Europe/Berlin:20260725T100000",
                "2026-07-25 11:00",
                false,
            ),
            (
                "DTSTART;TZID=America/New_York:20261225T200000",
                "2026-12-26 04:00",
                false,
            ),
            (
                "DTSTART;TZID=Benim Saatim:20261225T100000",
                "2026-12-25 10:00",
                true,
            ),
            ("DTSTART;VALUE=DATE:20261225", "2026-12-25 00:00", false),
            ("dtstart:20261225T070000Z", "2026-12-25 10:00", false),
        ] {
            let c = calendar(&event(&format!("SUMMARY:x\n{line}")));
            assert_eq!(starts(&c, 365), [at], "{line}");
            let zone = istanbul();
            let from = zone.utc(wall(2026, 1, 1, 0, 0));
            let found = &c.between(from, from + 365 * DAY)[0];
            assert_eq!(found.zone_unknown, unknown, "{line}");
            assert_eq!(found.all_day, line.contains("DATE:"), "{line}");
        }
    }

    #[test]
    fn whole_days_are_local_and_last_until_their_end() {
        let zone = istanbul();
        let c = calendar(&event(
            "SUMMARY:gezi\nDTSTART;VALUE=DATE:20261230\nDTEND;VALUE=DATE:20270102",
        ));
        let midnight = |y, m, d| zone.utc(wall(y, m, d, 0, 0));
        let found = c.between(midnight(2027, 1, 1), midnight(2027, 1, 2));
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].start, found[0].end),
            (midnight(2026, 12, 30), midnight(2027, 1, 2))
        );
        assert!(
            c.between(midnight(2027, 1, 2), midnight(2027, 1, 3))
                .is_empty()
        );
        // Some programs end a single day on the day itself.
        let c = calendar(&event(
            "DTSTART;VALUE=DATE:20261230\nDTEND;VALUE=DATE:20261230",
        ));
        assert_eq!(
            c.between(midnight(2026, 12, 30), midnight(2026, 12, 31))
                .len(),
            1
        );
    }

    #[test]
    fn repeat_rules() {
        let start = "DTSTART;TZID=Europe/Istanbul:20260105T100000";
        for (text, days, dates) in [
            ("FREQ=DAILY;COUNT=3", 60, vec!["01-05", "01-06", "01-07"]),
            (
                "FREQ=DAILY;INTERVAL=10;UNTIL=20260125",
                60,
                vec!["01-05", "01-15", "01-25"],
            ),
            (
                "FREQ=DAILY;UNTIL=20260107T070000Z",
                60,
                vec!["01-05", "01-06", "01-07"],
            ),
            (
                "FREQ=DAILY;UNTIL=20260107T065959Z",
                60,
                vec!["01-05", "01-06"],
            ),
            (
                "FREQ=DAILY;UNTIL=20260106T100000",
                60,
                vec!["01-05", "01-06"],
            ),
            ("FREQ=WEEKLY;COUNT=2", 60, vec!["01-05", "01-12"]),
            (
                "FREQ=WEEKLY;BYDAY=MO,WE,FR;COUNT=5",
                60,
                vec!["01-05", "01-07", "01-09", "01-12", "01-14"],
            ),
            (
                "FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,SU;COUNT=4",
                60,
                vec!["01-06", "01-11", "01-20", "01-25"],
            ),
            // With weeks from Sunday the first one ends before Sunday the 11th.
            (
                "FREQ=WEEKLY;INTERVAL=2;BYDAY=TU,SU;WKST=SU;COUNT=4",
                60,
                vec!["01-06", "01-18", "01-20", "02-01"],
            ),
            ("FREQ=MONTHLY;COUNT=3", 200, vec!["01-05", "02-05", "03-05"]),
            (
                "FREQ=MONTHLY;BYMONTHDAY=5;COUNT=2",
                200,
                vec!["01-05", "02-05"],
            ),
            ("FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=5", 300, vec!["01-05"]),
            ("freq=daily;count=2", 60, vec!["01-05", "01-06"]),
        ] {
            let want: Vec<String> = dates.iter().map(|d| format!("2026-{d} 10:00")).collect();
            assert_eq!(rule(start, text, days), want, "{text}");
        }
    }

    #[test]
    fn long_running_rules_reach_the_range() {
        // 2000-01-03 was a Monday, and so is 2026-01-05.
        let old = "DTSTART;TZID=Europe/Istanbul:20000103T100000";
        for (text, dates) in [
            ("FREQ=DAILY;INTERVAL=7", vec!["01-05", "01-12"]),
            (
                "FREQ=WEEKLY;BYDAY=MO,TH",
                vec!["01-01", "01-05", "01-08", "01-12"],
            ),
            ("FREQ=WEEKLY", vec!["01-05", "01-12"]),
            ("FREQ=MONTHLY", vec!["01-03"]),
            ("FREQ=YEARLY", vec!["01-03"]),
            // 2026-01-05 is 1357 weeks after the start, so the 1358th time.
            ("FREQ=WEEKLY;COUNT=1358", vec!["01-05"]),
            ("FREQ=WEEKLY;COUNT=1357", vec![]),
            ("FREQ=WEEKLY;BYDAY=MO,TH;COUNT=2715", vec!["01-01", "01-05"]),
            ("FREQ=DAILY;COUNT=9498", vec!["01-01", "01-02", "01-03"]),
            ("FREQ=MONTHLY;COUNT=313", vec!["01-03"]),
            ("FREQ=MONTHLY;COUNT=312", vec![]),
        ] {
            let want: Vec<String> = dates.iter().map(|d| format!("2026-{d} 10:00")).collect();
            assert_eq!(rule(old, text, 14), want, "{text}");
        }
    }

    #[test]
    fn days_a_month_or_year_lacks_are_passed_over() {
        let last = "DTSTART;TZID=Europe/Istanbul:20260131T100000";
        assert_eq!(
            rule(last, "FREQ=MONTHLY;COUNT=4", 365),
            [
                "2026-01-31 10:00",
                "2026-03-31 10:00",
                "2026-05-31 10:00",
                "2026-07-31 10:00"
            ]
        );
        let c = calendar(&event("DTSTART;VALUE=DATE:16040229\nRRULE:FREQ=YEARLY"));
        let zone = istanbul();
        let year = |y| {
            let from = zone.utc(wall(y, 1, 1, 0, 0));
            let found = c.between(from, from + 365 * DAY);
            found.first().map(|e| zone.wall(e.start).date())
        };
        assert_eq!((year(2027), year(2028)), (None, Some((2028, 2, 29))));
    }

    #[test]
    fn a_series_keeps_the_hour_of_its_own_zone_over_daylight_saving() {
        // Berlin's clocks change on 2026-03-29; Istanbul's do not.
        let berlin_time = "DTSTART;TZID=Europe/Berlin:20260328T100000";
        assert_eq!(
            rule(berlin_time, "FREQ=DAILY;COUNT=2", 365),
            ["2026-03-28 12:00", "2026-03-29 11:00"]
        );
        // One in UTC stays with UTC.
        assert_eq!(
            rule("DTSTART:20260328T090000Z", "FREQ=DAILY;COUNT=2", 365),
            ["2026-03-28 12:00", "2026-03-29 12:00"]
        );
        // A whole day is 23 hours long that night.
        let text = event("DTSTART;VALUE=DATE:20260329");
        let c = Calendar::parse(&text, &berlin()).unwrap();
        let from = berlin().utc(wall(2026, 3, 29, 0, 0));
        let found = &c.between(from, from + 3600)[0];
        assert_eq!(found.end - found.start, 23 * 3600);
    }

    #[test]
    fn left_out_and_changed_repetitions() {
        let series = "UID:a\nSUMMARY:eski\nDTSTART;TZID=Europe/Istanbul:20260105T100000\n\
                      RRULE:FREQ=DAILY;COUNT=5";
        // A count goes on over what is left out.
        let c = calendar(&event(&format!(
            "{series}\nEXDATE;TZID=Europe/Istanbul:20260106T100000,20260107T100000\n\
             EXDATE:20260109T070000Z"
        )));
        assert_eq!(starts(&c, 60), ["2026-01-05 10:00", "2026-01-08 10:00"]);
        let c = calendar(&event(&format!("{series}\nEXDATE;VALUE=DATE:20260106")));
        assert_eq!(starts(&c, 60).len(), 4);
        // One moved to the evening and one called off, whatever the order in the file.
        let moved = event(
            "UID:a\nSUMMARY:yeni\nRECURRENCE-ID;TZID=Europe/Istanbul:20260106T100000\n\
             DTSTART;TZID=Europe/Istanbul:20260106T190000",
        );
        let off = event(
            "UID:a\nSTATUS:CANCELLED\nRECURRENCE-ID:20260107T070000Z\nDTSTART:20260107T070000Z",
        );
        let whole = event(series);
        for text in [
            format!("{moved}{whole}{off}"),
            format!("{whole}{off}{moved}"),
        ] {
            let c = calendar(&text);
            assert_eq!(c.skipped, 0);
            assert_eq!(
                starts(&c, 60),
                [
                    "2026-01-05 10:00",
                    "2026-01-06 19:00",
                    "2026-01-08 10:00",
                    "2026-01-09 10:00"
                ]
            );
        }
        let c = calendar(&event("STATUS:CANCELLED\nDTSTART:20260107T070000Z"));
        assert!(starts(&c, 60).is_empty() && c.skipped == 0);
    }

    #[test]
    fn what_is_not_understood_is_skipped_and_counted() {
        for bad in [
            "SUMMARY:zamansız",
            "DTSTART:yarın",
            "DTSTART:20261325T100000",
            "DTSTART:20260229T100000",
            "DTSTART:20261225T250000",
            "DTSTART:2026-12-25T10:00:00",
            "DTSTART:20261225T10",
            "DTSTART:+026122T100000",
            "DTSTART:00011225T100000",
            "DTSTART:2026122çT100000",
            "DTSTART:20261225T100000\nDTEND:x",
            "DTSTART:20261225T100000\nDTEND;VALUE=DATE:20261226",
            "DTSTART:20261225T100000\nEXDATE:x",
            "DTSTART:20261225T100000\nRDATE:20261226T100000",
            "DTSTART:20261225T100000\nRRULE:FREQ=HOURLY",
            "DTSTART:20261225T100000\nRRULE:COUNT=3",
            "DTSTART:20261225T100000\nRRULE:FREQ=DAILY;INTERVAL=0",
            "DTSTART:20261225T100000\nRRULE:FREQ=DAILY;INTERVAL=-1",
            "DTSTART:20261225T100000\nRRULE:FREQ=DAILY;INTERVAL=99999999999999999999",
            "DTSTART:20261225T100000\nRRULE:FREQ=DAILY;COUNT=0",
            "DTSTART:20261225T100000\nRRULE:FREQ=DAILY;UNTIL=x",
            "DTSTART:20261225T100000\nRRULE:FREQ=MONTHLY;BYDAY=2TU",
            "DTSTART:20261225T100000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1",
            "DTSTART:20261225T100000\nRRULE:FREQ=WEEKLY;BYDAY=",
            "DTSTART:20261225T100000\nRRULE:FREQ=YEARLY;BYMONTHDAY=25",
            "DTSTART:20261225T100000\nRRULE:FREQ=DAILY;BYSETPOS=1",
            "DTSTART:20261225T100000\nRRULE:junk",
            "DTSTART:20261225T100000\nRRULE:FREQ=DAILY\nRRULE:FREQ=WEEKLY",
            "DTSTART:20260101T100000\nDTEND:20270101T100000\nRRULE:FREQ=DAILY",
        ] {
            let good = event("SUMMARY:iyi\nDTSTART:20260301T100000Z");
            let c = calendar(&format!("{}{good}", event(bad)));
            assert_eq!((c.skipped, c.entries.len()), (1, 1), "{bad}");
        }
    }

    #[test]
    fn junk_around_events_does_no_harm() {
        // An alarm's lines are not the event's.
        let c = calendar(&event(
            "SUMMARY:iş\nBEGIN:VALARM\nSUMMARY:alarm\nDTSTART:x\nEND:VALARM\n\
             DTSTART:20260301T100000Z",
        ));
        assert_eq!(c.entries.len(), 1);
        assert_eq!(c.entries[0].summary, "iş");
        // One without its end, then a good one, then one cut off by the end of the file.
        let text = format!(
            "\u{feff}rubbish\n\n: \n;;;\n\" : \nEND:VEVENT\nBEGIN:VEVENT\nDTSTART:20260301T100000Z\n{}\
             BEGIN:VEVENT\nDTSTART:20260301T100000Z\n",
            event("DTSTART:20260301T100000Z")
        );
        let c = Calendar::parse(&text, &istanbul()).unwrap();
        assert_eq!((c.skipped, c.entries.len()), (2, 1));
        for text in [
            "",
            " ",
            "\r",
            "\n \n",
            "BEGIN:VEVENT",
            "END:VEVENT",
            "<html></html>",
        ] {
            assert!(
                Calendar::parse(text, &istanbul())
                    .unwrap()
                    .entries
                    .is_empty()
            );
        }
        // Control characters and length.
        let c = calendar(&event(&format!(
            "SUMMARY:a\u{7}b\tc {}\nDTSTART:20260301T100000Z",
            "ç".repeat(5000)
        )));
        assert!(c.entries[0].summary.starts_with("a b c ç"));
        assert_eq!(c.entries[0].summary.chars().count(), MAX_TEXT);
    }

    #[test]
    fn a_duration_gives_the_end() {
        for (start, duration, secs) in [
            ("DTSTART:20261225T070000Z", "PT1H30M", 5400),
            ("DTSTART:20261225T070000Z", "+P1DT2H0M5S", 93_605),
            ("DTSTART:20261225T070000Z", "P2W", 14 * DAY),
            ("DTSTART;VALUE=DATE:20261225", "P2D", 2 * DAY),
        ] {
            let c = calendar(&event(&format!("{start}\nDURATION:{duration}")));
            let zone = istanbul();
            let from = zone.utc(wall(2026, 12, 25, 0, 0));
            let found = c.between(from, from + DAY);
            assert_eq!(found[0].end - found[0].start, secs, "{duration}");
        }
        for bad in [
            "DTSTART:20261225T070000Z\nDURATION:-PT1H",
            "DTSTART:20261225T070000Z\nDURATION:P",
            "DTSTART:20261225T070000Z\nDURATION:PT",
            "DTSTART:20261225T070000Z\nDURATION:1H",
            "DTSTART:20261225T070000Z\nDURATION:PT1X",
            "DTSTART:20261225T070000Z\nDURATION:PT5",
            "DTSTART:20261225T070000Z\nDURATION:P99999999999D",
            "DTSTART:20261225T070000Z\nDURATION:P4000D",
            "DTSTART:20261225T070000Z\nDURATION:PT1H\nDTEND:20261225T090000Z",
            "DTSTART;VALUE=DATE:20261225\nDURATION:PT1H",
        ] {
            let c = calendar(&event(bad));
            assert_eq!((c.skipped, c.entries.len()), (1, 0), "{bad}");
        }
    }

    #[test]
    fn only_a_whole_calendar_file_is_read() {
        let zone = istanbul();
        let dir = std::env::temp_dir().join(format!("nyx-agenda-ics-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("takvim.ics");
        let read = |text: &str| {
            std::fs::write(&path, text).unwrap();
            Calendar::read(&path, &zone).map(|c| c.entries.len())
        };
        let one = event("DTSTART:20260301T100000Z");
        let whole = format!("\u{feff}BEGIN:VCALENDAR\r\n{one}END:VCALENDAR\r\n");
        assert_eq!(read(&whole).unwrap(), 1);
        assert_eq!(read("BEGIN:VCALENDAR\nEND:VCALENDAR").unwrap(), 0);
        for bad in [
            "",
            "<html></html>",
            &whole[..whole.len() - 5],
            &" ".repeat(MAX_ICS + 1),
        ] {
            let kind = read(bad).unwrap_err().kind();
            assert_eq!(kind, io::ErrorKind::InvalidData);
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            Calendar::read(&path, &zone).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn size_and_number_are_capped() {
        let zone = istanbul();
        assert_eq!(
            Calendar::parse(&" ".repeat(MAX_ICS + 1), &zone).unwrap_err(),
            TooBig
        );
        let one = event("DTSTART:20260301T100000Z\nRRULE:FREQ=DAILY");
        let c = Calendar::parse(&one.repeat(MAX_EVENTS + 5), &zone).unwrap();
        assert_eq!((c.skipped, c.entries.len()), (5, MAX_EVENTS));
        let from = zone.utc(wall(2026, 3, 1, 0, 0));
        assert_eq!(c.between(from, from + DAY).len(), MAX_FOUND);
        // The soonest ones are the ones kept.
        let late = event("SUMMARY:geç\nDTSTART:20260309T100000Z").repeat(2 * MAX_FOUND);
        let soon = event("SUMMARY:erken\nDTSTART:20260302T100000Z").repeat(3);
        let c = Calendar::parse(&format!("{late}{late}{late}{soon}"), &zone).unwrap();
        let found = c.between(from, from + 30 * DAY);
        assert_eq!(found.len(), MAX_FOUND);
        assert!(found[..3].iter().all(|e| e.summary == "erken"));
        // A range too long to go through is cut, whatever it is.
        let c = calendar(&event("DTSTART:20260301T100000Z\nRRULE:FREQ=YEARLY"));
        assert_eq!(c.between(from, i64::MAX).len(), 2);
        assert!(c.between(i64::MIN, i64::MAX).is_empty());
    }

    #[test]
    fn no_cut_or_changed_file_panics() {
        let zone = istanbul();
        let good = event(
            "UID:ü\nSUMMARY:Doğum\\, günü\\\nDTSTART;TZID=\"Europe/Berlin\":20260301T100000\n\
             DTEND;TZID=Europe/Berlin:20260301T110000\nRRULE:FREQ=WEEKLY;BYDAY=MO,SU;\
             UNTIL=20261231T000000Z\nEXDATE:20260302T090000Z",
        );
        let from = zone.utc(wall(2026, 3, 1, 0, 0));
        for (at, _) in good.char_indices() {
            for with in ["", "\n", ":", ";", "=", "9", "ç", "\"", "-"] {
                let text = format!("{}{with}{}", &good[..at], good[at..].get(1..).unwrap_or(""));
                if let Ok(c) = Calendar::parse(&text, &zone) {
                    let _ = c.between(from, from + 40 * DAY);
                }
            }
        }
    }
}
