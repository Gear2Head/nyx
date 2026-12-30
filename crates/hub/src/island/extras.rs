//! The glue of the island's extras: the activities of the closed island and the wheel over it, the
//! privacy dots, a connected device's battery, the loaded models and the weather scene.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

use nyx_activity::{Activity, Board, Sky, Wheel};
use nyx_bridge::{limits, sessions};
use nyx_light::ui::{AgentSessionRow, Island, ModelRow, QuotaRow};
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
    agents: RefCell<Option<AgentsShown>>,
    lost: Timer,
}

#[derive(Clone, Debug, PartialEq)]
struct QuotaView {
    label: &'static str,
    percent: String,
    reset: String,
    share: f32,
    tier: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SessionView {
    id: String,
    project: String,
    state: String,
    kind: i32,
}

#[derive(Clone, Debug, PartialEq)]
struct AgentsShown {
    has_quota: bool,
    /// Why Claude's quota is not there, and the other providers and its age in one line.
    quota_state: String,
    quota_line: String,
    can_connect: bool,
    quotas: [QuotaView; 2],
    sessions: Vec<SessionView>,
    extra_sessions: i32,
    summary: String,
    dot_tone: i32,
    /// What the mascot tells of them all: 2 one waits, 1 one works, 0 neither.
    kind: i32,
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
    live.extras.lost.stop();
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
    if let Some((name, left)) = crate::focus::running() {
        let label = name.to_owned();
        all.push(Activity::Countdown { left, label });
    }
    if let Some((time, deaf)) = crate::meeting::running() {
        all.push(Activity::Meeting { time, deaf });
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
        Activity::Meeting { time, deaf } => {
            let label = if *deaf {
                "Toplantı · mikrofon yok"
            } else {
                "Toplantı dinleniyor"
            };
            let value = crate::meeting::clock_time(time.as_secs());
            (label.into(), value, 1.0)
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

fn quota_view(label: &'static str, window: Option<sessions::Window>, now: u64) -> QuotaView {
    let active = sessions::active_percent(window, now);
    let tier = sessions::quota_tier(active);
    let (percent, share) = match active {
        Some(used) => (limits::left(used), ((100.0 - used) / 100.0) as f32),
        None => ("—".into(), 0.0),
    };
    let reset = window.map_or_else(|| "—".into(), |w| limits::resets(w.resets_at, now));
    QuotaView {
        label,
        percent,
        reset,
        share,
        tier,
    }
}

fn build_agents(list: &[sessions::Session], quota: sessions::Quota, now: u64) -> AgentsShown {
    let has_quota = quota.five_hour.is_some() || quota.seven_day.is_some();
    let quotas = [
        quota_view("5 saat", quota.five_hour, now),
        quota_view("7 gün", quota.seven_day, now),
    ];
    let list = &sessions::lively(list, now);
    let ordered = sessions::ordered_sessions(list);
    let extra_sessions = ordered.len().saturating_sub(4) as i32;
    let sessions: Vec<SessionView> = ordered
        .into_iter()
        .take(4)
        .map(|s| {
            let name = s.project();
            let project = if name.is_empty() { "oturum" } else { name };
            let kind = match s.state {
                "hata verdi" => 3,
                "onay bekliyor" => 2,
                "çalışıyor" => 1,
                _ => 0,
            };
            // While it works, what it did last says more.
            let state = if kind == 1 && !s.step.is_empty() {
                s.step.clone()
            } else {
                s.state.to_owned()
            };
            SessionView {
                id: s.id.clone(),
                project: project.to_owned(),
                state,
                kind,
            }
        })
        .collect();
    let (summary, dot_tone) = sessions::left_pill(list, quota, now);
    // The most pressing one is the first; the mascot does not show a failed one.
    let kind = (sessions.iter().map(|s| s.kind))
        .find(|kind| *kind != 3)
        .unwrap_or(0);
    AgentsShown {
        has_quota,
        quota_state: String::new(),
        quota_line: String::new(),
        can_connect: false,
        quotas,
        sessions,
        extra_sessions,
        summary,
        dot_tone,
        kind,
    }
}

/// Why there is no quota of Claude's, and in one line what the two bars do not show: how old they
/// are, and the other providers.
fn quota_words(cards: &[limits::Card], has_quota: bool) -> (String, String) {
    let Some((claude, others)) = cards.split_first() else {
        return Default::default();
    };
    let age = claude.rows.first().filter(|_| has_quota);
    let age = age.and_then(|row| row.detail.rsplit(" · ").next());
    let line: Vec<String> = age
        .map(|age| format!("{} {age}", claude.name))
        .into_iter()
        .chain(others.iter().map(limits::brief))
        .collect();
    (claude.state.clone(), line.join(" · "))
}

fn apply_agents(island: &Island<'_>, shown: &AgentsShown) {
    island.set_has_quota(shown.has_quota);
    island.set_quota_state(shown.quota_state.as_str().into());
    island.set_can_connect(shown.can_connect);
    island.set_quota_line(shown.quota_line.as_str().into());
    let quotas: Vec<QuotaRow> = shown
        .quotas
        .iter()
        .map(|q| QuotaRow {
            label: q.label.into(),
            percent: q.percent.as_str().into(),
            reset: q.reset.as_str().into(),
            share: q.share,
            tier: q.tier,
        })
        .collect();
    island.set_quotas(ModelRc::new(VecModel::from(quotas)));
    let sessions: Vec<AgentSessionRow> = shown
        .sessions
        .iter()
        .map(|s| AgentSessionRow {
            project: s.project.as_str().into(),
            state: s.state.as_str().into(),
            kind: s.kind,
        })
        .collect();
    island.set_agent_sessions(ModelRc::new(VecModel::from(sessions)));
    island.set_extra_agent_sessions(shown.extra_sessions);
    island.set_agents_summary(shown.summary.as_str().into());
    island.set_agents_dot_tone(shown.dot_tone);
    island.set_agents_kind(shown.kind);
}

#[cfg(all(test, feature = "fake-light"))]
pub(crate) fn show_agents(
    island: &Island<'_>,
    list: &[sessions::Session],
    quota: sessions::Quota,
    now: u64,
) {
    let shown = build_agents(list, quota, now);
    apply_agents(island, &shown);
}

/// Goes to the window of the session in `row`, or says there for a moment that it is not found.
pub fn go_session(live: &Live, row: i32) {
    let id = {
        let shown = live.extras.agents.borrow();
        let sessions = shown.as_ref().map_or(&[][..], |s| &s.sessions);
        usize::try_from(row)
            .ok()
            .and_then(|i| Some(sessions.get(i)?.id.clone()))
    };
    let Some(id) = id else { return };
    if crate::agents::jump(&id) {
        return;
    }
    live.window.global::<Island>().set_agent_lost(row);
    live.extras
        .lost
        .start(TimerMode::SingleShot, super::rest::NEWS, || {
            super::with_live(|live| live.window.global::<Island>().set_agent_lost(-1));
        });
}

pub fn read_agents(live: &Live) {
    let (list, quota, cards) = crate::agents::snapshot();
    let mut shown = build_agents(&list, quota, limits::now());
    (shown.quota_state, shown.quota_line) = quota_words(&cards, shown.has_quota);
    shown.can_connect = crate::agents::link() == nyx_bridge::setup::Link::Off;
    if live.extras.agents.borrow().as_ref() == Some(&shown) {
        return;
    }
    let island = live.window.global::<Island>();
    // The rows may be others now.
    island.set_agent_lost(-1);
    apply_agents(&island, &shown);
    live.extras.agents.replace(Some(shown));
}

#[cfg(test)]
mod tests {
    use nyx_bridge::{
        limits::{Asked, Provider, Told},
        sessions::{Quota, Sessions, Window},
        setup::Link,
    };

    use super::*;

    #[test]
    fn the_band_tells_what_is_left_or_why_nothing_is_known() {
        const NOW: u64 = 1_800_000_000;
        let mut known = Sessions::default();
        known.note(Provider::Agy, Asked::Nothing);
        let (state, line) = quota_words(&limits::cards(&known, Link::Off, NOW), false);
        assert!(state.contains("bağlı değil"), "{state}");
        assert_eq!(line, "Agy bilgi vermiyor");

        let quota = Quota {
            five_hour: Some(Window {
                used: 23.0,
                resets_at: NOW + 3600,
            }),
            seven_day: None,
        };
        known.told(
            Provider::Claude,
            Told {
                quota,
                more: Vec::new(),
            },
            NOW - 180,
        );
        let (state, line) = quota_words(&limits::cards(&known, Link::On, NOW), true);
        assert_eq!(
            (state.as_str(), line.as_str()),
            ("", "Claude 3 dk önce · Agy bilgi vermiyor")
        );
        let shown = build_agents(&[], known.quota, NOW);
        assert_eq!(shown.quotas[0].percent, "%77 kaldı");
        assert_eq!(shown.quotas[0].reset, "1 sa sonra yenilenir");
        assert!((shown.quotas[0].share - 0.77).abs() < 1e-6);
        assert_eq!(shown.quotas[1].percent, "—");
        assert_eq!(shown.summary, "%77 kaldı");
    }
}
