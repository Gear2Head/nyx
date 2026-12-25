//! A warning shortly before rain, off until asked for. While on, the city in the settings is
//! looked up and its forecast fetched from Open-Meteo about every quarter of an hour; nothing is
//! sent in the quiet hours or while the warnings are off.

use std::{
    cell::RefCell,
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use nyx_handy::rain::{Ahead, Warned};
use nyx_light::ui::NyxState;
use slint::{Timer, TimerMode};

use crate::{island, island::clock, speech, system, voice, watch, weather};

/// How often the timer looks.
const EVERY: Duration = Duration::from_secs(60);
/// How often Open-Meteo is asked.
const ASK_EVERY: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
struct State {
    file: PathBuf,
    on: bool,
    warned: Warned,
    asked: Option<Instant>,
    /// The last answer and when it came, for a warning that had to wait.
    ahead: Option<(Instant, Ahead)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static TICK: Timer = Timer::default();
}

/// `prefs` is `hub.json`; the switch is kept beside it.
pub fn start(prefs: PathBuf) {
    let file = prefs.with_file_name("rain.json");
    let on = fs::read_to_string(&file).is_ok_and(|text| text.trim() == "true");
    STATE.with_borrow_mut(|s| {
        s.file = file;
        s.on = on;
    });
    TICK.with(|t| t.start(TimerMode::Repeated, EVERY, tick));
}

pub fn stop() {
    TICK.with(Timer::stop);
}

pub fn switch(on: bool) -> Result<String, String> {
    if on && weather::city().is_empty() {
        return Err("Önce Ayarlar'dan şehrini yaz.".into());
    }
    STATE.with_borrow_mut(|s| {
        fs::write(&s.file, on.to_string())
            .map_err(|e| format!("Yağmur uyarısı ayarı kaydedilemedi ({e})."))?;
        s.on = on;
        s.asked = None;
        s.ahead = None;
        Ok::<_, String>(())
    })?;
    Ok(if on {
        "Yağmur uyarısı açık. Open-Meteo'ya yalnız şehrinin adı ve yaklaşık konumu gider; sessiz \
         saatlerde hiçbir şey gönderilmez."
    } else {
        "Yağmur uyarısını kapattım."
    }
    .to_owned())
}

fn tick() {
    let alerts = watch::alerts();
    if !STATE.with_borrow(|s| s.on) || !alerts.on || alerts.hushed(clock::now().hour) {
        return;
    }
    if weather::city().is_empty() {
        return;
    }
    let due = STATE.with_borrow_mut(|s| {
        let due = s.asked.is_none_or(|at| at.elapsed() >= ASK_EVERY);
        if due {
            s.asked = Some(Instant::now());
        }
        due
    });
    if due {
        // Without the thread it is asked again in a quarter of an hour.
        let _ = std::thread::Builder::new()
            .name("nyx-rain".into())
            .spawn(|| {
                // A failure is silent: nobody asked, and the next look tries again.
                if let Ok((falling, hours)) = weather::ahead() {
                    let ahead = Ahead { falling, hours };
                    let _ = slint::invoke_from_event_loop(move || {
                        STATE.with_borrow_mut(|s| s.ahead = Some((Instant::now(), ahead)));
                        warn();
                    });
                }
            });
    }
    warn();
}

/// Gives the warning that is owed, once Nyx may speak up.
fn warn() {
    let alerts = watch::alerts();
    let free = system::locked() != Some(true)
        && (island::enabled() || speech::enabled())
        && !voice::occupied()
        && !voice::game_playing()
        && !island::covered_now();
    if !alerts.on || alerts.hushed(clock::now().hour) {
        return;
    }
    let line = STATE.with_borrow_mut(|s| {
        let (came, ahead) = s.ahead.as_ref().filter(|_| s.on)?;
        // The minutes count from when the answer came.
        let gone = (came.elapsed().as_secs() / 60) as u32;
        if came.elapsed() > ASK_EVERY {
            return None;
        }
        let ahead = Ahead {
            falling: ahead.falling,
            hours: ahead
                .hours
                .iter()
                .map(|&(m, c)| (m.saturating_sub(gone), c))
                .collect(),
        };
        let line = s.warned.owed(&ahead).filter(|_| free)?;
        s.warned.told();
        Some(line)
    });
    if let Some(line) = line {
        voice::show(NyxState::Happy, &line, true);
    }
}
