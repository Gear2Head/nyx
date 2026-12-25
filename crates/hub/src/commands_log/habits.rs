//! Finds commands the user often says together ("ışığı kapat", then "müziği durdur") in the
//! command log, to suggest one routine for them. It only counts what the opt-in log on this
//! computer holds: no model, nothing sent, nothing kept or suggested while the log is off. A declined
//! suggestion, or one she asked about, is a line of the same log, so it is forgotten when the log is cleared or its older
//! half, with the commands it came from, is dropped.

use std::collections::HashSet;

use super::*;
use crate::{
    command::{Site, Wireless},
    voice::routines::{self, MAX_ACTIONS, MAX_ROUTINES},
};

/// Commands said within this many seconds of each other are said together.
const TOGETHER: u64 = 2 * 60;
/// She asks about a habit at most once in this many seconds.
const ASK_EVERY: u64 = 24 * 60 * 60;
/// Times nearer than this many seconds are one time: trying something out over and over is no habit.
const APART: u64 = 60 * 60;
/// Seen together this often at least before a routine is suggested.
const MIN_TIMES: u32 = 4;
/// Only the last 30 days count, so a habit given up is not suggested.
const RECENT: u64 = 30 * 86_400;
/// The most commands counted, the newest ones.
const MAX_SAID: usize = 2000;
/// How many commands before one are looked at for what was said with it.
const LOOK_BACK: usize = 12;
/// How many wordings of a command are tried for one that a routine takes.
const MAX_WORDINGS: usize = 3;
/// The most wordings no routine takes that are tried in all, so the UI thread never works on them
/// for long.
const MAX_REFUSED: usize = 200;
/// The most suggestions remembered as declined, and as asked about, the newest ones.
const MAX_DECLINED: usize = 256;

/// One command that ran.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Said {
    time: u64,
    text: String,
    /// Its action as the log has it, the same whatever the words were.
    does: String,
}

/// What the log says of the user's habits; see [`read`].
#[derive(Debug, Default)]
pub struct Past {
    /// The oldest first.
    said: Vec<Said>,
    /// The actions of each declined suggestion.
    declined: Vec<Vec<String>>,
    /// The actions of each suggestion she asked about aloud, and when.
    asked: Vec<(u64, Vec<String>)>,
}

/// A routine worth offering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// In the user's own words and in the order last said; joined with ", " they are what
    /// [`routines::add`] takes.
    pub commands: Vec<String>,
    /// How many times they were said together.
    pub times: u32,
    does: Vec<String>,
}

impl Suggestion {
    /// The commands as [`routines::add`] takes them.
    pub fn list(&self) -> String {
        self.commands.join(", ")
    }

    /// Whether `just`, what commands did and when, holds all of it within [`TOGETHER`] of `now`.
    pub fn just_said(&self, just: &[(u64, String)], now: u64) -> bool {
        self.does.iter().all(|does| {
            just.iter()
                .any(|(time, did)| did == does && now.saturating_sub(*time) <= TOGETHER)
        })
    }
}

/// Reads the log in `dir` for [`suggest`]; not for the UI thread. What ran no command, holds
/// several, is private, or was corrected, then or later, is left out.
pub fn read(dir: &Path, now: u64) -> io::Result<Past> {
    let mut past = Past::default();
    let mut corrected = HashSet::new();
    for name in [FILE, OLD] {
        let file = match File::open(dir.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            file => file?,
        };
        let mut bytes = Vec::new();
        // `append` keeps a file under its cap.
        file.take(2 * CAP).read_to_end(&mut bytes)?;
        for line in String::from_utf8_lossy(&bytes).lines().rev() {
            let Some(entry) = entry(line) else {
                if past.declined.len() < MAX_DECLINED {
                    past.declined
                        .extend(marked(line, DECLINED).map(|(_, does)| does));
                }
                if past.asked.len() < MAX_DECLINED {
                    past.asked.extend(marked(line, ASKED));
                }
                continue;
            };
            if !entry.fixed.is_empty() {
                corrected.insert(nyx_intent::normalize(&entry.text));
            } else if past.said.len() < MAX_SAID {
                past.said.extend(said(entry, now));
            }
        }
    }
    past.said
        .retain(|said| !corrected.contains(&nyx_intent::normalize(&said.text)));
    // The clock may have been set back in between.
    past.said.reverse();
    past.said.sort_by_key(|said| said.time);
    Ok(past)
}

/// `entry` as one command of the user's, if it is one that counts at `now`.
fn said(entry: Entry, now: u64) -> Option<Said> {
    let [does] = entry.actions.as_slice() else {
        return None;
    };
    let recent = entry.time <= now && now - entry.time <= RECENT;
    let short = |text: &str| text.chars().count() <= MAX_TEXT;
    let counts = recent
        && ran_a_command(&entry.tier)
        && short(&entry.text)
        && short(does)
        && recallable(&entry.text);
    counts.then(|| Said {
        time: entry.time,
        does: does.clone(),
        text: entry.text,
    })
}

const DECLINED: &str = "declined";
const ASKED: &str = "asked";

/// The time and the actions of a line [`mark`] wrote as `what`.
fn marked(line: &str, what: &str) -> Option<(u64, Vec<String>)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let all: Vec<String> = value[what]
        .as_array()?
        .iter()
        .filter_map(|does| does.as_str().map(str::to_owned))
        .collect();
    let time = value["time"].as_u64().unwrap_or_default();
    (2..=MAX_ACTIONS)
        .contains(&all.len())
        .then_some((time, all))
}

/// Writes that `suggestion` was `what`. It has no `text`, so the Asistan page and its corrections
/// pass over it.
fn mark(suggestion: &Suggestion, what: &str, time: u64) {
    let line = on().then(|| mark_line(suggestion, what, time));
    #[cfg(test)]
    WRITTEN.with_borrow_mut(|lines| lines.extend(line.clone()));
    if let Some(line) = line {
        send(Job::Line(line));
    }
}

fn mark_line(suggestion: &Suggestion, what: &str, time: u64) -> String {
    serde_json::json!({"time": time, what: suggestion.does}).to_string()
}

/// Keeps `one` as the newest of `all`.
fn push<T>(all: &mut Vec<T>, one: T) {
    all.push(one);
    if all.len() > MAX_DECLINED {
        all.remove(0);
    }
}

/// The user does not want `suggestion`: neither it nor one with more or fewer of the same commands
/// comes again, from `past` or from the log as long as it holds this.
pub fn decline(past: &mut Past, suggestion: &Suggestion) {
    push(&mut past.declined, suggestion.does.clone());
    mark(suggestion, DECLINED, now());
}

/// She asks about `suggestion` aloud at `now`.
pub fn asked(past: &mut Past, suggestion: &Suggestion, now: u64) {
    push(&mut past.asked, (now, suggestion.does.clone()));
    mark(suggestion, ASKED, now);
}

/// The routine to ask about aloud at `now`: never twice about the same commands, or more or fewer
/// of them, and none within [`ASK_EVERY`] of the last.
pub fn to_ask(past: &mut Past, now: u64) -> Option<Suggestion> {
    let recent = |time: u64| time <= now && now - time < ASK_EVERY;
    if past.asked.iter().any(|(time, _)| recent(*time)) {
        return None;
    }
    let declined = past.declined.len();
    let asked = past.asked.iter().map(|(_, does)| does.clone());
    past.declined.extend(asked);
    let found = suggest(past);
    past.declined.truncate(declined);
    found
}

/// The one routine most worth offering, or `None`. Every command in it is one [`routines::add`]
/// takes; one that is part of a routine already or was declined is passed over. `None` as well while
/// the log is off. For the UI thread, as the rules are.
pub fn suggest(past: &Past) -> Option<Suggestion> {
    if !on() || routines::all().len() >= MAX_ROUTINES {
        return None;
    }
    let mut habits = Habits::of(&past.said);
    let mut taken: Option<Vec<Vec<String>>> = None;
    // The sets that are routines already: each other pair in one would only grow into it again.
    let mut done: Vec<Vec<usize>> = Vec::new();
    for (pair, times) in habits.pairs() {
        if done.iter().any(|set| pair.iter().all(|k| set.contains(k))) {
            continue;
        }
        if !habits.fit(&pair) || habits.refused(&pair, &past.declined) {
            continue;
        }
        let set = habits.grown(pair, times, &past.declined);
        let does = habits.does(&set);
        let taken = taken.get_or_insert_with(in_routines);
        if taken.iter().any(|routine| within(&does, routine)) {
            done.push(set);
            continue;
        }
        let (times, order) = habits.together(&set);
        let commands = order
            .iter()
            .filter_map(|kind| Some(habits.command(*kind)?.0))
            .collect();
        return Some(Suggestion {
            commands,
            times,
            does,
        });
    }
    None
}

fn within(part: &[String], all: &[String]) -> bool {
    part.iter().all(|does| all.contains(does))
}

/// What each of the user's routines does, as the log would have it.
fn in_routines() -> Vec<Vec<String>> {
    routines::all()
        .iter()
        .map(|routine| {
            routines::pieces(&routine.commands)
                .iter()
                .filter_map(|piece| routines::step(piece).ok())
                .map(|(action, _)| format!("{action:?}"))
                .collect()
        })
        .collect()
}

/// The commands said, by what they do.
struct Habits<'a> {
    said: &'a [Said],
    /// Each different action; its place here is its kind.
    kinds: Vec<&'a str>,
    /// The kind of each command in `said`.
    kind: Vec<usize>,
    /// Where in `said` each kind is.
    places: Vec<Vec<usize>>,
    /// How often two kinds, the lower first, were near each other; only from [`MIN_TIMES`] on.
    near: HashMap<[usize; 2], u32>,
    /// The words and the action of each kind asked about so far; `None` for one no routine takes.
    commands: HashMap<usize, Option<(String, Action)>>,
    /// The wordings tried so far that no routine takes.
    refused: usize,
}

impl<'a> Habits<'a> {
    fn of(said: &'a [Said]) -> Self {
        let (mut kinds, mut kind) = (Vec::new(), Vec::new());
        let mut places: Vec<Vec<usize>> = Vec::new();
        let mut seen = HashMap::new();
        for (at, said) in said.iter().enumerate() {
            let this = *seen.entry(said.does.as_str()).or_insert_with(|| {
                kinds.push(said.does.as_str());
                places.push(Vec::new());
                kinds.len() - 1
            });
            kind.push(this);
            places[this].push(at);
        }
        let mut near: HashMap<[usize; 2], u32> = HashMap::new();
        for at in 0..said.len() {
            for before in at.saturating_sub(LOOK_BACK)..at {
                let [a, b] = [kind[before], kind[at]];
                if a != b && said[at].time - said[before].time <= TOGETHER {
                    *near.entry([a.min(b), a.max(b)]).or_default() += 1;
                }
            }
        }
        near.retain(|_, count| *count >= MIN_TIMES);
        Self {
            said,
            kinds,
            kind,
            places,
            near,
            commands: HashMap::new(),
            refused: 0,
        }
    }

    /// The pairs often said together and how often, the most frequent first, then the newest.
    fn pairs(&self) -> Vec<(Vec<usize>, u32)> {
        let mut pairs: Vec<(Vec<usize>, u32, usize)> = self
            .near
            .keys()
            .filter_map(|pair| {
                let (times, _) = self.together(pair);
                let alone = pair.map(|kind| self.together(&[kind]).0);
                // Two that are said all day long also meet by chance.
                let often = times >= MIN_TIMES && times * 2 >= alone[0].min(alone[1]);
                let last = pair.iter().filter_map(|kind| self.places[*kind].last());
                often.then(|| (pair.to_vec(), times, last.max().copied().unwrap_or(0)))
            })
            .collect();
        pairs.sort_by(|a, b| (b.1, b.2, &a.0).cmp(&(a.1, a.2, &b.0)));
        pairs.into_iter().map(|(set, n, _)| (set, n)).collect()
    }

    /// How many times all of `set` were said within [`TOGETHER`], and in which order the last time.
    fn together(&self, set: &[usize]) -> (u32, Vec<usize>) {
        let mut last: Vec<Option<usize>> = vec![None; set.len()];
        let mut order = Vec::new();
        let mut times = 0;
        let mut counted: Option<u64> = None;
        let all = set.iter().flat_map(|kind| &self.places[*kind]);
        let mut all: Vec<usize> = all.copied().collect();
        all.sort_unstable();
        for at in all {
            let Some(place) = set.iter().position(|k| *k == self.kind[at]) else {
                continue;
            };
            last[place] = Some(at);
            let Some(mut places) = last.iter().copied().collect::<Option<Vec<usize>>>() else {
                continue;
            };
            places.sort_unstable();
            let now = self.said[at].time;
            if now - self.said[places[0]].time > TOGETHER {
                continue;
            }
            order = places.into_iter().map(|at| self.kind[at]).collect();
            if counted.is_none_or(|before| now - before >= APART) {
                times += 1;
                counted = Some(now);
            }
        }
        (times, order)
    }

    /// The actions of `set`.
    fn does(&self, set: &[usize]) -> Vec<String> {
        set.iter().map(|&kind| self.kinds[kind].into()).collect()
    }

    /// Whether `set` is one of `declined`, or has more or fewer of the same commands.
    fn refused(&self, set: &[usize], declined: &[Vec<String>]) -> bool {
        let does = self.does(set);
        declined
            .iter()
            .any(|no| within(no, &does) || within(&does, no))
    }

    /// `set` with every other command that is mostly said with it too, short of a declined one;
    /// `times` is how often `set` itself was.
    fn grown(&mut self, mut set: Vec<usize>, times: u32, declined: &[Vec<String>]) -> Vec<usize> {
        while set.len() < MAX_ACTIONS {
            let mut best: Option<(u32, Vec<usize>)> = None;
            for kind in 0..self.kinds.len() {
                let close = |k: &usize| self.near.contains_key(&[kind.min(*k), kind.max(*k)]);
                // Never so for one in `set`, as nothing is near itself.
                if !set.iter().all(close) {
                    continue;
                }
                let mut more = set.clone();
                more.push(kind);
                let (seen, _) = self.together(&more);
                if seen >= MIN_TIMES
                    && seen * 3 >= times * 2
                    && best.as_ref().is_none_or(|(most, _)| seen > *most)
                    && self.fit(&more)
                    && !self.refused(&more, declined)
                {
                    best = Some((seen, more));
                }
            }
            let Some((_, more)) = best else {
                break;
            };
            set = more;
        }
        set
    }

    /// Whether `set` can be one routine: each is a command a routine takes, none undoes another
    /// and all of them fit in.
    fn fit(&mut self, set: &[usize]) -> bool {
        let Some(commands) = set
            .iter()
            .map(|&kind| self.command(kind))
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        let clash = commands
            .iter()
            .enumerate()
            .any(|(at, (_, a))| commands[..at].iter().any(|(_, b)| undoes(a, b)));
        let list: Vec<&str> = commands.iter().map(|(text, _)| text.as_str()).collect();
        !clash && routines::fits("rutin", &list.join(", ")).is_ok()
    }

    /// The user's newest words for a kind of command that a routine takes, and the action.
    fn command(&mut self, kind: usize) -> Option<(String, Action)> {
        if let Some(known) = self.commands.get(&kind) {
            return known.clone();
        }
        let mut tried: Vec<String> = Vec::new();
        let mut found = None;
        for (said, _) in self
            .said
            .iter()
            .zip(&self.kind)
            .rev()
            .filter(|(_, k)| **k == kind)
        {
            let key = nyx_intent::normalize(&said.text);
            if tried.contains(&key) {
                continue;
            }
            if self.refused >= MAX_REFUSED {
                break;
            }
            found = command(said);
            self.refused += usize::from(found.is_none());
            tried.push(key);
            if found.is_some() || tried.len() == MAX_WORDINGS {
                break;
            }
        }
        self.commands.insert(kind, found.clone());
        found
    }
}

/// The words of `said` and its action, if a routine would do the same with these words alone. They
/// may have been the answer to a question, or have been understood by a model.
fn command(said: &Said) -> Option<(String, Action)> {
    let text = said.text.trim().trim_end_matches(['.', '!', '?', '…']);
    // A routine cannot run another one.
    let another = routines::has(text);
    if another || routines::fits("rutin", text).is_err() || routines::pieces(text) != [text] {
        return None;
    }
    let (action, _) = routines::step(text).ok()?;
    (format!("{action:?}") == said.does).then(|| (text.to_owned(), action))
}

/// Whether the later of two commands leaves nothing of the earlier, as in "ışığı aç" and "ışığı
/// kapat": said together, but nobody wants both in one routine.
fn undoes(a: &Action, b: &Action) -> bool {
    /// What a command changes; `None` where one more is no change of the one before.
    fn part(action: &Action) -> Option<&'static str> {
        Some(match action {
            Action::Power(_) => "power",
            Action::Color(_) | Action::Scene(_) | Action::Mode(_) => "look",
            Action::Brightness(_) | Action::LightStep(_) => "light",
            Action::Screen(_) | Action::SetScreen(_) => "screen",
            Action::Radio(Wireless::Wifi, _) => "wifi",
            Action::Radio(Wireless::Bluetooth, _) => "bluetooth",
            Action::Later(..) | Action::CancelTimers => "timer",
            Action::Media(_) | Action::Playlist(_) | Action::Search(Site::Spotify, _) => "music",
            Action::Volume(_) | Action::SetVolume(_) => "volume",
            Action::Search(..) => "search",
            Action::Time => "time",
            Action::Open(_)
            | Action::App(_)
            | Action::Site(_)
            | Action::Path(_)
            | Action::Weather(_)
            | Action::Calc(_)
            | Action::Stop => return None,
        })
    }
    let dark = |a: &Action, b: &Action| {
        matches!(a, Action::Power(false)) && matches!(part(b), Some("look" | "light"))
    };
    match (a, b) {
        (Action::Later(_, a), Action::Later(_, b)) => undoes(a, b),
        _ => (part(a).is_some() && part(a) == part(b)) || dark(a, b) || dark(b, a),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::voice::routines::tests::fresh;

    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 86_400;

    /// The log of commands said at these many seconds before [`NOW`], read back.
    struct Log(PathBuf);

    impl Log {
        fn new(name: &str) -> Self {
            fresh(&[]);
            set_on(true);
            let dir =
                std::env::temp_dir().join(format!("nyx-habits-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("folder");
            Self(dir)
        }

        fn write(&self, line: &str) {
            append(&self.0, line, CAP).expect("written");
        }

        fn say_as(&self, ago: u64, text: &str, tier: Tier, actions: &[Action]) {
            self.write(&line(true, false, text, tier, actions, NOW - ago).expect("on"));
        }

        /// `text` with the action the rules give it.
        fn say(&self, ago: u64, text: &str) {
            let (action, _) = routines::step(text).expect(text);
            self.say_as(ago, text, Tier::Rule, &[action]);
        }

        /// `texts` said ten seconds apart on each of the last `days` days.
        fn daily(&self, days: u64, texts: &[&str]) {
            for day in (1..=days).rev() {
                for (at, text) in texts.iter().enumerate() {
                    self.say(day * DAY - 10 * at as u64, text);
                }
            }
        }

        fn suggest(&self) -> Option<Suggestion> {
            suggest(&read(&self.0, NOW).expect("read"))
        }

        /// The suggested commands and how often they were seen.
        fn found(&self) -> Option<(Vec<String>, u32)> {
            self.suggest().map(|s| (s.commands, s.times))
        }
    }

    impl Drop for Log {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn some(commands: &[&str], times: u32) -> Option<(Vec<String>, u32)> {
        Some((commands.iter().map(|c| (*c).to_owned()).collect(), times))
    }

    #[test]
    fn what_is_often_said_together_is_suggested_in_the_users_words() {
        let log = Log::new("pair");
        assert_eq!(log.found(), None, "no log, nothing to say");
        log.daily(3, &["ışığı kapat", "müziği durdur"]);
        assert_eq!(log.found(), None, "three times is not often");
        // Other words and the other order are the same habit.
        log.say(600, "Müziği durdur.");
        log.say(590, "Lambayı söndür!");
        assert_eq!(log.found(), some(&["Müziği durdur", "Lambayı söndür"], 4));
        let commands = log.suggest().expect("one").commands.join(", ");
        assert_eq!(
            routines::add(&mut Vec::new(), "çıkıyorum", &commands),
            Ok(())
        );
    }

    #[test]
    fn it_grows_by_what_is_mostly_said_with_it_only() {
        let log = Log::new("grown");
        log.daily(6, &["ışığı kapat", "müziği durdur", "saat kaç"]);
        assert_eq!(
            log.found(),
            some(&["ışığı kapat", "müziği durdur", "saat kaç"], 6)
        );
        let log = Log::new("not-grown");
        log.daily(9, &["ışığı kapat", "müziği durdur"]);
        for day in 1..=4 {
            log.say(day * DAY - 20, "saat kaç");
        }
        assert_eq!(log.found(), some(&["ışığı kapat", "müziği durdur"], 9));
        // No more than a routine holds.
        let log = Log::new("many");
        let all = [
            "ışığı aç",
            "müziği aç",
            "saat kaç",
            "hava nasıl",
            "sesi kıs",
            "chrome'u aç",
            "spotify'ı aç",
        ];
        log.daily(5, &all);
        let (commands, times) = log.found().expect("one");
        assert_eq!((commands.len(), times), (MAX_ACTIONS, 5));
        // Nor more letters than it holds.
        let log = Log::new("long");
        let long: Vec<String> = (1..=6)
            .map(|n| format!("google'da {} {n} ara", "uzun ".repeat(6).trim()))
            .collect();
        let long: Vec<&str> = long.iter().map(String::as_str).collect();
        log.daily(5, &long);
        assert_eq!(log.found(), None, "one search undoes another");
        let apps = ["chrome'u aç", "spotify'ı aç", "discord'u aç", "steam'i aç"];
        let long = apps.map(|app| format!("{} {app}", "lütfen ".repeat(7).trim()));
        let long: Vec<&str> = long.iter().map(String::as_str).collect();
        log.daily(5, &long);
        let (commands, _) = log.found().expect("some of them");
        let joined = commands.join(", ");
        assert_eq!(commands.len(), 3, "{joined}");
        assert_eq!(routines::add(&mut Vec::new(), "çıkıyorum", &joined), Ok(()));
    }

    #[test]
    fn far_apart_by_chance_or_over_and_over_is_no_habit() {
        // 121 seconds apart; at 120 it is one.
        for (gap, times) in [(121, None), (120, some(&["ışığı kapat", "saat kaç"], 5))] {
            let log = Log::new("apart");
            for day in (1..=5).rev() {
                log.say(day * DAY, "ışığı kapat");
                log.say(day * DAY - gap, "saat kaç");
            }
            assert_eq!(log.found(), times, "{gap}");
        }
        // In one second, the order is that of the log.
        let log = Log::new("second");
        for day in (1..=5).rev() {
            log.say(day * DAY, "saat kaç");
            log.say(day * DAY, "ışığı kapat");
        }
        assert_eq!(log.found(), some(&["saat kaç", "ışığı kapat"], 5));
        // Tried out ten times in an hour.
        let log = Log::new("over");
        for at in (1..=10).rev() {
            log.say(at * 300, "ışığı kapat");
            log.say(at * 300 - 5, "saat kaç");
        }
        assert_eq!(log.found(), None);
        // Both are said often, together only now and then.
        let log = Log::new("chance");
        for day in (1..=20).rev() {
            log.say(day * DAY, "ışığı kapat");
            let gap = if day % 5 == 0 { 30 } else { 7200 };
            log.say(day * DAY - gap, "saat kaç");
        }
        assert_eq!(log.found(), None);
        // A month ago, or by a clock that was ahead.
        let log = Log::new("old");
        for day in (31..=40).rev() {
            log.say(day * DAY, "ışığı kapat");
            log.say(day * DAY - 10, "saat kaç");
        }
        let past = read(&log.0, NOW - 100 * DAY).expect("read");
        assert!(past.said.is_empty(), "{past:?}");
        assert_eq!(log.found(), None);
    }

    #[test]
    fn what_a_routine_refuses_is_never_suggested() {
        for (text, action) in [
            ("bilgisayarı kapat", Action::Time),
            ("kübra bilgisayarı kapat", Action::Time),
            ("wifi kapat", Action::Radio(Wireless::Wifi, false)),
            ("bluetooth kapat", Action::Radio(Wireless::Bluetooth, false)),
            (
                "5 dakika sonra wifi kapat",
                Action::Later(
                    Duration::from_secs(300),
                    Box::new(Action::Radio(Wireless::Wifi, false)),
                ),
            ),
            ("ekranda not defterini aç", Action::Time),
            ("indirilenler klasörünü aç", Action::Time),
            ("dur", Action::Stop),
            // Understood by a model or as an answer, not by the rules.
            ("ortamı karart", Action::Power(false)),
            ("mavi", Action::Color([0, 0, 255])),
            // Other than what these words do.
            ("ışığı aç", Action::Power(false)),
            // Not one command of a list.
            ("saat kaç, ışığı aç", Action::Time),
        ] {
            let log = Log::new("refused");
            for day in (1..=8).rev() {
                log.say_as(day * DAY, text, Tier::Qwen, std::slice::from_ref(&action));
                log.say(day * DAY - 5, "müziği durdur");
            }
            assert_eq!(log.found(), None, "{text}");
            // It does not hide what was said around it.
            for day in (1..=8).rev() {
                log.say(day * DAY - 8, "ışığı mavi yap");
            }
            assert_eq!(
                log.found(),
                some(&["müziği durdur", "ışığı mavi yap"], 8),
                "{text}"
            );
        }
    }

    #[test]
    fn what_did_not_run_is_private_or_was_corrected_does_not_count() {
        let ran = [Action::Time];
        for (text, tier, actions) in [
            ("saat kaç", Tier::None, &ran[..]),
            ("saat kaç", Tier::Dropped, &ran),
            ("saat kaç", Tier::Warned, &ran),
            ("saat kaç", Tier::Question, &ran),
            ("saat kaç", Tier::GaveUp, &ran),
            ("saat kaç", Tier::Rule, &[]),
            ("saat kaç", Tier::Agy, &[Action::Time, Action::Power(true)]),
            ("wifi şifresi kedi1234", Tier::Rule, &ran),
        ] {
            let log = Log::new("private");
            for day in (1..=6).rev() {
                log.say(day * DAY, "ışığı kapat");
                log.say_as(day * DAY - 5, text, tier, actions);
            }
            assert_eq!(log.found(), None, "{text} {tier:?}");
        }
        // The log never writes such a line itself.
        let log = Log::new("secret");
        for day in (1..=6).rev() {
            log.say(day * DAY, "ışığı kapat");
            let text = "google'da şifrem kedi1234 ara";
            let (action, _) = routines::step(text).expect("a search");
            let time = NOW - day * DAY + 5;
            let action = format!("{action:?}");
            log.write(
                &serde_json::json!({"time": time, "text": text, "tier": "rule", "actions": [action]})
                    .to_string(),
            );
        }
        assert_eq!(log.found(), None);
        // One correction tells that these words are misheard, also the times before and after.
        let log = Log::new("corrected");
        log.daily(6, &["ışığı kapat", "saat kaç"]);
        assert!(log.found().is_some());
        let at = NOW - 3 * DAY + 10;
        amend(&log.0, at, "saat kaç", "saati aç").expect("fix");
        assert_eq!(log.found(), None);
        amend(&log.0, at, "saat kaç", "").expect("taken back");
        assert!(log.found().is_some());
        log.say(5000, "Saat kaç?");
        amend(&log.0, NOW - 5000, "Saat kaç?", "saati aç").expect("fix");
        assert_eq!(log.found(), None, "the same words");
    }

    #[test]
    fn commands_that_undo_each_other_are_no_routine() {
        for (a, b, together) in [
            ("ışığı aç", "ışığı kapat", false),
            ("ışığı mavi yap", "ışığı kapat", false),
            ("ışığı mavi yap", "ışığı kırmızı yap", false),
            ("sesi aç", "sesi kıs", false),
            ("müziği aç", "müziği durdur", false),
            ("ışığı aç", "ışığı mavi yap", true),
            ("chrome'u aç", "spotify'ı aç", true),
            ("10 dakika sonra ışığı kapat", "ışığı aç", true),
        ] {
            let log = Log::new("undo");
            log.daily(6, &[a, b]);
            assert_eq!(log.found().is_some(), together, "{a}, {b}");
        }
    }

    #[test]
    fn a_routine_there_is_already_is_not_suggested() {
        let log = Log::new("known");
        log.daily(6, &["ışığı kapat", "müziği durdur"]);
        fresh(&[("çıkıyorum", "Müziği durdur, saat kaç, lambayı söndür")]);
        assert_eq!(log.found(), None);
        fresh(&[("çıkıyorum", "ışığı kapat")]);
        assert!(log.found().is_some(), "only a part of it");
        // What starts another routine is no command of one.
        let clock = Log::new("phrase");
        clock.daily(6, &["ışığı kapat", "saat kaç"]);
        assert!(clock.found().is_some());
        fresh(&[("saat kaç", "ışığı kapat")]);
        assert_eq!(clock.found(), None);
        let many: Vec<String> = (0..MAX_ROUTINES).map(|n| format!("rutin {n}")).collect();
        let many: Vec<(&str, &str)> = many.iter().map(|p| (p.as_str(), "saat kaç")).collect();
        fresh(&many);
        assert_eq!(log.found(), None, "no room for one more");
        fresh(&[]);
    }

    #[test]
    fn a_declined_one_does_not_come_back_until_the_log_is_cleared() {
        let log = Log::new("declined");
        log.daily(6, &["ışığı kapat", "müziği durdur"]);
        let no = log.suggest().expect("one");
        written();
        let mut past = read(&log.0, NOW).expect("read");
        decline(&mut past, &no);
        assert_eq!(suggest(&past), None, "what was read knows it too");
        let line = written().pop().expect("on");
        assert!(!line.contains("ışığı"), "{line}");
        set_on(false);
        assert_eq!(log.suggest(), None, "the log is off");
        decline(&mut past, &no);
        assert!(written().is_empty(), "the log is off");
        set_on(true);
        log.write(&line);
        assert_eq!(log.found(), None);
        // Nor with one more command, but others still do.
        for day in 1..=6 {
            log.say(day * DAY - 15, "saat kaç");
        }
        let (commands, _) = log.found().expect("another pair");
        assert_eq!(commands.len(), 2, "{commands:?}");
        log.write(&mark_line(&log.suggest().expect("one"), DECLINED, NOW));
        let entries = recent(&log.0, 100).expect("read");
        assert_eq!(entries.len(), 18, "the page does not show it");
        // It stays with the older half of the log.
        let log = Log::new("rotated");
        log.write(&mark_line(&no, DECLINED, NOW));
        fs::rename(log.0.join(FILE), log.0.join(OLD)).expect("rotate");
        log.daily(6, &["ışığı kapat", "müziği durdur"]);
        assert_eq!(log.found(), None);
        remove(&log.0).expect("clear");
        log.daily(6, &["ışığı kapat", "müziği durdur"]);
        assert!(log.found().is_some());
    }

    #[test]
    fn a_full_log_whose_habits_are_routines_already_is_not_gone_through_for_long() {
        let log = Log::new("busy");
        let sites: Vec<String> = (0..90).map(|n| format!("s{n}.com'u aç")).collect();
        let does: Vec<Action> = sites
            .iter()
            .map(|text| routines::step(text).expect(text).0)
            .collect();
        for day in (1..=22).rev() {
            for (n, text) in sites.iter().enumerate() {
                // Six at a time, then nothing for ten minutes.
                let ago = day * DAY - (n / 6 * 600 + n % 6) as u64;
                log.say_as(ago, text, Tier::Rule, std::slice::from_ref(&does[n]));
            }
        }
        let past = read(&log.0, NOW).expect("read");
        assert_eq!(past.said.len(), 22 * 90);
        assert_eq!(Habits::of(&past.said).pairs().len(), 15 * 15);
        assert_eq!(
            suggest(&past).map(|s| (s.commands.len(), s.times)),
            Some((6, 22))
        );
        let lists: Vec<String> = sites.chunks(6).map(|six| six.join(", ")).collect();
        let phrases: Vec<String> = (0..15).map(|n| format!("rutin {n}")).collect();
        let all: Vec<(&str, &str)> = phrases
            .iter()
            .zip(&lists)
            .map(|(phrase, list)| (phrase.as_str(), list.as_str()))
            .collect();
        fresh(&all);
        assert_eq!(suggest(&past), None);
        fresh(&[]);
    }

    /// What the log says once `texts` were said together on each of the last five days.
    pub(crate) fn past(texts: &[&str]) -> Past {
        // Tests on other threads read theirs at the same time.
        let log = Log::new(&format!("past-{:?}", std::thread::current().id()));
        log.daily(5, texts);
        read(&log.0, NOW).expect("read")
    }

    #[test]
    fn she_asks_once_about_a_habit_and_once_a_day() {
        let log = Log::new("asked");
        log.daily(6, &["ışığı kapat", "müziği durdur"]);
        let mut past = read(&log.0, NOW).expect("read");
        let one = to_ask(&mut past, NOW).expect("a habit");
        asked(&mut past, &one, NOW);
        assert_eq!(to_ask(&mut past, NOW + 90 * DAY), None, "never twice");
        assert_eq!(suggest(&past), Some(one.clone()), "the card still has it");
        assert!(past.declined.is_empty());
        // The log keeps it, and the page and the counting pass over the line.
        log.write(&mark_line(&one, ASKED, NOW));
        let mut again = read(&log.0, NOW).expect("read");
        assert_eq!((again.said.len(), again.asked.len()), (12, 1));
        assert_eq!(to_ask(&mut again, NOW + 90 * DAY), None);
        let rows = recent(&log.0, 50).expect("read");
        assert!(!rows.iter().any(|e| e.text.is_empty()));
    }

    #[test]
    fn one_left_unanswered_does_not_keep_her_from_asking_about_the_next() {
        let log = Log::new("next");
        for day in (1..=5).rev() {
            log.say(day * DAY, "ışığı kapat");
            log.say(day * DAY - 10, "müziği durdur");
            log.say(day * DAY - 6 * 3600, "saat kaç");
            log.say(day * DAY - 6 * 3600 - 10, "sesi aç");
        }
        let mut past = read(&log.0, NOW).expect("read");
        let first = to_ask(&mut past, NOW).expect("a habit");
        asked(&mut past, &first, NOW);
        assert_eq!(to_ask(&mut past, NOW + DAY - 1), None);
        let next = to_ask(&mut past, NOW + DAY).expect("the other");
        assert!(!within(&first.does, &next.does));
        assert_eq!(suggest(&past), Some(first));
    }

    #[test]
    fn a_habit_ends_with_the_last_of_its_commands() {
        let log = Log::new("ends");
        log.daily(5, &["ışığı kapat", "müziği durdur"]);
        let one = log.suggest().expect("a habit");
        let does = |n: usize, ago: u64| (NOW - ago, one.does[n].clone());
        assert!(!one.just_said(&[does(0, 5)], NOW));
        assert!(one.just_said(&[does(1, 60), does(0, 5)], NOW));
        assert!(!one.just_said(&[does(0, TOGETHER + 1), does(1, 5)], NOW));
    }

    #[test]
    fn routines_there_are_do_not_hide_a_new_habit() {
        let sites: Vec<String> = (0..48).map(|n| format!("s{n}.com'u aç")).collect();
        let lists: Vec<String> = sites.chunks(6).map(|six| six.join(", ")).collect();
        let phrases: Vec<String> = (0..8).map(|n| format!("rutin {n}")).collect();
        let all: Vec<(&str, &str)> = phrases
            .iter()
            .zip(&lists)
            .map(|(phrase, list)| (phrase.as_str(), list.as_str()))
            .collect();
        let log = Log::new("hidden");
        for day in (1..=12).rev() {
            for (n, text) in sites.iter().enumerate() {
                log.say(day * DAY - (n / 6 * 600 + n % 6) as u64, text);
            }
            if day > 1 {
                log.say(day * DAY - 9000, "ışığı kapat");
                log.say(day * DAY - 9010, "müziği durdur");
            }
        }
        fresh(&all);
        assert_eq!(log.found(), some(&["ışığı kapat", "müziği durdur"], 11));
        fresh(&[]);
    }

    #[test]
    fn a_broken_or_full_log_is_read_within_bounds() {
        let log = Log::new("broken");
        for line in [
            "{not json",
            "7",
            r#"{"declined":7}"#,
            r#"{"declined":[1,2]}"#,
            r#"{"declined":[]}"#,
            r#"{"time":1,"text":"saat kaç","tier":"rule","actions":7}"#,
        ] {
            log.write(line);
        }
        log.write(&format!(r#"{{"declined":["{}"]}}"#, "x".repeat(5000)));
        for n in 0..MAX_DECLINED + 9 {
            log.write(&format!(r#"{{"declined":["a{n}","b"]}}"#));
        }
        for n in 0..MAX_SAID as u64 + 500 {
            // All in one second, each with its own action.
            log.say_as(9, "saat kaç", Tier::Rule, &[Action::Site(n.to_string())]);
        }
        log.daily(5, &["ışığı kapat", "müziği durdur"]);
        let past = read(&log.0, NOW).expect("read");
        assert_eq!(past.said.len(), MAX_SAID);
        assert_eq!(past.declined.len(), MAX_DECLINED);
        assert!(past.said.is_sorted_by_key(|said| said.time));
        assert_eq!(
            suggest(&past).map(|s| s.commands),
            some(&["ışığı kapat", "müziği durdur"], 5).map(|s| s.0)
        );
    }
}
