//! How much Nyx is used, as counts per day and nothing else: no sentence, no audio, no name of a
//! song, file or site ever comes here. The usage page and the mascot's care game read it.

pub mod care;
pub mod date;

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

use serde::{Deserialize, Serialize};

pub use care::{Care, Deed};

/// The weeks of the year's heatmap.
pub const WEEKS: usize = 53;

/// What a command was about. A fixed list, so no text of the user's can be kept by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Feature {
    Light,
    Screen,
    Radio,
    Timer,
    Media,
    Volume,
    Apps,
    Web,
    Music,
    Files,
    Weather,
    Calc,
    Clock,
    Other,
}

impl Feature {
    pub fn label(self) -> &'static str {
        match self {
            Feature::Light => "Işık",
            Feature::Screen => "Ekran parlaklığı",
            Feature::Radio => "Wi-Fi ve Bluetooth",
            Feature::Timer => "Zamanlayıcı",
            Feature::Media => "Medya",
            Feature::Volume => "Ses düzeyi",
            Feature::Apps => "Uygulama açma",
            Feature::Web => "Site ve arama",
            Feature::Music => "Çalma listesi",
            Feature::Files => "Dosya",
            Feature::Weather => "Hava durumu",
            Feature::Calc => "Hesap",
            Feature::Clock => "Saat",
            Feature::Other => "Diğer",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Day {
    pub commands: u32,
    pub talks: u32,
    pub local: u32,
    pub cloud: u32,
    /// Minutes the computer was in use while Nyx ran.
    pub minutes: u32,
    pub dictations: u32,
    /// Dictated words, and the seconds they were spoken in.
    pub words: u32,
    pub spoken: u32,
    pub features: BTreeMap<Feature, u32>,
}

impl Day {
    pub fn uses(&self) -> u32 {
        self.commands.saturating_add(self.talks)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub commands: u64,
    pub talks: u64,
    pub local: u64,
    pub cloud: u64,
    pub minutes: u64,
    pub dictations: u64,
    pub words: u64,
    pub spoken: u64,
    /// The most used first.
    pub features: Vec<(Feature, u64)>,
}

/// Words a minute that most people type; dictated ones are held against it.
pub const TYPED: u64 = 45;
/// The largest stats file read; a year of days is well under 1 MiB.
const MAX_FILE: u64 = 16 << 20;

impl Totals {
    /// Dictated words a minute.
    pub fn pace(&self) -> u64 {
        (self.words * 60).checked_div(self.spoken).unwrap_or(0)
    }

    /// The minutes that dictating saved over typing at [`TYPED`].
    pub fn saved(&self) -> u64 {
        (self.words * 60 / TYPED).saturating_sub(self.spoken) / 60
    }
}

/// The days a total is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Week,
    Month,
    All,
}

impl Period {
    /// How many days up to today it holds, or `None` for every day there is.
    pub fn days(self) -> Option<i32> {
        match self {
            Period::Week => Some(7),
            Period::Month => Some(30),
            Period::All => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    pub level: u32,
    /// Experience inside this level, and what the level takes.
    pub into: u64,
    pub needs: u64,
}

/// Level `n` begins at `50 * n * (n - 1)` experience.
pub fn level(xp: u64) -> Level {
    // The largest n with n * (n - 1) <= xp / 50.
    let level = (4 * (xp / 50) + 1).isqrt().div_ceil(2);
    Level {
        level: level as u32,
        into: xp - 50 * level * (level - 1),
        needs: 100 * level,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    /// Whether anything is counted.
    pub on: bool,
    /// Whether the desktop mascot stays instead of leaving after a command.
    pub stays: bool,
    /// The mascot's look, by its place in the list of looks.
    pub look: usize,
    /// By day since 1970-01-01.
    pub days: BTreeMap<i32, Day>,
    pub care: Care,
}

impl Default for Stats {
    fn default() -> Self {
        Stats {
            on: true,
            stays: false,
            look: 0,
            days: BTreeMap::new(),
            care: Care::default(),
        }
    }
}

impl Stats {
    fn day(&mut self, day: i32, change: impl FnOnce(&mut Day)) -> bool {
        if self.on {
            change(self.days.entry(day).or_default());
        }
        self.on
    }

    /// Counts one command about `features`; `false` while counting is off.
    pub fn command(&mut self, day: i32, features: &[Feature]) -> bool {
        self.day(day, |d| {
            d.commands = d.commands.saturating_add(1);
            for &f in features {
                let n = d.features.entry(f).or_default();
                *n = n.saturating_add(1);
            }
        })
    }

    pub fn talk(&mut self, day: i32) -> bool {
        self.day(day, |d| d.talks = d.talks.saturating_add(1))
    }

    pub fn model(&mut self, day: i32, cloud: bool) -> bool {
        self.day(day, |d| {
            let n = if cloud { &mut d.cloud } else { &mut d.local };
            *n = n.saturating_add(1);
        })
    }

    pub fn dictation(&mut self, day: i32, words: u32, ms: u32) -> bool {
        self.day(day, |d| {
            d.dictations = d.dictations.saturating_add(1);
            d.words = d.words.saturating_add(words);
            d.spoken = d.spoken.saturating_add(ms.div_ceil(1000));
        })
    }

    pub fn minute(&mut self, day: i32) -> bool {
        self.day(day, |d| {
            d.minutes = d.minutes.saturating_add(1).min(24 * 60)
        })
    }

    /// Forgets every count and the game; the user's choices stay.
    pub fn clear(&mut self) {
        self.days.clear();
        self.care = Care::default();
    }

    pub fn totals(&self) -> Totals {
        Self::sum(self.days.values())
    }

    /// The totals of `period`, whose last day is `today`.
    pub fn totals_of(&self, period: Period, today: i32) -> Totals {
        match period.days() {
            Some(n) => Self::sum(self.days.range(today - n + 1..=today).map(|(_, d)| d)),
            None => self.totals(),
        }
    }

    /// The seven days up to `today`, the seven before them, and the busiest day of the first, if
    /// any was used.
    pub fn weeks(&self, today: i32) -> (Totals, Totals, Option<i32>) {
        let sum = |to: i32| Self::sum(self.days.range(to - 6..=to).map(|(_, d)| d));
        let busiest = self
            .days
            .range(today - 6..=today)
            .filter(|(_, d)| d.uses() > 0)
            .max_by_key(|(_, d)| d.uses())
            .map(|(&day, _)| day);
        (sum(today), sum(today - 7), busiest)
    }

    fn sum<'a>(days: impl Iterator<Item = &'a Day>) -> Totals {
        let mut t = Totals::default();
        let mut features = BTreeMap::new();
        for d in days {
            t.commands += u64::from(d.commands);
            t.talks += u64::from(d.talks);
            t.local += u64::from(d.local);
            t.cloud += u64::from(d.cloud);
            t.minutes += u64::from(d.minutes);
            t.dictations += u64::from(d.dictations);
            t.words += u64::from(d.words);
            t.spoken += u64::from(d.spoken);
            for (&f, &n) in &d.features {
                *features.entry(f).or_insert(0) += u64::from(n);
            }
        }
        t.features = features.into_iter().collect();
        t.features.sort_by_key(|&(f, n)| (std::cmp::Reverse(n), f));
        t
    }

    /// Commands and talks, which earn treats.
    pub fn uses(&self) -> u64 {
        self.days.values().map(|d| u64::from(d.uses())).sum()
    }

    pub fn xp(&self) -> u64 {
        // Not through `totals`, which allocates: this is asked for on every frame.
        let (mut commands, mut talks, mut minutes) = (0u64, 0u64, 0u64);
        for d in self.days.values() {
            commands += u64::from(d.commands);
            talks += u64::from(d.talks);
            minutes += u64::from(d.minutes);
        }
        (commands * 5 + talks * 8 + minutes / 10).saturating_add(self.care.xp)
    }

    /// The days in a row with a command or a talk: the run that reaches `today` (a day not used
    /// yet does not break it), and the longest.
    pub fn streaks(&self, today: i32) -> (u32, u32) {
        let (mut longest, mut run, mut last) = (0, 0, None);
        for (&day, _) in self.days.iter().filter(|(_, d)| d.uses() > 0) {
            run = if last == Some(day - 1) { run + 1 } else { 1 };
            longest = longest.max(run);
            last = Some(day);
        }
        let current = if last.is_some_and(|d| d >= today - 1) {
            run
        } else {
            0
        };
        (current, longest)
    }

    /// The year up to `today`, week by week from Monday: each day's use from 0 (none) to 4, or
    /// -1 for a day still to come.
    pub fn heatmap(&self, today: i32) -> Vec<i32> {
        let first = today - date::weekday(today) as i32 - 7 * (WEEKS as i32 - 1);
        let uses = |day| self.days.get(&day).map_or(0, Day::uses);
        let most = (first..=today).map(uses).max().unwrap_or(0).max(4);
        (first..first + 7 * WEEKS as i32)
            .map(|day| {
                if day > today {
                    -1
                } else {
                    (uses(day) * 4).div_ceil(most) as i32
                }
            })
            .collect()
    }

    /// The last `n` days up to `today`, the oldest first.
    pub fn trend(&self, today: i32, n: usize) -> Vec<Day> {
        (0..n as i32)
            .rev()
            .map(|back| self.days.get(&(today - back)).cloned().unwrap_or_default())
            .collect()
    }

    /// The counts kept at `path`; a fresh start when there are none. A file that cannot be read
    /// is an error, so it is not written over with nothing.
    pub fn load(path: &Path) -> io::Result<Stats> {
        let mut text = String::new();
        match File::open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Stats::default()),
            file => file?.take(MAX_FILE + 1).read_to_string(&mut text)?,
        };
        if text.len() as u64 > MAX_FILE {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        serde_json::from_str(&text).map_err(io::Error::other)
    }

    /// Writes beside `path` first, so a cut power leaves the old file or the new one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let beside = path.with_extension("tmp");
        fs::write(&beside, serde_json::to_vec(self).map_err(io::Error::other)?)?;
        fs::rename(&beside, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_add_up_and_rank_the_features() {
        let mut s = Stats::default();
        s.command(10, &[Feature::Light]);
        s.command(11, &[Feature::Media, Feature::Volume]);
        s.command(11, &[Feature::Media]);
        s.talk(11);
        s.model(11, true);
        s.model(11, false);
        s.minute(11);
        let t = s.totals();
        assert_eq!(
            (t.commands, t.talks, t.local, t.cloud, t.minutes),
            (3, 1, 1, 1, 1)
        );
        assert_eq!(t.features[0], (Feature::Media, 2));
        assert_eq!(t.features.len(), 3);
        assert_eq!(s.xp(), 23);
    }

    #[test]
    fn dictation_is_counted_by_words_and_time() {
        let mut s = Stats::default();
        assert_eq!((s.totals().pace(), s.totals().saved()), (0, 0));
        s.dictation(1, 300, 119_100);
        s.dictation(2, 60, 30_000);
        let t = s.totals();
        assert_eq!((t.dictations, t.words, t.spoken), (2, 360, 150));
        assert_eq!((t.pace(), t.saved()), (144, 5));
        assert_eq!(s.uses(), 0, "no command");
        let old: Day = serde_json::from_str(r#"{"commands": 2}"#).unwrap();
        assert_eq!((old.commands, old.words), (2, 0));
    }

    #[test]
    fn a_week_is_held_against_the_one_before() {
        let mut s = Stats::default();
        assert_eq!(s.weeks(20).2, None);
        for day in [7, 13, 14, 15, 15, 20] {
            s.command(day, &[]);
        }
        let (now, before, busiest) = s.weeks(20);
        assert_eq!((now.commands, before.commands, busiest), (4, 2, Some(15)));
    }

    #[test]
    fn a_period_holds_its_last_days_and_no_other() {
        let mut s = Stats::default();
        for day in [100, 94, 93, 71, 70, 101] {
            s.command(day, &[Feature::Light]);
        }
        let commands = |period| s.totals_of(period, 100).commands;
        assert_eq!(commands(Period::Week), 2);
        assert_eq!(commands(Period::Month), 4);
        assert_eq!(commands(Period::All), 6);
        let week = s.totals_of(Period::Week, 100);
        assert_eq!(week.features, [(Feature::Light, 2)]);
        assert_eq!(s.totals_of(Period::Week, 60), Totals::default());
    }

    #[test]
    fn nothing_is_counted_while_off_and_clear_keeps_the_choices() {
        let mut s = Stats {
            on: false,
            stays: true,
            ..Stats::default()
        };
        assert!(!s.command(1, &[Feature::Light]) && !s.talk(1) && !s.minute(1));
        assert!(s.days.is_empty());
        s.on = true;
        s.talk(1);
        s.care.xp = 9;
        s.clear();
        assert!(s.days.is_empty() && s.care == Care::default());
        assert!(s.stays && s.on);
    }

    #[test]
    fn streaks() {
        let mut s = Stats::default();
        for day in [1, 2, 3, 7, 8] {
            s.talk(day);
        }
        s.minute(9);
        assert_eq!(s.streaks(8), (2, 3));
        assert_eq!(s.streaks(9), (2, 3), "today is not over");
        assert_eq!(s.streaks(10), (0, 3));
        assert_eq!(Stats::default().streaks(10), (0, 0));
    }

    #[test]
    fn heatmap_is_whole_weeks_ending_this_week() {
        let today = date::day(2026, 12, 25);
        let mut s = Stats::default();
        for _ in 0..8 {
            s.talk(today);
        }
        s.talk(today - 1);
        let map = s.heatmap(today);
        assert_eq!(map.len(), WEEKS * 7);
        let at = 7 * (WEEKS - 1) + 4;
        assert_eq!(map[at - 1..=at + 2], [1, 4, -1, -1]);
    }

    #[test]
    fn trend_ends_today() {
        let mut s = Stats::default();
        s.talk(5);
        let t = s.trend(6, 3);
        assert_eq!(t.iter().map(Day::uses).collect::<Vec<_>>(), [0, 1, 0]);
    }

    #[test]
    fn levels() {
        assert_eq!(
            level(0),
            Level {
                level: 1,
                into: 0,
                needs: 100
            }
        );
        assert_eq!(level(99).level, 1);
        assert_eq!(
            level(100),
            Level {
                level: 2,
                into: 0,
                needs: 200
            }
        );
        assert_eq!(level(300).level, 3);
    }

    #[test]
    fn saved_counts_come_back_and_a_broken_file_is_not_a_fresh_start() {
        let dir = std::env::temp_dir().join(format!("nyx-usage-{}", std::process::id()));
        let path = dir.join("usage.json");
        assert_eq!(Stats::load(&path).unwrap(), Stats::default());
        let mut s = Stats::default();
        s.command(3, &[Feature::Calc]);
        s.save(&path).unwrap();
        assert_eq!(Stats::load(&path).unwrap(), s);
        fs::write(&path, "{").unwrap();
        assert!(Stats::load(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
