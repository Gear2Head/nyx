//! Nyx's side of [`nyx_usage`]: counts what ran into `usage.json` beside `hub.json`, and fills the
//! Kullanım page with its totals and the mascot's care game. Counts only; see the crate.

use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use nyx_bridge::cost;
use nyx_light::ui::{AppWindow, LimitCard, LimitRow, Usage, UsageBar, UsageCard, UsageShare};
use nyx_mate::Look;
use nyx_usage::{Deed, Feature, Period, Stats, TYPED, Totals, date};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use windows::Win32::{
    System::SystemInformation::GetTickCount,
    UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
};

use crate::{
    command::Action,
    island,
    spent::{self, Spent},
};

/// How often a minute of use is counted and the counts are written.
const MINUTE: Duration = Duration::from_secs(60);
/// The most features the page lists, and how many days apart the chart's axis names one.
const FEATURES: usize = 8;
const MARKS: usize = 5;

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

/// Counts one dictation that was pasted: `words` spoken in `ms` milliseconds, never which.
pub fn dictation(words: u32, ms: u32) {
    if store().is_some() {
        let day = today();
        change(|s| s.dictation(day, words, ms));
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
    let mut done = Err(UNREADABLE);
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

/// "12.345"
fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut told = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            told.push('.');
        }
        told.push(digit);
    }
    told
}

fn period(index: i32) -> Period {
    match index {
        0 => Period::Week,
        1 => Period::Month,
        _ => Period::All,
    }
}

/// The four cards on top, and two more once something was dictated. Without counts that could be read they tell nothing, not zero.
fn cards(totals: &Totals, known: bool) -> Vec<UsageCard> {
    let models = format!(
        "{} yerel, {} bulut",
        count(totals.local),
        count(totals.cloud)
    );
    let dictated = format!(
        "{} dikte, dakikada {} sözcük",
        count(totals.dictations),
        count(totals.pace())
    );
    let typed = format!("dakikada {TYPED} sözcük yazmaya göre");
    let mut all = vec![
        ("Komut", count(totals.commands), ""),
        ("Sohbet", count(totals.talks), ""),
        (
            "Aktif süre",
            hours(totals.minutes),
            "Nyx açıkken bilgisayar başında",
        ),
        (
            "Model çağrısı",
            count(totals.local.saturating_add(totals.cloud)),
            models.as_str(),
        ),
    ];
    if totals.dictations > 0 {
        all.push(("Dikte edilen sözcük", count(totals.words), &dictated));
        all.push(("Kazanılan süre", hours(totals.saved()), &typed));
    }
    all.into_iter()
        .map(|(name, value, sub)| UsageCard {
            name: name.into(),
            value: if known { value.into() } else { "—".into() },
            sub: if known { sub.into() } else { "".into() },
        })
        .collect()
}

/// The last seven days in a few sentences; empty when nothing was counted in them.
fn week(stats: &Stats, today: i32) -> String {
    const DAYS: [&str; 7] = [
        "pazartesi",
        "salı",
        "çarşamba",
        "perşembe",
        "cuma",
        "cumartesi",
        "pazar",
    ];
    let (now, before, busiest) = stats.weeks(today);
    if busiest.is_none() && now.dictations == 0 {
        return String::new();
    }
    let change = match now.commands.cmp(&before.commands) {
        _ if before.commands == 0 => String::new(),
        std::cmp::Ordering::Equal => " (önceki haftayla aynı)".into(),
        std::cmp::Ordering::Greater => format!(
            " (önceki haftadan {} fazla)",
            count(now.commands - before.commands)
        ),
        std::cmp::Ordering::Less => format!(
            " (önceki haftadan {} az)",
            count(before.commands - now.commands)
        ),
    };
    let mut told = format!(
        "{} komut{change}, {} sohbet.",
        count(now.commands),
        count(now.talks)
    );
    if now.words > 0 {
        told += &format!(" {} sözcük dikte ettin", count(now.words));
        if now.saved() > 0 {
            told += &format!(", yaklaşık {} kazandın", hours(now.saved()));
        }
        told.push('.');
    }
    if let Some(day) = busiest {
        told += &format!(" En yoğun gün {}.", DAYS[date::weekday(day)]);
    }
    told
}

/// How long each of the most used programs was in front, of `top`'s seconds.
fn programs(top: &[(String, u64)]) -> Vec<UsageShare> {
    let all: u64 = top.iter().map(|(_, seconds)| seconds).sum();
    top.iter()
        .take(FEATURES)
        .map(|(name, seconds)| UsageShare {
            name: name.as_str().into(),
            percent: (*seconds as f64 / all.max(1) as f64 * 100.0).round() as i32,
            told: hours(seconds / 60).into(),
        })
        .collect()
}

/// A bar for each of the last days up to `today`: a week's, or like every longer period a month's.
fn bars(stats: &Stats, today: i32, period: Period) -> Vec<UsageBar> {
    let (days, step) = match period {
        Period::Week => (7, 1),
        Period::Month | Period::All => (30, MARKS),
    };
    let trend = stats.trend(today, days);
    let most = trend.iter().map(|d| d.uses()).max().unwrap_or(0).max(1);
    trend
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let (_, month, of_month) = date::date(today - (days - 1 - i) as i32);
            UsageBar {
                share: d.uses() as f32 / most as f32,
                mark: if i % step == 0 || i == days - 1 {
                    of_month.to_string().into()
                } else {
                    "".into()
                },
                told: format!(
                    "{of_month} {}: {} kullanım",
                    island::clock::month_name(month),
                    count(d.uses().into())
                )
                .into(),
            }
        })
        .collect()
}

/// What the commands were about, each as its part of all of them.
fn shares(totals: &Totals) -> Vec<UsageShare> {
    let all: u64 = totals.features.iter().map(|&(_, n)| n).sum();
    totals
        .features
        .iter()
        .take(FEATURES)
        .map(|&(f, n)| UsageShare {
            name: f.label().into(),
            percent: (n as f64 / all.max(1) as f64 * 100.0).round() as i32,
            told: format!("{} kez", count(n)).into(),
        })
        .collect()
}

/// Fills in what is left of the models' quotas, told with its age.
fn show_limits(window: &AppWindow) {
    let (_, _, cards) = crate::agents::snapshot();
    let cards = cards
        .into_iter()
        .map(|card| {
            let rows = card.rows.into_iter().map(|row| LimitRow {
                name: row.name.into(),
                left: row.left.into(),
                detail: row.detail.into(),
                share: row.share,
            });
            LimitCard {
                name: card.name.into(),
                state: card.state.into(),
                rows: model_of(rows.collect()),
            }
        })
        .collect();
    let page = window.global::<Usage>();
    page.set_limits(model_of(cards));
    page.set_connect(crate::agents::link() == nyx_bridge::setup::Link::Off);
}

/// Fills in what Claude Code spent.
fn show_spent(window: &AppWindow) {
    let (rows, note, speed) = spent_rows(&spent::known());
    let page = window.global::<Usage>();
    page.set_spent(model_of(rows));
    page.set_spent_note(note.into());
    page.set_spent_speed(speed.into());
}

/// The rows of what was spent, the note under them, and the speed.
fn spent_rows(known: &Spent) -> (Vec<LimitRow>, String, String) {
    let (totals, short) = match known {
        Spent::Unread => return (Vec::new(), "Kayıtlar okunuyor…".into(), String::new()),
        Spent::Missing => {
            let note = "Bu bilgisayarda Claude Code kaydı bulunamadı.";
            return (Vec::new(), note.into(), String::new());
        }
        Spent::Known(totals, short) => (totals, *short),
    };
    let row = |name: &str, sum: &cost::Sum, share: f32| LimitRow {
        name: name.into(),
        left: cost::price_words(sum).into(),
        detail: format!("{} token", cost::tokens(sum.tokens)).into(),
        share,
    };
    let mut rows = vec![
        row("Bugün", &totals.today, -1.0),
        row("Son 7 gün", &totals.week, -1.0),
    ];
    rows.extend(totals.models.iter().take(FEATURES).map(|(name, sum)| {
        let share = sum.tokens as f64 / totals.week.tokens.max(1) as f64;
        row(name, sum, share as f32)
    }));
    let mut note = format!(
        "Claude Code'un bu bilgisayardaki kayıtlarından sayılır; önbellek de içindedir (B bin, M \
         milyon). Tutar, {} tarihli API fiyatlarının karşılığıdır, abonelikte ödediğin değildir.",
        cost::PRICED_ON
    );
    if short {
        note += " Kayıtlar çok büyük olduğu için bir kısmı sayılmadı.";
    }
    let speed = totals.speed;
    let speed = speed.map_or_else(String::new, |s| {
        format!("Son yanıtlar: saniyede {s:.0} token")
    });
    (rows, note, speed)
}

/// The quota changed; the page shows it if the window is open.
pub fn limits_changed() {
    if let Some(window) = crate::shell::window() {
        show_limits(&window);
        show_spent(&window);
    }
}

/// Fills the Kullanım page; `note` is what the last button had to say.
pub fn show(window: &AppWindow, note: &str) {
    change(|s| {
        s.care.pass(now());
        true
    });
    let (page, stats, day) = (window.global::<Usage>(), stats(), today());
    spent::look();
    show_limits(window);
    show_spent(window);
    let level = nyx_usage::level(stats.xp());
    let (streak, longest) = stats.streaks(day);
    let broken = BROKEN.with_borrow(Option::is_some);
    let chosen = period(page.get_period());
    let totals = stats.totals_of(chosen, day);
    page.set_broken(broken);
    page.set_cards(model_of(cards(&totals, !broken)));
    let days = bars(&stats, day, chosen);
    page.set_used(days.iter().any(|bar| bar.share > 0.0));
    page.set_span(format!("Son {} gün", days.len()).into());
    page.set_bars(model_of(days));
    page.set_shares(model_of(shares(&totals)));
    page.set_week(
        if broken {
            String::new()
        } else {
            week(&stats, day)
        }
        .into(),
    );
    let days = chosen.days().map_or(i64::from(u16::MAX), i64::from);
    page.set_programs(model_of(programs(&crate::screentime::top(days))));
    let last = stats.trend(day, 1).pop().unwrap_or_default();
    // Without counts that could be read these tell nothing, not zero.
    let told = |text: String| SharedString::from(if broken { String::new() } else { text });
    page.set_today(told(format!(
        "Bugün: {} komut, {} sohbet",
        last.commands, last.talks
    )));
    page.set_streak(told(format!("Seri: {streak} gün, en uzunu {longest} gün")));
    page.set_heat(model_of(if broken {
        Vec::new()
    } else {
        stats.heatmap(day)
    }));
    page.set_level(told(format!("Seviye {}", level.level)));
    page.set_level_text(told(format!(
        "{} / {} deneyim, toplam {}",
        count(level.into),
        count(level.needs),
        count(stats.xp())
    )));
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
    page.on_look_limits(|| {
        spent::look();
        limits_changed();
    });
    page.on_ask_limits(crate::agents::ask_quota);
    page.on_open_agents(crate::agents::show);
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
    let weak = window.as_weak();
    page.on_set_period(move |index| {
        if let Some(window) = weak.upgrade() {
            window.global::<Usage>().set_period(index.clamp(0, 2));
        }
        again("");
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
        island::mate_stays(stays());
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
    use slint::{
        Model, PlatformError,
        platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        },
    };
    use std::rc::Rc;

    #[test]
    fn counts_are_grouped_by_thousands() {
        assert_eq!(
            [0, 999, 1000, 12_345, 1_234_567].map(count),
            ["0", "999", "1.000", "12.345", "1.234.567"]
        );
    }

    #[test]
    fn the_chart_and_the_shares_tell_what_was_counted() {
        let today = date::day(2026, 3, 2);
        let mut stats = Stats::default();
        assert!(shares(&stats.totals()).is_empty());
        assert!(
            bars(&stats, today, Period::All)
                .iter()
                .all(|b| b.share == 0.0)
        );
        stats.command(today, &[Feature::Light, Feature::Media, Feature::Light]);
        stats.talk(today);
        stats.talk(today - 2);
        let week = bars(&stats, today, Period::Week);
        assert_eq!(week.len(), 7);
        assert_eq!(
            (week[6].share, week[4].share, week[5].share),
            (1.0, 0.5, 0.0)
        );
        assert_eq!(week[4].told, "28 Şubat: 1 kullanım");
        assert_eq!((week[4].mark.as_str(), week[6].mark.as_str()), ("28", "2"));
        let month = bars(&stats, today, Period::Month);
        let named: Vec<usize> = (0..month.len())
            .filter(|&i| !month[i].mark.is_empty())
            .collect();
        assert_eq!(named, [0, 5, 10, 15, 20, 25, 29]);
        let of = shares(&stats.totals());
        assert_eq!((of[0].name.as_str(), of[0].percent), ("Işık", 67));
        assert_eq!((of[1].percent, of[1].told.as_str()), (33, "1 kez"));
        let known = cards(&stats.totals(), true);
        assert_eq!(
            (known[0].value.as_str(), known[1].value.as_str()),
            ("1", "2")
        );
        assert!(cards(&stats.totals(), false).iter().all(|c| c.value == "—"));
        assert_eq!(known.len(), 4);
        stats.dictation(today, 450, 180_000);
        let known = cards(&stats.totals(), true);
        assert_eq!(known.len(), 6);
        assert_eq!(known[4].sub, "1 dikte, dakikada 150 sözcük");
        assert_eq!(known[5].value, "7 dk");
        let told = super::week(&stats, today);
        assert_eq!(
            told,
            "1 komut, 2 sohbet. 450 sözcük dikte ettin, yaklaşık 7 dk kazandın. En yoğun gün pazartesi."
        );
        assert_eq!(super::week(&stats, today + 30), "");
        let top = programs(&[("Chrome".into(), 5400), ("Kod".into(), 1800)]);
        assert_eq!((top[0].percent, top[0].told.as_str()), (75, "1 sa 30 dk"));
    }

    #[test]
    fn what_was_spent_is_told_by_model_and_never_guessed() {
        let sum = |tokens, cost, unpriced| cost::Sum {
            tokens,
            cost,
            unpriced,
        };
        let totals = cost::Totals {
            today: sum(1000, 0.5, 0),
            week: sum(4000, 2.0, 1000),
            models: vec![
                ("opus-5-6".into(), sum(3000, 2.0, 0)),
                ("yeni".into(), sum(1000, 0.0, 1000)),
            ],
            speed: Some(41.6),
        };
        let (rows, note, speed) = spent_rows(&Spent::Known(totals, false));
        let left: Vec<&str> = rows.iter().map(|r| r.left.as_str()).collect();
        assert_eq!(left[0], "0,50 $");
        assert_eq!(left[3], "fiyatı bilinmiyor");
        assert_eq!((rows[0].share, rows[2].share), (-1.0, 0.75));
        assert!(note.contains(cost::PRICED_ON), "{note}");
        assert_eq!(speed, "Son yanıtlar: saniyede 42 token");
        assert!(spent_rows(&Spent::Unread).0.is_empty());
    }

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
        assert_eq!(act(Deed::Pet), Err(UNREADABLE), "nothing was kept");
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

    #[test]
    fn the_page_of_an_unreadable_file_shows_no_zeros() {
        struct Offscreen;
        impl Platform for Offscreen {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
                Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
            }
        }
        let dir = std::env::temp_dir().join(format!("nyx-usage-broken-{}", std::process::id()));
        let path = dir.join("usage.json");
        fs::create_dir_all(&dir).unwrap();
        let _guard = fresh(&path);
        *store() = None;
        fs::write(&path, "{").unwrap();
        assert!(open(path).is_err());
        slint::platform::set_platform(Box::new(Offscreen)).unwrap();
        let window = AppWindow::new().unwrap();
        show(&window, "");
        let page = window.global::<Usage>();
        assert!(page.get_broken());
        assert_eq!(page.get_note(), UNREADABLE);
        let told = [page.get_today(), page.get_streak(), page.get_level()];
        assert!(told.iter().all(|t| t.is_empty()), "{told:?}");
        assert_eq!(page.get_heat().row_count(), 0);
        BROKEN.set(None);
        fs::remove_dir_all(dir).unwrap();
    }
}
