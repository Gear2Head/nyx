//! Screen time: every few seconds the program in front is noted by its file name, never its
//! window's title. Off until asked for; kept in `screentime.json` on this computer only.

use std::{
    cell::RefCell,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use nyx_handy::{Period, usage};
use slint::{Timer, TimerMode};

use crate::{island::clock, system};

const EVERY: Duration = Duration::from_secs(10);
/// Seconds without input after which nobody is taken to be looking, unless the program in front
/// fills the screen, as a film does.
const IDLE: u32 = 5 * 60;
/// Looks between two writes of the file.
const SAVE_EVERY: u32 = 6;

struct State {
    file: PathBuf,
    usage: usage::Usage,
    looked: Instant,
    input: Option<u32>,
    /// Seconds since the last input.
    idle: u32,
    looks: u32,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static TICK: Timer = Timer::default();
}

fn today() -> i64 {
    let now = clock::now();
    usage::day_number(now.year, now.month, now.day)
}

/// The file's counts. A broken one is set aside; one that can be neither read nor set aside is an
/// error, so it is never written over.
fn load(file: &Path) -> io::Result<usage::Usage> {
    match fs::read_to_string(file) {
        Ok(text) => {
            if let Ok(usage) = serde_json::from_str(&text) {
                return Ok(usage);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(usage::Usage::default()),
        // Not UTF-8.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {}
        Err(e) => return Err(e),
    }
    fs::rename(file, file.with_extension("json.bad"))?;
    Ok(usage::Usage::default())
}

fn save(file: &Path, usage: &usage::Usage) -> io::Result<()> {
    let new = file.with_extension("json.new");
    fs::write(&new, serde_json::to_vec(usage)?)?;
    fs::rename(new, file)
}

pub fn start(file: PathBuf) {
    let usage = match load(&file) {
        Ok(usage) => usage,
        // Without a state every screen time command says it cannot be used.
        Err(e) => {
            crate::voice::noted(format!("Ekran süresi dosyası okunamadı: {e}"));
            return;
        }
    };
    STATE.set(Some(State {
        file,
        usage,
        looked: Instant::now(),
        input: system::last_input(),
        idle: 0,
        looks: 0,
    }));
    TICK.with(|t| t.start(TimerMode::Repeated, EVERY, tick));
}

pub fn stop() {
    TICK.with(Timer::stop);
    if let Some(state) = STATE.take()
        && state.usage.on
    {
        let _ = save(&state.file, &state.usage);
    }
}

fn tick() {
    STATE.with_borrow_mut(|state| {
        let Some(state) = state else { return };
        // A sleep between two looks is no time at the screen.
        let passed = state.looked.elapsed().min(EVERY * 2);
        state.looked = Instant::now();
        let input = system::last_input();
        state.idle = if input == state.input {
            state.idle.saturating_add(passed.as_secs() as u32)
        } else {
            0
        };
        state.input = input;
        if !state.usage.on || system::locked() == Some(true) {
            return;
        }
        let Some(front) = lantern_game::foreground::current() else {
            return;
        };
        if state.idle >= IDLE && !front.covers_monitor {
            return;
        }
        state
            .usage
            .add(today(), &usage::app_name(&front.exe), passed.as_secs());
        state.looks += 1;
        if state.looks.is_multiple_of(SAVE_EVERY) {
            // Tried again in a minute.
            let _ = save(&state.file, &state.usage);
        }
    });
}

/// Changes the counts and keeps them.
fn change(edit: impl FnOnce(&mut usage::Usage)) -> Result<(), String> {
    STATE.with_borrow_mut(|state| {
        let state = state.as_mut().ok_or("Ekran süresi şu an kullanılamıyor.")?;
        edit(&mut state.usage);
        save(&state.file, &state.usage)
            .map_err(|e| format!("Ekran süresi dosyası yazılamadı ({e})."))
    })
}

pub fn switch(on: bool) -> Result<String, String> {
    change(|u| u.on = on)?;
    Ok(if on {
        "Ekran süresi tutuluyor. Yalnız uygulama adı ve süre, yalnız bu bilgisayarda."
    } else {
        "Ekran süresi tutmayı kapattım. Eski kayıtlar duruyor."
    }
    .to_owned())
}

pub fn delete() -> Result<String, String> {
    change(|u| u.days.clear())?;
    Ok("Ekran süresi kayıtlarını sildim.".to_owned())
}

/// The most used programs of the last `days` days with their seconds; none while it is off.
pub fn top(days: i64) -> Vec<(String, u64)> {
    STATE.with_borrow(|state| {
        let usage = state.as_ref().map(|s| &s.usage).filter(|u| u.on);
        usage.map_or_else(Vec::new, |u| u.top(today(), days))
    })
}

pub fn report(period: Period, app: Option<&str>) -> Result<String, String> {
    STATE.with_borrow(|state| {
        let usage = &state
            .as_ref()
            .ok_or("Ekran süresi şu an kullanılamıyor.")?
            .usage;
        if !usage.on && usage.days.is_empty() {
            return Ok("Ekran süresi kapalı. Açmak için «ekran süresini aç» de.".to_owned());
        }
        Ok(usage.report(today(), period, app))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_kept_and_a_broken_one_set_aside() {
        let file = std::env::temp_dir().join(format!("nyx-screentime-{}.json", std::process::id()));
        let mut usage = usage::Usage {
            on: true,
            ..Default::default()
        };
        usage.add(100, "chrome", 60);
        save(&file, &usage).unwrap();
        assert_eq!(load(&file).unwrap(), usage);
        let bad = file.with_extension("json.bad");
        for broken in [&b"{"[..], &b"\xff\xfe"[..]] {
            fs::write(&file, broken).unwrap();
            assert_eq!(load(&file).unwrap(), usage::Usage::default());
            assert!(bad.exists() && !file.exists());
        }
        fs::remove_file(bad).unwrap();
        // A folder stands for a file that cannot be read.
        fs::create_dir(&file).unwrap();
        assert!(load(&file).is_err() && file.is_dir());
        fs::remove_dir(file).unwrap();
    }
}
