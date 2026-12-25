//! Gün: what the light did and will do, and what stands on the day.

use std::collections::VecDeque;

use lantern_core::{
    action::{LightAction, Scene},
    schedule::LocalTime,
};
use nyx_light::{
    app, schedule_action,
    ui::{Lit, Mark},
};
use slint::Color;

const HOUR: f32 = 3600.0;
const DAY: u64 = 24 * 60 * 60;
/// The light is remembered in parts this long, in seconds.
const PART: u64 = 5 * 60;
/// How many lanes of flags there is room for, and how many hours one covers when the window shows
/// the day and when it shows an hour.
const LANES: i32 = 3;
const FLAG_DAY: f32 = 2.2;
const FLAG_HOUR: f32 = 0.26;
const HIDDEN: &str = "Kurduğun komut";

/// The light's full colour and its brightness, 0 to 1.
pub type Shine = ([u8; 3], f32);

/// The colours of the last day.
pub struct Past(VecDeque<(u64, Shine)>);

impl Past {
    pub const fn new() -> Self {
        Self(VecDeque::new())
    }

    /// The light at `now` in Unix seconds; a part keeps the last it had.
    pub fn note(&mut self, now: u64, light: Option<Shine>) {
        let part = now / PART;
        // The clock was set back.
        while self.0.back().is_some_and(|&(last, _)| last >= part) {
            self.0.pop_back();
        }
        while (self.0.front()).is_some_and(|&(first, _)| first + DAY / PART < part) {
            self.0.pop_front();
        }
        if let Some(light) = light {
            self.0.push_back((part, light));
        }
    }

    /// Neighbours of one colour as one, in hours from `now`.
    pub fn shown(&self, now: u64) -> Vec<Lit> {
        let mut runs: Vec<(u64, u64, Shine)> = Vec::new();
        for &(part, shine) in &self.0 {
            let (from, to) = (part * PART, ((part + 1) * PART).min(now));
            if from >= to {
                continue;
            }
            match runs.last_mut() {
                Some(run) if run.1 == from && run.2 == shine => run.1 = to,
                _ => runs.push((from, to, shine)),
            }
        }
        let runs = runs.into_iter();
        runs.map(|(from, to, shine)| {
            lit(
                (now - from) as f32 / -HOUR,
                (to - from) as f32 / HOUR,
                shine,
            )
        })
        .collect()
    }
}

fn lit(at: f32, long: f32, ([r, g, b], level): Shine) -> Lit {
    Lit {
        at,
        long,
        color: Color::from_rgb_u8(r, g, b),
        level,
    }
}

/// What the strip shows now; `None` while it is dark, unknown or not connected.
pub fn light_now() -> Option<Shine> {
    let (color, level) = app::with(|app| {
        let level = app.light.snapshot().light.brightness.unwrap_or(100);
        (nyx_light::glance(app).color, level)
    })?;
    // The glance has the brightness in the colour; here it is the height.
    let color = color?;
    let most = color.iter().copied().max().filter(|&most| most > 0)?;
    let full = color.map(|c| (u32::from(c) * 255 / u32::from(most)) as u8);
    Some((full, f32::from(level.min(100)) / 100.0))
}

/// A schedule of the light that will run within a day.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanAhead {
    pub id: String,
    /// "22:30"
    pub time: String,
    pub text: String,
    pub actions: Vec<LightAction>,
    /// In seconds from now.
    pub wait: u64,
}

fn all_plans() -> Vec<PlanAhead> {
    let now = LocalTime::now();
    let plans = app::with(|app| {
        let plans = app.light.settings().schedules.into_iter();
        plans
            .filter(|plan| plan.enabled)
            .map(|plan| PlanAhead {
                time: format!("{:02}:{:02}", plan.hour, plan.minute),
                text: schedule_action(&plan),
                wait: plan.due_in(now).as_secs(),
                id: plan.id,
                actions: plan.actions,
            })
            .collect::<Vec<_>>()
    });
    let mut plans = plans.unwrap_or_default();
    plans.sort_by_key(|plan| plan.wait);
    plans
}

/// The schedules of the next day, the first one first.
pub fn plans() -> Vec<PlanAhead> {
    let mut plans = all_plans();
    plans.retain(|plan| plan.wait <= DAY);
    plans
}

/// The next schedule, such as "22:30 Işığı kapat"; empty without one.
pub fn next() -> String {
    all_plans()
        .first()
        .map_or_else(String::new, |plan| format!("{} {}", plan.time, plan.text))
}

/// The light from now on, if only the schedules touch it.
pub fn ahead(now: Option<Shine>, plans: &[PlanAhead]) -> Vec<Lit> {
    let (mut shine, mut on) = (now, now.is_some());
    let mut out = Vec::new();
    let mut from = 0;
    let mut until = |from: u64, to: u64, shine: Option<Shine>, on: bool| {
        if let Some(shine) = shine.filter(|_| on && to > from) {
            out.push(lit(from as f32 / HOUR, (to - from) as f32 / HOUR, shine));
        }
    };
    // Whole minutes, as for everything else on the day.
    for plan in plans {
        let to = plan.wait.div_ceil(60) * 60;
        until(from, to, shine, on);
        from = to;
        for action in &plan.actions {
            let level = shine.map_or(1.0, |(_, level)| level);
            match action {
                LightAction::Power { on: power } => on = *power,
                LightAction::Brightness { percent } => {
                    shine = shine.map(|(color, _)| (color, f32::from(*percent) / 100.0));
                }
                look => {
                    let scene = Scene {
                        id: String::new(),
                        name: String::new(),
                        actions: vec![look.clone()],
                    };
                    if let Some(&color) = scene.palette().first() {
                        shine = Some((color.into(), level));
                    }
                }
            }
        }
    }
    until(from, DAY, shine, on);
    out
}

/// What stands on the day now.
pub struct Today {
    /// In Unix seconds, a whole minute.
    pub now: u64,
    /// Minutes since midnight.
    pub minute: u32,
    pub plans: Vec<PlanAhead>,
    /// Commands that wait: their moment in Unix seconds and what was said, unless it is hidden.
    pub waiting: Vec<(u64, Option<String>)>,
    /// The quiet hours, from and to.
    pub quiet: Option<(u8, u8)>,
    /// What was said: its moment, the time and the sentence.
    pub said: Vec<(u64, String, String)>,
}

impl Today {
    pub fn marks(&self) -> Vec<Mark> {
        let mut marks = Vec::new();
        let mut add = |at: f32, time: String, text: &str, kind: i32, id: &str| {
            marks.push(Mark {
                at,
                time: time.into(),
                text: text.into(),
                kind,
                id: id.into(),
                on: true,
                lane: 0,
                near_lane: 0,
            });
        };
        for plan in &self.plans {
            let at = (plan.wait.div_ceil(60) * 60) as f32 / HOUR;
            add(at, plan.time.clone(), &plan.text, 0, &plan.id);
        }
        if let Some((from, to)) = self.quiet {
            for (hour, text, kind) in [(from, "Sessiz saatler", 1), (to, "Sessiz saatler biter", 2)]
            {
                let wait = (u32::from(hour) * 60 + 24 * 60 - self.minute) % (24 * 60);
                add(wait as f32 / 60.0, format!("{hour:02}:00"), text, kind, "");
            }
        }
        for (due, said) in &self.waiting {
            let wait = due.saturating_sub(self.now) / 60;
            let clock = (u64::from(self.minute) + wait) % (24 * 60);
            let time = format!("{:02}:{:02}", clock / 60, clock % 60);
            let text = said.as_deref().unwrap_or(HIDDEN);
            add(wait as f32 / 60.0, time, text, 3, "");
        }
        for (at, time, said) in &self.said {
            let ago = self.now.saturating_sub(*at);
            if ago <= DAY {
                add(ago as f32 / -HOUR, time.clone(), said, 4, "");
            }
        }
        for (width, near) in [(FLAG_DAY, false), (FLAG_HOUR, true)] {
            for past in [false, true] {
                let of: Vec<usize> = (0..marks.len())
                    .filter(|&i| (marks[i].kind == 4) == past)
                    .collect();
                // The flags of the past hang to the left of their moment, the others to the right.
                let way = if past { -1.0 } else { 1.0 };
                let at: Vec<f32> = of.iter().map(|&i| marks[i].at * way).collect();
                for (&i, lane) in of.iter().zip(lanes(&at, width)) {
                    if near {
                        marks[i].near_lane = lane;
                    } else {
                        marks[i].lane = lane;
                    }
                }
            }
        }
        marks
    }
}

/// The lane of each flag that is `width` long and begins at `at`, so that none covers another or
/// its pole; -1 for one there is no room for.
fn lanes(at: &[f32], width: f32) -> Vec<i32> {
    let mut order: Vec<usize> = (0..at.len()).collect();
    // The later of two that begin together was added later, and lies above.
    order.sort_by(|&a, &b| at[b].total_cmp(&at[a]).then(b.cmp(&a)));
    let mut lanes = vec![-1; at.len()];
    for (place, &i) in order.iter().enumerate() {
        let over = order[..place].iter().filter(|&&j| at[j] - at[i] < width);
        let lane = over.map(|&j| lanes[j]).max().unwrap_or(-1) + 1;
        lanes[i] = if lane < LANES { lane } else { -1 };
    }
    lanes
}

#[cfg(test)]
mod tests {
    use lantern_core::color::rgb;

    use super::*;

    const RED: Shine = ([255, 0, 0], 1.0);

    fn plan(wait: u64, actions: Vec<LightAction>) -> PlanAhead {
        PlanAhead {
            id: wait.to_string(),
            time: "22:30".into(),
            text: "Gece".into(),
            actions,
            wait,
        }
    }

    #[test]
    fn flags_that_would_meet_lie_in_other_lanes() {
        assert_eq!(lanes(&[0.0, 5.0, 10.0], 2.0), [0, 0, 0]);
        assert_eq!(lanes(&[0.0, 1.0, 2.5], 2.0), [2, 1, 0]);
        assert_eq!(lanes(&[3.0, 3.0], 2.0), [1, 0]);
        // The fourth finds no lane and is left out, which frees nobody's.
        assert_eq!(lanes(&[0.0, 0.1, 0.2, 0.3], 2.0), [-1, 2, 1, 0]);
        assert!(lanes(&[], 2.0).is_empty());
    }

    #[test]
    fn the_past_is_joined_and_ends_now() {
        let mut past = Past::new();
        let start = 1_000 * PART;
        for minute in 0..20 {
            let light = if minute < 10 { Some(RED) } else { None };
            past.note(start + minute * 60, light);
        }
        let shown = past.shown(start + 20 * 60);
        assert_eq!(shown.len(), 1);
        assert!((shown[0].at + 1.0 / 3.0).abs() < 1e-4, "{shown:?}");
        assert!((shown[0].long - 1.0 / 6.0).abs() < 1e-4, "{shown:?}");
        // The part that runs is shown up to now only.
        let mut past = Past::new();
        past.note(start, Some(RED));
        assert!((past.shown(start + 60)[0].long - 1.0 / 60.0).abs() < 1e-4);
        assert!(past.shown(start).is_empty());
        // Older than a day is forgotten, and so is what a clock set back has not reached.
        past.note(start + DAY + 2 * PART, None);
        assert!(past.shown(start + DAY + 2 * PART).is_empty());
        past.note(start, Some(RED));
        past.note(start - DAY, Some(RED));
        assert_eq!(past.shown(start).len(), 1);
    }

    #[test]
    fn the_schedules_change_the_light_ahead() {
        let plans = [
            plan(
                3600,
                vec![
                    LightAction::Color {
                        color: rgb(0, 0, 255),
                    },
                    LightAction::Brightness { percent: 40 },
                ],
            ),
            plan(7200, vec![LightAction::Power { on: false }]),
            plan(10_800, vec![LightAction::Power { on: true }]),
        ];
        let lit = ahead(Some(RED), &plans);
        let shape: Vec<(f32, f32, u8, f32)> = lit
            .iter()
            .map(|l| (l.at, l.long, l.color.blue(), l.level))
            .collect();
        assert_eq!(
            shape,
            [
                (0.0, 1.0, 0, 1.0),
                (1.0, 1.0, 255, 0.4),
                (3.0, 21.0, 255, 0.4)
            ]
        );
        // Nothing is made up for a light nobody knows.
        assert!(ahead(None, &plans[1..]).is_empty());
    }

    #[test]
    fn marks_stand_at_their_moments() {
        let today = Today {
            now: 1_000_000 * 60,
            minute: 22 * 60 + 15,
            plans: vec![plan(15 * 60 - 7, Vec::new())],
            waiting: vec![
                (1_000_110 * 60, Some("müziği durdur".into())),
                (1_000_020 * 60, None),
            ],
            quiet: Some((23, 8)),
            said: vec![
                (999_940 * 60, "21:15".into(), "ışığı aç".into()),
                (999_000 * 60 - DAY, "05:35".into(), "eski".into()),
            ],
        };
        let marks = today.marks();
        let shape: Vec<(i32, f32, &str, &str)> = marks
            .iter()
            .map(|m| (m.kind, m.at, m.time.as_str(), m.text.as_str()))
            .collect();
        assert_eq!(
            shape,
            [
                (0, 0.25, "22:30", "Gece"),
                (1, 0.75, "23:00", "Sessiz saatler"),
                (2, 9.75, "08:00", "Sessiz saatler biter"),
                (3, 110.0 / 60.0, "00:05", "müziği durdur"),
                (3, 20.0 / 60.0, "22:35", HIDDEN),
                (4, -1.0, "21:15", "ışığı aç"),
            ]
        );
        assert!(marks.iter().all(|m| m.lane >= -1 && m.lane < LANES));
    }
}
