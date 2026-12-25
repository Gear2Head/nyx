//! The glue of the island's extras: the activities of the closed island and the wheel over it, the
//! privacy dots, a connected device's battery, the loaded models and the weather scene.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

use nyx_activity::{Activity, Board, Sky, Wheel};
use nyx_light::ui::{Island, ModelRow};
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};

use super::{
    Live, models,
    sense::{self, Sensed},
};

/// How long the sky is believed before it is asked again.
const SKY_EVERY: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub struct Extras {
    board: RefCell<Board>,
    wheel: Cell<Wheel>,
    /// Copies and downloads as last read.
    transfers: RefCell<Vec<Activity>>,
    /// Looks at the waiting timers once a second.
    pub clock: Timer,
    watch: RefCell<Option<sense::Watch>>,
    monitor: RefCell<Option<models::Monitor>>,
    sky_asked: Cell<Option<Instant>>,
}

/// Starts the readings; without their thread the extras only stay away.
pub fn start(live: &Live) {
    live.extras.watch.replace(sense::start(deliver).ok());
    live.extras
        .clock
        .start(TimerMode::Repeated, Duration::from_secs(1), || {
            super::with_live(refresh);
        });
}

pub fn stop(live: &Live) {
    live.extras.clock.stop();
    live.extras.watch.take();
}

fn deliver(sensed: Sensed) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(move || {
        super::with_live(|live| take(live, sensed));
    });
}

fn take(live: &Live, sensed: Sensed) {
    let island = live.window.global::<Island>();
    if island.get_mic_used() != sensed.microphone || island.get_cam_used() != sensed.camera {
        island.set_mic_used(sensed.microphone);
        island.set_cam_used(sensed.camera);
        live.layered.changed();
    }
    live.extras.transfers.replace(sensed.transfers);
    if let Some((name, percent)) = sensed.arrived.into_iter().next() {
        island.set_hud_name(name.into());
        super::show_hud(live, 2, i32::from(percent), false);
    }
    refresh(live);
}

/// Gathers the activities again and shows the chosen one.
pub fn refresh(live: &Live) {
    let island = live.window.global::<Island>();
    let mut all = live.extras.transfers.borrow().clone();
    if let Some((due, said)) = crate::timer::next() {
        let left = Duration::from_secs(due.saturating_sub(crate::commands_log::now()));
        all.push(Activity::Countdown { left, label: said });
    }
    if island.get_media() {
        all.push(Activity::Music);
    }
    live.extras.board.borrow_mut().set(all);
    show(live);
}

fn show(live: &Live) {
    let island = live.window.global::<Island>();
    let turned = island.get_activity_share() < 0.0;
    let wanted = {
        let board = live.extras.board.borrow();
        let wanted = board.wants_pill();
        if let Some((at, activity)) = board.shown().filter(|_| wanted) {
            let (label, value, share) = describe(activity);
            island.set_activity_label(label.into());
            island.set_activity_value(value.into());
            island.set_activity_share(share);
            island.set_activity_at(at as i32);
            island.set_activity_count(board.len() as i32);
        }
        wanted
    };
    let mut rest = live.rest.get();
    let before = rest.view();
    rest.activity(wanted);
    live.rest.set(rest);
    if rest.view() != before {
        super::rest_changed(live);
    } else if wanted {
        live.layered.changed();
        // The pulse runs for the turning ring alone.
        if turned != (island.get_activity_share() < 0.0) {
            super::schedule(live);
        }
    }
}

/// The pill's label, the figure beside it and the ring's share.
fn describe(activity: &Activity) -> (String, String, f32) {
    match activity {
        // Music keeps its own notch and never gets here.
        Activity::Music => (String::new(), String::new(), -1.0),
        Activity::Countdown { left, label } => {
            let s = left.as_secs();
            let value = if s >= 3600 {
                format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
            } else {
                format!("{:02}:{:02}", s / 60, s % 60)
            };
            // A still, whole ring: only a transfer of unknown share turns.
            (label.clone(), value, 1.0)
        }
        Activity::Transfer { label, share, mb } => {
            let value = match share {
                Some(s) => format!("%{:.0}", s * 100.0),
                None => mb.map_or_else(String::new, models::size),
            };
            (label.clone(), value, share.unwrap_or(-1.0))
        }
    }
}

/// The wheel over the closed island: with several activities it moves between them, and with Ctrl
/// or otherwise it turns the volume. The open panel's own lists get it instead.
pub fn wheel(live: &Live, delta: i32, control: bool) {
    let mut wheel = live.extras.wheel.get();
    let notches = wheel.notches(delta);
    live.extras.wheel.set(wheel);
    if notches == 0 {
        return;
    }
    let several = live.extras.board.borrow().len() > 1;
    if several && !control {
        live.extras.board.borrow_mut().turn(-notches);
        show(live);
    } else if let Some(volume) = live.volume.borrow().as_ref() {
        let now = live.window.global::<Island>().get_volume();
        if now >= 0 {
            volume.set((now + notches * 2).clamp(0, 100));
            // The island's own change is not news to the volume thread, so the pill is shown here.
            let next = (now + notches * 2).clamp(0, 100);
            live.window.global::<Island>().set_volume(next);
            super::show_hud(live, 0, next, false);
        }
    }
}

/// The models' list while the panel's band shows it, read on the panel's sample timer.
pub fn read_models(live: &Live) {
    if !live.window.global::<Island>().get_models_shown() {
        live.extras.monitor.take();
        return;
    }
    let mut monitor = live.extras.monitor.borrow_mut();
    if monitor.is_none() {
        *monitor = models::Monitor::new();
    }
    let Some(monitor) = monitor.as_mut() else {
        return;
    };
    let rows: Vec<ModelRow> = monitor
        .read()
        .into_iter()
        .map(|m| {
            let ram = format!("RAM {}", models::size(m.ram));
            let memory = match m.vram {
                Some(vram) => format!("{ram} · VRAM {}", models::size(vram)),
                None => ram,
            };
            ModelRow {
                name: m.name.into(),
                memory: memory.into(),
            }
        })
        .collect();
    live.window
        .global::<Island>()
        .set_models(ModelRc::new(VecModel::from(rows)));
}

/// Takes the conversation's and the screen task's models out of memory. The listening model stays,
/// as Nyx would be deaf without it, and the small command model leaves on its own after two
/// minutes.
pub fn unload() {
    crate::talk::rest();
    crate::screen::rest();
}

/// Asks for the sky once in a while, when the panel opens.
pub fn look_up_sky(live: &Live) {
    if crate::weather::city().is_empty() {
        let island = live.window.global::<Island>();
        island.set_sky(-1);
        island.set_temperature("".into());
        return;
    }
    let fresh = live.extras.sky_asked.get();
    if fresh.is_some_and(|at| at.elapsed() < SKY_EVERY) {
        return;
    }
    live.extras.sky_asked.set(Some(Instant::now()));
    // Without the thread the scene only stays as it was.
    let _ = std::thread::Builder::new()
        .name("island-sky".into())
        .spawn(|| {
            let sky = crate::weather::sky();
            let _ = slint::invoke_from_event_loop(move || {
                super::with_live(|live| show_sky(live, sky));
            });
        });
}

fn show_sky(live: &Live, sky: Option<(u8, i32)>) {
    let island = live.window.global::<Island>();
    let (kind, temperature) = sky.map_or((-1, String::new()), |(code, temp)| {
        let kind = match Sky::of(code) {
            Sky::Clear => 0,
            Sky::Cloudy => 1,
            Sky::Fog => 2,
            Sky::Rain => 3,
            Sky::Snow => 4,
            Sky::Storm => 5,
        };
        (kind, format!("{temp}°"))
    });
    island.set_sky(kind);
    island.set_temperature(temperature.into());
}
