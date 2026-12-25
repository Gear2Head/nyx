//! Nyx's side of [`nyx_usage`]: counts what ran into `usage.json` beside `hub.json`, and fills the
//! Kullanım page with its totals and the mascot's care game. Counts only; see the crate.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use nyx_light::ui::{AppWindow, Usage};
use nyx_mate::Look;
use nyx_usage::{Deed, Feature, Stats, date};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use windows::Win32::{
    System::SystemInformation::GetTickCount,
    UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
};

use crate::{command::Action, island};

/// How often a minute of use is counted and the counts are written.
const MINUTE: Duration = Duration::from_secs(60);
/// The days of the trend bars.
const TREND: usize = 30;

struct Store {
    path: PathBuf,
    stats: Stats,
    dirty: bool,
}

/// The cloud and talk threads count too, hence a lock.
static STORE: Mutex<Option<Store>> = Mutex::new(None);

thread_local! {
    static CLOCK: Timer = Timer::default();
}

fn store() -> MutexGuard<'static, Option<Store>> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

fn change(f: impl FnOnce(&mut Stats) -> bool) {
    if let Some(store) = store().as_mut() {
        store.dirty |= f(&mut store.stats);
    }
}

/// A copy of the counts, or nothing before [`start`].
fn stats() -> Stats {
    store()
        .as_ref()
        .map_or_else(Stats::default, |s| s.stats.clone())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn today() -> i32 {
    let now = island::clock::now();
    date::day(now.year, now.month, now.day)
}

/// Seconds since the last key press or mouse move, by Windows.
pub fn idle() -> Duration {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a live local of the size given.
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return Duration::ZERO;
    }
    // SAFETY: no arguments.
    let tick = unsafe { GetTickCount() };
    Duration::from_millis(u64::from(tick.wrapping_sub(info.dwTime)))
}

/// Reads the counts kept beside `prefs`. A file that cannot be read is left as it is and nothing
/// is counted, so it is not written over.
pub fn start(prefs: &Path) {
    let path = prefs.with_file_name("usage.json");
    match Stats::load(&path) {
        Ok(stats) => {
            *store() = Some(Store {
                path,
                stats,
                dirty: false,
            });
        }
        Err(e) => crate::voice::noted(format!("Kullanım sayaçları okunamadı: {e}")),
    }
    CLOCK.with(|clock| clock.start(TimerMode::Repeated, MINUTE, minute));
    island::mate_stays(stays());
}

pub fn stop() {
    CLOCK.with(Timer::stop);
    island::mate_stays(false);
    save();
    *store() = None;
}

fn minute() {
    if idle() < MINUTE {
        let day = today();
        change(|s| s.minute(day));
    }
    save();
}

fn save() {
    if let Some(store) = store().as_mut()
        && store.dirty
    {
        match store.stats.save(&store.path) {
            Ok(()) => store.dirty = false,
            // Tried again in a minute.
            Err(e) => eprintln!("usage: {e}"),
        }
    }
}

fn feature(action: &Action) -> Feature {
    match action {
        Action::Power(_)
        | Action::Color(_)
        | Action::Brightness(_)
        | Action::LightStep(_)
        | Action::Scene(_)
        | Action::Mode(_) => Feature::Light,
        Action::Screen(_) | Action::SetScreen(_) => Feature::Screen,
        Action::Radio(..) => Feature::Radio,
        Action::Later(..) | Action::CancelTimers => Feature::Timer,
        Action::Media(_) => Feature::Media,
        Action::Volume(_) | Action::SetVolume(_) => Feature::Volume,
        Action::Open(_) | Action::App(_) => Feature::Apps,
        Action::Site(_) | Action::Search(..) => Feature::Web,
        Action::Playlist(_) => Feature::Music,
        Action::Path(_) => Feature::Files,
        Action::Weather(_) => Feature::Weather,
        Action::Calc(_) => Feature::Calc,
        Action::Time => Feature::Clock,
        Action::Stop => Feature::Other,
    }
}

/// Counts one command that ran; only what kind its actions are is kept.
pub fn command(actions: &[Action]) {
    if store().is_none() {
        return;
    }
    let features: Vec<Feature> = actions.iter().map(feature).collect();
    let day = today();
    change(|s| s.command(day, &features));
}

/// Counts one turn of a talk with Nyx.
pub fn talk() {
    if store().is_some() {
        let day = today();
        change(|s| s.talk(day));
    }
}

/// Counts one call of a model, on this computer or in the cloud.
pub fn model(cloud: bool) {
    if store().is_some() {
        let day = today();
        change(|s| s.model(day, cloud));
    }
}

/// Whether the desktop mascot is to stay.
pub fn stays() -> bool {
    store().as_ref().is_some_and(|s| s.stats.stays)
}

/// The mascot's look, as far as the level opens it.
pub fn look() -> Look {
    let stats = stats();
    Look::open(stats.look, nyx_usage::level(stats.xp()).level)
}

/// A click on the mascot.
pub fn petted() {
    let _ = act(Deed::Pet);
}

fn act(deed: Deed) -> Result<(), &'static str> {
    let mut done = Ok(());
    change(|s| {
        let uses = s.uses();
        done = s.care.act(deed, uses, now());
        true
    });
    done
}

fn hours(minutes: u64) -> String {
    if minutes < 60 {
        format!("{minutes} dk")
    } else {
        format!("{} sa {} dk", minutes / 60, minutes % 60)
    }
}

fn model_of<T: Clone + 'static>(all: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(all))
}

/// Fills the Kullanım page; `note` is what the last button had to say.
pub fn show(window: &AppWindow, note: &str) {
    change(|s| {
        s.care.pass(now());
        true
    });
    let (page, stats, day) = (window.global::<Usage>(), stats(), today());
    let totals = stats.totals();
    let level = nyx_usage::level(stats.xp());
    let (streak, longest) = stats.streaks(day);
    let tiles: [(&str, String); 8] = [
        ("Komut", totals.commands.to_string()),
        ("Sohbet", totals.talks.to_string()),
        ("Seri", format!("{streak} gün")),
        ("En uzun seri", format!("{longest} gün")),
        ("Yerel model", totals.local.to_string()),
        ("Bulut", totals.cloud.to_string()),
        ("Aktif süre", hours(totals.minutes)),
        ("Deneyim", stats.xp().to_string()),
    ];
    page.set_tiles(model_of(
        tiles
            .into_iter()
            .map(|(name, value)| (SharedString::from(name), SharedString::from(value)))
            .collect(),
    ));
    let trend = stats.trend(day, TREND);
    let most = trend.iter().map(|d| d.uses()).max().unwrap_or(0).max(1);
    page.set_trend(model_of(
        trend
            .iter()
            .map(|d| d.uses() as f32 / most as f32)
            .collect(),
    ));
    let last = trend.last().cloned().unwrap_or_default();
    page.set_today(format!("Bugün: {} komut, {} sohbet", last.commands, last.talks).into());
    page.set_heat(model_of(stats.heatmap(day)));
    let top = totals.features.first().map_or(1, |&(_, n)| n).max(1);
    page.set_features(model_of(
        totals
            .features
            .iter()
            .take(6)
            .map(|&(f, n)| {
                // Slint orders the fields of the struct by name: count, name, share.
                (
                    SharedString::from(n.to_string()),
                    SharedString::from(f.label()),
                    n as f32 / top as f32,
                )
            })
            .collect(),
    ));
    page.set_level(format!("Seviye {}", level.level).into());
    page.set_level_text(format!("{} / {} deneyim", level.into, level.needs).into());
    page.set_level_share(level.into as f32 / level.needs as f32);
    page.set_full(i32::from(stats.care.full));
    page.set_joy(i32::from(stats.care.joy));
    page.set_treats(stats.care.treats(stats.uses()) as i32);
    let looks: Vec<SharedString> = Look::ALL
        .iter()
        .map(|l| {
            if l.level() <= level.level {
                l.name().into()
            } else {
                format!("{} (seviye {})", l.name(), l.level()).into()
            }
        })
        .collect();
    page.set_looks(model_of(looks));
    let chosen = Look::open(stats.look, level.level);
    page.set_look(Look::ALL.iter().position(|&l| l == chosen).unwrap_or(0) as i32);
    page.set_counting(stats.on);
    page.set_stays(stats.stays);
    page.set_girl(island::girl());
    page.set_note(note.into());
}

/// Hooks the page's buttons up.
pub fn bind(window: &AppWindow) {
    let page = window.global::<Usage>();
    let weak = window.as_weak();
    let redraw = move |note: &str| {
        save();
        if let Some(window) = weak.upgrade() {
            show(&window, note);
        }
    };
    let again = redraw.clone();
    page.on_care(move |deed| {
        let deed = if deed == 0 { Deed::Feed } else { Deed::Play };
        match act(deed) {
            Ok(()) => {
                island::mate_cheer();
                again("");
            }
            Err(why) => again(why),
        }
    });
    let again = redraw.clone();
    page.on_set_counting(move |on| {
        change(|s| {
            s.on = on;
            true
        });
        again("");
    });
    let again = redraw.clone();
    page.on_set_stays(move |on| {
        change(|s| {
            s.stays = on;
            true
        });
        island::mate_stays(on);
        again("");
    });
    let again = redraw.clone();
    page.on_set_look(move |index| {
        let level = nyx_usage::level(stats().xp()).level;
        let wanted = Look::ALL.get(index as usize).copied();
        let open = wanted.is_some_and(|l| l.level() <= level);
        if open {
            change(|s| {
                s.look = index as usize;
                true
            });
            island::mate_redress();
        }
        again(if open {
            ""
        } else {
            "Bu görünüm daha açılmadı."
        });
    });
    page.on_clear(move || {
        change(|s| {
            s.clear();
            true
        });
        redraw("Kullanım verisi silindi.");
    });
}
