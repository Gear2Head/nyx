//! What the island's small extras decide, apart from Windows: which activity the closed island
//! shows, how far a copy is, which files are downloads under way, whether a microphone or camera
//! is in use, which device just connected and what sky the weather scene draws.

pub mod ring;

use std::time::Duration;

/// One thing going on that the closed island can show.
#[derive(Clone, Debug, PartialEq)]
pub enum Activity {
    Music,
    /// A command that waits: the time left and what was said.
    Countdown {
        left: Duration,
        label: String,
    },
    /// A copy or a download; `share` is `None` when nothing tells how far it is, and `mb` is what
    /// a download holds so far.
    Transfer {
        label: String,
        share: Option<f32>,
        mb: Option<u64>,
    },
    /// A meeting is written down: for how long now, and whether the microphone is away.
    Meeting {
        time: Duration,
        deaf: bool,
    },
    /// Another program is in a call: which one, and for how long now.
    Call {
        app: &'static str,
        time: Duration,
    },
}

impl Activity {
    /// What makes two readings the same activity, so the choice stays on it.
    fn key(&self) -> (u8, &str) {
        match self {
            Self::Music => (0, ""),
            Self::Countdown { label, .. } => (1, label),
            Self::Transfer { label, .. } => (2, label),
            Self::Meeting { .. } => (3, ""),
            Self::Call { app, .. } => (4, app),
        }
    }
}

/// The activities at once and the one shown; the wheel moves through them.
#[derive(Debug, Default)]
pub struct Board {
    all: Vec<Activity>,
    chosen: usize,
}

impl Board {
    /// Takes the new readings. The choice stays on the same activity; one that ended gives way to
    /// the one now in its place, and a new one is shown at once.
    pub fn set(&mut self, mut all: Vec<Activity>) {
        all.sort_by_key(|a| a.key().0);
        // A meeting that is listened to stays in sight until the user turns away from it.
        let meets = matches!(self.shown(), Some((_, Activity::Meeting { .. })));
        let fresh = all
            .iter()
            .position(|a| *a != Activity::Music && !self.all.iter().any(|b| b.key() == a.key()));
        let kept = self
            .all
            .get(self.chosen)
            .and_then(|c| all.iter().position(|a| a.key() == c.key()));
        let first = if meets {
            kept.or(fresh)
        } else {
            fresh.or(kept)
        };
        self.chosen = first.unwrap_or_else(|| self.chosen.min(all.len().saturating_sub(1)));
        self.all = all;
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The one shown and its place among them.
    pub fn shown(&self) -> Option<(usize, &Activity)> {
        self.all.get(self.chosen).map(|a| (self.chosen, a))
    }

    /// Moves `steps` on, round at the ends.
    pub fn turn(&mut self, steps: i32) {
        let len = i64::try_from(self.all.len()).unwrap_or(0);
        if len > 0 {
            let at = i64::try_from(self.chosen).unwrap_or(0) + i64::from(steps);
            self.chosen = usize::try_from(at.rem_euclid(len)).unwrap_or(0);
        }
    }

    /// Whether the closed island needs its activity pill: anything but music alone.
    pub fn wants_pill(&self) -> bool {
        matches!(self.shown(), Some((_, a)) if *a != Activity::Music)
    }
}

/// Turns raw wheel deltas into whole notches; fine wheels send fractions of the 120 of one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wheel(i32);

impl Wheel {
    pub fn notches(&mut self, delta: i32) -> i32 {
        if delta.signum() != self.0.signum() {
            self.0 = 0;
        }
        self.0 = self.0.saturating_add(delta);
        let whole = self.0 / 120;
        self.0 -= whole * 120;
        whole
    }
}

/// The share of a copy from the title of Explorer's progress window, such as "%45 tamamlandı" or
/// "45% complete".
pub fn copy_share(title: &str) -> Option<f32> {
    let chars: Vec<char> = title.chars().take(256).collect();
    let digits = |range: &mut dyn Iterator<Item = usize>| {
        range
            .take_while(|&i| chars.get(i).is_some_and(char::is_ascii_digit))
            .collect::<Vec<_>>()
    };
    chars.iter().enumerate().find_map(|(at, &c)| {
        if c != '%' {
            return None;
        }
        let mut before = digits(&mut (0..at).rev());
        before.reverse();
        let run = if before.is_empty() {
            digits(&mut (at + 1..chars.len()))
        } else {
            before
        };
        let number: String = run.iter().map(|&i| chars[i]).collect();
        let percent: u32 = number.parse().ok()?;
        (percent <= 100).then_some(percent as f32 / 100.0)
    })
}

/// A browser still writing this file: its name without the marking ending.
pub fn partial_download(file_name: &str) -> Option<&str> {
    [".crdownload", ".part", ".opdownload", ".download"]
        .iter()
        .find_map(|end| {
            let at = file_name.len().checked_sub(end.len())?;
            let tail = file_name.get(at..)?;
            tail.eq_ignore_ascii_case(end).then(|| &file_name[..at])
        })
        .filter(|stem| !stem.is_empty())
}

/// Whether Windows' consent store says an app uses the microphone or camera now: it started and
/// has not stopped.
pub fn in_use(started: u64, stopped: u64) -> bool {
    started != 0 && stopped == 0
}

/// The program that calls people, from the name the consent store has for one that uses the
/// microphone: a path with `#` for `\\`, or a package.
// shortcut: they also hold the microphone in a sound test, and a browser's call is not known.
pub fn caller(name: &str) -> Option<&'static str> {
    let file = name.rsplit('#').next()?.to_ascii_lowercase();
    match file.as_str() {
        "ms-teams.exe" | "teams.exe" => Some("Teams"),
        "zoom.exe" => Some("Zoom"),
        "discord.exe" | "discordptb.exe" | "discordcanary.exe" => Some("Discord"),
        _ if file.starts_with("msteams_") || file.starts_with("microsoftteams_") => Some("Teams"),
        _ => None,
    }
}

/// Seconds since 1970 from a time in Windows' steps of 100 ns since 1601.
pub fn unix(filetime: u64) -> u64 {
    (filetime / 10_000_000).saturating_sub(11_644_473_600)
}

/// A device with a battery as last read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub connected: bool,
    pub battery: Option<u8>,
}

/// Tells which devices connected since the last read.
#[derive(Debug, Default)]
pub struct Devices(Option<Vec<String>>);

impl Devices {
    /// The devices that came now with a known battery. The first read only takes stock. A device
    /// whose battery is not known yet is told once it is.
    pub fn arrived(&mut self, now: &[Device]) -> Vec<(String, u8)> {
        let present: Vec<&Device> = now.iter().filter(|d| d.connected).collect();
        let Some(before) = &self.0 else {
            self.0 = Some(present.iter().map(|d| d.name.clone()).collect());
            return Vec::new();
        };
        let new: Vec<(String, u8)> = present
            .iter()
            .filter(|d| !before.contains(&d.name))
            .filter_map(|d| Some((d.name.clone(), d.battery?.min(100))))
            .collect();
        self.0 = Some(
            present
                .iter()
                .filter(|d| d.battery.is_some() || before.contains(&d.name))
                .map(|d| d.name.clone())
                .collect(),
        );
        new
    }
}

/// What the weather scene draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sky {
    Clear,
    Cloudy,
    Fog,
    Rain,
    Snow,
    Storm,
}

impl Sky {
    /// From a WMO weather code.
    pub fn of(code: u8) -> Self {
        match code {
            0 | 1 => Self::Clear,
            45 | 48 => Self::Fog,
            51..=67 | 80..=82 => Self::Rain,
            71..=77 | 85 | 86 => Self::Snow,
            95..=99 => Self::Storm,
            _ => Self::Cloudy,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timer(label: &str) -> Activity {
        Activity::Countdown {
            left: Duration::from_secs(9),
            label: label.into(),
        }
    }

    #[test]
    fn a_new_activity_shows_and_the_choice_follows_it() {
        let mut board = Board::default();
        board.set(vec![Activity::Music]);
        assert!(!board.wants_pill(), "music alone keeps its own notch");
        board.set(vec![Activity::Music, timer("a")]);
        assert_eq!(board.shown(), Some((1, &timer("a"))));
        board.turn(1);
        assert_eq!(board.shown(), Some((0, &Activity::Music)));
        assert!(!board.wants_pill());
        board.turn(-1);
        assert!(board.wants_pill());
        board.set(vec![timer("a")]);
        assert_eq!(board.shown(), Some((0, &timer("a"))));
        board.set(Vec::new());
        assert!(board.shown().is_none() && board.is_empty());
        board.turn(3);
    }

    #[test]
    fn a_growing_download_stays_the_same_activity() {
        let download = |mb| Activity::Transfer {
            label: "a.zip".into(),
            share: None,
            mb: Some(mb),
        };
        let mut board = Board::default();
        board.set(vec![timer("a"), download(1)]);
        board.set(vec![timer("a"), download(2)]);
        assert_eq!(board.shown(), Some((0, &timer("a"))));
    }

    #[test]
    fn a_meeting_stays_in_sight_until_the_user_turns_away() {
        let meeting = |secs| Activity::Meeting {
            time: Duration::from_secs(secs),
            deaf: false,
        };
        let mut board = Board::default();
        board.set(vec![Activity::Music, meeting(1)]);
        assert_eq!(board.shown(), Some((1, &meeting(1))));
        board.set(vec![Activity::Music, timer("a"), meeting(2)]);
        assert_eq!(board.shown(), Some((2, &meeting(2))), "a timer began");
        board.turn(-1);
        board.set(vec![Activity::Music, timer("a"), meeting(3)]);
        assert_eq!(board.shown(), Some((1, &timer("a"))));
        board.set(vec![Activity::Music]);
        assert!(!board.wants_pill());
    }

    #[test]
    fn wheel_fractions_add_up_and_a_turn_back_starts_over() {
        let mut wheel = Wheel::default();
        assert_eq!(wheel.notches(120), 1);
        assert_eq!(wheel.notches(60), 0);
        assert_eq!(wheel.notches(60), 1);
        assert_eq!(wheel.notches(60), 0);
        assert_eq!(wheel.notches(-60), 0);
        assert_eq!(wheel.notches(-180), -2);
    }

    #[test]
    fn a_copys_percent_is_read_in_either_order() {
        assert_eq!(copy_share("%45 tamamlandı"), Some(0.45));
        assert_eq!(copy_share("100% complete"), Some(1.0));
        assert_eq!(copy_share("3 öğe kopyalanıyor"), None);
        assert_eq!(copy_share("%999"), None);
        assert_eq!(copy_share("%"), None);
    }

    #[test]
    fn browsers_mark_what_they_still_write() {
        assert_eq!(partial_download("a.zip.crdownload"), Some("a.zip"));
        assert_eq!(partial_download("b.PART"), Some("b"));
        assert_eq!(partial_download(".part"), None);
        assert_eq!(partial_download("şarkı.mp3"), None);
        assert_eq!(partial_download("ş"), None);
    }

    #[test]
    fn a_device_is_told_once_when_it_connects_with_a_battery() {
        let device = |connected, battery| Device {
            name: "Kulaklık".into(),
            connected,
            battery,
        };
        let mut devices = Devices::default();
        assert!(devices.arrived(&[device(true, Some(80))]).is_empty());
        assert!(devices.arrived(&[device(false, Some(80))]).is_empty());
        assert!(devices.arrived(&[device(true, None)]).is_empty());
        assert_eq!(
            devices.arrived(&[device(true, Some(130))]),
            [("Kulaklık".to_owned(), 100)]
        );
        assert!(devices.arrived(&[device(true, Some(79))]).is_empty());
    }

    #[test]
    fn codes_map_to_skies() {
        for (code, sky) in [
            (0, Sky::Clear),
            (3, Sky::Cloudy),
            (48, Sky::Fog),
            (81, Sky::Rain),
            (86, Sky::Snow),
            (99, Sky::Storm),
        ] {
            assert_eq!(Sky::of(code), sky, "{code}");
        }
        assert!(in_use(1, 0) && !in_use(1, 2) && !in_use(0, 0));
    }

    #[test]
    fn a_call_is_known_by_the_program_that_holds_the_microphone() {
        for (name, app) in [
            (
                r"C:#Users#a#AppData#Local#Discord#app-1.0#Discord.exe",
                Some("Discord"),
            ),
            ("C:#Program Files#Zoom#bin#Zoom.exe", Some("Zoom")),
            ("MSTeams_8wekyb3d8bbwe", Some("Teams")),
            ("C:#Teams#obs64.exe", None),
            ("C:#x#notzoom.exe", None),
            ("", None),
        ] {
            assert_eq!(caller(name), app, "{name}");
        }
        assert_eq!(unix(116_444_736_000_000_000), 0);
        assert_eq!(unix(116_444_736_010_000_000), 1);
        assert_eq!(unix(5), 0);
    }

    #[test]
    fn a_call_shows_while_it_lasts_and_stays_one_as_its_time_runs() {
        let call = |s| Activity::Call {
            app: "Discord",
            time: Duration::from_secs(s),
        };
        let mut board = Board::default();
        board.set(vec![Activity::Music, call(1)]);
        assert!(board.wants_pill());
        board.turn(1);
        board.set(vec![Activity::Music, call(2)]);
        assert_eq!(
            board.shown(),
            Some((0, &Activity::Music)),
            "turned away from"
        );
        board.set(Vec::new());
        assert!(!board.wants_pill());
    }
}
