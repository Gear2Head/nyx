//! The dynamic island: a notch at the top of the primary or the chosen monitor that turns into a music bar while
//! something plays and opens into a panel of media, calendar, system and controls when the pointer
//! rests on it. It never takes the focus, steps aside for full-screen windows and reads numbers
//! only while they show.

mod access;
mod chime;
pub mod choices;
pub mod clock;
mod drop;
mod extras;
mod front;
mod girl;
mod glass;
mod hover;
mod layered;
mod lyrics;
mod mascot;
mod mate;
mod media;
mod meter;
mod mixer;
mod models;
mod outputs;
mod rest;
mod roam;
mod sense;
mod share;
#[cfg(all(test, feature = "fake-light"))]
mod shots;
mod spring;
pub mod system;
mod typing;
pub mod volume;

use std::{
    cell::{Cell, RefCell},
    hash::BuildHasher,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use lantern_game::foreground;
use nyx_light::ui::{Choice, Island, IslandWindow, NyxState, Theme};
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, SharedPixelBuffer, SharedString, Timer,
    TimerMode, VecModel,
};
use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONULL, MonitorFromWindow},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, IsZoomed},
    },
};

use crate::{
    platform,
    settings::{HubPrefs, Skin},
};
use chime::Chime;
use girl::Sprite;
use hover::{DWELL, DWELL_OVER_TABS, Do, Hover, Input, IslandState};
use layered::{Event, Layered};
use mascot::{Gaze, Poke, Pokes};
pub use media::Button;
use media::{Media, Player, Repeat, Update};
use meter::Meter;
use mixer::App;
use rest::Rest;
use spring::{
    ACTIVITY, AWAY, COMPACT, GREETING, HUD, IN_GREETING, IN_PANEL, IN_VOICE, INFO, MUSIC,
    MUSIC_LEAN, Moon, Motion, NOTCH, NOTCH_LEAN, PANEL, PANEL_TALL, PEEK, Place, SHEET, SHEET_TALL,
    Shape, VOICE,
};
use system::Sampler;
use typing::Typing;
use volume::{Heard, Volume};

/// The players with a session, as their id and name, and the one the user picked.
type Players = (Vec<(String, String)>, Option<String>);

/// One mixer row as the island shows it: muted, the app's name and its volume.
type AppRow = (bool, SharedString, i32);

/// The invisible strip under the notch that catches the pointer, in DIP.
const STRIP: (f32, f32) = (240.0, 10.0);
const STRIP_POLL: Duration = Duration::from_millis(25);
/// While the pointer is further than this from the strip's middle, or under it, in DIP, it cannot
/// be there within one look, so the looks come less often.
const STRIP_NEAR: (f32, f32) = (420.0, 240.0);
const STRIP_FAR_POLL: Duration = Duration::from_millis(100);
/// How far outside the panel the pointer may wander before it closes, in DIP.
const MARGIN: f32 = 12.0;
/// Room for the drop shadow beside and under the box, in DIP.
const SHADOW: (f32, f32) = (20.0, 26.0);
/// The old content fades out this fast before the new one comes.
const CONTENT_OUT: Duration = Duration::from_millis(100);
/// The new content fades in this long once the box is 60 % wide.
const CONTENT_IN: Duration = Duration::from_millis(180);
/// After this many seconds the last part of the new content is in too, see `Island.part`.
const PARTS_IN: f32 = 0.36;
/// How often Nyx's voice is looked at, and what needs no smoother pace.
const PULSE: Duration = Duration::from_millis(62);
/// `Island.tick` counts this many a second, in fractions, while the mascot or the bars show.
const BEATS: f32 = 16.0;
/// `Island.tick` starts over after an hour, where every loop drawn from it is whole.
const BEATS_ROUND: f32 = 3600.0 * BEATS;
/// The mascot and the bars are drawn at every display frame, but no closer than this.
const PULSE_FLOOR: Duration = Duration::from_millis(8);
/// The music notch's bars are 4 DIP high and play for hours, and a pinned panel stays as long: half
/// the frames do.
const BARS_FLOOR: Duration = Duration::from_millis(30);
/// A panel that closes later than this shows the time it has left.
const COUNTED: Duration = Duration::from_secs(1);
/// An open panel nobody touched this long lets the mascot doze off.
const DROWSY: Duration = Duration::from_secs(60);
/// The accent without a coloured cover.
const BLUE: Color = Color::from_rgb_u8(0x3B, 0x82, 0xF6);
/// An old cover is gone this long after the new one came: `Cover` in island.slint fades for 250 ms.
const COVER_GONE: Duration = Duration::from_millis(400);
/// The accent of a new cover comes in this long.
const TINT: Duration = Duration::from_millis(250);
/// Reduced motion fades for this long instead of moving.
const FADE: Duration = Duration::from_millis(120);
/// A notch that rests this long gives its bitmap back.
const FREE_AFTER: Duration = Duration::from_secs(10);
/// After the start, so the first greeting does not share its frames with the opening window.
const FIRST_HELLO: Duration = Duration::from_millis(1200);
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// The eyes close for this long, and open as long again.
const BLINK: Duration = Duration::from_millis(110);
/// How long a line handed to Nyx's voice may take to sound before no face waits for it any more.
const UNHEARD: Duration = Duration::from_secs(60);
/// The height the panel gives the pixel girl's frame, in DIP.
const GIRL_SLOT: f32 = 100.0;
/// The tallest frame the slot may pick at any scale, in DIP. Her feet stand at 110 in the panel,
/// so this leaves 14 over her head for the halo and the sleeping z's.
#[cfg(test)]
const GIRL_MAX: f32 = 96.0;

/// The opacity fade that replaces motion when Windows animations are off.
#[derive(Clone, Copy)]
struct Fade {
    start: Instant,
    closing: bool,
}

/// How the content of a new view comes: the old one fades out, the new one waits for the box to
/// grow and fades in. `from` is the opacity each fade began with, so one that is cut short goes on
/// from what shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reveal {
    Out {
        start: Instant,
        next: i32,
        from: f32,
    },
    Wait,
    In {
        start: Instant,
        from: f32,
    },
}

impl Reveal {
    /// One frame on: what comes next, the content's opacity, and the view to show now if it
    /// changes. `wide` is whether the box is 60 % of its way.
    fn advance(self, now: Instant, wide: bool) -> (Option<Self>, f32, Option<i32>) {
        let share = |start: Instant, time: Duration| {
            (now.saturating_duration_since(start).as_secs_f32() / time.as_secs_f32()).min(1.0)
        };
        match self {
            Self::Out { start, next, from } => {
                let t = share(start, CONTENT_OUT);
                if t < 1.0 {
                    (Some(self), from * (1.0 - t * t), None)
                } else if next == 0 {
                    // The plain notch has nothing to fade in.
                    (None, 1.0, Some(next))
                } else {
                    (Some(Self::Wait), 0.0, Some(next))
                }
            }
            Self::Wait if wide => (
                Some(Self::In {
                    start: now,
                    from: 0.0,
                }),
                0.0,
                None,
            ),
            Self::Wait => (Some(self), 0.0, None),
            Self::In { start, from } => {
                let t = share(start, CONTENT_IN);
                if t < 1.0 {
                    let left = (1.0 - t).powi(3);
                    (Some(self), 1.0 - (1.0 - from) * left, None)
                } else {
                    (None, 1.0, None)
                }
            }
        }
    }
}

/// Where the track was when it was read, its length, when that was, and whether it runs.
#[derive(Clone, Copy)]
struct Timeline {
    position: Duration,
    length: Duration,
    read: Instant,
    running: bool,
}

struct Live {
    window: IslandWindow,
    layered: Rc<Layered>,
    hover: Cell<Hover>,
    rest: Cell<Rest>,
    motion: Cell<Motion>,
    moon: Cell<Moon>,
    calm: bool,
    fade: Cell<Option<Fade>>,
    last_frame: Cell<Instant>,
    /// The time base of the pointer's moves.
    born: Instant,
    dwell: Timer,
    linger: Timer,
    free: Timer,
    sampling: Timer,
    /// Ends the music bar's or the peek pill's moment.
    peek: Timer,
    /// The clock and the track's time.
    tick: Timer,
    blink: Timer,
    pokes: Cell<Pokes>,
    /// Ends the mascot's dizziness.
    dizzy: Timer,
    /// The last frame of the mascot and the level bars.
    pulsed: Cell<Instant>,
    /// The last time what needs no smooth pace was looked at.
    beat: Cell<Instant>,
    /// The shape, the content or the fade is on its way.
    unsettled: Cell<bool>,
    /// Since when and for how long the pointer is away from a panel that shows its countdown.
    leaving: Cell<Option<(Instant, Duration)>>,
    /// Since when Nyx says hello.
    hello: Cell<Option<Instant>>,
    /// Ends the hello.
    greeting: Timer,
    strip_watch: Timer,
    sampling_on: Cell<bool>,
    pulse_on: Cell<bool>,
    strip_on: Cell<bool>,
    sampler: RefCell<Sampler>,
    /// Runs only while the music notch shows something that plays.
    meter: RefCell<Option<Meter>>,
    level: Cell<f32>,
    reveal: Cell<Option<Reveal>>,
    /// The same for what the band under the panel shows.
    band_reveal: Cell<Option<Reveal>>,
    /// The voice pill's line as it is written, on the pulse.
    typing: RefCell<Typing>,
    /// The view the island is on its way to; `Island.view` lags while the old content fades.
    heading: Cell<i32>,
    /// The panel shows the system details.
    tall: Cell<bool>,
    /// The notch leans out under a resting pointer.
    leaning: Cell<bool>,
    last_input: Cell<Instant>,
    /// The day the calendar shows.
    date: Cell<Option<(i32, u32, u32)>>,
    media: Media,
    /// The track last heard of; the outer `None` until the media thread first spoke.
    track: RefCell<Option<Option<(String, String)>>>,
    timeline: Cell<Option<Timeline>>,
    /// Who names the track the island shows.
    player: Cell<Player>,
    /// Hears the volume while the island lives, for the panel and the HUD; `None` once it failed,
    /// until the panel opens again.
    volume: RefCell<Option<Volume>>,
    /// The tall panel shows the mixer instead of the system details.
    mixer: Cell<bool>,
    /// The mixer's apps, in the order of its rows.
    apps: RefCell<Vec<App>>,
    rows: Rc<VecModel<AppRow>>,
    /// Each row's app icon, empty when it has none.
    icons: Rc<VecModel<Image>>,
    /// The app whose row the pointer changed last: its volume, mute and when.
    changed_app: Cell<Option<(u32, i32, bool, Instant)>>,
    /// The monitor's DPI and the bitmap's corner the island was made for.
    place: (u32, (i32, i32)),
    /// The panel's pixel girl, only while the panel shows her.
    girl: RefCell<Option<Sprite>>,
    extras: extras::Extras,
    share: share::State,
    /// Takes files dragged over the island.
    _drops: Option<drop::Registered>,
    lyrics: lyrics::State,
    players: RefCell<Players>,
    /// The output devices in the order the band lists them.
    outputs: RefCell<Vec<outputs::Output>>,
    /// Her next frame while the panel shows her and reduced motion stops the pulse.
    girl_frames: Timer,
    /// Moves the island a pixel for an OLED screen, and how often it did.
    drift: Timer,
    drifted: Cell<u32>,
    /// Reads the screen behind the open island; `None` until it is wanted.
    glass: RefCell<Option<glass::Glass>>,
    /// Lets the old cover go once the new one faded in.
    cover: Timer,
    /// The accent on its way: from one to the other, since when.
    tint: Cell<Option<(Color, Color, Instant)>>,
    /// Ends the full-screen hooks when dropped.
    _front: Option<front::Watch>,
}

thread_local! {
    static LIVE: RefCell<Option<Rc<Live>>> = const { RefCell::new(None) };
    static PREFS: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static ON: Cell<bool> = const { Cell::new(false) };
    /// The girl skin is chosen.
    static GIRL: Cell<bool> = const { Cell::new(false) };
    /// The island may make its short sounds.
    static SOUNDS: Cell<bool> = const { Cell::new(false) };
    static INTRUDERS: Cell<i32> = const { Cell::new(0) };
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    /// Something the island could not do that the settings page should say.
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
    /// The volume's failure is told once per run, not at every opening.
    static VOLUME_NOTED: Cell<bool> = const { Cell::new(false) };
    /// The hub's Medya page shows the mixer, so the apps are read while the island's is closed.
    static HUB_APPS: Cell<bool> = const { Cell::new(false) };
    /// What Nyx's voice says for the pill's line, see [`aloud`].
    static ALOUD: RefCell<String> = const { RefCell::new(String::new()) };
    /// Looks whether Nyx's voice sounds, from a line handed to it until it is silent.
    static VOICE_ON: Timer = Timer::default();
}

/// Lets the hub read what the island knows and press its buttons; `None` while it is off.
pub fn with_island<R>(f: impl FnOnce(&Island) -> R) -> Option<R> {
    live().map(|live| f(&live.window.global::<Island>()))
}

/// The title and artist of the song that plays and whether Spotify plays it, when its player surely
/// knows them; a browser's tab may be named anything.
pub fn song() -> Option<(String, String, bool)> {
    let live = live()?;
    let player = live.player.get();
    with_island(|island| {
        let (title, artist) = (island.get_title(), island.get_artist());
        let sure = player != Player::Other && island.get_playing();
        (sure && !title.trim().is_empty() && !artist.trim().is_empty()).then(|| {
            let spotify = player == Player::Spotify;
            (title.into(), artist.into(), spotify)
        })
    })
    .flatten()
}

/// What the player is at, for a command that waits for its end.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub title: String,
    pub playing: bool,
    /// `None` when the player does not say how long it is.
    pub left: Option<Duration>,
}

/// The song or video of the current player; `None` while there is none or the island is off.
pub fn track() -> Option<Track> {
    let live = live()?;
    let island = live.window.global::<Island>();
    let time = live.timeline.get().filter(|t| !t.length.is_zero());
    island.get_media().then(|| Track {
        title: island.get_title().into(),
        playing: island.get_playing(),
        left: time.map(|t| {
            let moved = if t.running {
                t.read.elapsed()
            } else {
                Duration::ZERO
            };
            t.length.saturating_sub(t.position + moved)
        }),
    })
}

/// Has the player read again, as Windows tells of no jump within a song.
pub fn read_media() {
    with_live(|live| live.media.read());
}

/// Has the apps of the mixer read while the hub's Medya page shows them.
pub fn watch_apps(on: bool) {
    HUB_APPS.set(on);
    with_live(|live| {
        if let Some(volume) = live.volume.borrow().as_ref() {
            volume.apps(on || live.mixer.get() && view(live) == IslandState::Panel);
        }
    });
}

fn live() -> Option<Rc<Live>> {
    LIVE.with_borrow(Clone::clone)
}

/// Reads the choice kept at `prefs` and shows the island when it is on.
pub fn start(prefs: PathBuf) {
    let chosen = HubPrefs::load(&prefs);
    let on = chosen.island;
    crate::home::start(chosen.look, chosen.pins);
    GIRL.set(chosen.mascot == Skin::Girl);
    SOUNDS.set(chosen.sounds);
    mate::remember(chosen.mate_at);
    choices::remember(chosen.island_choices);
    PREFS.set(Some(prefs));
    let shown = if on { create() } else { Ok(()) };
    ON.set(on && shown.is_ok());
    if let Err(e) = shown {
        nyx_light::win::error_box(&e);
    }
    if !chosen.greeted {
        Timer::single_shot(FIRST_HELLO, || {
            // One that cannot show now is tried again at the next start.
            if can_greet() {
                // Not kept, it only comes once more.
                let _ = write(|prefs| prefs.greeted = true);
                greet();
            }
        });
    }
}

/// Whether the island makes its short sounds.
pub fn chimes() -> bool {
    SOUNDS.get()
}

/// Turns the island's short sounds on or off and keeps the choice.
pub fn set_chimes(on: bool) -> Result<(), String> {
    SOUNDS.set(on);
    save(|prefs| prefs.sounds = on)
}

/// Makes a short sound, unless the user turned them off, a full-screen window is in front, or it
/// would sound into an open microphone or over Nyx's voice.
fn sound(chime: Chime) {
    if SOUNDS.get() && !front::covered() && !crate::voice::hears() && !crate::speech::speaking() {
        chime::play(chime);
    }
}

/// The focus timer's work or break is over.
pub(crate) fn rang() {
    sound(Chime::Bell);
}

/// Whether Nyx can say hello now: never for reduced motion, nor where it would not be seen or
/// cover what the user looks at.
pub fn can_greet() -> bool {
    live().is_some_and(|live| {
        let mut rest = live.rest.get();
        !live.calm
            && !front::covered()
            && !layered::is_unseen()
            && view(&live) != IslandState::Panel
            && rest.greet()
    })
}

/// Nyx wakes on the island and says hello for a moment.
pub fn greet() {
    if !can_greet() {
        return;
    }
    with_live(|live| {
        let mut rest = live.rest.get();
        rest.greet();
        live.rest.set(rest);
        live.window.global::<Island>().set_hello(0.0);
        live.hello.set(Some(Instant::now()));
        live.greeting
            .start(TimerMode::SingleShot, rest::GREET, || with_live(greeted));
        rest_changed(live);
    });
    sound(Chime::Hello);
}

/// The hello is over, or gives way to what the user must see.
fn greeted(live: &Live) {
    let mut rest = live.rest.get();
    let showed = rest.greeted();
    live.rest.set(rest);
    if showed {
        rest_changed(live);
    }
}

pub fn enabled() -> bool {
    ON.get()
}

/// What the settings page should say about the island, empty when all is well.
pub fn note() -> String {
    // The bar's comes along, as the page has no other place for it.
    let mut notes = vec![NOTE.with_borrow(Clone::clone), crate::bar::note()];
    notes.retain(|note| !note.is_empty());
    notes.join("\n")
}

/// Whether Win+Alt+I is the island's; `None` while there is no island.
pub fn toggle_key() -> Option<bool> {
    live().map(|live| live.layered.has_toggle_key())
}

/// Turns the island on or off and keeps the choice once it holds.
pub fn set_enabled(on: bool) -> Result<(), String> {
    if on {
        create()?;
    } else {
        destroy();
    }
    ON.set(on);
    save(|prefs| prefs.island = on)
}

/// Whether the words of songs are fetched, and whether files may be sent to a device nearby; as
/// chosen on the island.
pub fn outgoing() -> (bool, bool) {
    read_prefs().map_or((false, false), |p| (p.lyrics, p.localsend))
}

/// Opens the panel at the switch of the songs' words, or with `files` at the one of sending. False
/// without an island.
pub fn show_switch(files: bool) -> bool {
    let Some(live) = live() else { return false };
    if view(&live) != IslandState::Panel {
        step(&live, Input::Toggle);
    }
    let island = live.window.global::<Island>();
    let (band, shown) = if files {
        (Band::Share, island.get_share_band())
    } else {
        (Band::Media, island.get_media_band())
    };
    if !shown {
        toggle_sheet(&live, band);
    }
    true
}

/// Whether the pixel girl is the mascot.
pub fn girl() -> bool {
    GIRL.get()
}

/// Dresses Nyx in `skin` and keeps the choice once it holds.
pub fn set_skin(skin: Skin) -> Result<(), String> {
    GIRL.set(skin == Skin::Girl);
    if skin != Skin::Girl {
        mate::dismiss();
    }
    with_live(|live| {
        move_moon(live, view(live), true);
        schedule(live);
    });
    save(|prefs| prefs.mascot = skin)
}

/// Keeps `change` in `hub.json`, or says that it holds only until Nyx restarts.
pub(crate) fn save(change: impl FnOnce(&mut HubPrefs)) -> Result<(), String> {
    write(change)
        .map_err(|e| format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner."))
}

/// The choices kept in `hub.json`, once the island was started.
fn read_prefs() -> Option<HubPrefs> {
    PREFS.with_borrow(|path| path.as_deref().map(HubPrefs::load))
}

/// Writes `change` into `hub.json`.
pub(crate) fn write(change: impl FnOnce(&mut HubPrefs)) -> std::io::Result<()> {
    let path = PREFS.with_borrow(Clone::clone);
    path.map_or(Ok(()), |path| {
        let mut prefs = HubPrefs::load(&path);
        change(&mut prefs);
        prefs.save(&path)
    })
}

pub use mate::{cheer as mate_cheer, redress as mate_redress};
pub use roam::keep as mate_stays;

/// Has [`write`] keep the choices of this thread's test in `path`.
#[cfg(test)]
pub(crate) fn keep_in(path: Option<PathBuf>) {
    PREFS.set(path);
}

/// Frees the island, at the end or when it is turned off.
pub fn stop() {
    mate::dismiss();
    destroy();
}

fn create() -> Result<(), String> {
    if live().is_some() {
        return Ok(());
    }
    let failed = |e: &dyn std::fmt::Display| format!("Dinamik ada açılamadı: {e}");
    let sampler = Sampler::new().map_err(|e| failed(&e))?;
    let place = placement().ok_or_else(|| failed(&"ekran bulunamadı"))?;
    let layered = Layered::new(place.0 as f32 / 96.0, place.1, on_event).map_err(|e| failed(&e))?;
    let window = platform::island(layered.clone(), IslandWindow::new).map_err(|e| failed(&e))?;
    NOTE.set(if layered.has_toggle_key() {
        String::new()
    } else {
        "Win+Alt+I kısayolunu başka bir uygulama kullanıyor; ada yalnız fareyle açılır.".into()
    });
    let chosen = choices::get();
    if chosen.hidden && !layered.follow_unseen() {
        note_too(choices::SEEN);
    }
    if chosen.glass && !layered.keep_out(true) {
        note_too(choices::NO_GLASS);
    }
    let calm = !nyx_light::win::animations_enabled();
    window.global::<Theme>().set_calm(calm);
    bind(&window);
    let media = Media::start(deliver).map_err(|e| failed(&e))?;
    window.show().map_err(|e| failed(&e))?;
    let drops = layered.hwnd();
    // The island's full-screen hooks tell the desktop mate too, and take the one slot from hers.
    mate::release_watch();
    let mut hover = Hover::default();
    hover.set_rules(choices::rules());
    let live = Rc::new(Live {
        window,
        layered,
        hover: Cell::new(hover),
        rest: Cell::default(),
        motion: Cell::new(Motion::at(NOTCH)),
        moon: Cell::new(Moon::at(AWAY)),
        calm,
        fade: Cell::new(None),
        last_frame: Cell::new(Instant::now()),
        born: Instant::now(),
        dwell: Timer::default(),
        linger: Timer::default(),
        free: Timer::default(),
        sampling: Timer::default(),
        peek: Timer::default(),
        tick: Timer::default(),
        blink: Timer::default(),
        pokes: Cell::default(),
        dizzy: Timer::default(),
        pulsed: Cell::new(Instant::now()),
        beat: Cell::new(Instant::now()),
        unsettled: Cell::new(false),
        leaving: Cell::new(None),
        hello: Cell::new(None),
        greeting: Timer::default(),
        strip_watch: Timer::default(),
        sampling_on: Cell::new(false),
        pulse_on: Cell::new(false),
        strip_on: Cell::new(false),
        sampler: RefCell::new(sampler),
        meter: RefCell::new(None),
        level: Cell::new(0.0),
        reveal: Cell::new(None),
        band_reveal: Cell::new(None),
        typing: RefCell::new(Typing::new(String::new(), Instant::now())),
        heading: Cell::new(0),
        tall: Cell::new(false),
        leaning: Cell::new(false),
        last_input: Cell::new(Instant::now()),
        date: Cell::new(None),
        media,
        track: RefCell::new(None),
        timeline: Cell::new(None),
        player: Cell::default(),
        volume: RefCell::new(None),
        mixer: Cell::new(false),
        apps: RefCell::new(Vec::new()),
        rows: Rc::new(VecModel::default()),
        icons: Rc::new(VecModel::default()),
        changed_app: Cell::new(None),
        place,
        girl: RefCell::new(None),
        girl_frames: Timer::default(),
        drift: Timer::default(),
        drifted: Cell::new(0),
        glass: RefCell::new(None),
        cover: Timer::default(),
        tint: Cell::new(None),
        extras: extras::Extras::default(),
        share: share::State::default(),
        _drops: drop::register(drops),
        lyrics: lyrics::State::default(),
        players: RefCell::default(),
        outputs: RefCell::default(),
        // Without the hooks the island only stays over full-screen windows.
        _front: front::Watch::start(covered),
    });
    let island = live.window.global::<Island>();
    island.set_apps(ModelRc::from(live.rows.clone()));
    island.set_app_icons(ModelRc::from(live.icons.clone()));
    LIVE.set(Some(live.clone()));
    listen_volume(&live);
    extras::start(&live);
    extras::read_agents(&live);
    lyrics::start(&live);
    share::start(&live);
    choices::drift_later(&live);
    show_shape(&live);
    schedule(&live);
    rest(&live);
    if front::covered() {
        covered(true);
    }
    Ok(())
}

fn destroy() {
    let Some(live) = LIVE.take() else { return };
    for timer in [
        &live.dwell,
        &live.linger,
        &live.free,
        &live.sampling,
        &live.peek,
        &live.tick,
        &live.blink,
        &live.dizzy,
        &live.greeting,
        &live.strip_watch,
        &live.girl_frames,
        &live.drift,
        &live.cover,
    ] {
        timer.stop();
    }
    extras::stop(&live);
    live.volume.take();
    live.meter.take();
    live.girl.take();
    live.layered.frames(false);
    // Nothing is left to hide if this fails, because the window is dropped next.
    let _ = live.window.hide();
    drop(live);
    mate::watch_alone();
    NOTE.set(String::new());
    VOLUME_NOTED.set(false);
    nyx_light::win::trim_memory();
}

fn bind(window: &IslandWindow) {
    let island = window.global::<Island>();
    let press = |button| move || with_live(|live| live.media.press(button));
    island.on_previous(press(Button::Previous));
    island.on_play_pause(press(Button::Toggle));
    island.on_next(press(Button::Next));
    island.on_shuffles(press(Button::Shuffle));
    island.on_repeats(press(Button::Repeat));
    island.on_set_volume(|percent| {
        with_live(|live| {
            let percent = percent.clamp(0, 100);
            if let Some(volume) = live.volume.borrow().as_ref() {
                live.window.global::<Island>().set_volume(percent);
                volume.set(percent);
            }
        });
    });
    island.on_settings(|| crate::shell::open(None));
    island.on_mic(crate::voice::mic);
    island.on_poke(poke);
    island.on_pin(|| {
        with_live(|live| {
            step(live, Input::Pin);
            show_pin(live);
        });
    });
    island.on_show_intruders(crate::identity::show_attempts);
    island.set_intruders(INTRUDERS.get());
    island.set_recording(RECORDING.get());
    island.on_toggle_details(|| with_live(|live| toggle_sheet(live, Band::System)));
    island.on_toggle_mixer(|| with_live(|live| toggle_sheet(live, Band::Mixer)));
    island.on_toggle_models(|| with_live(|live| toggle_sheet(live, Band::Models)));
    island.on_unload_models(extras::unload);
    island.on_toggle_agents(|| with_live(|live| toggle_sheet(live, Band::Agents)));
    island.on_open_agents(crate::agents::show);
    island.on_toggle_share_band(|| with_live(|live| toggle_sheet(live, Band::Share)));
    island.on_share_act(|i| with_live(|live| share::act(live, i)));
    island.on_unshelve(|i| with_live(|live| share::unshelve(live, i)));
    island.on_pick_peer(|i| with_live(|live| share::pick_peer(live, i)));
    island.on_find_text(|| with_live(share::find_text));
    island.on_read_qr(|| with_live(share::read_qr));
    island.on_set_send(|on| with_live(|live| share::set_send(live, on)));
    island.on_toggle_media_band(|| with_live(|live| toggle_sheet(live, Band::Media)));
    island.on_set_lyrics(|on| with_live(|live| lyrics::set_enabled(live, on)));
    island.on_translate_lyrics(|| with_live(lyrics::translate));
    island.on_pick_player(|row| {
        with_live(|live| {
            let players = live.players.borrow();
            // The first row is Windows' own choice.
            let id = usize::try_from(row - 1)
                .ok()
                .and_then(|i| players.0.get(i))
                .map(|(id, _)| id.clone());
            live.media.choose(id);
        });
    });
    island.on_pick_output(|row| {
        with_live(|live| {
            let outputs = live.outputs.borrow();
            let picked = usize::try_from(row).ok().and_then(|i| outputs.get(i));
            if let Some(output) = picked {
                pick_output(output.id.clone());
            }
        });
    });
    island.on_set_app_volume(|row, percent| {
        with_live(|live| {
            let Some(pid) = app_at(live, row) else { return };
            let percent = percent.clamp(0, 100);
            if let Some(volume) = live.volume.borrow().as_ref() {
                set_row(live, row, |r| r.2 = percent);
                volume.set_app(pid, percent);
            }
        });
    });
    island.on_mute_app(|row| {
        with_live(|live| {
            let Some(pid) = app_at(live, row) else { return };
            let Some((muted, _, _)) = live.rows.row_data(row as usize) else {
                return;
            };
            if let Some(volume) = live.volume.borrow().as_ref() {
                set_row(live, row, |r| r.0 = !muted);
                volume.mute_app(pid, !muted);
            }
        });
    });
    island.on_seek(|share| with_live(|live| seek(live, share)));
    island.on_ask_press(|| match ASKER.get() {
        Asker::Kubra => crate::kubra::press(),
        Asker::Screen => crate::screen::press(),
        Asker::Tools => crate::mcp::press(),
        Asker::Agent => crate::agents::press(),
    });
    island.on_ask_release(|| match ASKER.get() {
        Asker::Kubra => crate::kubra::release(),
        Asker::Screen => crate::screen::release(),
        Asker::Tools => crate::mcp::release(),
        Asker::Agent => crate::agents::release(),
    });
    island.on_ask_arm(crate::agents::arm);
    island.on_ask_pick(crate::agents::pick);
    island.on_ask_fold(crate::agents::fold);
    island.on_ask_scroll(crate::agents::scroll);
    island.on_ask_cancel(|| ask_cancel("İptal"));
}

/// What the band under the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Band {
    System,
    Mixer,
    Models,
    Media,
    Share,
    Agents,
}

/// Opens the band under the panel, swaps what it shows, or closes it when it already shows that.
fn toggle_sheet(live: &Live, band: Band) {
    if view(live) != IslandState::Panel {
        return;
    }
    let island = live.window.global::<Island>();
    let shown = if live.mixer.get() {
        Band::Mixer
    } else if island.get_models_shown() {
        Band::Models
    } else if island.get_media_band() {
        Band::Media
    } else if island.get_share_band() {
        Band::Share
    } else if island.get_agents_shown() {
        Band::Agents
    } else {
        Band::System
    };
    let was_tall = live.tall.get();
    let tall = !(was_tall && shown == band);
    live.tall.set(tall);
    show_mixer(live, tall && band == Band::Mixer);
    island.set_models_shown(tall && band == Band::Models);
    let media = tall && band == Band::Media;
    island.set_media_band(media);
    if !media {
        live.lyrics.forget_failed();
    }
    island.set_share_band(tall && band == Band::Share);
    let agents = tall && band == Band::Agents;
    island.set_agents_shown(agents);
    island.set_details(tall);
    show_band(live, if tall { band as i32 + 1 } else { 0 });
    extras::read_models(live);
    if agents {
        extras::read_agents(live);
        crate::agents::ask_quota(false);
    }
    if media {
        show_players(live);
        read_outputs();
        lyrics::refresh(live);
    }
    if tall == was_tall {
        return;
    }
    let mut motion = live.motion.get();
    // The panel stays open, so it springs both ways.
    motion.aim(shape(IslandState::Panel, tall), true);
    if live.calm {
        motion.snap();
    }
    live.motion.set(motion);
    run_frames(live);
}

/// Fades from the band that shows to `band`, 0 for none, or swaps them at once for reduced motion.
fn show_band(live: &Live, band: i32) {
    let island = live.window.global::<Island>();
    let (reveal, now) = if live.calm {
        (None, Some((band, 1.0)))
    } else {
        let (shown, content) = (island.get_band(), island.get_band_content());
        retarget(live.band_reveal.get(), shown, content, band, Instant::now())
    };
    if let Some((band, content)) = now {
        island.set_band(band);
        island.set_band_content(content);
    }
    live.band_reveal.set(reveal);
    if reveal.is_some() {
        run_frames(live);
    }
}

/// Shows the mixer or hides it, and has the apps read only while it shows.
fn show_mixer(live: &Live, on: bool) {
    if live.mixer.replace(on) == on {
        return;
    }
    live.window.global::<Island>().set_mixer(on);
    if let Some(volume) = live.volume.borrow().as_ref() {
        volume.apps(on || HUB_APPS.get());
    }
}

/// The app in mixer row `row`.
fn app_at(live: &Live, row: i32) -> Option<u32> {
    let row = usize::try_from(row).ok()?;
    live.apps.borrow().get(row).map(|app| app.pid)
}

/// Shows the pointer's change in mixer row `row` at once, and holds it against older reads.
fn set_row(live: &Live, row: i32, change: impl FnOnce(&mut AppRow)) {
    let Some(pid) = app_at(live, row) else { return };
    let Ok(row) = usize::try_from(row) else {
        return;
    };
    if let Some(mut data) = live.rows.row_data(row) {
        change(&mut data);
        live.changed_app
            .set(Some((pid, data.2, data.0, Instant::now())));
        live.rows.set_row_data(row, data);
    }
}

fn show_apps(live: &Live, mut apps: Vec<App>) {
    mixer::hold(&mut apps, live.changed_app.get(), Instant::now());
    let rows: Vec<AppRow> = apps
        .iter()
        .map(|app| (app.muted, app.name.as_str().into(), app.percent))
        .collect();
    // Row by row while the apps are the same: a reset would make the rows anew, and the one being
    // dragged would lose the pointer.
    let pids = |list: &[App]| list.iter().map(|app| app.pid).collect::<Vec<_>>();
    if pids(&apps) == pids(&live.apps.borrow()) && live.rows.row_count() == rows.len() {
        for (at, row) in rows.into_iter().enumerate() {
            if live.rows.row_data(at).as_ref() != Some(&row) {
                live.rows.set_row_data(at, row);
            }
        }
    } else {
        live.rows.set_vec(rows);
    }
    // A drag changes only the volumes; the icons are made again only when they change.
    let icons = |list: &[App]| list.iter().map(|app| app.icon.clone()).collect::<Vec<_>>();
    if icons(&apps) != icons(&live.apps.borrow()) {
        live.icons.set_vec(
            apps.iter()
                .map(|app| app.icon.as_deref().map(icon_image).unwrap_or_default())
                .collect::<Vec<_>>(),
        );
    }
    live.apps.replace(apps);
}

/// An app's icon as the mixer shows it.
fn icon_image(rgba: &[u8]) -> Image {
    let side = mixer::ICON as u32;
    debug_assert_eq!(rgba.len(), (side * side * 4) as usize);
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(rgba, side, side))
}

/// Moves the track to `share` of its length, and shows it there at once.
fn seek(live: &Live, share: f32) {
    let island = live.window.global::<Island>();
    let Some(mut t) = live.timeline.get() else {
        return;
    };
    if !island.get_can_seek() || t.length.is_zero() || !share.is_finite() {
        return;
    }
    t.position = t.length.mul_f32(share.clamp(0.0, 1.0));
    t.read = Instant::now();
    live.timeline.set(Some(t));
    show_time(live);
    live.media.seek(share);
}

fn with_live(f: impl FnOnce(&Live)) {
    if let Some(live) = live() {
        f(&live);
    }
}

/// What the island shows now.
fn view(live: &Live) -> IslandState {
    if live.rest.get().view() == IslandState::Sheet {
        IslandState::Sheet
    } else if live.hover.get().state() == IslandState::Panel {
        IslandState::Panel
    } else {
        live.rest.get().view()
    }
}

/// The view's shape; `tall` is the panel with its system details, or the sheet with a whole call.
fn shape(view: IslandState, tall: bool) -> Shape {
    match view {
        IslandState::Music => MUSIC,
        IslandState::Compact => COMPACT,
        IslandState::Peek => PEEK,
        IslandState::Live => VOICE,
        IslandState::Hud => HUD,
        IslandState::Activity => ACTIVITY,
        IslandState::Info => INFO,
        IslandState::Greeting => GREETING,
        IslandState::Sheet if tall => SHEET_TALL,
        IslandState::Sheet => SHEET,
        IslandState::Panel if tall => PANEL_TALL,
        IslandState::Panel => PANEL,
        _ => NOTCH,
    }
}

/// The shape `view` takes with what it shows now: the voice pill is as tall as its text.
fn wanted(live: &Live, view: IslandState) -> Shape {
    let tall = match view {
        IslandState::Panel => live.tall.get(),
        IslandState::Sheet => matches!(ASKER.get(), Asker::Tools | Asker::Agent),
        _ => false,
    };
    if view == IslandState::Sheet && live.window.global::<Island>().get_ask_folded() {
        return ACTIVITY;
    }
    let mut shape = shape(view, tall);
    if view == IslandState::Live {
        shape.height = live.window.get_pill_height();
    }
    shape
}

/// Writes the voice pill's line on, and grows the pill with it. Answers whether more comes.
fn write_line(live: &Live) -> bool {
    let typing = live.typing.borrow();
    let (text, more) = typing.shown(Instant::now());
    let island = live.window.global::<Island>();
    if island.get_typed() != text {
        island.set_typed(text.into());
    }
    let pill = index(IslandState::Live);
    let mut motion = live.motion.get();
    let target = wanted(live, IslandState::Live);
    let resting = live.heading.get() == pill && live.fade.get().is_none() && !front::covered();
    if resting && motion.target() != target {
        motion.aim(target, target.height > motion.shape().height);
        if live.calm {
            motion.snap();
        }
        live.motion.set(motion);
        run_shape(live);
    }
    more
}

/// How long the voice pill needs to write `line` and have it read.
pub fn reading(line: &str) -> Duration {
    typing::reading(line.chars().count().try_into().unwrap_or(u32::MAX))
}

/// Where the crescent stands in `view`. The pixel girl takes its place in the panel.
fn moon(view: IslandState, girl: bool) -> Place {
    match view {
        IslandState::Live => IN_VOICE,
        IslandState::Greeting => IN_GREETING,
        IslandState::Panel if !girl => IN_PANEL,
        _ => AWAY,
    }
}

/// Sends the crescent to its place in `view`, or puts it there at once.
fn move_moon(live: &Live, view: IslandState, at_once: bool) {
    let place = moon(view, GIRL.get());
    let mut moon = live.moon.get();
    if at_once {
        moon = Moon::at(place);
    } else {
        moon.aim(place);
    }
    live.moon.set(moon);
    show_moon(live);
}

fn show_moon(live: &Live) {
    put_moon(&live.window.global::<Island>(), live.moon.get().place());
}

fn put_moon(island: &Island, at: Place) {
    island.set_moon_x(at.x);
    island.set_moon_y(at.y);
    island.set_moon_size(at.size);
    island.set_moon_shown(at.shown / 100.0);
}

/// The view's number in `Island.view`.
fn index(view: IslandState) -> i32 {
    match view {
        IslandState::Compact => 1,
        IslandState::Peek => 2,
        IslandState::Panel => 3,
        IslandState::Music => 4,
        IslandState::Live => 5,
        IslandState::Hud => 6,
        IslandState::Sheet => 7,
        IslandState::Activity => 8,
        IslandState::Greeting => 9,
        IslandState::Info => 10,
        _ => 0,
    }
}

/// Makes the screen reader's text from what the island shows now.
fn tell(live: &Live) {
    let island = live.window.global::<Island>();
    let (title, artist) = (island.get_title(), island.get_artist());
    let (ask_title, ask_text) = (island.get_ask_title(), island.get_ask_text());
    let line = mate::cut(&island.get_line(), mate::MAX_REPLY);
    let hud_name = island.get_hud_name();
    let parts = access::Parts::of(&access::State {
        // Hidden for a full-screen app, it shows nothing.
        view: if front::covered() {
            IslandState::Notch
        } else {
            view(live)
        },
        busy: island.get_nyx() != NyxState::Idle,
        line: &line,
        media: island.get_media(),
        title: &title,
        artist: &artist,
        playing: island.get_playing(),
        hud_kind: island.get_hud_kind(),
        hud_name: &hud_name,
        hud_level: island.get_hud_level(),
        hud_muted: island.get_hud_muted(),
        ask_title: &ask_title,
        ask_text: &ask_text,
        countdown: island.get_ask_countdown(),
        focus: island.get_ask_focus(),
    });
    // A copy: raising the notification may let other messages in, and her voice with them.
    live.layered.tell(&parts, &ALOUD.with_borrow(Clone::clone));
}

/// Nyx's voice says `line`, after what it says already when `after`: a screen reader is not to
/// say it over her.
pub fn aloud(line: &str, after: bool) {
    ALOUD.with_borrow_mut(|aloud| {
        if !after {
            aloud.clear();
        }
        aloud.push_str(&access::bare(line));
    });
    // From the timer: the voice only begins once this returned.
    VOICE_ON.with(|timer| {
        timer.start(TimerMode::SingleShot, PULSE, || {
            follow_voice(Instant::now(), false);
        });
    });
}

/// Lets the faces speak while Nyx's voice sounds, and looks again until it is silent. `begun` is
/// whether it sounded `since` a line was handed to it.
fn follow_voice(since: Instant, begun: bool) {
    let speaking = crate::speech::speaking();
    let heard = crate::speech::line().is_some_and(crate::speech::heard);
    let sounds = sounds(speaking, crate::speech::level(), heard);
    // An open microphone is what the user must see, even should she speak into it.
    show_talking(sounds && !crate::voice::hears());
    let begun = begun || sounds;
    if followed(begun, speaking, since.elapsed()) {
        VOICE_ON.with(|timer| {
            timer.start(TimerMode::SingleShot, PULSE, move || {
                follow_voice(since, begun);
            });
        });
    }
}

/// Whether Nyx's voice is heard now: she also counts as `speaking` while a voice loads, which can
/// take seconds. A line that was `heard` goes on sounding through its pauses.
fn sounds(speaking: bool, level: f32, heard: bool) -> bool {
    speaking && (heard || level > 0.0)
}

/// Whether the voice is still to be looked at: until it is silent after it `begun`, or, when
/// nothing sounds, for [`UNHEARD`].
fn followed(begun: bool, speaking: bool, since: Duration) -> bool {
    if begun { speaking } else { since < UNHEARD }
}

/// Opens the faces' mouths for Nyx's voice, or gives them back what they showed.
fn show_talking(on: bool) {
    mate::talking(on);
    with_live(|live| {
        let island = live.window.global::<Island>();
        if island.get_talking() == on {
            return;
        }
        island.set_talking(on);
        if !on {
            island.set_voice(0.0);
        }
        schedule(live);
    });
}

/// What was handed to her voice never sounded, so the screen reader is to say it after all.
pub fn unheard() {
    ALOUD.with_borrow_mut(String::clear);
    with_live(|live| live.layered.retell());
}

/// What the window reports; answers whether frames should keep coming, or whether a press is used
/// up.
fn on_event(event: Event) -> bool {
    let Some(live) = live() else { return false };
    if event == Event::Tell {
        tell(&live);
        return false;
    }
    // The sheet takes the keys, and the pointer acts only on its buttons.
    if live.rest.get().view() == IslandState::Sheet {
        match event {
            Event::Frame => return frame(&live),
            Event::Escape => ask_cancel("Esc"),
            Event::Key(key) => match ASKER.get() {
                Asker::Kubra => crate::kubra::key(key),
                Asker::Screen => crate::screen::key(key),
                Asker::Tools => crate::mcp::key(key),
                Asker::Agent => {}
            },
            Event::Wheel { delta, .. } if ASKER.get() == Asker::Agent => {
                // Three lines a notch; a touchpad's smaller turns move one.
                let lines = (delta.abs() / 40).max(1);
                crate::agents::scroll(-delta.signum() * lines);
            }
            Event::Display => {
                ask_cancel("ekran değişti");
                replace_later();
            }
            _ => {}
        }
        return false;
    }
    let input = match event {
        Event::Frame => return frame(&live),
        Event::Key(_) | Event::Tell => return false,
        Event::Wheel {
            delta,
            control,
            x,
            y,
        } => {
            if view(&live) == IslandState::Panel {
                live.layered.scroll(x, y, delta);
            } else {
                // A pointer that scrolls is not resting: the panel stays shut until it leaves.
                step(&live, Input::Press);
                extras::wheel(&live, delta, control);
            }
            return false;
        }
        Event::Middle => {
            step(&live, Input::Press);
            // Nothing playing is nothing to say here.
            let _ = media(Button::Toggle, None);
            return false;
        }
        Event::Move { x, y } => {
            if view(&live) != IslandState::Panel {
                if layered::is_unseen() {
                    return false;
                }
                if !in_closed(x, y, live.layered.width(), wanted(&live, view(&live))) {
                    if !live.hover.get().inside() {
                        return false;
                    }
                    Input::Leave
                } else {
                    Input::Move {
                        x,
                        y,
                        at: live.born.elapsed(),
                    }
                }
            } else {
                Input::Move {
                    x,
                    y,
                    at: live.born.elapsed(),
                }
            }
        }
        // The music bar has its own buttons.
        Event::Press if view(&live) == IslandState::Compact => Input::Press,
        Event::Press => {
            let closed = view(&live) != IslandState::Panel;
            step(&live, Input::Click);
            return closed && view(&live) == IslandState::Panel;
        }
        Event::Leave if view(&live) != IslandState::Panel && cursor_at_closed(&live).is_some() => {
            return false;
        }
        Event::Leave => Input::Leave,
        // Hidden for a full-screen app, the panel would open unseen and take its Esc.
        Event::Toggle if front::covered() => return false,
        Event::Toggle => Input::Toggle,
        Event::Escape => Input::Escape,
        Event::Display => {
            replace_later();
            return false;
        }
    };
    step(&live, input);
    false
}

fn step(live: &Live, input: Input) {
    if matches!(
        input,
        Input::Move { .. } | Input::Press | Input::Click | Input::Toggle
    ) {
        live.last_input.set(Instant::now());
    }
    let mut hover = live.hover.get();
    let done = hover.step(input);
    live.hover.set(hover);
    match done {
        Do::Nothing => {}
        Do::Dwell => {
            live.dwell.start(TimerMode::SingleShot, dwell_time(), || {
                with_live(|live| {
                    if mouse_down() {
                        step(live, Input::Press);
                    } else if cursor_at_closed(live).is_none() {
                        step(live, Input::Leave);
                    } else {
                        step(live, Input::Dwelled);
                    }
                });
            });
            lean(live, true);
        }
        Do::StopDwell => {
            live.dwell.stop();
            lean(live, false);
        }
        Do::Linger => {
            let time = hover.linger();
            live.linger.start(TimerMode::SingleShot, time, || {
                with_live(|live| {
                    let near = live.layered.cursor().is_some_and(|(x, y)| {
                        let panel = shape(IslandState::Panel, live.tall.get());
                        near_panel(x, y, live.layered.width(), panel)
                    });
                    step(live, Input::Lingered { near });
                    // Waiting again for a pointer still close by is no new countdown to show.
                    count_down(live, Duration::ZERO);
                });
            });
            count_down(live, time);
        }
        Do::StopLinger => {
            live.linger.stop();
            count_down(live, Duration::ZERO);
        }
        Do::Open => fold(live, true),
        Do::Close => fold(live, false),
    }
}

/// The pin as it is now. A pinned panel may stay for hours, so Esc is left to the other apps.
fn show_pin(live: &Live) {
    let hover = live.hover.get();
    let pinned = hover.pinned();
    live.window.global::<Island>().set_pinned(pinned);
    live.layered
        .take_escape(hover.state() == IslandState::Panel && !pinned);
}

/// Shows how much of `time` is left before the panel closes, or no longer when it is short. For
/// reduced motion it never shows.
fn count_down(live: &Live, time: Duration) {
    if live.calm || time < COUNTED {
        if live.leaving.take().is_some() {
            live.window.global::<Island>().set_countdown(0.0);
        }
        return;
    }
    live.leaving.set(Some((Instant::now(), time)));
    live.layered.frames(true);
}

/// The notch leans out a little while the pointer rests on it, and back when it goes.
fn lean(live: &Live, on: bool) {
    let rest = view(live);
    let target = match (rest, on) {
        (IslandState::Notch, true) => NOTCH_LEAN,
        (IslandState::Music, true) => MUSIC_LEAN,
        (IslandState::Notch | IslandState::Music, false) => shape(rest, false),
        _ => return,
    };
    if live.calm || live.leaning.replace(on) == on {
        return;
    }
    let mut motion = live.motion.get();
    motion.lean(target);
    live.motion.set(motion);
    run_frames(live);
}

/// Shows `next` the way it comes without reduced motion: the old content fades out first.
fn show_view(live: &Live, next: i32) {
    live.heading.set(next);
    let island = live.window.global::<Island>();
    let (reveal, now) = retarget(
        live.reveal.get(),
        island.get_view(),
        island.get_content(),
        next,
        Instant::now(),
    );
    if let Some((view, content)) = now {
        swap_view(live, view);
        island.set_content(content);
    }
    live.reveal.set(reveal);
}

/// Shows `view` with none of its parts in yet; the plain notch has none.
fn swap_view(live: &Live, view: i32) {
    let island = live.window.global::<Island>();
    island.set_view(view);
    island.set_entered(if view == 0 { PARTS_IN } else { 0.0 });
}

/// `view` with all of it in, for reduced motion and where nothing is seen.
fn set_view(live: &Live, view: IslandState) {
    let island = live.window.global::<Island>();
    live.heading.set(index(view));
    island.set_view(index(view));
    island.set_entered(PARTS_IN);
    move_moon(live, view, true);
}

/// How the content heads for `next` from the view shown with its opacity: what reveals it, and
/// the view and opacity to set at once, if any. A running fade-out only changes its goal, or turns
/// back when that is what still shows; empty or clear content is swapped at once.
fn retarget(
    reveal: Option<Reveal>,
    shown: i32,
    content: f32,
    next: i32,
    now: Instant,
) -> (Option<Reveal>, Option<(i32, f32)>) {
    match reveal {
        Some(Reveal::Out { .. }) if shown == next => (
            Some(Reveal::In {
                start: now,
                from: content,
            }),
            None,
        ),
        Some(Reveal::Out { start, from, .. }) => (Some(Reveal::Out { start, next, from }), None),
        _ if shown == next => (reveal, None),
        _ if shown == 0 || content <= 0.0 => {
            let empty = next == 0;
            let content = if empty { 1.0 } else { 0.0 };
            ((!empty).then_some(Reveal::Wait), Some((next, content)))
        }
        _ => (
            Some(Reveal::Out {
                start: now,
                next,
                from: content,
            }),
            None,
        ),
    }
}

/// Whether a box `width` wide is far enough on its way to `target` for the new content: 60 % of
/// the target when it grows, within a quarter of it when it shrinks.
fn ready(width: f32, target: f32) -> bool {
    if width <= target {
        width >= 0.6 * target
    } else {
        width <= 1.25 * target
    }
}

/// Starts the shape towards the panel, or back to what rests.
fn fold(live: &Live, open: bool) {
    debug_assert_eq!(live.hover.get().state() == IslandState::Panel, open);
    live.layered.changed();
    glass::follow(live);
    live.dwell.stop();
    live.linger.stop();
    count_down(live, Duration::ZERO);
    live.free.stop();
    live.leaning.set(false);
    let island = live.window.global::<Island>();
    if open {
        // The panel takes the greeting's place, for good.
        let mut rest = live.rest.get();
        rest.greeted();
        live.rest.set(rest);
        live.tall.set(false);
        island.set_details(false);
        island.set_models_shown(false);
        island.set_media_band(false);
        live.lyrics.forget_failed();
        island.set_share_band(false);
        island.set_agents_shown(false);
        island.set_dragging(false);
        show_mixer(live, false);
        live.band_reveal.set(None);
        island.set_band(0);
        island.set_band_content(1.0);
        // The pointer may have left with the last panel, which nothing told.
        island.set_moon_hover(false);
        extras::read_agents(live);
        live.last_input.set(Instant::now());
    } else if live.mixer.get() {
        // The mixer fades out as it was; only its reads stop, unless the hub shows them.
        if let Some(volume) = live.volume.borrow().as_ref() {
            volume.apps(HUB_APPS.get());
        }
    }
    let target = view(live);
    if !live.calm {
        show_view(live, index(target));
        move_moon(live, target, false);
    } else if open {
        // Reduced motion keeps the content while it fades out, and starts clear when it opens.
        set_view(live, target);
    }
    if live.calm && open {
        island.set_fade(0.0);
    }
    show_pin(live);
    let mut motion = live.motion.get();
    motion.aim(wanted(live, target), open);
    if live.calm {
        live.fade.set(Some(Fade {
            start: Instant::now(),
            closing: !open,
        }));
        // Opening jumps and fades in; closing fades out first and jumps after.
        if open {
            motion.snap();
        }
    }
    // Hidden for a full-screen app, nothing is seen: land at once, with no frames and no paint.
    if !open && front::covered() {
        motion.snap();
        live.fade.set(None);
        live.reveal.set(None);
        set_view(live, target);
        island.set_content(1.0);
        island.set_fade(1.0);
        live.motion.set(motion);
        schedule(live);
        live.layered.frames(false);
        return;
    }
    live.motion.set(motion);
    run_frames(live);
}

/// The closed island changed what it shows: the bar came or went, or a peek.
fn rest_changed(live: &Live) {
    live.layered.changed();
    glass::follow(live);
    let target = live.rest.get().view();
    let island = live.window.global::<Island>();
    // The panel lands on the new rest when it closes; so does a fade that is running.
    let resting = live.hover.get().state() != IslandState::Panel && live.fade.get().is_none();
    // A way that a full-screen window cut short ends below, wherever it led.
    let cut = front::covered()
        && live.hover.get().state() != IslandState::Panel
        && (live.fade.get().is_some() || live.unsettled.get());
    if !cut && (!resting || live.heading.get() == index(target)) {
        schedule(live);
        return;
    }
    live.free.stop();
    live.leaning.set(false);
    // Hidden for a full-screen app, nothing is seen: land at once, with no frames and no paint.
    if front::covered() {
        let mut motion = live.motion.get();
        motion.aim(wanted(live, target), false);
        motion.snap();
        live.motion.set(motion);
        live.fade.set(None);
        live.reveal.set(None);
        set_view(live, target);
        island.set_fade(1.0);
        island.set_content(1.0);
        live.unsettled.set(false);
        rest(live);
        undress(live);
        schedule(live);
        live.layered.frames(false);
        return;
    }
    if live.calm {
        set_view(live, target);
    } else {
        show_view(live, index(target));
        move_moon(live, target, false);
    }
    let mut motion = live.motion.get();
    let wanted = wanted(live, target);
    motion.aim(wanted, wanted.width > motion.shape().width);
    if live.calm {
        motion.snap();
    }
    live.motion.set(motion);
    run_frames(live);
}

fn run_frames(live: &Live) {
    schedule(live);
    run_shape(live);
}

/// Runs frames until the shape is where it is going.
fn run_shape(live: &Live) {
    show_shape(live);
    live.unsettled.set(true);
    live.last_frame.set(Instant::now());
    live.layered.frames(true);
}

/// One display frame: what is on its way moves on, and the mascot and the bars while they show.
/// Answers whether more frames are needed; with nothing on the move they stop.
fn frame(live: &Live) -> bool {
    let now = Instant::now();
    if live.unsettled.get() {
        move_shape(live, now);
    }
    if live.pulse_on.get() {
        let since = now.saturating_duration_since(live.pulsed.get());
        let floor = if view(live) == IslandState::Music || live.hover.get().pinned() {
            BARS_FLOOR
        } else {
            PULSE_FLOOR
        };
        if since >= floor {
            live.pulsed.set(now);
            pulse(live, now, since);
        }
    }
    if let Some((start, time)) = live.leaving.get() {
        let gone = now.saturating_duration_since(start).as_secs_f32() / time.as_secs_f32();
        live.window
            .global::<Island>()
            .set_countdown((1.0 - gone).max(0.0));
    }
    if let Some((from, to, start)) = live.tint.get() {
        let t = now.saturating_duration_since(start).as_secs_f32() / TINT.as_secs_f32();
        if t < 1.0 {
            let island = live.window.global::<Island>();
            island.set_accent(to.mix(&from, t));
        } else {
            end_tint(live);
        }
    }
    if let Some(start) = live.hello.get() {
        // Whatever ended it, the picture stays as it was while it goes.
        if live.rest.get().view() == IslandState::Greeting {
            live.window
                .global::<Island>()
                .set_hello(now.saturating_duration_since(start).as_secs_f32());
        } else {
            live.hello.set(None);
        }
    }
    live.unsettled.get()
        || live.pulse_on.get()
        || live.leaving.get().is_some()
        || live.tint.get().is_some()
        || live.hello.get().is_some()
}

/// Shows the accent at the end of its way.
fn end_tint(live: &Live) {
    if let Some((_, to, _)) = live.tint.take() {
        live.window.global::<Island>().set_accent(to);
    }
}

/// The album's colour, also while the island still changes to it.
pub fn accent() -> Option<Color> {
    let live = live()?;
    let to = live.tint.get().map(|(_, to, _)| to);
    Some(to.unwrap_or_else(|| live.window.global::<Island>().get_accent()))
}

/// Moves the springs, the closing curve or the fade on and shows the shape.
fn move_shape(live: &Live, now: Instant) {
    let elapsed = now - live.last_frame.replace(now);
    let mut motion = live.motion.get();
    let mut moving = !live.calm && motion.advance(elapsed);
    let mut moon = live.moon.get();
    if moon.advance(elapsed) || moon != live.moon.get() {
        moving = true;
        live.moon.set(moon);
        show_moon(live);
    }
    moving |= move_content(live, now, elapsed, motion);
    if let Some(fade) = live.fade.get() {
        let t = (now - fade.start).as_secs_f32() / FADE.as_secs_f32();
        let t = t.min(1.0);
        let opacity = if fade.closing { 1.0 - t } else { t };
        let island = live.window.global::<Island>();
        island.set_fade(opacity);
        if t < 1.0 {
            moving = true;
        } else {
            live.fade.set(None);
            if fade.closing {
                // What rests may have changed while the panel faded.
                let target = view(live);
                motion.aim(wanted(live, target), false);
                motion.snap();
                set_view(live, target);
                island.set_fade(1.0);
                schedule(live);
            }
        }
    }
    live.motion.set(motion);
    show_shape(live);
    if !moving {
        live.unsettled.set(false);
        rest(live);
        undress(live);
    }
}

/// Moves the content of the view and of the panel's band on; answers whether more is to come.
fn move_content(live: &Live, now: Instant, elapsed: Duration, motion: Motion) -> bool {
    let island = live.window.global::<Island>();
    if let Some(reveal) = live.reveal.get() {
        let wide = ready(motion.shape().width, motion.target().width);
        let (next, content, view) = reveal.advance(now, wide);
        if let Some(view) = view {
            swap_view(live, view);
        }
        island.set_content(content);
        live.reveal.set(next);
    }
    // The parts stay as they are while they fade out.
    let entered = island.get_entered();
    let entering = entered < PARTS_IN;
    if entering && matches!(live.reveal.get(), None | Some(Reveal::In { .. })) {
        island.set_entered(entered + elapsed.min(Duration::from_millis(100)).as_secs_f32());
    }
    if let Some(reveal) = live.band_reveal.get() {
        // The band's words come once the panel is far enough down to show them.
        let low = ready(motion.shape().height, motion.target().height);
        let (next, content, band) = reveal.advance(now, low);
        if let Some(band) = band {
            island.set_band(band);
        }
        island.set_band_content(content);
        live.band_reveal.set(next);
    }
    entering || live.reveal.get().is_some() || live.band_reveal.get().is_some()
}

/// Once the notch is still, its bitmap goes after a while; the screen keeps the picture.
fn rest(live: &Live) {
    if view(live) == IslandState::Notch {
        let weak = Rc::downgrade(&live.layered);
        live.free.start(TimerMode::SingleShot, FREE_AFTER, move || {
            if let Some(layered) = weak.upgrade() {
                layered.free_bitmap();
            }
        });
    }
}

fn show_shape(live: &Live) {
    let shape = live.motion.get().shape();
    let island = live.window.global::<Island>();
    if island.get_box_width() != shape.width {
        island.set_box_width(shape.width);
    }
    if island.get_box_height() != shape.height {
        island.set_box_height(shape.height);
    }
    if island.get_shoulder() != shape.shoulder {
        island.set_shoulder(shape.shoulder);
    }
    if island.get_radius() != shape.radius {
        island.set_radius(shape.radius);
    }
    let (width, height) = outline(shape);
    live.layered.show_box(width, height);
}

fn outline(shape: Shape) -> (f32, f32) {
    (
        shape.width + 2.0 * (shape.shoulder + SHADOW.0),
        shape.height + SHADOW.1,
    )
}

fn in_strip(x: f32, y: f32, width: f32) -> bool {
    let half = STRIP.0 / 2.0;
    let centre = width / 2.0;
    (centre - half..=centre + half).contains(&x) && (0.0..=STRIP.1).contains(&y)
}

fn in_closed(x: f32, y: f32, width: f32, shape: Shape) -> bool {
    let half = shape.width / 2.0 + shape.shoulder;
    let centre = width / 2.0;
    in_strip(x, y, width)
        || ((centre - half..=centre + half).contains(&x) && (0.0..=shape.height).contains(&y))
}

fn cursor_at_closed(live: &Live) -> Option<(f32, f32)> {
    let (x, y) = live.layered.cursor()?;
    in_closed(x, y, live.layered.width(), wanted(live, view(live))).then_some((x, y))
}

fn mouse_down() -> bool {
    // SAFETY: plain key-state queries testing the current down bit only.
    unsafe {
        [VK_LBUTTON.0, VK_RBUTTON.0, VK_MBUTTON.0]
            .into_iter()
            .any(|k| GetAsyncKeyState(i32::from(k)) as u16 & 0x8000 != 0)
    }
}

/// How soon to look at the pointer again when it is at `cursor` in a bitmap `width` DIP wide.
fn strip_pace(cursor: Option<(f32, f32)>, width: f32) -> Duration {
    let near =
        cursor.is_some_and(|(x, y)| (x - width / 2.0).abs() <= STRIP_NEAR.0 && y <= STRIP_NEAR.1);
    if near { STRIP_POLL } else { STRIP_FAR_POLL }
}

fn poll_strip(live: &Live) {
    if front::covered()
        || layered::is_unseen()
        || matches!(view(live), IslandState::Panel | IslandState::Sheet)
    {
        return;
    }
    let pace = strip_pace(live.layered.cursor(), live.layered.width());
    if live.strip_watch.interval() != pace {
        live.strip_watch.set_interval(pace);
    }
    match cursor_at_closed(live) {
        Some((x, y)) => {
            if mouse_down() {
                step(live, Input::Press);
            } else {
                let now = live.born.elapsed();
                let fresh = live
                    .hover
                    .get()
                    .last_at()
                    .is_some_and(|at| now.saturating_sub(at) < STRIP_POLL);
                if !fresh {
                    step(live, Input::Move { x, y, at: now });
                }
            }
        }
        None if live.hover.get().inside() => step(live, Input::Leave),
        None => {}
    }
}

/// Whether a pointer at `x`, `y` DIP in a bitmap `width` DIP wide is within the margin of the
/// open `panel`.
fn near_panel(x: f32, y: f32, width: f32, panel: Shape) -> bool {
    let half = (panel.width + 2.0 * panel.shoulder) / 2.0 + MARGIN;
    let centre = width / 2.0;
    (centre - half..=centre + half).contains(&x) && y <= panel.height + MARGIN
}

/// The dwell is longer over a maximised window, whose tabs sit right under the strip.
fn dwell_time() -> Duration {
    // SAFETY: plain queries on whatever window is in front; a stale one only yields false.
    let over_tabs = unsafe {
        let front = GetForegroundWindow();
        let mut rect = RECT::default();
        let own = choices::monitor();
        let top = foreground::monitor_rect(own).map(|r| r.top);
        IsZoomed(front).as_bool()
            && MonitorFromWindow(front, MONITOR_DEFAULTTONULL) == own
            && GetWindowRect(front, &mut rect).is_ok()
            && top.is_some_and(|top| rect.top <= top)
    };
    if over_tabs { DWELL_OVER_TABS } else { DWELL }
}

/// Runs what the visible view needs and nothing else: numbers, volume and blinking only while the
/// panel is open, the clock while the panel or the bar shows.
fn schedule(live: &Live) {
    let covered = front::covered();
    let shown = if covered {
        IslandState::Notch
    } else {
        view(live)
    };
    let open = shown == IslandState::Panel;
    let island = live.window.global::<Island>();
    if live.sampling_on.replace(open) != open {
        if open {
            live.sampler.borrow_mut().begin();
            live.sampling
                .start(TimerMode::Repeated, SAMPLE_EVERY, || with_live(sample));
            // A volume thread that failed gets another try at each opening.
            if live.volume.borrow().is_none() {
                listen_volume(live);
            }
            blink_later(live, false);
            extras::look_up_sky(live);
        } else {
            live.sampling.stop();
            live.sampler.borrow_mut().rest();
            live.blink.stop();
            island.set_blink(false);
        }
    }
    if matches!(shown, IslandState::Panel | IslandState::Compact) {
        tick(live);
    } else {
        live.tick.stop();
    }
    // The mascot and the level bars move only where they show, and never for reduced motion;
    // paused bars lie flat, so nothing needs frames then.
    let playing = live.rest.get().playing();
    // Reduced motion stops the pulse, except for the mouths that follow Nyx's voice and the bars
    // that follow the microphone.
    let voiced = island.get_talking() || island.get_nyx() == NyxState::Listening;
    // The voice pill writes its line on the pulse too.
    let writing = shown == IslandState::Live && write_line(live);
    let animate =
        (!live.calm || voiced || writing) && moves(shown, playing, island.get_activity_share());
    if live.pulse_on.replace(animate) != animate {
        live.pulsed.set(Instant::now());
    }
    if animate {
        // The frames stop by themselves once nothing moves.
        live.layered.frames(true);
    }
    let metering = animate && !live.calm && shown == IslandState::Music;
    if metering != live.meter.borrow().is_some() {
        // Without a meter the bars run their calm loop.
        let meter = metering.then(Meter::start).and_then(Result::ok);
        live.level.set(0.0);
        island.set_level(-1.0);
        live.meter.replace(meter);
    }
    let unseen = layered::is_unseen();
    if unseen && !open && live.hover.get().inside() {
        step(live, Input::Leave);
    }
    let watching = !covered && !unseen && !matches!(shown, IslandState::Panel | IslandState::Sheet);
    if live.strip_on.replace(watching) != watching {
        if watching {
            live.strip_watch
                .start(TimerMode::Repeated, STRIP_POLL, || with_live(poll_strip));
        } else {
            live.strip_watch.stop();
        }
    }
    dress(live, shown);
}

/// Whether what `shown` draws moves by itself. The activity pill does only for the turning ring of
/// a transfer of unknown `share`; its figures come with their own readings.
fn moves(shown: IslandState, playing: bool, share: f32) -> bool {
    match shown {
        IslandState::Panel | IslandState::Live => true,
        IslandState::Activity => share < 0.0,
        IslandState::Music => playing,
        _ => false,
    }
}

/// The panel's pixel girl follows the mood while the panel shows her; closed, she is dropped
/// whole, strip and all.
fn dress(live: &Live, shown: IslandState) {
    let island = live.window.global::<Island>();
    if !GIRL.get() || shown != IslandState::Panel {
        live.girl.take();
        live.girl_frames.stop();
        undress(live);
        return;
    }
    let mood = girl::mood(
        island.get_nyx(),
        island.get_listening(),
        island.get_drowsy(),
    );
    let state = girl::clip(girl::face(mood, island.get_talking()));
    let now = Instant::now();
    let mut slot = live.girl.borrow_mut();
    let sheet = match slot.as_mut() {
        Some(sprite) => sprite.show(state, now),
        None => {
            let (tier, scale) = girl::tier(GIRL_SLOT, live.layered.scale());
            island.set_girl_scale(scale as i32);
            Sprite::new(tier, state, now).map(|(sprite, sheet)| {
                *slot = Some(sprite);
                Some(sheet)
            })
        }
    };
    match (sheet, slot.as_ref()) {
        (Ok(sheet), Some(sprite)) => {
            wear(&island, sprite, sheet);
            // The pulse moves her otherwise; without it she still finishes what she plays.
            match sprite.next_due().filter(|_| !live.pulse_on.get()) {
                Some(due) => live.girl_frames.start(
                    TimerMode::SingleShot,
                    due.saturating_duration_since(now),
                    || {
                        with_live(|live| {
                            let shown = if front::covered() {
                                IslandState::Notch
                            } else {
                                view(live)
                            };
                            dress(live, shown);
                        });
                    },
                ),
                None => live.girl_frames.stop(),
            }
        }
        // The bundled sheets are tested; should one still fail, the crescent stands in.
        _ => {
            slot.take();
            island.set_girl(false);
            live.moon.set(Moon::at(IN_PANEL));
            show_moon(live);
        }
    }
}

/// Lets her last strip go once the panel no longer shows it: at once for the crescent skin, after
/// the closing fade for hers.
fn undress(live: &Live) {
    let island = live.window.global::<Island>();
    let gone = !GIRL.get() || island.get_view() != index(IslandState::Panel);
    if gone && live.girl.borrow().is_none() && island.get_girl() {
        island.set_girl(false);
        island.set_girl_sheet(Image::default());
    }
}

/// Puts the girl's frame, and her new strip if the clip changed, on the panel.
fn wear(island: &Island<'_>, sprite: &Sprite, sheet: Option<Image>) {
    if let Some(sheet) = sheet {
        island.set_girl_sheet(sheet);
        island.set_girl_size(sprite.size() as i32);
        island.set_girl_overlay(sprite.overlay());
        island.set_girl_anchors(sprite.anchors());
    }
    let (frame, dy) = sprite.frame();
    island.set_girl_frame(frame);
    island.set_girl_dy(dy);
    island.set_girl(true);
}

/// `tick` after `since`, in sixteenths of a second. A stall is not caught up on.
fn next_beat(tick: f32, since: Duration) -> (f32, f32) {
    let beats = since.min(Duration::from_millis(100)).as_secs_f32() * BEATS;
    ((tick + beats) % BEATS_ROUND, beats)
}

/// One frame of the mascot and the level bars, `since` after the last.
fn pulse(live: &Live, now: Instant, since: Duration) {
    let island = live.window.global::<Island>();
    let (tick, beats) = next_beat(island.get_tick(), since);
    island.set_tick(tick);
    if let Some(meter) = live.meter.borrow().as_ref() {
        let level = meter
            .peak()
            .map_or(-1.0, |peak| meter::ease(live.level.get(), peak, beats));
        live.level.set(level.max(0.0));
        island.set_level(level);
    }
    // The listening bars follow the microphone. `ease` takes a peak and eases its square root, so
    // the level, already in decibels, goes in squared.
    if island.get_listening() {
        island.set_mic_level(meter::ease(
            island.get_mic_level(),
            nyx_voice::mic_level().powi(2),
            beats,
        ));
    }
    // The mouths follow the voice only while Nyx speaks; silent, they shut once.
    let voice = if island.get_talking() {
        crate::speech::level()
    } else {
        0.0
    };
    if voice > 0.0 || island.get_voice() != 0.0 {
        island.set_voice(girl::mouth(voice));
    }
    if let Some(sprite) = live.girl.borrow_mut().as_mut() {
        sprite.speak(voice);
    }
    let shown = view(live);
    if shown == IslandState::Live && !write_line(live) && live.calm {
        // Reduced motion needs no more pulses once the line is written.
        schedule(live);
    }
    look(live, shown, beats);
    if now.saturating_duration_since(live.beat.get()) < PULSE {
        return;
    }
    live.beat.set(now);
    let drowsy = shown == IslandState::Panel && live.last_input.get().elapsed() >= DROWSY;
    if island.get_drowsy() != drowsy {
        island.set_drowsy(drowsy);
    }
    dress(live, shown);
    if shown == IslandState::Panel {
        lyrics::refresh(live);
    }
}

fn sample(live: &Live) {
    let island = live.window.global::<Island>();
    let (now, drive) = {
        let mut sampler = live.sampler.borrow_mut();
        let now = sampler.full();
        (now, sampler.drive().to_owned())
    };
    island.set_cpu(system::percent(now.cpu).into());
    island.set_cpu_level(system::level(now.cpu));
    island.set_cpu_share(now.cpu.unwrap_or(0.0) / 100.0);
    island.set_gpu(system::percent(now.gpu).into());
    island.set_gpu_level(system::level(now.gpu));
    island.set_gpu_share(now.gpu.unwrap_or(0.0) / 100.0);
    let heat = crate::nvidia::temperature().map(|c| format!("{c}°"));
    island.set_gpu_temp(heat.unwrap_or_default().into());
    island.set_ghz(system::ghz(now.ghz).into());
    let ram = system::share(now.ram);
    island.set_ram(system::percent(ram).into());
    island.set_ram_level(system::level(ram));
    island.set_ram_share(ram.unwrap_or(0.0) / 100.0);
    island.set_ram_detail(system::memory(now.ram).into());
    let disk = system::share(now.disk);
    island.set_disk(system::percent(disk).into());
    island.set_disk_level(system::level(disk));
    island.set_disk_share(disk.unwrap_or(0.0) / 100.0);
    island.set_disk_detail(system::disk(&drive, now.disk).into());
    extras::read_models(live);
    extras::read_agents(live);
    // A device plugged in or taken out shows within a second.
    if island.get_media_band() {
        read_outputs();
    }
}

/// The band's list of players: Windows' own choice first.
fn show_players(live: &Live) {
    let players = live.players.borrow();
    let (all, chosen) = &*players;
    let mut rows = vec![Choice {
        name: "Otomatik".into(),
        picked: chosen.is_none(),
    }];
    rows.extend(all.iter().map(|(id, name)| Choice {
        name: name.as_str().into(),
        picked: chosen.as_ref() == Some(id),
    }));
    live.window
        .global::<Island>()
        .set_players(ModelRc::new(VecModel::from(rows)));
}

/// Reads the output devices on a thread of their own.
fn read_outputs() {
    // Without the thread the list only stays as it was.
    let _ = std::thread::Builder::new()
        .name("island-outputs".into())
        .spawn(|| {
            let found = outputs::list();
            let _ =
                slint::invoke_from_event_loop(move || with_live(|live| show_outputs(live, found)));
        });
}

fn show_outputs(live: &Live, found: Result<Vec<outputs::Output>, String>) {
    // A failed read keeps the last list.
    let Ok(found) = found else { return };
    if *live.outputs.borrow() == found {
        return;
    }
    let rows: Vec<Choice> = found
        .iter()
        .map(|o| Choice {
            name: o.name.as_str().into(),
            picked: o.default,
        })
        .collect();
    live.window
        .global::<Island>()
        .set_outputs(ModelRc::new(VecModel::from(rows)));
    live.outputs.replace(found);
}

fn pick_output(id: String) {
    let _ = std::thread::Builder::new()
        .name("island-outputs".into())
        .spawn(move || {
            let set = outputs::set_default(&id);
            let found = outputs::list();
            let _ = slint::invoke_from_event_loop(move || {
                with_live(|live| {
                    if let Err(e) = set {
                        NOTE.set(format!("Ses çıkışı değiştirilemedi: {e}"));
                    }
                    show_outputs(live, found);
                });
            });
        });
}

/// Shows the time and the track's time, and wakes again when either changes.
fn tick(live: &Live) {
    let island = live.window.global::<Island>();
    let now = clock::now();
    let clock = clock::hhmm(now);
    if island.get_clock() != clock.as_str() {
        island.set_clock(clock.into());
    }
    let date = (now.year, now.month, now.day);
    if live.date.replace(Some(date)) != Some(date) {
        let (week, today) = clock::week(now.year, now.month, now.day);
        let week: Vec<i32> = week.iter().map(|&d| d as i32).collect();
        island.set_week(ModelRc::new(VecModel::from(week)));
        island.set_today(today as i32);
        island.set_date(clock::date(now.month, now.day, today).into());
    }
    let running = live.timeline.get().is_some_and(|t| t.running);
    show_time(live);
    lyrics::refresh(live);
    if view(live) == IslandState::Panel {
        extras::read_agents(live);
    }
    live.tick.start(
        TimerMode::SingleShot,
        clock::next_tick(now, running),
        || with_live(tick),
    );
}

fn show_time(live: &Live) {
    let island = live.window.global::<Island>();
    let (elapsed, total, share) = time(live);
    island.set_elapsed(elapsed.into());
    island.set_total(total.into());
    island.set_progress(share);
}

/// How far the track is now, how long it is and the share of it, for the hub.
pub fn track_time() -> Option<(String, String, f32)> {
    live().map(|live| time(&live))
}

fn time(live: &Live) -> (String, String, f32) {
    let Some(t) = live.timeline.get() else {
        return ("00:00".into(), "—".into(), 0.0);
    };
    let moved = if t.running {
        t.read.elapsed()
    } else {
        Duration::ZERO
    };
    let at = (t.position + moved).min(t.length);
    if t.length.is_zero() {
        return (clock::mmss(at), "—".into(), 0.0);
    }
    let share = at.as_secs_f32() / t.length.as_secs_f32();
    (clock::mmss(at), clock::mmss(t.length), share)
}

/// Closes the eyes after a random 2.5 to 6 seconds, for [`BLINK`], and opens them again. `just`
/// after a first blink a second may follow at once.
fn blink_later(live: &Live, just: bool) {
    let seed = std::collections::hash_map::RandomState::new().hash_one(live.born.elapsed());
    let (gap, second) = mascot::next_blink(seed, just);
    live.blink.start(TimerMode::SingleShot, gap, move || {
        with_live(|live| {
            live.window.global::<Island>().set_blink(true);
            live.blink.start(TimerMode::SingleShot, BLINK, move || {
                with_live(|live| {
                    live.window.global::<Island>().set_blink(false);
                    blink_later(live, !second);
                });
            });
        });
    });
}

/// A click on the mascot: it listens, or gets dizzy from the third fast one. The first two of
/// those began to listen and stopped it again.
fn poke() {
    let Some(live) = live() else { return };
    // The girl has no dizzy face.
    if GIRL.get() {
        crate::voice::mic();
        return;
    }
    let mut pokes = live.pokes.get();
    let meant = pokes.poke(Instant::now());
    live.pokes.set(pokes);
    match meant {
        Poke::Listen => crate::voice::mic(),
        Poke::Nothing => {}
        Poke::Dizzy => {
            live.window.global::<Island>().set_dizzy(true);
            live.dizzy.start(TimerMode::SingleShot, mascot::DIZZY, || {
                with_live(|live| live.window.global::<Island>().set_dizzy(false));
            });
            sound(Chime::Dizzy);
        }
    }
}

/// Turns the crescent's eyes towards the pointer, `beats` after the last time.
fn look(live: &Live, shown: IslandState, beats: f32) {
    let island = live.window.global::<Island>();
    // The face's middle, from the island's middle and from the top.
    let face = match shown {
        IslandState::Panel => (-4.0, 48.0),
        IslandState::Live => (-117.0, 17.0),
        _ => return,
    };
    let away = live.calm || GIRL.get() || island.get_drowsy();
    let goal = live
        .layered
        .cursor()
        .filter(|_| !away)
        .map_or(Gaze::default(), |(x, y)| {
            Gaze::at(x - live.layered.width() / 2.0 - face.0, y - face.1)
        });
    let now = Gaze {
        x: island.get_gaze_x(),
        y: island.get_gaze_y(),
    };
    let next = now.follow(goal, beats);
    if next != now {
        island.set_gaze_x(next.x);
        island.set_gaze_y(next.y);
    }
}

fn listen_volume(live: &Live) {
    match Volume::start(heard) {
        Ok(volume) => {
            volume.apps(live.mixer.get() && view(live) == IslandState::Panel || HUB_APPS.get());
            live.volume.replace(Some(volume));
        }
        Err(e) => volume_failed(live, &e.to_string()),
    }
}

fn heard(generation: u64, heard: Heard) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(move || {
        with_live(|live| {
            let current = live.volume.borrow().as_ref().map(Volume::generation);
            if current != Some(generation) {
                return;
            }
            match heard {
                Heard::Level {
                    percent,
                    muted,
                    news,
                } => {
                    live.window.global::<Island>().set_volume(percent);
                    if news {
                        show_hud(live, 0, percent, muted);
                    }
                }
                Heard::Apps(apps) => show_apps(live, apps),
                Heard::NoSpeakers => live.window.global::<Island>().set_volume(-1),
                Heard::Failed(e) => {
                    live.volume.take();
                    volume_failed(live, &e);
                }
            }
            crate::shell::media_changed();
        });
    });
}

/// Shows the light's or the screen's new brightness in the HUD pill for a moment, unless the
/// panel or a full-screen window is in front. The volume's comes from Windows on its own.
pub fn brightness(percent: u8) {
    with_live(|live| show_hud(live, 1, i32::from(percent.min(100)), false));
}

/// Tells for a moment that a coding agent's turn in `project` ended or failed.
pub fn agent_news(project: &str, failed: bool) {
    with_live(|live| {
        let seen =
            !matches!(view(live), IslandState::Panel | IslandState::Sheet) && !front::covered();
        if seen {
            live.window.global::<Island>().set_hud_name(project.into());
            show_hud(live, if failed { 4 } else { 3 }, 0, false);
            sound(if failed { Chime::Failed } else { Chime::Done });
        }
    });
}

/// `kind` 0 is the volume, 1 the light's brightness, 2 a device's battery, 3 an agent's turn that
/// ended and 4 one that failed.
fn show_hud(live: &Live, kind: i32, percent: i32, muted: bool) {
    let quiet = live.hover.get().state() == IslandState::Panel || front::covered();
    let mut rest = live.rest.get();
    let Some(time) = rest.hud(quiet) else { return };
    live.rest.set(rest);
    let island = live.window.global::<Island>();
    island.set_hud_kind(kind);
    island.set_hud_level(percent);
    island.set_hud_muted(muted);
    let time = if kind >= 3 { rest::NEWS } else { time };
    end_moment_later(live, time);
    rest_changed(live);
}

/// Ends the music bar's, the peek pill's or the HUD's moment after `time`.
fn end_moment_later(live: &Live, time: Duration) {
    live.peek.start(TimerMode::SingleShot, time, || {
        with_live(|live| {
            let mut rest = live.rest.get();
            rest.shown();
            live.rest.set(rest);
            rest_changed(live);
        });
    });
}

/// Shows no volume, and tells the settings page once why.
fn volume_failed(live: &Live, why: &str) {
    live.window.global::<Island>().set_volume(-1);
    if !VOLUME_NOTED.replace(true) {
        note_too(&format!("Ses düzeyi okunamadı: {why}"));
    }
}

/// Adds `line` to what the settings page says.
fn note_too(line: &str) {
    NOTE.with_borrow_mut(|note| {
        if !note.is_empty() {
            note.push('\n');
        }
        note.push_str(line);
    });
}

/// Shows what Nyx's voice does: `state` on the mascot, `line` under it and in the voice pill,
/// which stays while the state is not idle.
pub fn voice(state: NyxState, line: &str) {
    mate::voice(state, line);
    crate::bar::voice(state, line);
    crate::home::voice(state, line);
    with_live(|live| {
        let island = live.window.global::<Island>();
        island.set_nyx(state);
        island.set_listening(state == NyxState::Listening);
        // Each listening starts its bars flat; the voice engine reports the microphone.
        island.set_mic_level(if state == NyxState::Listening {
            0.0
        } else {
            -1.0
        });
        island.set_line(line.into());
        // Gone idle, the pill keeps its words while it fades out.
        if state == NyxState::Idle {
            ALOUD.with_borrow_mut(String::clear);
        } else {
            let mut line = mate::cut(line, mate::MAX_REPLY);
            // The pill's moving dots stand for these.
            if state == NyxState::Thinking && line.ends_with('…') {
                line.pop();
            }
            live.typing.borrow_mut().set(line, Instant::now());
            write_line(live);
        }
        let mut rest = live.rest.get();
        rest.voice(state != NyxState::Idle);
        // An open microphone is never hidden, not even by the greeting.
        if state == NyxState::Listening {
            rest.greeted();
        }
        live.rest.set(rest);
        rest_changed(live);
    });
}

/// Who the approval sheet asks for; its buttons, keys and Esc go there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asker {
    Kubra,
    Screen,
    /// One of the user's own tools.
    Tools,
    /// A coding agent's permission request or question.
    Agent,
}

thread_local! {
    static ASKER: Cell<Asker> = const { Cell::new(Asker::Kubra) };
}

fn ask_cancel(why: &str) {
    match ASKER.get() {
        Asker::Kubra => crate::kubra::cancel(why),
        Asker::Screen => crate::screen::cancel(why),
        Asker::Tools => crate::mcp::cancel(),
        Asker::Agent => crate::agents::cancel(why),
    }
}

/// Shows Kübra's approval sheet with `text`, or the countdown before a shutdown or restart, with
/// "İptal" on the keyboard. `false` when the island is off or hidden for a full-screen window:
/// then nothing can be approved.
pub fn sheet(text: &str, countdown: bool) -> bool {
    ask(text, countdown, Asker::Kubra)
}

/// Shows the screen agent's approval sheet with `text`; `false` as for [`sheet`].
pub fn screen_sheet(text: &str) -> bool {
    ask(text, false, Asker::Screen)
}

/// Shows the approval sheet for a call of one of the user's own tools; `false` as for [`sheet`].
pub fn tool_sheet(text: &str) -> bool {
    ask(text, false, Asker::Tools)
}

fn ask(text: &str, countdown: bool, asker: Asker) -> bool {
    let Some(live) = live() else { return false };
    if front::covered() {
        return false;
    }
    // One sheet at a time: the other asker's stays until it is answered.
    if live.rest.get().view() == IslandState::Sheet && ASKER.get() != asker {
        // An agent can ask in its terminal; the user's own work cannot wait for it.
        if ASKER.get() != Asker::Agent {
            return false;
        }
        crate::agents::yield_sheet();
    }
    let new = live.rest.get().view() != IslandState::Sheet;
    ASKER.set(asker);
    // An open panel closes first, so the sheet is all the pointer can act on, and one about to
    // open under a resting pointer stays shut.
    step(&live, Input::Hide);
    let island = live.window.global::<Island>();
    island.set_ask_text(text.into());
    island.set_ask_title(
        match asker {
            Asker::Kubra => "KÜBRA · ONAY",
            Asker::Screen => "EKRAN · ONAY",
            Asker::Tools => "ARAÇ · ONAY",
            Asker::Agent => "AJAN · ONAY",
        }
        .into(),
    );
    island.set_ask_tall(matches!(asker, Asker::Tools | Asker::Agent));
    island.set_ask_options(ModelRc::default());
    island.set_ask_send(false);
    island.set_ask_folds(asker == Asker::Agent);
    island.set_ask_folded(false);
    island.set_ask_scrolls(false);
    island.set_ask_unread(false);
    island.set_ask_no(
        if asker == Asker::Agent {
            "Reddet"
        } else {
            "İptal"
        }
        .into(),
    );
    island.set_ask_countdown(countdown);
    island.set_ask_held(0.0);
    island.set_ask_focus(0);
    // A coding agent's sheet comes unasked, maybe while the user types: it takes no key.
    let keys = asker != Asker::Agent;
    // Their Esc is the sheet's now.
    crate::marks::stop();
    live.layered.take_escape(keys);
    live.layered.take_sheet_keys(keys);
    let mut rest = live.rest.get();
    rest.sheet(true);
    live.rest.set(rest);
    rest_changed(&live);
    crate::bar::asked();
    if new && !countdown {
        sound(Chime::Ask);
    }
    true
}

pub fn agents_changed() {
    with_live(|live| {
        if view(live) == IslandState::Panel || live.heading.get() == index(IslandState::Panel) {
            extras::read_agents(live);
        }
    });
}

/// Shows the sheet of an agent, to be filled by [`agent_shows`]; `false` as for [`sheet`].
pub fn agent_sheet() -> bool {
    ask("", false, Asker::Agent)
}

/// What an agent's sheet shows.
pub struct AgentSheet {
    pub title: String,
    pub text: String,
    /// The text is longer than what shows of it, and its end was not on show yet.
    pub scrolls: bool,
    pub unread: bool,
    /// A question's options, and whether several may be picked.
    pub options: Vec<String>,
    pub multi: bool,
}

pub fn agent_shows(sheet: AgentSheet) {
    with_live(|live| {
        let island = live.window.global::<Island>();
        island.set_ask_title(sheet.title.into());
        island.set_ask_text(sheet.text.into());
        island.set_ask_scrolls(sheet.scrolls);
        island.set_ask_unread(sheet.unread);
        if !sheet.options.is_empty() {
            let rows: Vec<SharedString> = sheet.options.iter().map(Into::into).collect();
            island.set_ask_options(ModelRc::new(VecModel::from(rows)));
            island.set_ask_send(sheet.multi);
            island.set_ask_no("Terminalde".into());
        }
        live.layered.changed();
    });
}

/// Folds an agent's sheet to a strip, or opens it again.
pub fn agent_folds(folded: bool) {
    with_live(|live| {
        live.window.global::<Island>().set_ask_folded(folded);
        live.layered.changed();
        let wanted = wanted(live, view(live));
        let mut motion = live.motion.get();
        motion.aim(wanted, wanted.width > motion.shape().width);
        if live.calm {
            motion.snap();
        }
        live.motion.set(motion);
        run_frames(live);
    });
}

/// Said on a sheet whose "Onayla" nothing can hold, see [`crate::hold::guarded`].
const UNGUARDED: &str = "Onay için güvenli giriş kurulamadı, yalnız iptal edilebilir.";

/// The sheet's hold on "Onayla", 0 to 1, the seconds left and the key's button: 0 "İptal".
pub fn sheet_shows(held: f32, left: u64, focus: i32) {
    with_live(|live| {
        let island = live.window.global::<Island>();
        let text = island.get_ask_text();
        if !island.get_ask_countdown() && !crate::hold::guarded() && !text.starts_with(UNGUARDED) {
            // First, so a long question's elided end cannot hide it.
            island.set_ask_text(format!("{UNGUARDED}\n{text}").into());
            live.layered.changed();
        }
        if island.get_ask_focus() != focus {
            live.layered.changed();
        }
        island.set_ask_held(held);
        island.set_ask_left(left.min(99) as i32);
        island.set_ask_focus(focus);
    });
}

pub fn sheet_closed() {
    crate::bar::sheet_closed();
    with_live(|live| {
        live.layered.take_sheet_keys(false);
        live.layered
            .take_escape(live.hover.get().state() == IslandState::Panel);
        let mut rest = live.rest.get();
        rest.sheet(false);
        live.rest.set(rest);
        rest_changed(live);
        come_back(live);
    });
}

/// The screen agent's progress in the voice pill, 0 to 1, or `None` when no task runs. While a
/// task runs the island and the desktop mate stay out of its screenshots.
pub fn task(progress: Option<f32>) {
    if layered::unseen(progress.is_some()) {
        mate::follow_unseen();
        with_live(|live| {
            live.layered.follow_unseen();
            schedule(live);
        });
    }
    crate::bar::task(progress);
    with_live(|live| {
        let share = progress.map_or(-1.0, |p| p.clamp(0.0, 1.0));
        live.window.global::<Island>().set_task(share);
    });
}

/// The recorded attempts of strangers, shown in the panel.
pub fn identity_attempts(count: usize) {
    let count = i32::try_from(count).unwrap_or(i32::MAX);
    INTRUDERS.set(count);
    with_live(|live| live.window.global::<Island>().set_intruders(count));
}

/// The red dot while the camera records a stranger.
pub fn identity_recording(on: bool) {
    RECORDING.set(on);
    with_live(|live| live.window.global::<Island>().set_recording(on));
}

/// The folder downloads go to.
pub fn downloads() -> Option<PathBuf> {
    sense::downloads()
}

/// What was heard, for the desktop mate's bubble, the command bar and the hub's talk.
pub fn said(text: &str) {
    let text = &crate::english::original(text);
    mate::said(text);
    crate::bar::said(text);
    crate::home::said(text);
}

/// The mascot jumps as a wake word is heard.
pub fn jump() {
    with_live(|live| {
        let island = live.window.global::<Island>();
        island.set_jump_at(island.get_tick());
    });
}

/// Whether a full-screen window is in front.
pub fn covered_now() -> bool {
    // shortcut: without the island nothing reports changes, so voice asks only when a command
    // begins or a game starts or ends; run front::Watch on its own if that proves too late.
    if live().is_some() {
        front::covered()
    } else {
        front::check()
    }
}

/// The line a test expects where a full-screen window, the real one in front of this PC, has
/// `full` said before `line` is reached.
#[cfg(test)]
pub(crate) fn line_for_test(full: &'static str, line: &'static str) -> &'static str {
    if covered_now() { full } else { line }
}

/// Whether an approval sheet is up, over anything else the island has to show.
pub fn asking() -> bool {
    live().is_some_and(|live| live.rest.get().view() == IslandState::Sheet)
}

/// The screen's tools, for the action wheel.
pub fn find_text() {
    with_live(share::find_text);
}

pub fn read_qr() {
    with_live(share::read_qr);
}

/// A media key for what plays: `None` toggles, `Some(true)` plays and `Some(false)` pauses only
/// when needed. Fails while nothing plays or the island, which reads the media, is off.
pub fn media(button: Button, play: Option<bool>) -> Result<(), String> {
    let live = live().ok_or("Medya için dinamik adayı aç.")?;
    let island = live.window.global::<Island>();
    if !island.get_media() {
        return Err("Çalan bir şey yok.".into());
    }
    let can = match button {
        Button::Previous => island.get_can_previous(),
        Button::Toggle => island.get_can_toggle(),
        Button::Next => island.get_can_next(),
        Button::Shuffle => island.get_shuffle() >= 0,
        Button::Repeat => island.get_repeat() >= 0,
    };
    if !can {
        return Err("Oynatıcı bunu desteklemiyor.".into());
    }
    if play.is_none_or(|play| play != island.get_playing()) {
        live.media.press(button);
    }
    Ok(())
}

fn covered(covered: bool) {
    crate::voice::covered(covered);
    mate::covered(covered);
    let Some(live) = live() else { return };
    live.layered.cover(covered);
    if covered {
        end_tint(&live);
        // An unseen sheet would keep Enter, Space, Tab and Esc from the full-screen window.
        if asking() {
            ask_cancel("tam ekran");
        }
        let mut rest = live.rest.get();
        rest.hide();
        live.rest.set(rest);
        live.peek.stop();
        step(&live, Input::Hide);
    } else {
        // A panel closed while hidden never painted its landing; show the shape it landed on.
        show_shape(&live);
    }
    rest_changed(&live);
    come_back(&live);
}

/// A pinned panel opens again once nothing is in its way.
fn come_back(live: &Live) {
    if !front::covered() && live.rest.get().view() != IslandState::Sheet {
        step(live, Input::Back);
    }
}

fn deliver(generation: u64, update: Update) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(move || {
        let current = live().map(|live| live.media.generation());
        if media::is_current(current, generation) {
            with_live(|live| show_media(live, update));
            crate::shell::media_changed();
            crate::wait::song_changed();
        }
    });
}

fn show_media(live: &Live, update: Update) {
    let island = live.window.global::<Island>();
    match update {
        Update::Unavailable => island.set_media_failed(true),
        Update::Players(players, chosen) => {
            live.players.replace((players, chosen));
            show_players(live);
        }
        Update::Now(now) => {
            let key = now.as_ref().map(|n| (n.title.clone(), n.artist.clone()));
            let before = live.track.replace(Some(key.clone()));
            let new_track = key.is_some() && before.is_some_and(|before| before != key);
            live.timeline.set(now.as_ref().map(|n| Timeline {
                position: n.position,
                length: n.length,
                read: Instant::now(),
                running: n.playing,
            }));
            live.player
                .set(now.as_ref().map(|n| n.player).unwrap_or_default());
            island.set_media(now.is_some());
            let now = now.unwrap_or_default();
            island.set_title(now.title.into());
            island.set_artist(now.artist.into());
            island.set_playing(now.playing);
            island.set_can_previous(now.can_previous);
            island.set_can_toggle(now.can_toggle);
            island.set_can_next(now.can_next);
            island.set_shuffle(now.shuffle.map_or(-1, i32::from));
            island.set_repeat(match now.repeat {
                None => -1,
                Some(Repeat::Off) => 0,
                Some(Repeat::List) => 1,
                Some(Repeat::Track) => 2,
            });
            island.set_can_seek(now.can_seek && !now.length.is_zero());
            let quiet = live.hover.get().state() == IslandState::Panel || front::covered();
            let mut rest = live.rest.get();
            let moment = rest.media(key.is_some(), now.playing, new_track, quiet);
            live.rest.set(rest);
            if let Some(time) = moment {
                end_moment_later(live, time);
            } else if !rest.showing() {
                live.peek.stop();
            }
            rest_changed(live);
            extras::refresh(live);
        }
        Update::Cover(cover) => {
            // The old cover fades out over the new one, unless there was none.
            if !live.calm && !front::covered() && island.get_has_art() {
                island.set_old_art(island.get_art());
                island.set_has_old_art(true);
                live.cover.start(TimerMode::SingleShot, COVER_GONE, || {
                    with_live(|live| {
                        let island = live.window.global::<Island>();
                        island.set_has_old_art(false);
                        island.set_old_art(Image::default());
                    });
                });
            }
            island.set_covers(island.get_covers().wrapping_add(1) % 1000);
            let accent = cover.as_ref().and_then(media::accent);
            let to = accent.map_or(BLUE, |[r, g, b]| Color::from_rgb_u8(r, g, b));
            live.tint
                .set(Some((island.get_accent(), to, Instant::now())));
            if live.calm || front::covered() {
                end_tint(live);
            } else {
                live.layered.frames(true);
            }
            island.set_has_art(cover.is_some());
            island.set_art(cover.map(Image::from_rgba8).unwrap_or_default());
        }
    }
}

/// The DPI of the island's monitor and where the bitmap's top-left corner goes on it.
fn placement() -> Option<(u32, (i32, i32))> {
    let monitor = choices::monitor();
    let area = foreground::monitor_rect(monitor)?;
    let dpi = dpi(monitor);
    Some((dpi, origin(area, dpi as f32 / 96.0)))
}

/// The bitmap's top-left corner: centred at the top of the monitor.
fn origin(area: RECT, scale: f32) -> (i32, i32) {
    let (width, _) = layered::bitmap_size(scale);
    (
        area.left + (area.right - area.left - width as i32) / 2,
        area.top,
    )
}

/// Monitors, their order or their scale changed. Once Windows has settled, the island is made
/// again on its monitor, at that one's scale, if that moved it.
fn replace_later() {
    /// Windows sends a burst of these while it rearranges the monitors.
    const SETTLE: Duration = Duration::from_millis(500);
    thread_local! {
        static WAITING: Cell<bool> = const { Cell::new(false) };
    }
    if WAITING.replace(true) {
        return;
    }
    // Not the island's own timer: the island it would belong to is dropped in there.
    Timer::single_shot(SETTLE, || {
        WAITING.set(false);
        replace();
    });
}

/// Makes the island again where it belongs, unless it is there. A sheet that waits for an answer
/// is cancelled, as the new island would not show it.
fn replace() {
    let Some(live) = live() else { return };
    if placement().is_none_or(|p| p == live.place) {
        return;
    }
    if asking() {
        ask_cancel("ekran değişti");
    }
    // What Nyx is saying carries over; the media thread tells the new island what plays.
    let (nyx, line) = {
        let island = live.window.global::<Island>();
        (island.get_nyx(), island.get_line())
    };
    let pinned = live.hover.get().pinned();
    drop(live);
    destroy();
    match create() {
        Ok(()) => {
            voice(nyx, &line);
            if pinned {
                with_live(|live| {
                    let mut hover = live.hover.get();
                    hover.pin_again();
                    live.hover.set(hover);
                    come_back(live);
                });
            }
        }
        Err(e) => {
            ON.set(false);
            NOTE.set(e);
        }
    }
}

fn dpi(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (96, 96);
    // SAFETY: both pointers refer to live locals.
    let asked = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    if asked.is_ok() { x } else { 96 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_she_says_aloud_is_kept_from_the_screen_reader() {
        let aloud = || ALOUD.with_borrow(Clone::clone);
        crate::speech::say("Sessiz.");
        assert_eq!(aloud(), "", "without a voice the screen reader says it");
        crate::speech::tests::mute(false);
        crate::speech::say("Saat üç.");
        crate::speech::add("Hava güzel.");
        assert_eq!(aloud(), "SaatüçHavagüzel");
        crate::speech::say("Tamam.");
        assert_eq!(aloud(), "Tamam");
        crate::speech::tests::fail();
        assert_eq!(aloud(), "", "nothing sounded, so the screen reader says it");
    }

    #[test]
    fn the_activity_pill_pulses_only_for_an_unknown_share() {
        let (tick, beats) = next_beat(4.0, Duration::from_micros(62_500));
        assert_eq!((tick, beats), (5.0, 1.0));
        assert_eq!(next_beat(0.0, Duration::from_secs(9)).1, 1.6, "a stall");
        assert!(next_beat(BEATS_ROUND - 0.5, Duration::from_millis(62)).0 < 1.0);
        assert!(moves(IslandState::Activity, false, -1.0));
        assert!(!moves(IslandState::Activity, false, 1.0));
        assert!(!moves(IslandState::Activity, false, 0.4));
        assert!(moves(IslandState::Music, true, -1.0) && !moves(IslandState::Music, false, -1.0));
    }

    #[test]
    fn a_face_speaks_only_while_her_voice_sounds_and_then_shows_her_mood_again() {
        assert!(!sounds(true, 0.0, false), "her voice still loads");
        assert!(sounds(true, 0.4, false));
        assert!(sounds(true, 0.0, true), "a pause between two words");
        assert!(!sounds(false, 0.0, true), "said, and silent since");
        for mood in [NyxState::Happy, NyxState::Error, NyxState::Listening] {
            assert_eq!(girl::face(mood, true), NyxState::Speaking);
            assert_eq!(girl::face(mood, false), mood);
        }
    }

    #[test]
    fn the_voice_is_followed_until_it_is_silent_or_never_came() {
        let moment = Duration::from_secs(1);
        assert!(followed(false, false, moment), "handed over, not heard yet");
        assert!(followed(true, true, UNHEARD * 2), "a long answer");
        assert!(!followed(true, false, moment));
        assert!(!followed(false, true, UNHEARD), "it never sounded");
    }

    #[test]
    fn the_strip_widens_the_notch_but_not_the_panel() {
        assert_eq!(outline(NOTCH), (166.0, 32.0));
        assert_eq!(outline(PANEL), (904.0, 162.0));
        assert_eq!(outline(COMPACT), (458.0, 68.0));
        assert_eq!(
            outline(PANEL_TALL),
            layered::MAX_BOX,
            "the tall panel fills the bitmap"
        );
        let width = layered::MAX_BOX.0;
        assert!(in_strip(332.0, 9.5, width));
        assert!(in_strip(572.0, 0.0, width));
        assert!(!in_strip(331.5, 5.0, width));
        assert!(!in_strip(452.0, -0.5, width));
        assert!(!in_strip(452.0, 10.5, width));
        assert!(in_closed(350.0, 8.0, width, NOTCH));
        assert!(!in_closed(350.0, 15.0, width, NOTCH));
        assert!(in_closed(260.0, 35.0, width, COMPACT));
        assert!(!in_closed(260.0, 50.0, width, COMPACT));
    }

    #[test]
    fn the_margin_reaches_12_dip_around_the_panel() {
        let width = 864.0;
        assert!(near_panel(432.0, 100.0, width, PANEL));
        assert!(near_panel(-12.0, 0.0, width, PANEL));
        assert!(!near_panel(-12.5, 0.0, width, PANEL));
        assert!(near_panel(876.0, 148.0, width, PANEL));
        assert!(!near_panel(432.0, 148.5, width, PANEL));
        assert!(
            near_panel(432.0, 216.0, width, PANEL_TALL),
            "the details reach lower"
        );
    }

    #[test]
    fn content_fades_out_waits_for_the_box_and_fades_in() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let from = 1.0;
        let out = Reveal::Out {
            start: t0,
            next: 3,
            from,
        };
        let (next, content, view) = out.advance(ms(50), false);
        assert_eq!((next, view), (Some(out), None));
        assert!((content - 0.75).abs() < 1e-3, "1 − t², got {content}");
        assert_eq!(
            out.advance(ms(100), false),
            (Some(Reveal::Wait), 0.0, Some(3))
        );
        let gone = Reveal::Out {
            start: t0,
            next: 0,
            from,
        };
        assert_eq!(
            gone.advance(ms(120), false),
            (None, 1.0, Some(0)),
            "the plain notch"
        );
        assert_eq!(
            Reveal::Wait.advance(ms(10), false),
            (Some(Reveal::Wait), 0.0, None)
        );
        let fade_in = Reveal::In {
            start: ms(10),
            from: 0.0,
        };
        assert_eq!(
            Reveal::Wait.advance(ms(10), true),
            (Some(fade_in), 0.0, None)
        );
        let (_, content, _) = fade_in.advance(ms(100), true);
        assert!(
            (content - 0.875).abs() < 1e-3,
            "1 − (1 − t)³, got {content}"
        );
        assert_eq!(fade_in.advance(ms(190), true), (None, 1.0, None));
    }

    #[test]
    fn a_new_view_swaps_clear_content_and_fades_out_shown_content() {
        let t0 = Instant::now();
        let out = |next| {
            Some(Reveal::Out {
                start: t0,
                next,
                from: 1.0,
            })
        };
        assert_eq!(
            retarget(None, 0, 1.0, 3, t0),
            (Some(Reveal::Wait), Some((3, 0.0)))
        );
        assert_eq!(
            retarget(None, 1, 0.0, 0, t0),
            (None, Some((0, 1.0))),
            "clear to the notch"
        );
        assert_eq!(
            retarget(None, 1, 1.0, 3, t0),
            (out(3), None),
            "shown content goes first"
        );
        let later = t0 + Duration::from_millis(40);
        assert_eq!(
            retarget(out(3), 1, 0.5, 4, later),
            (out(4), None),
            "only the goal changes"
        );
        let wait = Some(Reveal::Wait);
        assert_eq!(
            retarget(wait, 3, 0.0, 3, t0),
            (wait, None),
            "already heading there"
        );
    }

    #[test]
    fn a_change_cut_short_goes_on_from_what_shows() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        // A view that is 40 % in gives way to another: no flash of the full one.
        let fading_in = Some(Reveal::In {
            start: t0,
            from: 0.0,
        });
        let (out, swap) = retarget(fading_in, 3, 0.4, 5, ms(30));
        assert_eq!(swap, None);
        let out = out.expect("it fades out first");
        assert!((out.advance(ms(30), true).1 - 0.4).abs() < 1e-3);
        assert!(out.advance(ms(60), true).1 < 0.4);
        // Asked back while it fades out, it comes back from there.
        let (back, swap) = retarget(Some(out), 3, 0.3, 3, ms(60));
        assert_eq!(swap, None);
        let back = back.expect("it fades in again");
        assert!((back.advance(ms(60), true).1 - 0.3).abs() < 1e-3);
        assert_eq!(back.advance(ms(240), true), (None, 1.0, None));
    }

    #[test]
    fn the_pointer_is_looked_at_less_often_while_it_is_far() {
        assert_eq!(strip_pace(Some((452.0, 5.0)), 904.0), STRIP_POLL);
        assert_eq!(strip_pace(Some((452.0, 700.0)), 904.0), STRIP_FAR_POLL);
        assert_eq!(strip_pace(Some((-300.0, 5.0)), 904.0), STRIP_FAR_POLL);
        assert_eq!(strip_pace(None, 904.0), STRIP_FAR_POLL);
    }

    #[test]
    fn the_crescent_has_one_place_in_each_view_that_shows_it() {
        assert_eq!(moon(IslandState::Panel, false), IN_PANEL);
        assert_eq!(moon(IslandState::Panel, true), AWAY, "the girl is there");
        assert_eq!(moon(IslandState::Live, true), IN_VOICE);
        for view in [
            IslandState::Notch,
            IslandState::Music,
            IslandState::Info,
            IslandState::Sheet,
        ] {
            assert_eq!(moon(view, false), AWAY);
        }
    }

    #[test]
    fn the_girl_leaves_room_over_her_head_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            let (tier, k) = girl::tier(GIRL_SLOT, scale);
            let dip = (tier.size() * k) as f32 / scale;
            assert!((72.0..=GIRL_MAX).contains(&dip), "{dip} DIP at {scale}×");
        }
    }

    #[test]
    fn the_bitmap_centres_on_the_monitor_at_its_scale() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        assert_eq!(origin(rect(0, 0, 1920, 1080), 1.0), (508, 0));
        assert_eq!(
            origin(rect(0, 0, 2560, 1440), 1.5),
            (602, 0),
            "1356 px wide at 150 %"
        );
        assert_eq!(
            origin(rect(-1920, -200, 0, 880), 1.0),
            (-1412, -200),
            "a monitor left of and above another"
        );
        assert_eq!(
            origin(rect(0, 0, 800, 600), 1.0),
            (-52, 0),
            "wider than a small monitor, still centred"
        );
    }

    #[test]
    fn content_waits_for_the_box_both_ways() {
        assert!(!ready(400.0, 840.0));
        assert!(ready(505.0, 840.0), "60 % grown");
        assert!(!ready(400.0, 100.0), "far too wide for the notch");
        assert!(ready(125.0, 100.0), "within a quarter");
        assert!(ready(100.0, 100.0));
    }
}
