//! What plays, from the media controls Windows shows over the volume. One thread listens to the
//! events of the current session and reads it again only when one arrives.

use std::{
    io::{self, Cursor},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};

use slint::{Rgba8Pixel, SharedPixelBuffer};
use windows::{
    Foundation::TypedEventHandler,
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
        GlobalSystemMediaTransportControlsSessionPlaybackInfo as Info,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Media::MediaPlaybackAutoRepeatMode as Mode,
    Storage::Streams::DataReader,
};

/// A cover file larger than this is left out; real ones are a few hundred kilobytes.
const COVER_BYTES: u64 = 4 * 1024 * 1024;
/// The cover is shown at up to 88 logical pixels, so this is sharp up to 200 % scale.
const COVER_SIDE: u32 = 176;

/// How far a session can be trusted to name a song.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Player {
    /// A browser's tab or an app not known here: the title may be anything.
    #[default]
    Other,
    Music,
    Spotify,
}

/// The player by its application id, "Spotify.exe" or "SpotifyAB.SpotifyMusic_…!Spotify".
fn player(id: &str) -> Player {
    const MUSIC: [&str; 10] = [
        "appleinc.applemusic",
        "appleinc.itunes",
        "itunes",
        "microsoft.zunemusic",
        "tidal",
        "deezer",
        "foobar2000",
        "aimp",
        "musicbee",
        "winamp",
    ];
    let id = id.to_lowercase();
    if id.starts_with("spotify") {
        Player::Spotify
    } else if MUSIC.iter().any(|app| id.starts_with(app)) {
        Player::Music
    } else {
        Player::Other
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Playing {
    pub player: Player,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub can_previous: bool,
    pub can_toggle: bool,
    pub can_next: bool,
    /// The player lets the position be changed.
    pub can_seek: bool,
    /// Whether the tracks are shuffled; `None` when the player does not let it be changed.
    pub shuffle: Option<bool>,
    pub repeat: Option<Repeat>,
    /// How far the track is, when it was read.
    pub position: Duration,
    /// Zero when the player does not say.
    pub length: Duration,
}

/// What the island is told from the media thread.
pub enum Update {
    Now(Option<Playing>),
    /// A new cover for a new track; `None` when it has none or it could not be read.
    Cover(Option<SharedPixelBuffer<Rgba8Pixel>>),
    /// Windows did not give its media controls, so nothing about media is known.
    Unavailable,
    /// The players with a session, as their id and name, and the one the user picked.
    Players(Vec<(String, String)>, Option<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Previous,
    Toggle,
    Next,
    Shuffle,
    /// To the next of [`Repeat`].
    Repeat,
}

/// What begins again once it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repeat {
    Off,
    List,
    Track,
}

impl Repeat {
    fn next(self) -> Self {
        match self {
            Self::Off => Self::List,
            Self::List => Self::Track,
            Self::Track => Self::Off,
        }
    }

    fn of(mode: Mode) -> Self {
        match mode {
            Mode::List => Self::List,
            Mode::Track => Self::Track,
            _ => Self::Off,
        }
    }

    fn mode(self) -> Mode {
        match self {
            Self::Off => Mode::None,
            Self::List => Mode::List,
            Self::Track => Mode::Track,
        }
    }
}

/// The facts of one session as Windows gives them.
pub struct Facts {
    pub player: Player,
    pub status: Status,
    pub title: String,
    pub artist: String,
    /// Previous, play or pause, next, seek.
    pub controls: [bool; 4],
    pub shuffle: Option<bool>,
    pub repeat: Option<Repeat>,
    /// Position and length.
    pub timeline: (Duration, Duration),
}

/// A closed session or one without a title has nothing to show.
pub fn playing(facts: Option<Facts>) -> Option<Playing> {
    let facts = facts.filter(|f| f.status != Status::Closed && !f.title.trim().is_empty())?;
    let [can_previous, can_toggle, can_next, can_seek] = facts.controls;
    let (position, length) = facts.timeline;
    Some(Playing {
        player: facts.player,
        position: position.min(length),
        length,
        title: facts.title.trim().into(),
        artist: facts.artist.trim().into(),
        playing: facts.status == Status::Playing,
        can_previous,
        can_toggle,
        can_next,
        can_seek,
        shuffle: facts.shuffle,
        repeat: facts.repeat,
    })
}

enum Job {
    /// Windows picked another session.
    Session,
    /// The session's track or playback changed.
    Read,
    Press(Button),
    /// Moves the track to this share of its length.
    Seek(f32),
    Stop,
    /// Follow this player, or with `None` whichever Windows picks.
    Choose(Option<String>),
}

pub struct Media {
    jobs: Sender<Job>,
    generation: u64,
}

/// Each media thread has its own number, so a thread that ends late cannot speak for a newer one.
fn next_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Whether an update from thread `from` belongs to the island whose thread is `current`.
pub fn is_current(current: Option<u64>, from: u64) -> bool {
    current == Some(from)
}

impl Media {
    /// `deliver` gets every update with the thread's [`Media::generation`].
    pub fn start(deliver: fn(u64, Update)) -> io::Result<Self> {
        let generation = next_generation();
        let (jobs, inbox) = channel();
        let me = jobs.clone();
        // Not joined: a WinRT call can hang, and the main thread must not wait for it. The thread
        // ends at the next job it reads after `Stop`.
        std::thread::Builder::new()
            .name("island-media".into())
            .spawn(move || listen(&inbox, &me, |update| deliver(generation, update)))?;
        Ok(Self { jobs, generation })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn press(&self, button: Button) {
        // Fails only once the thread has ended, and then there is no session to press.
        let _ = self.jobs.send(Job::Press(button));
    }

    /// Reads the session now, without an event.
    pub fn read(&self) {
        let _ = self.jobs.send(Job::Read);
    }

    /// Follows the player of this id from now on, or with `None` whichever Windows picks.
    pub fn choose(&self, id: Option<String>) {
        let _ = self.jobs.send(Job::Choose(id));
    }

    /// Moves the track to `share` of its length, 0 to 1.
    pub fn seek(&self, share: f32) {
        let _ = self.jobs.send(Job::Seek(share));
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Stop);
    }
}

/// The current session, with the tokens of its two events while they could be subscribed.
struct Watched {
    session: Session,
    tokens: Option<(i64, i64)>,
}

impl Watched {
    /// A session whose events cannot be subscribed is still read, at every new session.
    fn new(session: Session, me: &Sender<Job>) -> Self {
        let tokens = subscribe(&session, me).ok();
        Self { session, tokens }
    }
}

fn subscribe(session: &Session, me: &Sender<Job>) -> windows::core::Result<(i64, i64)> {
    let (a, b) = (me.clone(), me.clone());
    let properties = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
        let _ = a.send(Job::Read);
        Ok(())
    }))?;
    let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
        let _ = b.send(Job::Read);
        Ok(())
    }));
    match playback {
        Ok(playback) => Ok((properties, playback)),
        Err(e) => {
            let _ = session.RemoveMediaPropertiesChanged(properties);
            Err(e)
        }
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        if let Some((properties, playback)) = self.tokens {
            let _ = self.session.RemoveMediaPropertiesChanged(properties);
            let _ = self.session.RemovePlaybackInfoChanged(playback);
        }
    }
}

/// What decides whether the cover is read again: a new track, or a cover that came later.
type Track = Option<(String, String, bool)>;

fn listen(inbox: &Receiver<Job>, me: &Sender<Job>, deliver: impl Fn(Update)) {
    let Ok(manager) = Manager::RequestAsync().and_then(|op| op.join()) else {
        return deliver(Update::Unavailable);
    };
    let tx = me.clone();
    let changed = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Job::Session);
        Ok(())
    }));
    let tx = me.clone();
    let listed = manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Job::Session);
        Ok(())
    }));
    let mut watched: Option<Watched> = None;
    let mut chosen: Option<String> = None;
    let mut players: Vec<(String, String)> = Vec::new();
    let mut track: Track = None;
    let mut next = Some(Job::Session);
    'jobs: while let Some(job) = next {
        // Events come in bursts; one read answers them all.
        let (mut session, mut read, mut presses, mut seek) = (false, false, Vec::new(), None);
        for job in std::iter::once(job).chain(inbox.try_iter()) {
            match job {
                Job::Session => session = true,
                Job::Read => read = true,
                Job::Press(button) => presses.push(button),
                Job::Seek(share) => seek = Some(share),
                Job::Stop => break 'jobs,
                Job::Choose(id) => {
                    chosen = id;
                    session = true;
                    // Told again even if the list is the same: the pick changed.
                    players.clear();
                }
            }
        }
        if session {
            drop(watched.take());
            let all = sessions(&manager);
            // A picked player that closed gives way to Windows' choice, for good.
            if chosen
                .as_ref()
                .is_some_and(|id| !all.iter().any(|(other, _)| other == id))
            {
                chosen = None;
            }
            watched = match &chosen {
                Some(id) => all
                    .iter()
                    .find(|(other, _)| other == id)
                    .map(|(_, s)| s.clone()),
                None => manager.GetCurrentSession().ok(),
            }
            .map(|s| Watched::new(s, me));
            let now: Vec<(String, String)> = all
                .iter()
                .map(|(id, _)| (id.clone(), player_name(id)))
                .collect();
            if now != players {
                players = now;
                deliver(Update::Players(players.clone(), chosen.clone()));
            }
            read = true;
        }
        if let Some(w) = &watched {
            // A player that tells of no change is read all the same.
            read |= !presses.is_empty();
            for button in presses {
                press(&w.session, button);
            }
            // The player may not report its new position, or may refuse it; either way the
            // island shows where it really is.
            if let Some(share) = seek {
                seek_to(&w.session, share);
                read = true;
            }
        }
        if read {
            let (now, properties) = describe(watched.as_ref().map(|w| &w.session));
            let thumbnail = properties.as_ref().is_some_and(|p| p.Thumbnail().is_ok());
            let key = now
                .as_ref()
                .map(|p| (p.title.clone(), p.artist.clone(), thumbnail));
            deliver(Update::Now(now));
            if key != track {
                track = key;
                let cover = properties
                    .filter(|_| thumbnail && track.is_some())
                    .and_then(|p| cover(&p));
                deliver(Update::Cover(cover));
            }
        }
        next = inbox.recv().ok();
    }
    drop(watched);
    if let Ok(token) = listed {
        let _ = manager.RemoveSessionsChanged(token);
    }
    if let Ok(token) = changed {
        let _ = manager.RemoveCurrentSessionChanged(token);
    }
}

/// The most players listed.
const MAX_PLAYERS: usize = 6;

/// Every player with a session, by its application id.
fn sessions(manager: &Manager) -> Vec<(String, Session)> {
    let Ok(all) = manager.GetSessions() else {
        return Vec::new();
    };
    all.into_iter()
        .filter_map(|s| {
            let id = s.SourceAppUserModelId().ok()?.to_string_lossy();
            Some((id, s))
        })
        .take(MAX_PLAYERS)
        .collect()
}

/// A readable name from an application id such as "SpotifyAB.SpotifyMusic_x!Spotify",
/// "chrome.exe" or a browser's bare hash.
fn player_name(id: &str) -> String {
    let app = id.rsplit('!').next().unwrap_or(id);
    let app = app.strip_suffix(".exe").unwrap_or(app);
    let app = app.rsplit(['.', '\\']).next().unwrap_or(app);
    if app.len() >= 16 && app.chars().all(|c| c.is_ascii_hexdigit()) {
        // Firefox names its session by a hash.
        return "Tarayıcı".into();
    }
    app.chars().take(32).collect()
}

/// A session that does not answer is shown as no session; there is nothing to do about it.
fn describe(session: Option<&Session>) -> (Option<Playing>, Option<Properties>) {
    let Some(session) = session else {
        return (None, None);
    };
    let properties = session
        .TryGetMediaPropertiesAsync()
        .and_then(|op| op.join())
        .ok();
    let info = session.GetPlaybackInfo().ok();
    let facts = properties.as_ref().zip(info).and_then(|(p, info)| {
        let controls = info.Controls().ok()?;
        Some(Facts {
            // Without its id the session is only not trusted.
            player: session
                .SourceAppUserModelId()
                .map(|id| player(&id.to_string_lossy()))
                .unwrap_or_default(),
            status: info.PlaybackStatus().ok()?,
            title: p.Title().ok()?.to_string_lossy(),
            artist: p.Artist().map(|a| a.to_string_lossy()).unwrap_or_default(),
            controls: [
                controls.IsPreviousEnabled().unwrap_or(false),
                controls.IsPlayPauseToggleEnabled().unwrap_or(false),
                controls.IsNextEnabled().unwrap_or(false),
                controls.IsPlaybackPositionEnabled().unwrap_or(false),
            ],
            shuffle: shuffled(&info),
            repeat: repeated(&info),
            timeline: session
                .GetTimelineProperties()
                .ok()
                .and_then(|t| {
                    let ticks = |span: windows::Foundation::TimeSpan| span.duration;
                    // Not `-`: it panics when the player's stamp is ahead of this clock.
                    let age = windows::Foundation::DateTime::now()
                        .universal_time
                        .saturating_sub(t.LastUpdatedTime().ok()?.universal_time);
                    Some(timeline(
                        ticks(t.StartTime().ok()?),
                        ticks(t.EndTime().ok()?),
                        ticks(t.Position().ok()?),
                        age,
                        info.PlaybackStatus().ok()? == Status::Playing,
                    ))
                })
                .unwrap_or_default(),
        })
    });
    (playing(facts), properties)
}

/// Whether the player shuffles, if it lets that be changed. One that does not tell is off.
fn shuffled(info: &Info) -> Option<bool> {
    info.Controls().ok()?.IsShuffleEnabled().ok()?.then(|| {
        info.IsShuffleActive()
            .and_then(|on| on.Value())
            .unwrap_or(false)
    })
}

/// What the player repeats, if it lets that be changed.
fn repeated(info: &Info) -> Option<Repeat> {
    info.Controls().ok()?.IsRepeatEnabled().ok()?.then(|| {
        info.AutoRepeatMode()
            .and_then(|mode| mode.Value())
            .map_or(Repeat::Off, Repeat::of)
    })
}

/// Position and length from the player's numbers in 100 ns ticks. A playing track moved on by
/// `age` since the player last reported; a paused one did not.
// shortcut: read at play, pause, track changes and the island's own seeks only, so a seek made in
// the player shows at the next of those;
// subscribe to TimelinePropertiesChanged if that ever feels late.
fn timeline(start: i64, end: i64, position: i64, age: i64, playing: bool) -> (Duration, Duration) {
    let length = end.saturating_sub(start).max(0);
    // A player that never stamps its position would otherwise look run to the end.
    let moved = if playing && age < length {
        age.max(0)
    } else {
        0
    };
    let at = position
        .saturating_sub(start)
        .saturating_add(moved)
        .clamp(0, length);
    let time = |ticks: i64| Duration::from_nanos((ticks as u64).saturating_mul(100));
    (time(at), time(length))
}

fn press(session: &Session, button: Button) {
    if crate::gate::pass("media key").is_err() {
        return;
    }
    let pressed = match button {
        Button::Previous => session.TrySkipPreviousAsync(),
        Button::Toggle => session.TryTogglePlayPauseAsync(),
        Button::Next => session.TrySkipNextAsync(),
        // From what the player says now, not from what was shown.
        Button::Shuffle => session.GetPlaybackInfo().and_then(|info| {
            session.TryChangeShuffleActiveAsync(!shuffled(&info).unwrap_or(false))
        }),
        Button::Repeat => session.GetPlaybackInfo().and_then(|info| {
            let next = repeated(&info).unwrap_or(Repeat::Off).next();
            session.TryChangeAutoRepeatModeAsync(next.mode())
        }),
    };
    // The player refuses quietly when it cannot; its next event shows the real state.
    let _ = pressed.and_then(|op| op.join());
}

/// Asks the player to move to `share` of the track. It refuses quietly when it cannot; the read
/// after it shows where the track really is.
fn seek_to(session: &Session, share: f32) {
    if crate::gate::pass("media key").is_err() {
        return;
    }
    let target = session.GetTimelineProperties().ok().and_then(|t| {
        position(
            t.StartTime().ok()?.duration,
            t.EndTime().ok()?.duration,
            share,
        )
    });
    if let Some(target) = target {
        let _ = session
            .TryChangePlaybackPositionAsync(target)
            .and_then(|op| op.join());
    }
}

/// The player's position in 100 ns ticks for `share` of a track from `start` to `end`; `None`
/// when the track has no length or the share is not a number.
fn position(start: i64, end: i64, share: f32) -> Option<i64> {
    let length = end.saturating_sub(start);
    if length <= 0 || !share.is_finite() {
        return None;
    }
    let share = f64::from(share.clamp(0.0, 1.0));
    Some(start.saturating_add((length as f64 * share).round() as i64))
}

/// The cover, made small. A missing or unreadable one only leaves the frame empty.
fn cover(properties: &Properties) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let stream = properties
        .Thumbnail()
        .ok()?
        .OpenReadAsync()
        .ok()?
        .join()
        .ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > COVER_BYTES {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    reader.LoadAsync(size as u32).ok()?.join().ok()?;
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let image = decode(&bytes)?;
    Some(SharedPixelBuffer::clone_from_slice(
        image.as_raw(),
        image.width(),
        image.height(),
    ))
}

/// The cover's own colour for the island's one accent: the saturation-weighted mean of a 16 × 16
/// grid, made bright and calm enough to read on the near-black surface. `None` for a grey cover.
pub fn accent(cover: &SharedPixelBuffer<Rgba8Pixel>) -> Option<[u8; 3]> {
    let (w, h) = (cover.width() as usize, cover.height() as usize);
    let pixels = cover.as_slice();
    if w == 0 || h == 0 || pixels.len() < w * h {
        return None;
    }
    let (mut sum, mut weight, mut count) = ([0.0f32; 3], 0.0f32, 0.0f32);
    for gy in 0..16 {
        for gx in 0..16 {
            let p = pixels[(gy * h / 16) * w + gx * w / 16];
            let rgb = [p.r, p.g, p.b].map(|c| f32::from(c) / 255.0);
            let s = hsl(rgb).1;
            for (total, c) in sum.iter_mut().zip(rgb) {
                *total += c * s;
            }
            weight += s;
            count += 1.0;
        }
    }
    if weight / count < 0.08 {
        return None;
    }
    let (hue, s, l) = hsl(sum.map(|c| c / weight));
    Some(rgb(hue, s.min(0.75), l.clamp(0.58, 0.72)).map(|c| (c * 255.0).round() as u8))
}

/// Hue in turns, saturation and lightness, all 0 to 1.
fn hsl([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let hue = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (hue / 6.0, s.min(1.0), l)
}

fn rgb(hue: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((hue * 6.0).rem_euclid(2.0) - 1.0).abs());
    let [r, g, b] = match (hue * 6.0) as u32 {
        0 => [c, x, 0.0],
        1 => [x, c, 0.0],
        2 => [0.0, c, x],
        3 => [0.0, x, c],
        4 => [x, 0.0, c],
        _ => [c, 0.0, x],
    };
    [r, g, b].map(|v| v + l - c / 2.0)
}

/// Decodes within fixed limits, so a hostile file cannot ask for gigabytes.
fn decode(bytes: &[u8]) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(80 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    Some(image.thumbnail(COVER_SIDE, COVER_SIDE).to_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(status: Status, title: &str) -> Option<Facts> {
        Some(Facts {
            player: Player::Spotify,
            status,
            title: title.into(),
            artist: " Sanatçı ".into(),
            controls: [false, true, true, true],
            shuffle: Some(true),
            repeat: None,
            timeline: (Duration::from_secs(41), Duration::from_secs(184)),
        })
    }

    #[test]
    fn only_a_music_player_names_a_song_surely() {
        for (id, want) in [
            ("Spotify.exe", Player::Spotify),
            (
                "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify",
                Player::Spotify,
            ),
            (
                "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic",
                Player::Music,
            ),
            ("Chrome", Player::Other),
            ("MSEdge", Player::Other),
            ("308046B0AF4A39CB", Player::Other),
            ("", Player::Other),
        ] {
            assert_eq!(player(id), want, "{id}");
        }
    }

    #[test]
    fn players_are_named_for_people() {
        for (id, want) in [
            ("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify", "Spotify"),
            ("chrome.exe", "chrome"),
            ("308046B0AF4A39CB", "Tarayıcı"),
            ("MSEdge", "MSEdge"),
        ] {
            assert_eq!(player_name(id), want, "{id}");
        }
    }

    #[test]
    fn a_late_thread_cannot_speak_for_a_newer_island() {
        let (old, new) = (next_generation(), next_generation());
        assert_ne!(old, new);
        assert!(is_current(Some(new), new));
        assert!(!is_current(Some(new), old), "the closed island's thread");
        assert!(!is_current(None, old), "no island");
    }

    #[test]
    fn repeat_goes_round_and_keeps_its_windows_name() {
        let mut repeat = Repeat::Off;
        for next in [Repeat::List, Repeat::Track, Repeat::Off] {
            repeat = repeat.next();
            assert_eq!(repeat, next);
            assert_eq!(Repeat::of(repeat.mode()), repeat);
        }
    }

    #[test]
    fn sessions_map_to_what_the_island_shows() {
        let now = playing(facts(Status::Playing, " Şarkı ")).unwrap();
        assert_eq!(
            now,
            Playing {
                player: Player::Spotify,
                title: "Şarkı".into(),
                artist: "Sanatçı".into(),
                playing: true,
                can_previous: false,
                can_toggle: true,
                can_next: true,
                can_seek: true,
                shuffle: Some(true),
                repeat: None,
                position: Duration::from_secs(41),
                length: Duration::from_secs(184),
            }
        );
        for status in [
            Status::Paused,
            Status::Stopped,
            Status::Changing,
            Status::Opened,
        ] {
            assert!(!playing(facts(status, "Şarkı")).unwrap().playing);
        }
        assert_eq!(playing(facts(Status::Closed, "Şarkı")), None);
        assert_eq!(playing(facts(Status::Playing, "  ")), None);
        assert_eq!(playing(None), None);
    }

    #[test]
    fn the_timeline_runs_on_only_while_playing() {
        let s = 10_000_000;
        assert_eq!(
            timeline(0, 184 * s, 41 * s, 2 * s, true),
            (Duration::from_secs(43), Duration::from_secs(184))
        );
        assert_eq!(
            timeline(0, 184 * s, 41 * s, 2 * s, false).0,
            Duration::from_secs(41)
        );
        assert_eq!(
            timeline(0, 10 * s, 9 * s, 5 * s, true).0,
            Duration::from_secs(10),
            "never past the end"
        );
        assert_eq!(
            timeline(5 * s, 15 * s, 7 * s, -s, true).0,
            Duration::from_secs(2),
            "a clock that runs late"
        );
        assert_eq!(
            timeline(0, 0, 3 * s, 0, true),
            (Duration::ZERO, Duration::ZERO),
            "no length given"
        );
        assert_eq!(
            timeline(0, 10 * s, 2 * s, 400_000 * s, true).0,
            Duration::from_secs(2),
            "an unstamped position does not run to the end"
        );
        assert!(
            timeline(0, i64::MAX, 0, 0, false).1 > Duration::ZERO,
            "a huge length does not wrap"
        );
    }

    #[test]
    fn seeking_maps_the_share_to_the_players_ticks() {
        let s = 10_000_000;
        assert_eq!(position(0, 200 * s, 0.25), Some(50 * s));
        assert_eq!(position(5 * s, 15 * s, 0.5), Some(10 * s), "from the start");
        assert_eq!(position(0, 100 * s, 1.7), Some(100 * s), "held at the end");
        assert_eq!(position(0, 100 * s, -1.0), Some(0));
        assert_eq!(position(0, 0, 0.5), None, "no length");
        assert_eq!(position(0, 100 * s, f32::NAN), None);
        assert_eq!(position(0, i64::MAX, 1.0), Some(i64::MAX), "no overflow");
    }

    fn cover(rgb: [u8; 3]) -> SharedPixelBuffer<Rgba8Pixel> {
        let mut b = SharedPixelBuffer::<Rgba8Pixel>::new(2, 2);
        for p in b.make_mut_slice() {
            *p = Rgba8Pixel::new(rgb[0], rgb[1], rgb[2], 255);
        }
        b
    }

    #[test]
    fn the_accent_is_the_covers_colour_made_readable() {
        assert_eq!(
            accent(&cover([255, 0, 0])),
            Some([228, 68, 68]),
            "pure red, calmed"
        );
        assert_eq!(
            accent(&cover([20, 60, 140])),
            Some([68, 121, 228]),
            "dark blue, lifted"
        );
        assert_eq!(accent(&cover([128, 128, 130])), None, "grey has no colour");
        assert_eq!(accent(&SharedPixelBuffer::new(0, 0)), None, "empty");
    }

    #[test]
    fn covers_are_made_small_and_odd_files_are_refused() {
        let mut png = Vec::new();
        image::RgbaImage::new(600, 300)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let small = decode(&png).unwrap();
        assert_eq!(
            (small.width(), small.height()),
            (COVER_SIDE, COVER_SIDE / 2)
        );
        assert!(decode(b"not an image").is_none());
        let mut huge = Vec::new();
        image::GrayImage::new(5000, 10)
            .write_to(&mut Cursor::new(&mut huge), image::ImageFormat::Png)
            .unwrap();
        assert!(decode(&huge).is_none(), "wider than the limit");
    }
}
