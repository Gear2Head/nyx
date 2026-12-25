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

/// The file's counts. One that cannot be read is set aside rather than written over.
fn load(file: &Path) -> usage::Usage {
    let Ok(text) = fs::read_to_string(file) else {
        return usage::Usage::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|_| {
        let _ = fs::rename(file, file.with_extension("json.bad"));
        usage::Usage::default()
    })
}

fn save(file: &Path, usage: &usage::Usage) -> io::Result<()> {
    let new = file.with_extension("json.new");
    fs::write(&new, serde_json::to_vec(usage)?)?;
    fs::rename(new, file)
}

pub fn start(file: PathBuf) {
    let usage = load(&file);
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
        assert_eq!(load(&file), usage);
        fs::write(&file, "{").unwrap();
        assert_eq!(load(&file), usage::Usage::default());
        let bad = file.with_extension("json.bad");
        assert!(bad.exists() && !file.exists());
        fs::remove_file(bad).unwrap();
    }
}
