use super::*;
use crate::GameInfo;
use lantern_flash::{MAX_TRANSITIONS, SIGNALS, THRESHOLDS, signals};

const BASE: [u8; 3] = [20, 60, 200];

struct Run {
    reactor: Reactor,
    start: Instant,
    ms: u64,
    /// Alternates the base colour on every tick.
    strobe: bool,
    out: Vec<(u64, [u8; 3])>,
}

impl Run {
    fn new() -> Self {
        Self::with(ReactorConfig::default())
    }

    fn with(config: ReactorConfig) -> Self {
        Self {
            reactor: Reactor::new(config),
            start: Instant::now(),
            ms: 0,
            strobe: false,
            out: vec![],
        }
    }

    /// Breathes at any low health.
    fn breathing() -> Self {
        let mut config = ReactorConfig::default();
        config.heartbeat.enabled = false;
        Self::with(config)
    }

    fn now(&self) -> Instant {
        self.start + Duration::from_millis(self.ms)
    }

    fn event(&mut self, e: GameEvent) {
        self.reactor.event(&e, self.now());
    }

    fn tick(&mut self) -> Option<[u8; 3]> {
        let base = match self.strobe {
            true => [(self.ms / 50 % 2) as u8 * 255; 3],
            false => BASE,
        };
        let c = self.reactor.tick(base, self.now());
        self.out.push((self.ms, c.unwrap_or(base)));
        self.ms += 50;
        c
    }

    fn run(&mut self, ms: u64) -> Option<[u8; 3]> {
        (0..ms / 50).map(|_| self.tick()).last().unwrap()
    }

    /// Most opposing swings above a threshold in any second, measured from the output only.
    fn worst_transitions(&self) -> usize {
        let worst = |i: usize| {
            let values = self.out.iter().map(|(ms, c)| (*ms, signals(*c)[i]));
            let first = signals(self.out[0].1)[i];
            let (mut low, mut high, mut rising) = (first, first, None);
            let mut times = vec![];
            for (ms, v) in values {
                (low, high) = (low.min(v), high.max(v));
                if rising != Some(true) && v - low >= THRESHOLDS[i] {
                    (rising, high) = (Some(true), v);
                    times.push(ms);
                } else if rising != Some(false) && high - v >= THRESHOLDS[i] {
                    (rising, low) = (Some(false), v);
                    times.push(ms);
                }
            }
            most_per_second(&times)
        };
        (0..SIGNALS).map(worst).max().unwrap()
    }
}

fn most_per_second(times: &[u64]) -> usize {
    let within = |t: u64| times.iter().filter(|&&u| u >= t && u < t + 1000).count();
    times.iter().map(|&t| within(t)).max().unwrap_or(0)
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > 60 && g < 30 && b < 60
}

#[test]
fn idle_costs_nothing() {
    let mut r = Run::new();
    assert_eq!(r.reactor.next_wake(), None);
    assert_eq!(r.tick(), None);
    assert_eq!(r.reactor.next_wake(), None);
    r.event(GameEvent::Health(Some(1.0)));
    assert_eq!(r.reactor.next_wake(), Some(r.now()));
    assert_eq!(r.tick(), None);
    assert_eq!(r.reactor.next_wake(), None);
}

#[test]
fn low_health_fades_in_breathes_and_returns_to_base() {
    let mut r = Run::breathing();
    r.event(GameEvent::Health(Some(0.08)));
    let first = r.run(100).unwrap();
    assert!(first[2] > 120, "must not jump: {first:?}");
    assert!(is_red(r.run(4000).unwrap()));
    let reds: Vec<_> = r.out[60..].iter().map(|o| o.1[0]).collect();
    assert!(reds.iter().max().unwrap() - reds.iter().min().unwrap() > 30);
    // Inside the hysteresis band it stays; above it the light goes back.
    r.event(GameEvent::Health(Some(0.38)));
    assert!(r.run(6000).is_some());
    r.event(GameEvent::Health(Some(0.41)));
    assert_eq!(r.run(6000), None);
    assert_eq!(r.reactor.next_wake(), None);
    let ([.., before, last], _) = r.out.split_at(r.out.len()) else {
        unreachable!()
    };
    assert_eq!((before.1, last.1), (BASE, BASE));
}

#[test]
fn breathing_quickens_as_health_falls() {
    let turns = |health| {
        let mut r = Run::breathing();
        r.event(GameEvent::Health(Some(health)));
        r.run(3000);
        r.out.clear();
        r.run(20_000);
        let reds: Vec<_> = r.out.iter().map(|o| o.1[0]).collect();
        let middle = (reds.iter().max().unwrap() / 2) + (reds.iter().min().unwrap() / 2);
        reds.windows(2)
            .filter(|w| w[0] <= middle && w[1] > middle)
            .count()
    };
    assert!(turns(0.02) > turns(0.3) + 4);
}

/// How often the light rises out of the dark.
fn beats(out: &[(u64, [u8; 3])]) -> usize {
    let lit = |o: &(u64, [u8; 3])| o.1[0] > 60;
    out.windows(2).filter(|w| !lit(&w[0]) && lit(&w[1])).count()
}

#[test]
fn a_heartbeat_replaces_the_breath_near_death_and_stays_within_the_limit() {
    let mut r = Run::new();
    r.event(GameEvent::Health(Some(0.18)));
    r.run(4000);
    assert_eq!(r.reactor.leading(), Some(Reaction::LowHealth));
    let counts = [0.17, 0.09, 0.01].map(|health| {
        r.event(GameEvent::Health(Some(health)));
        r.run(3000);
        r.out.clear();
        r.run(10_000);
        assert!(r.worst_transitions() <= MAX_TRANSITIONS);
        assert!(r.out.iter().any(|o| o.1 == [0; 3]), "the rest is dark");
        beats(&r.out)
    });
    // Two in 1.3 s at first. Near death the heart slows and its second beat fades.
    assert!((14..=17).contains(&counts[0]), "{counts:?}");
    assert!(
        (5..=7).contains(&counts[2]) && counts.is_sorted_by(|a, b| a >= b),
        "{counts:?}"
    );
    // It does not flip between the two around the threshold.
    r.event(GameEvent::Health(Some(0.19)));
    r.run(2000);
    r.out.clear();
    r.run(4000);
    assert!(beats(&r.out) >= 5);
    r.event(GameEvent::Health(Some(0.25)));
    r.run(3000);
    r.out.clear();
    r.run(4000);
    assert_eq!(r.reactor.leading(), Some(Reaction::LowHealth));
    assert!(beats(&r.out) <= 1, "one slow breath");
}

/// When double beats begin after a dark rest, and the brightest red, in `from..to` ms.
fn heart(out: &[(u64, [u8; 3])], from: u64, to: u64) -> (Vec<u64>, u8) {
    let out: Vec<_> = out.iter().filter(|o| (from..to).contains(&o.0)).collect();
    let starts = out
        .windows(3)
        .filter(|w| w[0].1[0] == 0 && w[1].1[0] == 0 && w[2].1[0] > 0)
        .map(|w| w[2].0);
    let brightest = out.iter().map(|o| o.1[0]).max().unwrap_or(0);
    (starts.collect(), brightest)
}

/// The longest time between two double beats.
fn longest(starts: &[u64]) -> u64 {
    starts
        .windows(2)
        .map(|w| w[1] - w[0])
        .max()
        .unwrap_or(u64::MAX)
}

#[test]
fn the_heart_tires_towards_death() {
    let tired = [0.17, 0.13, 0.09, 0.05, 0.01].map(|health| {
        let mut r = Run::new();
        r.event(GameEvent::Health(Some(health)));
        r.run(5000);
        r.out.clear();
        r.run(20_000);
        assert!(r.worst_transitions() <= MAX_TRANSITIONS);
        let (starts, peak) = heart(&r.out, 0, u64::MAX);
        (starts.len(), peak)
    });
    let (cycles, peaks): (Vec<_>, Vec<_>) = tired.into_iter().unzip();
    // 20 s of a period from 1.3 s down to about 1.87 s.
    assert!(cycles.is_sorted_by(|a, b| a >= b), "{cycles:?}");
    assert!(cycles[0] >= 14 && cycles[4] <= 11, "{cycles:?}");
    assert!(peaks.is_sorted_by(|a, b| a >= b), "{peaks:?}");
    assert!(
        u32::from(peaks[4]) < u32::from(peaks[0]) * 2 / 3,
        "{peaks:?}"
    );
    // The second beat fades before the first.
    let dub = |s| beat(BEATS[1].0 + BEAT_RISE, s) / beat(BEAT_RISE, s);
    assert!(dub(DYING_STRENGTH) < dub(1.0) - 0.1);
}

#[test]
fn a_new_beat_or_hit_races_the_heart_within_the_limit() {
    for softness in [0.0, 0.5, 1.0] {
        let mut config = ReactorConfig {
            softness,
            ..ReactorConfig::default()
        };
        // A slow hit flash would hide the rest between the beats.
        config.damage.enabled = false;
        let mut r = Run::with(config);
        r.event(GameEvent::Health(Some(0.3)));
        r.run(2000);
        r.out.clear();
        let at = r.ms;
        r.event(GameEvent::Health(Some(0.1)));
        r.run(10_000);
        let (rush, strong) = heart(&r.out, at, at + 3200);
        let (calm, weak) = heart(&r.out, at + 5000, at + 10_000);
        assert!(rush.len() >= 2 && longest(&rush) <= 900, "{rush:?}");
        assert!(calm.len() >= 2 && calm.windows(2).all(|w| w[1] - w[0] >= 1300));
        assert!(strong > weak, "{strong} {weak}");
        // A new hit races it again.
        let at = r.ms;
        r.event(GameEvent::Health(Some(0.05)));
        r.run(3200);
        let (again, _) = heart(&r.out, at, at + 3200);
        assert!(again.len() >= 2 && longest(&again) <= 900, "{again:?}");
        // Three flashes a second at most, whatever the softness.
        assert!(r.worst_transitions() <= MAX_TRANSITIONS);
        let rises: Vec<u64> = r
            .out
            .windows(2)
            .filter(|w| w[0].1[0] < 25 && w[1].1[0] >= 25)
            .map(|w| w[1].0)
            .collect();
        for t in &rises {
            let second = rises.iter().filter(|u| (*t..t + 1000).contains(*u));
            assert!(second.count() <= 3, "{rises:?}");
        }
        // Death in the middle of the race still stops the heart.
        r.event(GameEvent::Health(Some(0.01)));
        r.run(700);
        r.event(GameEvent::Death);
        r.out.clear();
        r.run(15_000);
        assert_eq!(beats(&r.out), 0);
        assert_eq!(r.out.last().unwrap().1, BASE);
    }
}

#[test]
fn a_racing_heart_never_needs_the_flash_limit() {
    for softness in [0.0, 0.5, 1.0] {
        let mut config = ReactorConfig {
            softness,
            ..ReactorConfig::default()
        };
        for other in [&mut config.low_health, &mut config.damage, &mut config.heal] {
            other.enabled = false;
        }
        let mut r = Run::with(config);
        // Hits in quick succession keep the heart racing.
        for health in [0.17, 0.12, 0.07, 0.02] {
            r.event(GameEvent::Health(Some(health)));
            r.run(1500);
        }
        r.run(3000);
        assert!(beats(&r.out) >= 8, "{}", beats(&r.out));
        assert_eq!(r.reactor.held, 0, "{softness}");
    }
}

#[test]
fn a_heartbeat_comes_softly_and_stops_at_death_or_with_the_game() {
    for end in [
        vec![GameEvent::Death, GameEvent::Health(Some(0.0))],
        vec![GameEvent::Death],
        vec![GameEvent::GameStopped],
        vec![GameEvent::Health(None)],
    ] {
        for wait in (0..1000).step_by(100) {
            let mut r = Run::new();
            r.event(GameEvent::Health(Some(0.03)));
            r.run(300);
            let step = |w: &[(u64, [u8; 3])]| {
                lantern_flash::distance(perceived(w[0].1), perceived(w[1].1))
            };
            let largest = r.out.windows(2).map(step).fold(0.0, f32::max);
            assert!(largest < 0.2, "{largest}");
            r.run(3000 + wait);
            for event in &end {
                r.event(event.clone());
            }
            r.out.clear();
            r.run(12_000);
            // At most the return from the dark to the light before.
            assert_eq!(beats(&r.out), 0, "{end:?} {wait}");
            let last = r.out.last().unwrap().1;
            assert_eq!(last, BASE, "{end:?}");
        }
    }
}

#[test]
fn old_settings_get_the_heartbeat_and_it_can_be_tried_while_off() {
    let mut old = serde_json::to_value(ReactorConfig::default()).unwrap();
    old.as_object_mut().unwrap().remove("heartbeat");
    let mut config: ReactorConfig = serde_json::from_value(old).unwrap();
    assert_eq!(config, ReactorConfig::default());
    config.heartbeat.enabled = false;
    let mut r = Run::with(config);
    r.event(GameEvent::Test(Reaction::Heartbeat));
    r.run(4000);
    assert!(beats(&r.out) >= 5, "{}", beats(&r.out));
    assert_eq!(r.run(5000), None);
}

#[test]
fn unknown_health_is_not_low_health() {
    let mut r = Run::new();
    r.event(GameEvent::Health(Some(0.1)));
    r.run(2000);
    r.event(GameEvent::Health(None));
    assert_eq!(r.run(5000), None);
    r.event(GameEvent::Health(Some(f32::NAN)));
    assert_eq!(r.run(100), None);
}

#[test]
fn one_shots_show_their_colour_and_end() {
    for (event, channel) in [
        (GameEvent::Achievement, 0),
        (GameEvent::Flashed(1.0), 1),
        (GameEvent::RoundWon, 1),
        (GameEvent::Kill, 0),
        (GameEvent::BombExploded, 0),
    ] {
        let mut r = Run::new();
        r.event(event.clone());
        r.run(5000);
        let peak = r.out.iter().map(|o| o.1[channel]).max().unwrap();
        assert!(peak > 120, "{event:?} {peak}");
        assert_eq!(r.tick(), None, "{event:?}");
    }
    let mut r = Run::new();
    r.event(GameEvent::Achievement);
    assert!(r.run(2800).is_some());
    assert_eq!(r.run(300), None);
}

#[test]
fn damage_heal_and_death() {
    let mut r = Run::new();
    r.event(GameEvent::Health(Some(1.0)));
    r.event(GameEvent::Health(Some(0.7)));
    r.run(250);
    assert!(r.out.iter().any(|o| o.1[0] > 150));
    assert_eq!(r.run(1100), None);
    r.event(GameEvent::Health(Some(0.9)));
    r.out.clear();
    r.run(2500);
    assert!(r.out.iter().any(|o| o.1[1] > 100));
    r.event(GameEvent::Death);
    r.event(GameEvent::Health(Some(0.0)));
    let dim = r.run(4000).unwrap();
    assert!(dim[0] > 40 && dim[0] < 70 && dim[2] < 10, "{dim:?}");
    assert_eq!(r.run(8000), None);
}

#[test]
fn flash_outranks_low_health_and_stopping_clears_everything() {
    let mut r = Run::new();
    r.event(GameEvent::Health(Some(0.1)));
    r.run(3000);
    r.event(GameEvent::Flashed(1.0));
    assert!(r.run(250).unwrap().iter().all(|&c| c > 230));
    r.event(GameEvent::BombPlanted);
    r.event(GameEvent::Ambient([9, 9, 9]));
    r.event(GameEvent::GameStopped);
    assert_eq!(r.run(6000), None);
}

#[test]
fn disabled_and_zero_intensity_reactions_do_nothing() {
    let mut config = ReactorConfig::default();
    config.damage.enabled = false;
    config.low_health.enabled = false;
    config.heartbeat.enabled = false;
    config.kill.intensity = f32::NAN;
    let mut r = Run::with(config);
    r.event(GameEvent::Health(Some(1.0)));
    r.event(GameEvent::Health(Some(0.1)));
    assert_eq!(r.run(500), None);
    r.event(GameEvent::Kill);
    r.run(1000);
    assert!(r.out.iter().all(|o| o.1 == BASE));
    // A preview works for disabled reactions too.
    r.event(GameEvent::Test(Reaction::LowHealth));
    assert!(is_red(r.run(3500).unwrap()));
    assert_eq!(r.run(6000), None);
}

#[test]
fn every_test_trigger_shows_something_and_ends() {
    for reaction in Reaction::ALL {
        let mut r = Run::new();
        r.event(GameEvent::Test(reaction));
        r.run(2000);
        assert!(r.out.iter().any(|o| o.1 != BASE), "{reaction:?}");
        assert_eq!(r.run(12_000), None, "{reaction:?}");
    }
}

#[test]
fn steady_ambient_is_smooth_and_sleeps() {
    let mut config = ReactorConfig::default();
    config.ambient.enabled = true;
    let mut r = Run::with(config);
    r.event(GameEvent::Ambient([250, 10, 10]));
    assert!(r.run(100).unwrap()[0] < 120);
    assert_eq!(r.run(6000), Some([250, 10, 10]));
    assert_eq!(r.reactor.next_wake(), None);
    assert_eq!(r.run(1000), Some([250, 10, 10]));
}

#[test]
fn never_more_than_three_flashes_per_second() {
    let mut busiest = 0;
    // Every reaction, retriggered at many rates, over each other.
    let periods = [50, 100, 150, 200, 250, 350, 500, 700];
    for (period, strobe) in periods.iter().flat_map(|&p| [(p, false), (p, true)]) {
        let mut config = ReactorConfig {
            softness: 0.0,
            ..ReactorConfig::default()
        };
        config.ambient.enabled = true;
        config.ambient.intensity = 0.5;
        let mut r = Run::with(config);
        r.strobe = strobe;
        r.event(GameEvent::BombPlanted);
        for i in 0..(20_000 / period) {
            r.event(match i % 9 {
                0 => GameEvent::Flashed(1.0),
                1 => GameEvent::Health(Some(0.9)),
                2 => GameEvent::Death,
                3 => GameEvent::Kill,
                4 => GameEvent::Health(Some(0.1)),
                5 => GameEvent::Ambient([255; 3]),
                6 => GameEvent::Achievement,
                7 => GameEvent::Ambient([0; 3]),
                _ => GameEvent::BombPlanted,
            });
            r.run(period);
        }
        let worst = r.worst_transitions();
        assert!(worst <= MAX_TRANSITIONS, "period {period}: {worst}");
        busiest = busiest.max(worst);
    }
    assert!(busiest >= 2, "{busiest}");
}

#[test]
fn limiter_holds_a_strobe_and_lets_it_go_again() {
    let mut limiter = FlashLimiter::default();
    let start = Instant::now();
    limiter.commit([0; 3], start);
    let mut shown = [0; 3];
    let mut passed = vec![];
    for i in 1..=100u64 {
        let now = start + Duration::from_millis(i * 20);
        let color = if i % 2 == 1 { [255; 3] } else { [0; 3] };
        if limiter.allows(color, now) {
            limiter.commit(color, now);
            if color != shown {
                passed.push(i * 20);
            }
            shown = color;
        }
    }
    assert!(passed.len() > MAX_TRANSITIONS, "must recover");
    assert!(most_per_second(&passed) <= MAX_TRANSITIONS);
}

#[test]
fn bomb_pulse_accelerates_but_stays_capped() {
    let mut r = Run::new();
    r.event(GameEvent::GameStarted(GameInfo {
        exe: "cs2.exe".into(),
        name: "CS2".into(),
        process: Default::default(),
        known: false,
    }));
    r.event(GameEvent::BombPlanted);
    r.run(39_000);
    let peaks = |from: u64| {
        let reds: Vec<_> = r
            .out
            .iter()
            .filter(|o| (from..from + 5000).contains(&o.0))
            .map(|o| o.1[0])
            .collect();
        reds.windows(3)
            .filter(|w| w[0] < w[1] && w[1] >= w[2])
            .count()
    };
    let (early, late) = (peaks(1000), peaks(34_000));
    assert!(early <= 5 && (6..=9).contains(&late), "{early} {late}");
    r.event(GameEvent::BombDefused);
    assert_eq!(r.run(3000), None);
}

#[test]
fn a_wild_threshold_cannot_blacken_the_light_for_good() {
    let config: ReactorConfig = serde_json::from_str(r#"{"low_health_below":1e300}"#).unwrap();
    let mut r = Run::with(config);
    r.event(GameEvent::Health(Some(0.5)));
    r.run(1000);
    r.event(GameEvent::GameStopped);
    assert_eq!(r.run(6000), None);
}

/// Runs one event from a settled reactor. Gives the largest perceived change per 50 ms frame,
/// when the change is 90 % done and when the light is back at the base.
fn curve(softness: f32, event: GameEvent) -> (f32, u64, Option<u64>) {
    let mut r = Run::with(ReactorConfig {
        softness,
        ..ReactorConfig::default()
    });
    r.event(GameEvent::Health(Some(1.0)));
    r.tick();
    r.out.clear();
    r.event(event);
    r.run(8000);
    let values: Vec<_> = r.out.iter().map(|o| perceived(o.1)).collect();
    let away = |v: &[f32; 3]| lantern_flash::distance(*v, perceived(BASE));
    let peak = values.iter().map(away).fold(0.0, f32::max);
    let step = values
        .windows(2)
        .map(|w| lantern_flash::distance(w[0], w[1]))
        .fold(0.0, f32::max);
    let risen = values.iter().position(|v| away(v) >= peak * 0.9).unwrap();
    let last = values.iter().rposition(|v| away(v) > 0.0).unwrap();
    let back = (last + 1 < values.len()).then_some(last as u64 * 50);
    (step, risen as u64 * 50, back)
}

#[test]
fn reactions_rise_and_fall_softly_and_in_time() {
    let hit = || GameEvent::Health(Some(0.6));
    let cases = [
        // event, largest step, 90 % risen within, back between
        (hit(), 0.3, 150..=200, 1000..=1250),
        (GameEvent::Kill, 0.2, 200..=300, 1500..=1750),
        (GameEvent::Achievement, 0.15, 350..=500, 2600..=2950),
        (GameEvent::RoundWon, 0.12, 400..=600, 3000..=3450),
        (GameEvent::Flashed(1.0), 0.5, 50..=150, 1700..=2100),
    ];
    for (event, largest, rise, back) in cases {
        let (step, risen, end) = curve(0.5, event.clone());
        assert!(step < largest, "{event:?} steps {step}");
        assert!(rise.contains(&risen), "{event:?} rises in {risen} ms");
        assert!(back.contains(&end.unwrap()), "{event:?} ends at {end:?}");
    }
    // Low health has no end of its own.
    let (step, risen, end) = curve(0.5, GameEvent::Health(Some(0.3)));
    assert!(step < 0.35 && end.is_none(), "{step} {risen}");

    let ends = [0.0, 0.5, 1.0].map(|softness| curve(softness, hit()).2.unwrap());
    assert!(ends[0] < 650 && ends[2] > 2300, "{ends:?}");
    assert!(curve(0.0, GameEvent::Flashed(1.0)).2.unwrap() >= 1500);
}

#[test]
fn a_new_base_colour_below_a_reaction_does_not_jump() {
    let mut r = Run::new();
    r.event(GameEvent::RoundWon);
    r.run(800);
    let mut last = None;
    for _ in 0..10 {
        r.ms += 50;
        let next = perceived(r.reactor.tick([255, 0, 0], r.now()).unwrap());
        let step = last.map_or(0.0, |l| lantern_flash::distance(l, next));
        assert!(step < 0.1, "{step}");
        last = Some(next);
    }
}

#[test]
fn old_settings_get_the_default_softness() {
    let config: ReactorConfig = serde_json::from_str(r#"{"low_health_below":0.2}"#).unwrap();
    assert_eq!((config.softness, config.pace()), (0.5, 1.0));
    let wild = ReactorConfig {
        softness: f32::NAN,
        ..config
    };
    assert_eq!(wild.pace(), 1.0);
}

fn started(exe: &str) -> GameEvent {
    GameEvent::GameStarted(GameInfo {
        exe: exe.into(),
        name: String::new(),
        process: Default::default(),
        known: false,
    })
}

fn look(look: Look, agent: &str) -> ReactorConfig {
    ReactorConfig {
        valorant: ValorantConfig {
            look,
            agent: agent.into(),
        },
        ..ReactorConfig::default()
    }
}

#[test]
fn the_agent_light_drifts_below_the_reactions_only_in_valorant() {
    let mut r = Run::with(look(Look::Agent, "Jett"));
    r.event(started("cs2.exe"));
    assert_eq!(r.run(2000), None);
    r.event(started(valorant::EXE));
    let first = r.run(3000).unwrap();
    assert!(first[2] > 150 && first[2] > first[0], "{first:?}");
    let wait = r.reactor.next_wake().unwrap() - r.now();
    assert!(
        wait > Duration::from_millis(100),
        "a drift needs few steps: {wait:?}"
    );
    assert_ne!(r.run(12_000).unwrap(), first);
    let step = |w: &[(u64, [u8; 3])]| distance(perceived(w[0].1), perceived(w[1].1));
    assert!(r.out.windows(2).map(step).fold(0.0, f32::max) < 0.15);

    // Dimmer in a dark scene.
    let bright = r.run(50).unwrap();
    r.event(GameEvent::Ambient([0; 3]));
    let dark = r.run(4000).unwrap();
    assert!(dark.iter().max().unwrap() * 3 < *bright.iter().max().unwrap());

    r.event(GameEvent::Health(Some(1.0)));
    r.event(GameEvent::Health(Some(0.3)));
    let low = r.run(2500).unwrap();
    assert!(low[0] > 30 && low[0] > 2 * low[2], "{low:?}");
    assert_eq!(r.reactor.leading(), Some(Reaction::LowHealth));
    r.event(GameEvent::Health(Some(1.0)));
    r.run(6000);
    assert_eq!(r.reactor.leading(), Some(Reaction::Ambient));
    r.event(GameEvent::GameStopped);
    assert_eq!(r.run(6000), None, "the base look returns");
    assert_eq!(r.reactor.next_wake(), None);
}

#[test]
fn the_combat_light_is_dim_tightens_gently_and_sleeps() {
    let mut r = Run::with(look(Look::Combat, ""));
    r.event(started(valorant::EXE));
    r.event(GameEvent::Health(Some(1.0)));
    let calm = r.run(15_000).unwrap();
    assert!(calm.iter().all(|&c| c < 60), "{calm:?}");
    assert_eq!(r.reactor.next_wake(), None);
    r.event(GameEvent::Health(Some(0.5)));
    let tense = r.run(15_000).unwrap();
    assert!(tense[0] > calm[0] && tense[2] < calm[2], "{tense:?}");
    assert_eq!(r.reactor.leading(), Some(Reaction::Ambient));
    r.event(GameEvent::RoundWon);
    r.run(1000);
    assert_eq!(r.reactor.leading(), Some(Reaction::RoundWin));
}

#[test]
fn looks_change_without_a_jump_and_keep_the_flash_limit() {
    let mut config = look(Look::Screen, "Viper");
    config.ambient.enabled = true;
    config.ambient.intensity = 0.4;
    let mut r = Run::with(config.clone());
    r.event(started(valorant::EXE));
    r.event(GameEvent::Ambient([250, 250, 250]));
    r.run(5000);
    r.out.clear();
    for next in [Look::Agent, Look::Combat, Look::Screen] {
        config.valorant.look = next;
        r.reactor.set_config(config.clone(), r.now());
        r.run(5000);
    }
    let step = |w: &[(u64, [u8; 3])]| distance(perceived(w[0].1), perceived(w[1].1));
    let largest = r.out.windows(2).map(step).fold(0.0, f32::max);
    assert!(largest < 0.12, "{largest}");

    for kind in [Look::Agent, Look::Combat] {
        let mut r = Run::with(ReactorConfig {
            softness: 0.0,
            ..look(kind, "Neon")
        });
        r.event(started(valorant::EXE));
        for i in 0..200u64 {
            r.event(match i % 6 {
                0 => GameEvent::Ambient([255; 3]),
                1 => GameEvent::Health(Some(1.0)),
                2 => GameEvent::Kill,
                3 => GameEvent::Ambient([0; 3]),
                4 => GameEvent::Health(Some(0.1)),
                _ if i % 12 == 5 => GameEvent::UltimateReady,
                _ => GameEvent::MatchLost,
            });
            r.event(GameEvent::BuyPhase(i % 4 < 2));
            r.run(100 + i % 4 * 50);
        }
        assert!(r.worst_transitions() <= MAX_TRANSITIONS);
    }
}

#[test]
fn old_settings_keep_the_screen_colour_in_valorant() {
    let mut old = serde_json::to_value(ReactorConfig::default()).unwrap();
    old.as_object_mut().unwrap().remove("valorant");
    let config: ReactorConfig = serde_json::from_value(old).unwrap();
    assert_eq!(config.valorant.look, Look::Screen);
    let mut r = Run::with(config);
    r.event(started(valorant::EXE));
    r.event(GameEvent::Ambient([250, 10, 10]));
    assert_eq!(r.run(1000), None, "the screen colour is off by default");
}

#[test]
fn the_buy_phase_calms_the_base_light_and_a_lost_match_fades_slowly() {
    let mut r = Run::with(look(Look::Combat, ""));
    r.event(started(valorant::EXE));
    let usual = r.run(8000).unwrap();
    r.event(GameEvent::BuyPhase(true));
    let calm = r.run(8000).unwrap();
    assert!(calm[2] < usual[2] / 2, "{calm:?} {usual:?}");
    r.event(GameEvent::BuyPhase(false));
    assert_eq!(r.run(8000), Some(usual));

    let length = |event: GameEvent| {
        let mut r = Run::new();
        r.event(event);
        (0..400).take_while(|_| r.tick().is_some()).count() * 50
    };
    let (round, whole) = (length(GameEvent::RoundLost), length(GameEvent::MatchLost));
    assert!((3000..4000).contains(&round) && (7000..10_000).contains(&whole));
    let mut config = ReactorConfig::default();
    config.round_loss.enabled = false;
    let mut r = Run::with(config);
    r.event(GameEvent::MatchLost);
    assert_eq!(r.tick(), None);
}

/// The screen light settled on `from`, then shown `to` for `ms`: what is left of the way, as a
/// share of it in perceived lightness.
fn left_of_the_way(from: [u8; 3], to: [u8; 3], ms: u64) -> f32 {
    let mut config = ReactorConfig::default();
    config.ambient.enabled = true;
    let mut r = Run::with(config);
    r.event(GameEvent::Ambient(from));
    r.run(5000);
    r.event(GameEvent::Ambient(to));
    // The first tick is one frame after the cut.
    let shown = r.run(ms).unwrap();
    distance(perceived(shown), perceived(to)) / distance(perceived(from), perceived(to))
}

#[test]
fn a_scene_cut_settles_quickly_and_a_drift_stays_calm() {
    let cut = left_of_the_way([0, 40, 255], [255, 90, 0], 500);
    assert!(cut < 0.1, "{cut}");
    let drift = left_of_the_way([200, 120, 60], [200, 132, 60], 500);
    assert!(drift > 0.2, "{drift}");
}

#[test]
fn a_cut_slows_down_evenly_and_then_the_light_sleeps() {
    let mut config = ReactorConfig::default();
    config.ambient.enabled = true;
    let mut r = Run::with(config);
    r.event(GameEvent::Ambient([20, 20, 20]));
    r.run(5000);
    r.event(GameEvent::Ambient([250, 250, 250]));
    let levels: Vec<f32> = (0..40).map(|_| perceived(r.tick().unwrap())[0]).collect();
    let steps: Vec<f32> = levels.windows(2).map(|w| w[1] - w[0]).collect();
    // Rounding to whole levels of the strip moves a step by a little.
    assert!(steps.windows(2).all(|w| w[1] <= w[0] + 0.01), "{steps:?}");
    assert_eq!(r.reactor.next_wake(), None);
    // Noise around a still picture stays as small as it is.
    for i in 0..40 {
        r.event(GameEvent::Ambient([250 - i % 2 * 3; 3]));
        assert!(r.tick().unwrap()[0] >= 247);
    }
}

#[test]
fn a_game_that_stops_lets_its_reactions_fade_out_quickly() {
    for event in [GameEvent::GameStopped, started("other.exe")] {
        let mut r = Run::new();
        r.event(GameEvent::MatchLost);
        r.run(2000).unwrap();
        r.event(event.clone());
        r.out.drain(..r.out.len() - 1);
        assert_eq!(r.run(800), None, "{event:?}");
        let step = |w: &[(u64, [u8; 3])]| distance(perceived(w[0].1), perceived(w[1].1));
        let largest = r.out.windows(2).map(step).fold(0.0, f32::max);
        assert!(largest < 0.2, "no jump: {largest}");
        assert_eq!(r.reactor.next_wake(), None);
    }
}
