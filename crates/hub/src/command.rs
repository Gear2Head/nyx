//! What a spoken command does. The recognised text is untrusted: an app is only ever one of the
//! intent table's allowlist, mapped here to a fixed target, and search words reach the browser or
//! Spotify only percent-encoded and cut short.

use lantern_core::action::LightAction;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nyx_intent::{Match, Slot};
use nyx_light::app::{self, App};

use crate::{
    gate,
    island::{self, Button},
    journal::{self, Dial, Turn},
};

/// The longest search handed on, in characters.
const MAX_QUERY: usize = 200;
/// One volume step, in percent.
const VOLUME_STEP: i32 = 10;
/// One step of the light's or the screen's brightness, in percent.
const BRIGHTNESS_STEP: i32 = 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Power(bool),
    Color([u8; 3]),
    Brightness(u8),
    /// The light's brightness up or down by this many percent.
    LightStep(i32),
    /// The screen's brightness up or down by this many percent.
    Screen(i32),
    /// The screen's brightness to this percent.
    SetScreen(u8),
    /// Wi-Fi or Bluetooth on or off.
    Radio(Wireless, bool),
    /// An action run once after a while; see [`crate::timer`]. Its reply is the sentence without
    /// the delay, as [`crate::voice::rules`] gives it.
    Later(Duration, Box<Action>),
    /// Drops every waiting [`Action::Later`].
    CancelTimers,
    /// A scene by its id.
    Scene(String),
    Mode(Mode),
    Media(Media),
    /// Percent up or down.
    Volume(i32),
    /// To this percent.
    SetVolume(u8),
    Open(Target),
    /// An installed program by its name, or the few it may be; see [`crate::apps`].
    App(Vec<nyx_apps::App>),
    /// A checked `http(s)` URL from [`crate::site`].
    Site(String),
    Search(Site, String),
    /// One of the user's own Spotify playlists, by a name close to this.
    Playlist(String),
    /// Opens or makes a file or folder; see [`crate::paths`].
    Path(crate::paths::Wish),
    /// A question about the weather; see [`crate::weather`].
    Weather(nyx_weather::Ask),
    /// A calculation; see [`crate::calc`].
    Calc(nyx_calc::Ask),
    Time,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Game,
    Music,
    Screen,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Play,
    Pause,
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wireless {
    Wifi,
    Bluetooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    YouTube,
    Spotify,
    Google,
}

/// An app of the intent table's `app.open` allowlist and what Windows opens for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: &'static str,
    pub open: &'static str,
}

/// Every canonical name of `app.open` in `phrases.tr.json`; nothing else can be opened.
const APPS: &[Target] = &[
    app("chrome", "chrome.exe"),
    app("vscode", "vscode:"),
    app("spotify", "spotify:"),
    app("discord", "discord:"),
    app("steam", "steam://open/main"),
    app("youtube", "https://www.youtube.com/"),
    app("edge", "microsoft-edge:"),
    app("firefox", "firefox.exe"),
    app("terminal", "wt.exe"),
    app("notepad", "notepad.exe"),
    app("calc", "calc.exe"),
    app("explorer", "explorer.exe"),
    app("whatsapp", "whatsapp:"),
    app("telegram", "tg:"),
    app("obs", "obs64.exe"),
    app("settings", "ms-settings:"),
    app("epic", "com.epicgames.launcher:"),
    app("lychnos", LYCHNOS),
];
/// Found on PATH or under App Paths, as obs64.exe is.
pub const LYCHNOS: &str = "lychnos.exe";

const fn app(name: &'static str, open: &'static str) -> Target {
    Target { name, open }
}

/// The apps of [`APPS`] with a foreign name, as it is written, those opened the most first; whisper
/// knows the Turkish ones without a hint.
pub const FOREIGN_APPS: &[&str] = &[
    "Discord",
    "Steam",
    "Epic Games",
    "Chrome",
    "WhatsApp",
    "Telegram",
    "Firefox",
    "OBS",
];
/// The sites a search is ordered on, as [`FOREIGN_APPS`].
pub const SEARCH_SITES: &[&str] = &["YouTube", "Spotify", "Google"];

/// The canonical names of the apps that can be opened.
#[cfg(test)]
pub fn app_names() -> impl Iterator<Item = &'static str> {
    APPS.iter().map(|app| app.name)
}

/// What a match asks for, or the short reason it cannot be done.
/// The reason a matched command lacks what it needs.
pub const UNCLEAR: &str = "Bunu anlayamadım.";
/// "Çalma listemi çal" does not say which one.
pub const WHICH_LIST: &str = "Hangi çalma listesini çalayım?";

pub fn action(m: &Match) -> Result<Action, &'static str> {
    let text = || match m.slots.get("query") {
        Some(Slot::Text(text)) => Some(text.as_str()),
        _ => None,
    };
    // "Işığı yüzde 30 kıs" says how much; "ışığı kıs" does not.
    let step = |usual: i32| match m.slots.get("level") {
        Some(Slot::Level(by)) => i32::from((*by).min(100)),
        _ => usual,
    };
    let search = |site| {
        query(text().ok_or(UNCLEAR)?)
            .map(|q| Action::Search(site, q))
            .ok_or("Ne arayayım?")
    };
    Ok(match m.intent.as_str() {
        "light.on" => Action::Power(true),
        "light.off" => Action::Power(false),
        "light.color" => match m.slots.get("color") {
            Some(Slot::Color(rgb)) => Action::Color(*rgb),
            _ => return Err(UNCLEAR),
        },
        "light.brightness" => match m.slots.get("level") {
            Some(Slot::Level(level)) => Action::Brightness((*level).min(100)),
            _ => return Err(UNCLEAR),
        },
        "light.up" => Action::LightStep(step(BRIGHTNESS_STEP)),
        "light.down" => Action::LightStep(-step(BRIGHTNESS_STEP)),
        "screen.up" => Action::Screen(step(BRIGHTNESS_STEP)),
        "screen.down" => Action::Screen(-step(BRIGHTNESS_STEP)),
        "screen.brightness" => match m.slots.get("level") {
            Some(Slot::Level(level)) => Action::SetScreen((*level).min(100)),
            _ => return Err(UNCLEAR),
        },
        "wifi.on" => Action::Radio(Wireless::Wifi, true),
        "wifi.off" => Action::Radio(Wireless::Wifi, false),
        "bluetooth.on" => Action::Radio(Wireless::Bluetooth, true),
        "bluetooth.off" => Action::Radio(Wireless::Bluetooth, false),
        "timer.cancel" => Action::CancelTimers,
        "scene.apply" => Action::Scene(text().ok_or(UNCLEAR)?.to_owned()),
        "mode.game" => Action::Mode(Mode::Game),
        "mode.music" => Action::Mode(Mode::Music),
        "mode.screen" => Action::Mode(Mode::Screen),
        "mode.off" => Action::Mode(Mode::Off),
        "media.play" => Action::Media(Media::Play),
        "media.pause" => Action::Media(Media::Pause),
        "media.next" => Action::Media(Media::Next),
        "media.prev" => Action::Media(Media::Previous),
        "volume.up" => Action::Volume(step(VOLUME_STEP)),
        "volume.down" => Action::Volume(-step(VOLUME_STEP)),
        "volume.set" => match m.slots.get("level") {
            Some(Slot::Level(level)) => Action::SetVolume((*level).min(100)),
            _ => return Err(UNCLEAR),
        },
        "app.open" => {
            let name = text().ok_or(UNCLEAR)?;
            let target = APPS.iter().find(|app| app.name == name);
            Action::Open(*target.ok_or("Bu uygulamayı tanımıyorum.")?)
        }
        "youtube.search" => search(Site::YouTube)?,
        "google.search" => search(Site::Google)?,
        "spotify.play" => search(Site::Spotify)?,
        "spotify.playlist" => match search(Site::Spotify)? {
            Action::Search(_, name)
                if ["calma", "muzik"].contains(&nyx_intent::fold(&name).as_str()) =>
            {
                return Err(WHICH_LIST);
            }
            Action::Search(_, name) => Action::Playlist(name),
            _ => return Err(UNCLEAR),
        },
        "file.open" | "folder.open" | "file.create" | "folder.create" => {
            let said = query(text().ok_or(UNCLEAR)?).ok_or(UNCLEAR)?;
            crate::paths::action(&m.intent, said).ok_or(UNCLEAR)?
        }
        "assistant.time" => Action::Time,
        "assistant.stop" => Action::Stop,
        _ => return Err(UNCLEAR),
    })
}

/// The search words without control characters, at most [`MAX_QUERY`] characters; `None` when
/// nothing is left.
fn query(text: &str) -> Option<String> {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cut: String = clean.chars().take(MAX_QUERY).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// RFC 3986 percent-encoding of UTF-8: only unreserved characters stay as they are.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// What Windows opens for a search.
pub fn search_target(site: Site, query: &str) -> String {
    match site {
        Site::YouTube => format!(
            "https://www.youtube.com/results?search_query={}",
            encode(query)
        ),
        Site::Spotify => format!("spotify:search:{}", encode(query)),
        Site::Google => format!("https://www.google.com/search?q={}", encode(query)),
    }
}

/// The intent's own reply as a sentence: its first letter capitalised the Turkish way.
pub fn sentence(reply: &str) -> String {
    let mut chars = reply.trim().chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let upper = match first {
        'i' => "İ".to_owned(),
        'ı' => "I".to_owned(),
        c => c.to_uppercase().collect(),
    };
    format!("{upper}{}.", chars.as_str().trim_end_matches('.'))
}

/// How an action ended: done with a reply, failed with a reason, or still running on a thread
/// that reports back through [`crate::voice::finish`].
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    Failed(String),
    Running,
}

/// Does `action` on the main thread, or starts it on a thread when Windows may block. What it
/// changes is noted, so the user can take it back.
pub fn run(action: Action, reply: String, ticket: u64) -> Outcome {
    #[cfg(test)]
    gate::note(&action);
    journal::begin(&action, ticket);
    let outcome = start(action, reply, ticket);
    journal::close(&outcome);
    outcome
}

fn start(action: Action, reply: String, ticket: u64) -> Outcome {
    let done = |result: Result<(), String>| match result {
        Ok(()) => Outcome::Done(reply.clone()),
        Err(why) => Outcome::Failed(why),
    };
    // Synthetic input never goes to a full-screen game.
    let nudge = matches!(
        action,
        Action::Open(_)
            | Action::App(_)
            | Action::Site(_)
            | Action::Search(..)
            | Action::Playlist(_)
    ) && !island::covered_now();
    match action {
        Action::Power(on) => done(light(|app| {
            journal::apply(app, vec![LightAction::Power { on }]);
            Ok(())
        })),
        Action::Color(rgb) => done(light(|app| {
            journal::apply(app, vec![LightAction::Color { color: rgb.into() }]);
            Ok(())
        })),
        Action::Brightness(percent) => light_level(|power, _| Some(absolute(power, percent))),
        Action::LightStep(delta) => light_level(|power, now| stepped(power, now, delta)),
        Action::Screen(delta) => screen(ticket, move |now| now + delta),
        Action::SetScreen(level) => screen(ticket, move |_| i32::from(level)),
        Action::Radio(kind, on) => later(ticket, move || {
            if kind == Wireless::Bluetooth && !on {
                // Unknown counts as Bluetooth: asking once too often beats a deaf Nyx.
                let mic = crate::system::mic_on_bluetooth().unwrap_or(true);
                let mut asked = BLUETOOTH_ASKED.lock().unwrap_or_else(|e| e.into_inner());
                // A timer only ever asks: the confirmation must be said by the user.
                let said = ticket != crate::voice::TIMED;
                if !may_cut_mic(mic, said, &mut asked, Instant::now()) {
                    return Ok(BLUETOOTH_WARNING.to_owned());
                }
            }
            crate::system::set_radio(kind, on)?;
            Ok(match (kind, on) {
                (Wireless::Wifi, true) => "Wi-Fi açıldı.",
                (Wireless::Wifi, false) => {
                    "Wi-Fi kapatıldı. İnternet dönene kadar bulut yardımı çalışmaz."
                }
                (Wireless::Bluetooth, true) => "Bluetooth açıldı.",
                (Wireless::Bluetooth, false) => {
                    "Bluetooth kapatıldı. Işık, Bluetooth açılana kadar bağlanamaz."
                }
            }
            .to_owned())
        }),
        Action::Later(after, _) => match crate::timer::start(after, reply) {
            Ok(reply) => Outcome::Done(reply),
            Err(why) => Outcome::Failed(why),
        },
        Action::CancelTimers => {
            let (count, gone) = crate::timer::cancel();
            let line = match count {
                0 => "Bekleyen zamanlayıcı yok.".to_owned(),
                n => format!("{n} zamanlayıcı iptal edildi."),
            };
            if gone {
                Outcome::Done(line)
            } else {
                Outcome::Failed(format!(
                    "{line} Ama kaydı silemedim, Nyx yeniden açılınca geri gelebilir."
                ))
            }
        }
        Action::Scene(id) => done(light(|app| {
            let scene = app.light.settings().scenes.into_iter().find(|s| s.id == id);
            let scene = scene.ok_or("Bu sahneyi bulamadım.")?;
            journal::apply(app, scene.actions);
            Ok(())
        })),
        Action::Mode(mode) => done(light(|app| {
            match mode {
                Mode::Game => app.change_game(|p| p.watch.enabled = true),
                Mode::Music => app.change_audio(|p| p.on = true),
                Mode::Screen => app.change_game(|p| {
                    p.watch.enabled = true;
                    p.watch.ambient_always = true;
                    p.react.ambient.enabled = true;
                }),
                Mode::Off => {
                    app.change_audio(|p| p.on = false);
                    failed(app)?;
                    app.change_game(|p| p.watch.enabled = false);
                }
            }
            Ok(())
        })),
        Action::Media(media) if spotify_on() => later(ticket, move || spotify_media(media, reply)),
        Action::Media(media) => done(local_media(media)),
        Action::Volume(delta) => volume(ticket, move |now| now + delta),
        Action::SetVolume(level) => volume(ticket, move |_| i32::from(level)),
        Action::Open(target) => later(ticket, move || {
            shell_open(target.open, nudge)
                .map(|()| reply)
                .map_err(|why| format!("Açılamadı: {why}"))
        }),
        Action::App(apps) => later(ticket, move || {
            crate::apps::run(apps, ticket, |target| shell_open(target, nudge))
        }),
        Action::Site(url) => later(ticket, move || {
            shell_open(&url, nudge)
                .map(|()| reply)
                .map_err(|why| format!("Açılamadı: {why}"))
        }),
        Action::Search(Site::Spotify, query) if spotify_on() => {
            later(ticket, move || match nyx_spotify::play_search(&query) {
                Ok(name) => Ok(format!("{} çalınıyor.", short(&name))),
                Err(nyx_spotify::Error::NotConnected) => {
                    shell_open(&search_target(Site::Spotify, &query), nudge)
                        .map(|()| reply)
                        .map_err(|why| format!("Açılamadı: {why}"))
                }
                Err(why) => Err(why.to_string()),
            })
        }
        Action::Search(site, query) => {
            let target = search_target(site, &query);
            later(ticket, move || {
                shell_open(&target, nudge)
                    .map(|()| reply)
                    .map_err(|why| format!("Açılamadı: {why}"))
            })
        }
        Action::Playlist(name) => later(ticket, move || {
            let played = if spotify_on() {
                nyx_spotify::play_playlist(&name)
            } else {
                Err(nyx_spotify::Error::NotConnected)
            };
            match played {
                Ok(list) => Ok(format!("{} çalınıyor.", short(&list))),
                // Without a connection the list is looked for in the app.
                Err(nyx_spotify::Error::NotConnected) => {
                    shell_open(&search_target(Site::Spotify, &name), nudge)
                        .map(|()| "Spotify bağlı değil; listeyi Spotify'da aradım.".to_owned())
                        .map_err(|why| format!("Açılamadı: {why}"))
                }
                Err(why) => Err(why.to_string()),
            }
        }),
        Action::Path(wish) => later(ticket, move || crate::paths::run(wish, ticket)),
        Action::Weather(ask) => later(ticket, move || crate::weather::tell(ask)),
        Action::Calc(ask) => crate::calc::run(ask, ticket),
        Action::Time => {
            let now = island::clock::now();
            Outcome::Done(format!("Saat {}.", island::clock::hhmm(now)))
        }
        Action::Stop => Outcome::Done(reply),
    }
}

/// Whether the Spotify Web API is used; tests never reach it.
pub(crate) fn spotify_on() -> bool {
    !cfg!(test) && nyx_spotify::connected()
}

/// A name from Spotify, cut to a length worth saying.
fn short(name: &str) -> String {
    name.chars().take(80).collect()
}

/// The island's media keys; main thread only.
fn local_media(media: Media) -> Result<(), String> {
    match media {
        Media::Play => island::media(Button::Toggle, Some(true)),
        Media::Pause => island::media(Button::Toggle, Some(false)),
        Media::Next => island::media(Button::Next, None),
        Media::Previous => island::media(Button::Previous, None),
    }
}

/// Media through Spotify when it is what plays, else through the island's media keys; a
/// Spotify failure also falls back to them and is told only when they fail too.
fn spotify_media(media: Media, reply: String) -> Result<String, String> {
    use nyx_spotify::Control;
    let control = match media {
        Media::Play => Control::Play,
        Media::Pause => Control::Pause,
        Media::Next => Control::Next,
        Media::Previous => Control::Previous,
    };
    let spotify = match nyx_spotify::control(control) {
        Ok(true) => return Ok(reply),
        Ok(false) | Err(nyx_spotify::Error::NotConnected) => None,
        // The skip may have landed; the media key would skip a second song.
        Err(why @ nyx_spotify::Error::Unsure(_)) => return Err(why.to_string()),
        Err(why) => Some(why.to_string()),
    };
    match on_main(move || local_media(media)) {
        Ok(Ok(())) => Ok(reply),
        Ok(Err(why)) | Err(why) => Err(spotify.unwrap_or(why)),
    }
}

/// Runs `f` on the main thread and waits for its result.
fn on_main<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    slint::invoke_from_event_loop(move || {
        let _ = tx.send(f());
    })
    .map_err(|e| e.to_string())?;
    // The closure, and the sender in it, is dropped unrun when the app quits.
    rx.recv().map_err(|e| e.to_string())
}

/// Runs `f` with the light and reads what the light said: its notice is empty after a success,
/// and says why otherwise, such as no light being connected.
fn light(f: impl FnOnce(&App) -> Result<(), String>) -> Result<(), String> {
    app::with(|app| {
        f(app)?;
        failed(app)
    })
    .unwrap_or_else(|| Err("Işık şu an Lantern'de.".into()))
}

/// Sets the light's brightness to what `to` makes of its power and level, if known, and tells
/// the island; `to` answers whether to turn the light on too, or `None` to leave it as it is.
fn light_level(to: impl FnOnce(Option<bool>, Option<u8>) -> Option<(bool, u8)>) -> Outcome {
    let mut percent = None;
    let result = light(|app| {
        let state = journal::light_now(app);
        let Some((on, level)) = to(state.power, state.brightness) else {
            return Ok(());
        };
        let level = level.min(100);
        percent = Some(level);
        let mut actions = Vec::with_capacity(2);
        if on {
            actions.push(LightAction::Power { on: true });
        }
        actions.push(LightAction::Brightness { percent: level });
        journal::apply(app, actions);
        Ok(())
    });
    match (result, percent) {
        (Ok(()), None) => Outcome::Done("Işık kapalı.".into()),
        (Ok(()), Some(percent)) => {
            island::brightness(percent);
            Outcome::Done(format!("Parlaklık %{percent}."))
        }
        (Err(why), _) => Outcome::Failed(why),
    }
}

/// A light step from `now`: the new level and whether to turn the light on for it. A light
/// that is off comes on at the step up and stays off at a step down (`None`).
fn stepped(power: Option<bool>, now: Option<u8>, delta: i32) -> Option<(bool, u8)> {
    let off = power == Some(false);
    if off && delta < 0 {
        return None;
    }
    // An unknown level counts as full, as the light page shows it.
    Some((
        off,
        (i32::from(now.unwrap_or(100)) + delta).clamp(1, 100) as u8,
    ))
}

/// An absolute light level: a light that is off comes on at it, as at a step up, unless it is 0.
fn absolute(power: Option<bool>, percent: u8) -> (bool, u8) {
    (power == Some(false) && percent > 0, percent)
}

fn failed(app: &App) -> Result<(), String> {
    let notice = app.draft.borrow().notice.clone();
    if notice.is_empty() {
        Ok(())
    } else {
        Err(notice)
    }
}

/// The answer of a Bluetooth off that did not run and asks to be said again.
pub const BLUETOOTH_WARNING: &str = "Mikrofon Bluetooth'ta olabilir; kapatırsam seni duyamam. \
     Yine de kapatmak için yarım dakika içinde yeniden söyle.";

/// When a Bluetooth off that would cut the microphone was last warned about.
static BLUETOOTH_ASKED: Mutex<Option<Instant>> = Mutex::new(None);
/// How long the warning waits for the same command again.
const CONFIRM_WAIT: Duration = Duration::from_secs(30);

/// Whether Bluetooth may go off at `now`: at once when the microphone is not on it, otherwise
/// only when the user `said` the command again within [`CONFIRM_WAIT`] of the warning, which
/// `asked` keeps.
fn may_cut_mic(
    mic_on_bluetooth: bool,
    said: bool,
    asked: &mut Option<Instant>,
    now: Instant,
) -> bool {
    if !mic_on_bluetooth {
        return true;
    }
    if said
        && asked
            .take()
            .is_some_and(|at| now.saturating_duration_since(at) <= CONFIRM_WAIT)
    {
        return true;
    }
    *asked = Some(now);
    false
}

/// Sets the volume to `to` of its current percent.
fn volume(ticket: u64, to: impl Fn(i32) -> i32 + Send + 'static) -> Outcome {
    let turn = Turn::new(to);
    later(ticket, move || {
        // Spotify playing on a phone or speaker is turned there; otherwise this computer.
        if spotify_on()
            && let Ok(Some(percent)) = nyx_spotify::volume(|now| turn.to(Dial::Spotify, now))
        {
            turn.done(ticket, Dial::Spotify);
            return Ok(format!("Spotify sesi %{percent}."));
        }
        let percent = journal::set_dial(Dial::Volume, &|now| turn.to(Dial::Volume, now))?;
        turn.done(ticket, Dial::Volume);
        Ok(format!("Ses %{percent}."))
    })
}

/// Sets the screen's brightness to `to` of its current percent and shows it in the island's HUD.
fn screen(ticket: u64, to: impl Fn(i32) -> i32 + Send + 'static) -> Outcome {
    let turn = Turn::new(to);
    later(ticket, move || {
        let (percent, reply) = crate::system::screen(|now| turn.to(Dial::Screen, now))?;
        turn.done(ticket, Dial::Screen);
        // Fails only while the app quits.
        let _ = slint::invoke_from_event_loop(move || island::brightness(percent));
        Ok(reply)
    })
}

/// Runs `job` on its own thread, which hands the result to the main thread.
pub(crate) fn later(
    ticket: u64,
    job: impl FnOnce() -> Result<String, String> + Send + 'static,
) -> Outcome {
    /// Gives its place back when the thread ends, or when it never starts.
    struct Place;
    impl Drop for Place {
        fn drop(&mut self) {
            RUNNING.fetch_sub(1, Ordering::AcqRel);
        }
    }
    #[cfg(all(test, feature = "fake-light"))]
    if journal::tests::BUSY.get() {
        return Outcome::Failed(BUSY.into());
    }
    if RUNNING.fetch_add(1, Ordering::AcqRel) >= MAX_RUNNING {
        drop(Place);
        return Outcome::Failed(BUSY.into());
    }
    let place = Place;
    #[cfg(all(test, feature = "fake-light"))]
    let Some(job) = journal::tests::kept(ticket, job) else {
        return Outcome::Running;
    };
    if gate::pass("command").is_err() {
        return Outcome::Running;
    }
    let spawned = std::thread::Builder::new()
        .name("nyx-command".into())
        .spawn(move || {
            let _place = place;
            let result = job();
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || {
                journal::ended(ticket, &result);
                crate::voice::finish(ticket, result);
            });
        });
    match spawned {
        Ok(_) => Outcome::Running,
        // The closure, and the place in it, is dropped with the error.
        Err(e) => Outcome::Failed(format!("Başlatılamadı: {e}")),
    }
}

/// Opens a sign-in page in the browser, from any thread. It follows a click in the settings, so
/// Nyx already has the input that lets the browser come to the front.
pub fn open_url(url: &str) -> Result<(), String> {
    shell_open(url, false)
}

/// Starts the program at `path`; Windows may ask the user first, and a no is an error.
pub fn open_file(path: &std::path::Path) -> Result<(), String> {
    shell_open(path.to_str().ok_or("yolu okunamadı")?, false)
}

/// Commands running on their own threads; a hung shell call cannot pile up more than this.
static RUNNING: AtomicUsize = AtomicUsize::new(0);
const MAX_RUNNING: usize = 4;
const BUSY: &str = "Meşgulüm, birazdan dene.";
/// How long an opened program gets to show its window before Nyx stops looking for it.
const FRONT_WAIT: Duration = Duration::from_secs(3);
const FRONT_POLL: Duration = Duration::from_millis(100);

/// Opens a fixed program, URI or URL the way Explorer would and brings what opens to the front;
/// nothing reaches a command line. `nudge` allows the synthetic input Windows may need for that;
/// it is off while something full-screen, such as a game, is in front.
fn shell_open(target: &str, nudge: bool) -> Result<(), String> {
    gate::pass("open")?;
    use windows::{
        Win32::{
            Foundation::{CloseHandle, WAIT_OBJECT_0},
            System::{
                Com::{
                    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
                    CoUninitialize,
                },
                Threading::{GetProcessId, WaitForInputIdle, WaitForSingleObject},
            },
            UI::{
                Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
                WindowsAndMessaging::{ASFW_ANY, SW_SHOWNORMAL},
            },
        },
        core::{HSTRING, PCWSTR, w},
    };
    struct Com(bool);
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: pairs the successful initialisation on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }
    // SAFETY: the shell wants COM on this thread; the guard releases it.
    let _com =
        Com(
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
                .is_ok(),
        );
    // A URL or URI goes to an app that may already run and raises its own window, so it gets
    // the right first; a program started here gets it for its own process only.
    let program = target.ends_with(".exe");
    if !program {
        allow(ASFW_ANY, nudge);
    }
    let file = HSTRING::from(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to live through the call.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| e.message())?;
    if info.hProcess.is_invalid() {
        return Ok(());
    }
    let process = info.hProcess;
    // SAFETY: the handle is ours until closed below; a process without a message loop or one
    // that already ended only makes the waits return early.
    let pid = unsafe { GetProcessId(process) };
    if program {
        allow(pid, nudge);
    }
    // SAFETY: as above.
    let _ = unsafe { WaitForInputIdle(process, FRONT_WAIT.as_millis() as u32) };
    let deadline = Instant::now() + FRONT_WAIT;
    while Instant::now() < deadline {
        if let Some(window) = window_of(pid) {
            raise(window, nudge);
            break;
        }
        // A launcher such as chrome.exe hands the work to a running copy and ends; that copy
        // raises its own window.
        // SAFETY: as above.
        if unsafe { WaitForSingleObject(process, FRONT_POLL.as_millis() as u32) } == WAIT_OBJECT_0 {
            break;
        }
    }
    // SAFETY: closed once, here.
    let _ = unsafe { CloseHandle(process) };
    Ok(())
}

/// Lets process `pid` (or any, with `ASFW_ANY`) raise its window. Windows allows that only
/// to the process with the last input; a voice command has none, so when the call is refused
/// and `nudge` allows, an empty mouse move is sent as Nyx's own input and the call repeated.
fn allow(pid: u32, nudge: bool) {
    use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    // SAFETY: plain calls; a refusal only leaves the window behind as before.
    unsafe {
        if AllowSetForegroundWindow(pid).is_err() && nudge {
            send_nudge();
            let _ = AllowSetForegroundWindow(pid);
        }
    }
}

/// Brings `window` to the front, nudging as [`allow`] does when Windows refuses.
fn raise(window: windows::Win32::Foundation::HWND, nudge: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    // SAFETY: a stale handle only makes these calls fail.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        if !SetForegroundWindow(window).as_bool() && nudge {
            send_nudge();
            let _ = SetForegroundWindow(window);
        }
    }
}

/// One zeroed relative mouse move: it moves nothing but counts as Nyx's input.
fn send_nudge() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
    let input = INPUT {
        r#type: INPUT_MOUSE,
        ..Default::default()
    };
    // SAFETY: one input from a local array.
    let _ = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

/// The first visible top-level window of process `pid`.
fn window_of(pid: u32) -> Option<windows::Win32::Foundation::HWND> {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM},
            UI::WindowsAndMessaging::{
                EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsWindowVisible,
            },
        },
        core::BOOL,
    };
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the `Search` below, alive for the whole enumeration.
        let search = unsafe { &mut *(data.0 as *mut Search) };
        let mut pid = 0;
        // SAFETY: a stale handle only makes these calls fail.
        let mine = unsafe {
            GetWindowThreadProcessId(window, Some(&mut pid));
            pid == search.pid
                && IsWindowVisible(window).as_bool()
                && GetWindow(window, GW_OWNER).is_err()
        };
        if mine {
            search.found = Some(window);
        }
        BOOL::from(!mine)
    }
    let mut search = Search { pid, found: None };
    // SAFETY: `search` outlives the call; ending the walk early reports an error that means
    // nothing here.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM((&raw mut search) as isize)) };
    search.found
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use nyx_intent::Intents;

    use super::*;

    fn heard(text: &str) -> Result<Action, &'static str> {
        let intents = Intents::builtin();
        action(&intents.match_text(text).unwrap_or_else(|| panic!("{text}")))
    }

    fn matched(intent: &str, slots: &[(&str, Slot)]) -> Match {
        Match {
            intent: intent.into(),
            slots: slots
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect::<BTreeMap<_, _>>(),
            score: 1.0,
            reply: None,
        }
    }

    #[test]
    fn every_intent_of_the_table_maps_to_an_action() {
        assert_eq!(heard("ışıkları aç"), Ok(Action::Power(true)));
        assert_eq!(heard("ışıkları kapat"), Ok(Action::Power(false)));
        assert_eq!(heard("ışığı mavi yap"), Ok(Action::Color([0, 0, 255])));
        assert_eq!(heard("müziği durdur"), Ok(Action::Media(Media::Pause)));
        assert_eq!(heard("sesi aç"), Ok(Action::Volume(10)));
        assert_eq!(heard("saat kaç"), Ok(Action::Time));
        assert_eq!(
            heard("sabah kahvesi çalma listemi çal"),
            Ok(Action::Playlist("sabah kahvesi".into()))
        );
        assert_eq!(
            action(&matched(
                "spotify.playlist",
                &[("query", Slot::Text(" ".into()))]
            )),
            Err("Ne arayayım?")
        );
        assert_eq!(
            heard("spotify aç"),
            Ok(Action::Open(Target {
                name: "spotify",
                open: "spotify:"
            }))
        );
        for (intent, want) in [
            ("mode.game", Action::Mode(Mode::Game)),
            ("mode.music", Action::Mode(Mode::Music)),
            ("mode.screen", Action::Mode(Mode::Screen)),
            ("mode.off", Action::Mode(Mode::Off)),
            ("media.play", Action::Media(Media::Play)),
            ("media.next", Action::Media(Media::Next)),
            ("media.prev", Action::Media(Media::Previous)),
            ("volume.down", Action::Volume(-10)),
            ("assistant.stop", Action::Stop),
            ("light.up", Action::LightStep(20)),
            ("light.down", Action::LightStep(-20)),
            ("screen.up", Action::Screen(20)),
            ("screen.down", Action::Screen(-20)),
            ("wifi.on", Action::Radio(Wireless::Wifi, true)),
            ("wifi.off", Action::Radio(Wireless::Wifi, false)),
            ("bluetooth.on", Action::Radio(Wireless::Bluetooth, true)),
            ("bluetooth.off", Action::Radio(Wireless::Bluetooth, false)),
            ("timer.cancel", Action::CancelTimers),
        ] {
            assert_eq!(action(&matched(intent, &[])), Ok(want), "{intent}");
        }
        assert_eq!(
            action(&matched("light.brightness", &[("level", Slot::Level(40))])),
            Ok(Action::Brightness(40))
        );
        assert_eq!(
            heard("ses seviyesini yüzde yüz yap"),
            Ok(Action::SetVolume(100))
        );
        assert_eq!(
            heard("ekran parlaklığını yüzde 40 yap"),
            Ok(Action::SetScreen(40))
        );
        assert_eq!(
            heard("interneti kapat"),
            Ok(Action::Radio(Wireless::Wifi, false))
        );
        assert_eq!(heard("ışıkları kıs"), Ok(Action::LightStep(-20)));
        assert_eq!(heard("ışıkları yüzde 35 kıs"), Ok(Action::LightStep(-35)));
        assert_eq!(heard("sesi yüzde 5 artır"), Ok(Action::Volume(5)));
        assert_eq!(
            action(&matched("screen.brightness", &[])),
            Err("Bunu anlayamadım.")
        );
        assert_eq!(
            action(&matched("volume.set", &[])),
            Err("Bunu anlayamadım.")
        );
        assert_eq!(
            action(&matched(
                "scene.apply",
                &[("query", Slot::Text("s1".into()))]
            )),
            Ok(Action::Scene("s1".into()))
        );
    }

    #[test]
    fn every_app_of_the_allowlist_has_a_target_and_nothing_else_opens() {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../intent/data/phrases.tr.json")).unwrap();
        let names: Vec<&str> = table
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["intent"] == "app.open")
            .unwrap()["slots"]["query"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .map(|v| v.split_once(':').map_or(v, |(_, canon)| canon))
            .collect();
        for name in &names {
            let m = matched("app.open", &[("query", Slot::Text((*name).into()))]);
            assert!(
                matches!(action(&m), Ok(Action::Open(t)) if t.name == *name),
                "{name}"
            );
        }
        assert_eq!(APPS.len(), {
            let mut unique = names.clone();
            unique.sort_unstable();
            unique.dedup();
            unique.len()
        });
        for name in [
            "cmd.exe /c del",
            "powershell",
            "",
            "C:\\Windows\\System32\\cmd.exe",
        ] {
            let m = matched("app.open", &[("query", Slot::Text(name.into()))]);
            assert_eq!(action(&m), Err("Bu uygulamayı tanımıyorum."), "{name}");
        }
        assert_eq!(action(&matched("app.open", &[])), Err("Bunu anlayamadım."));
        assert_eq!(action(&matched("nope", &[])), Err("Bunu anlayamadım."));
    }

    #[test]
    fn every_hinted_name_opens_or_is_searched_on() {
        for app in FOREIGN_APPS {
            let action = heard(&format!("{app} aç"));
            assert!(matches!(action, Ok(Action::Open(_))), "{app} {action:?}");
        }
        for site in SEARCH_SITES {
            let verb = if *site == "Spotify" { "çal" } else { "ara" };
            let action = heard(&format!("{site}'da kedi {verb}"));
            assert!(matches!(action, Ok(Action::Search(..))), "{site}");
        }
    }

    #[test]
    fn searches_are_cleaned_cut_and_encoded() {
        let search = |site, text: &str| {
            action(&matched(
                if site == Site::YouTube {
                    "youtube.search"
                } else {
                    "spotify.play"
                },
                &[("query", Slot::Text(text.into()))],
            ))
        };
        assert_eq!(
            search(Site::YouTube, "  lo-fi\u{7}  müzik "),
            Ok(Action::Search(Site::YouTube, "lo-fi müzik".into()))
        );
        assert_eq!(search(Site::Spotify, " \t "), Err("Ne arayayım?"));
        let long = "a".repeat(500);
        assert!(
            matches!(search(Site::Spotify, &long), Ok(Action::Search(_, q)) if q.chars().count() == MAX_QUERY)
        );
        assert_eq!(
            search_target(Site::YouTube, "ışık & \"ses\"/?#"),
            "https://www.youtube.com/results?search_query=%C4%B1%C5%9F%C4%B1k%20%26%20%22ses%22%2F%3F%23"
        );
        assert_eq!(
            search_target(Site::Spotify, "Sezen Aksu"),
            "spotify:search:Sezen%20Aksu"
        );
        assert_eq!(
            search_target(Site::Google, "a&b #c"),
            "https://www.google.com/search?q=a%26b%20%23c"
        );
        assert_eq!(encode("aZ09-._~"), "aZ09-._~");
    }

    #[test]
    fn run_answers_honestly_without_the_light_or_the_island() {
        assert!(
            matches!(run(Action::Time, String::new(), 0), Outcome::Done(t) if t.starts_with("Saat ") && t.ends_with('.') && t.chars().count() == 11)
        );
        assert_eq!(
            run(Action::Stop, "Tamam durdum.".into(), 0),
            Outcome::Done("Tamam durdum.".into())
        );
        let away = Outcome::Failed("Işık şu an Lantern'de.".into());
        assert_eq!(run(Action::Power(true), "x".into(), 0), away);
        assert_eq!(run(Action::Mode(Mode::Off), "x".into(), 0), away);
        assert_eq!(run(Action::Scene("s1".into()), "x".into(), 0), away);
        assert_eq!(run(Action::LightStep(-20), "x".into(), 0), away);
        assert_eq!(
            run(Action::CancelTimers, "x".into(), 0),
            Outcome::Done("Bekleyen zamanlayıcı yok.".into())
        );
        assert_eq!(
            run(Action::Media(Media::Play), "x".into(), 0),
            Outcome::Failed("Medya için dinamik adayı aç.".into())
        );
    }

    #[test]
    fn running_commands_are_bounded() {
        RUNNING.store(MAX_RUNNING, Ordering::Release);
        assert_eq!(
            later(0, || Ok(String::new())),
            Outcome::Failed("Meşgulüm, birazdan dene.".into())
        );
        assert_eq!(
            RUNNING.load(Ordering::Acquire),
            MAX_RUNNING,
            "the place is given back"
        );
        RUNNING.store(0, Ordering::Release);
    }

    #[test]
    fn a_step_up_turns_an_off_light_on_and_a_step_down_leaves_it_off() {
        assert_eq!(stepped(Some(false), Some(40), 20), Some((true, 60)));
        assert_eq!(stepped(Some(false), Some(40), -20), None);
        assert_eq!(stepped(Some(true), Some(10), -20), Some((false, 1)));
        assert_eq!(stepped(None, None, 20), Some((false, 100)));
        assert_eq!(stepped(Some(true), Some(90), 20), Some((false, 100)));
        assert_eq!(
            absolute(Some(false), 40),
            (true, 40),
            "an off light comes on"
        );
        assert_eq!(absolute(Some(false), 0), (false, 0), "a zero leaves it off");
        assert_eq!(absolute(Some(true), 40), (false, 40));
        assert_eq!(absolute(None, 40), (false, 40));
    }

    #[test]
    fn bluetooth_off_asks_again_only_when_the_microphone_is_on_it() {
        let now = Instant::now();
        let mut asked = None;
        assert!(may_cut_mic(false, true, &mut asked, now));
        assert_eq!(asked, None);
        assert!(!may_cut_mic(true, true, &mut asked, now), "first it warns");
        assert!(
            may_cut_mic(true, true, &mut asked, now + CONFIRM_WAIT),
            "said again in time"
        );
        assert_eq!(asked, None, "one confirmation, one off");
        assert!(!may_cut_mic(true, true, &mut asked, now));
        let late = now + CONFIRM_WAIT + Duration::from_secs(1);
        assert!(
            !may_cut_mic(true, true, &mut asked, late),
            "too late warns again"
        );
        assert!(may_cut_mic(
            true,
            true,
            &mut asked,
            late + Duration::from_secs(1)
        ));
        assert!(!may_cut_mic(true, true, &mut asked, late), "warned again");
        assert!(
            !may_cut_mic(true, false, &mut asked, late),
            "a timer never stands for the user's confirmation"
        );
        assert!(asked.is_some(), "it asks the user instead");
    }

    #[test]
    fn replies_read_as_sentences() {
        assert_eq!(sentence("ışıklar açıldı"), "Işıklar açıldı.");
        assert_eq!(sentence("ileri sarıldı."), "İleri sarıldı.");
        assert_eq!(sentence("  "), "");
    }
}
