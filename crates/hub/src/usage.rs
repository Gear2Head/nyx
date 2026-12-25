//! Nyx's side of [`nyx_usage`]: counts what ran into `usage.json` beside `hub.json`, and fills the
//! Kullanım page with its totals and the mascot's care game. Counts only; see the crate.

use std::{
    cell::RefCell,
    fs, io,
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
    /// The file that could not be read; nothing is counted until the user removes it.
    static BROKEN: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

const UNREADABLE: &str = "Kullanım verisi okunamadığı için sayılmıyor. “Sil” bozuk dosyayı \
kaldırıp sayımı yeniden başlatır.";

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
    if let Err(e) = open(prefs.with_file_name("usage.json")) {
        crate::voice::noted(format!("Kullanım sayaçları okunamadı: {e}"));
    }
    CLOCK.with(|clock| clock.start(TimerMode::Repeated, MINUTE, minute));
    island::mate_stays(stays());
}

fn open(path: PathBuf) -> io::Result<()> {
    let loaded = Stats::load(&path);
    BROKEN.set(loaded.is_err().then(|| path.clone()));
    let stats = loaded?;
    *store() = Some(Store {
        path,
        stats,
        dirty: false,
    });
    Ok(())
}

/// The page's "Sil": every count goes, and an unreadable file with it.
fn clear() -> Result<(), String> {
    if let Some(path) = BROKEN.with_borrow(Clone::clone) {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(format!("Kullanım dosyası silinemedi: {e}"));
            }
            _ => open(path).map_err(|e| format!("Kullanım sayaçları okunamadı: {e}"))?,
        }
    }
    change(|s| {
        s.clear();
        true
    });
    save().map_err(|e| format!("Kullanım verisi silinemedi: {e}"))
}

pub fn stop() {
    CLOCK.with(Timer::stop);
    island::mate_stays(false);
    saved();
    *store() = None;
}

fn minute() {
    if idle() < MINUTE {
        let day = today();
        change(|s| s.minute(day));
    }
    saved();
}

fn save() -> io::Result<()> {
    if let Some(store) = store().as_mut()
        && store.dirty
    {
        store.stats.save(&store.path)?;
        store.dirty = false;
    }
    Ok(())
}

/// [`save`] where nothing is claimed about it; a failed one is tried again in a minute.
fn saved() {
    if let Err(e) = save() {
        eprintln!("usage: {e}");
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
    // Read in place: the roaming mascot asks on every frame.
    let (look, xp) = store()
        .as_ref()
        .map_or((0, 0), |s| (s.stats.look, s.stats.xp()));
    Look::open(look, nyx_usage::level(xp).level)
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
    let broken = BROKEN.with_borrow(Option::is_some);
    page.set_note(
        if note.is_empty() && broken {
            UNREADABLE
        } else {
            note
        }
        .into(),
    );
}

/// Hooks the page's buttons up.
pub fn bind(window: &AppWindow) {
    let page = window.global::<Usage>();
    let weak = window.as_weak();
    let redraw = move |note: &str| {
        saved();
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
    page.on_clear(move || match clear() {
        Ok(()) => redraw("Kullanım verisi silindi."),
        Err(why) => redraw(&why),
    });
}

/// The store is the process's one, so tests that look at it take turns.
#[cfg(test)]
static TESTS: Mutex<()> = Mutex::new(());

/// Starts a test on an empty store kept at `path`.
#[cfg(test)]
pub fn fresh(path: &Path) -> MutexGuard<'static, ()> {
    let guard = TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let _ = fs::remove_file(path);
    open(path.to_owned()).unwrap();
    guard
}

#[cfg(test)]
pub fn cloud_calls() -> u64 {
    stats().totals().cloud
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sil_removes_an_unreadable_file_and_counts_anew_or_says_it_could_not() {
        let dir = std::env::temp_dir().join(format!("nyx-usage-clear-{}", std::process::id()));
        let path = dir.join("usage.json");
        fs::create_dir_all(&dir).unwrap();
        let _guard = fresh(&path);
        *store() = None;
        fs::write(&path, "{").unwrap();
        assert!(open(path.clone()).is_err());
        assert!(store().is_none() && BROKEN.with_borrow(Option::is_some));
        clear().unwrap();
        assert!(BROKEN.with_borrow(Option::is_none));
        assert_eq!(Stats::load(&path).unwrap(), Stats::default());
        talk();
        assert!(stats().totals().talks >= 1);
        // A folder in the file's place cannot be removed as a file.
        *store() = None;
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(open(path.clone()).is_err());
        assert!(clear().is_err());
        assert!(path.is_dir() && BROKEN.with_borrow(Option::is_some));
        BROKEN.set(None);
        fs::remove_dir_all(dir).unwrap();
    }
}
