//! Turns game events into an overlay colour. Pure: time and base colour come from the caller.
//!
//! The times of every reaction are decided here, and colours are mixed in perceived lightness. The
//! light engine only adds its short frame smoothing.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use lantern_flash::{FlashLimiter, Glide, distance, light, perceived};
use serde::{Deserialize, Serialize};

use crate::GameEvent;
use crate::valorant::{self, Look, ValorantConfig};

/// Twice the frame rate of the light, so that its frames never repeat an old colour.
const TICK: Duration = Duration::from_millis(25);
/// Enough for a colour that drifts for many seconds.
const DRIFT_TICK: Duration = Duration::from_millis(200);
/// Shorter rises look like a switch. This is also what a flashbang gets.
const MIN_ATTACK: f32 = 0.12;
/// How fast the colour below the reactions follows, for example when the music stops.
const BASE_RATE: f32 = 13.0;
/// Time constants of the colour below the reactions.
const AMBIENT_FADE: f32 = 0.4;
/// The screen colour follows a cut this fast, so that it settles in about 0.4 s. From the small
/// to the large end of `CUT`, in perceived light still to go, a change counts more as a cut.
const CUT_FADE: f32 = 0.1;
const CUT: (f32, f32) = (0.05, 0.25);
const AGENT_FADE: f32 = 0.6;
const COMBAT_FADE: f32 = 1.5;
/// A drifting colour is never reached, only followed this closely.
const AGENT_NEAR: f32 = 0.15;
/// How long the reactions of a game that stopped or gave way take to go.
const LEAVE: f32 = 0.4;
/// The end of a match is the slow version of the end of a round.
const MATCH_STRETCH: f32 = 2.5;
/// Level of the light below the reactions while weapons are bought.
const CALM_LEVEL: f32 = 0.65;
const DEATH_FOR: Duration = Duration::from_secs(6);
const TEST_FOR: Duration = Duration::from_secs(4);
/// The CS2 bomb timer is 40 s; the pulse ends on its own if no follow-up event arrives.
const BOMB_FUSE: f32 = 40.0;
const BOMB_MAX: Duration = Duration::from_secs(45);
/// Low health ends this far above the threshold, so regeneration around it does not flicker.
const LOW_HYSTERESIS: f32 = 0.05;
/// Health steps smaller than this are regeneration or reading noise.
const HEALTH_STEP: f32 = 0.04;
/// Health below this share of the low-health threshold beats, until it is this much above it.
const BEAT_BELOW: f32 = 0.5;
const BEAT_HYSTERESIS: f32 = 0.02;
/// Seconds from one double beat to the next, at the threshold and near death: the heart tires.
const BEAT_PERIOD: (f32, f32) = (1.3, 1.9);
/// Strength of the beats near death, in perceived light (about 45 % of the brightness).
const DYING_STRENGTH: f32 = 0.7;
/// The second beat weakens with this power of the strength, so it fades before the first.
const DUB_WEAKENS: f32 = 1.5;
/// Entering the beat or a new hit in it races the heart at full strength for this long. Two
/// beats in 0.85 s keep any second at three flashes or fewer.
const RUSH_FOR: f32 = 3.0;
const RUSH_PERIOD: f32 = 0.85;
/// When each beat starts in seconds, and how strong it is.
const BEATS: [(f32, f32); 2] = [(0.0, 1.0), (0.25, 0.75)];
const BEAT_RISE: f32 = 0.08;
const BEAT_HOLD: f32 = 0.07;
/// How long the first and the second beat take to go dark.
const BEAT_FALL: [f32; 2] = [0.1, 0.26];
/// How fast the beat takes over from the light before it. The softness does not change it.
const BEAT_FADE: f32 = 0.3;
/// Severity used when only the heuristic cue is known.
const CUE_SEVERITY: f32 = 0.5;

/// Every reaction, ordered from lowest to highest priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reaction {
    Ambient,
    LowHealth,
    Heartbeat,
    Ultimate,
    RoundWin,
    RoundLoss,
    Bomb,
    Heal,
    Kill,
    Damage,
    Achievement,
    Death,
    Flash,
}

impl Reaction {
    pub const ALL: [Reaction; 13] = [
        Reaction::Ambient,
        Reaction::LowHealth,
        Reaction::Heartbeat,
        Reaction::Ultimate,
        Reaction::RoundWin,
        Reaction::RoundLoss,
        Reaction::Bomb,
        Reaction::Heal,
        Reaction::Kill,
        Reaction::Damage,
        Reaction::Achievement,
        Reaction::Death,
        Reaction::Flash,
    ];

    /// Attack, hold and release in seconds of the one-shot part. `pace` is 1 at the default
    /// softness.
    fn envelope(self, pace: f32) -> (f32, f32, f32) {
        let (attack, hold, release) = match self {
            Reaction::Damage => (0.2, 0.1, 0.9),
            Reaction::Kill => (0.3, 0.2, 1.2),
            Reaction::Heal => (0.5, 0.3, 1.3),
            Reaction::Achievement => (0.5, 0.8, 1.6),
            Reaction::Ultimate => (0.8, 0.6, 1.8),
            Reaction::RoundWin | Reaction::RoundLoss => (0.6, 1.2, 1.6),
            // Bright light in the eyes comes at once at any softness, but never leaves abruptly.
            Reaction::Flash => return (MIN_ATTACK, 0.15, 1.8 * pace.max(1.0)),
            // Explosion.
            Reaction::Bomb => (0.2, 0.3, 1.6),
            Reaction::Ambient | Reaction::LowHealth | Reaction::Heartbeat | Reaction::Death => {
                return (0.0, 0.0, 0.0);
            }
        };
        ((attack * pace).max(MIN_ATTACK), hold, release * pace)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReactionConfig {
    pub enabled: bool,
    /// Not used by `ambient`, which takes its colour from the screen.
    pub color: [u8; 3],
    /// How strongly the reaction covers the base colour, `0.0..=1.0`.
    pub intensity: f32,
}

impl Default for ReactionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            color: [255; 3],
            intensity: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReactorConfig {
    /// How slowly reactions come and go, `0.0..=1.0`.
    pub softness: f32,
    /// Health fraction at which the low-health light starts.
    pub low_health_below: f32,
    pub ambient: ReactionConfig,
    pub low_health: ReactionConfig,
    /// Takes the place of `low_health` when very little health is left.
    pub heartbeat: ReactionConfig,
    pub ultimate: ReactionConfig,
    pub round_win: ReactionConfig,
    pub round_loss: ReactionConfig,
    pub bomb: ReactionConfig,
    pub heal: ReactionConfig,
    pub kill: ReactionConfig,
    pub damage: ReactionConfig,
    pub achievement: ReactionConfig,
    pub death: ReactionConfig,
    pub flash: ReactionConfig,
    /// What the light does below the reactions in Valorant.
    pub valorant: ValorantConfig,
}

impl Default for ReactorConfig {
    fn default() -> Self {
        let on = |color, intensity| ReactionConfig {
            enabled: true,
            color,
            intensity,
        };
        Self {
            softness: 0.5,
            low_health_below: 0.35,
            ambient: ReactionConfig {
                enabled: false,
                ..ReactionConfig::default()
            },
            low_health: on([180, 0, 0], 1.0),
            heartbeat: on([210, 0, 0], 1.0),
            ultimate: on([40, 210, 170], 0.7),
            round_win: on([40, 200, 90], 0.8),
            round_loss: on([60, 50, 150], 0.7),
            bomb: on([255, 90, 0], 0.85),
            heal: on([30, 210, 80], 0.6),
            kill: on([255, 170, 60], 0.6),
            damage: on([255, 0, 0], 0.9),
            achievement: on([255, 180, 30], 1.0),
            death: on([60, 0, 0], 1.0),
            flash: on([255, 255, 255], 1.0),
            valorant: ValorantConfig::default(),
        }
    }
}

impl ReactorConfig {
    /// Multiplies the times of the reactions: 0.4 at 0, 1 in the middle, 2.5 at 1.
    fn pace(&self) -> f32 {
        let softness = if self.softness.is_finite() {
            self.softness.clamp(0.0, 1.0)
        } else {
            0.5
        };
        0.4 * 6.25f32.powf(softness)
    }

    pub fn get(&self, reaction: Reaction) -> &ReactionConfig {
        match reaction {
            Reaction::Ambient => &self.ambient,
            Reaction::LowHealth => &self.low_health,
            Reaction::Heartbeat => &self.heartbeat,
            Reaction::Ultimate => &self.ultimate,
            Reaction::RoundWin => &self.round_win,
            Reaction::RoundLoss => &self.round_loss,
            Reaction::Bomb => &self.bomb,
            Reaction::Heal => &self.heal,
            Reaction::Kill => &self.kill,
            Reaction::Damage => &self.damage,
            Reaction::Achievement => &self.achievement,
            Reaction::Death => &self.death,
            Reaction::Flash => &self.flash,
        }
    }
}

type Rgb = [f32; 3];

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// How strong the light of a heartbeat is this many seconds after it began: lub, dub, rest.
/// `strength` weakens both beats, the second one more.
fn beat(t: f32, strength: f32) -> f32 {
    let level = |(((start, peak), fall), weaken): (((f32, f32), f32), f32)| {
        let t = t - start;
        let end = BEAT_RISE + BEAT_HOLD;
        peak * weaken * ease(t / BEAT_RISE) * (1.0 - ease((t - end) / fall))
    };
    BEATS
        .into_iter()
        .zip(BEAT_FALL)
        .zip([strength, strength.powf(DUB_WEAKENS)])
        .map(level)
        .fold(0.0, f32::max)
}

/// A level that moves towards its target without jumps.
#[derive(Debug, Default, Clone, Copy)]
struct Follow(f32);

impl Follow {
    fn step(&mut self, target: f32, tau: f32, dt: f32) {
        self.0 += (target - self.0) * (1.0 - (-dt / tau).exp());
        if (target - self.0).abs() < 0.004 {
            self.0 = target;
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Pulse {
    start: Instant,
    from: f32,
    peak: f32,
    /// How many times longer than usual it lasts.
    stretch: f32,
    /// When its game went, and its level then.
    left: Option<(Instant, f32)>,
}

impl Pulse {
    /// `None` once the pulse is over.
    fn level(&self, (attack, hold, release): (f32, f32, f32), now: Instant) -> Option<f32> {
        if let Some((at, from)) = self.left {
            let t = now.saturating_duration_since(at).as_secs_f32() / LEAVE;
            return (t < 1.0).then(|| from * (1.0 - ease(t)));
        }
        let [attack, hold, release] = [attack, hold, release].map(|t| t * self.stretch);
        let t = now.saturating_duration_since(self.start).as_secs_f32();
        if t < attack {
            Some(self.from + (self.peak - self.from) * ease(t / attack))
        } else if t < attack + hold {
            Some(self.peak)
        } else if t < attack + hold + release {
            Some(self.peak * (1.0 - ease((t - attack - hold) / release)))
        } else {
            None
        }
    }
}

#[derive(Debug)]
pub struct Reactor {
    config: ReactorConfig,
    base: Glide<3>,
    health: Option<f32>,
    cue: bool,
    low: bool,
    dead_until: Option<Instant>,
    /// The last value before death does not count any more. The next one read does.
    died: bool,
    bomb_since: Option<Instant>,
    ambient_target: Option<[u8; 3]>,
    ambient_color: Rgb,
    /// The look and whether it was dimmed for buying, at the last tick.
    looked: (Look, bool),
    /// That just changed, which is no scene cut and stays slow.
    turning: bool,
    valorant: bool,
    /// Weapons are being bought.
    calm: bool,
    /// When the colours of an agent began to drift.
    drift_since: Option<Instant>,
    pulses: [Option<Pulse>; Reaction::ALL.len()],
    tests: [Option<Instant>; Reaction::ALL.len()],
    ambient_level: Follow,
    low_level: Follow,
    severity: Follow,
    breath: f32,
    beating: bool,
    beat_level: Follow,
    /// Seconds since the last double beat began.
    beat_at: f32,
    beat_light: f32,
    /// Strength of the current double beat, fixed while it beats.
    beat_strength: f32,
    /// Seconds of adrenaline left.
    rush: f32,
    bomb_level: Follow,
    bomb_phase: f32,
    death_level: Follow,
    limiter: FlashLimiter,
    /// How often the limiter had to hold a colour back.
    #[cfg(test)]
    held: usize,
    shown: Option<[u8; 3]>,
    last_tick: Option<Instant>,
    wake: Option<Instant>,
    leading: Option<Reaction>,
}

impl Reactor {
    pub fn new(config: ReactorConfig) -> Self {
        Self {
            config,
            base: Glide::new([0.0; 3]),
            health: None,
            cue: false,
            low: false,
            dead_until: None,
            died: false,
            bomb_since: None,
            ambient_target: None,
            ambient_color: [0.0; 3],
            looked: (Look::Screen, false),
            turning: false,
            valorant: false,
            calm: false,
            drift_since: None,
            pulses: Default::default(),
            tests: Default::default(),
            ambient_level: Follow::default(),
            low_level: Follow::default(),
            severity: Follow::default(),
            breath: 0.0,
            beating: false,
            beat_level: Follow::default(),
            beat_at: 0.0,
            beat_light: 0.0,
            beat_strength: 1.0,
            rush: 0.0,
            bomb_level: Follow::default(),
            bomb_phase: 0.0,
            death_level: Follow::default(),
            limiter: FlashLimiter::default(),
            #[cfg(test)]
            held: 0,
            shown: None,
            last_tick: None,
            wake: None,
            leading: None,
        }
    }

    pub fn set_config(&mut self, config: ReactorConfig, now: Instant) {
        self.config = config;
        self.update_low();
        self.wake = Some(now);
    }

    /// When [`Reactor::tick`] must run next. `None` means the overlay stays as it is until the
    /// next event, configuration change or base colour change, so the caller can sleep.
    pub fn next_wake(&self) -> Option<Instant> {
        self.wake
    }

    /// The topmost reaction that coloured the last tick.
    pub fn leading(&self) -> Option<Reaction> {
        self.leading
    }

    pub fn event(&mut self, event: &GameEvent, now: Instant) {
        match event {
            GameEvent::GameStarted(_) | GameEvent::GameStopped => {
                self.valorant =
                    matches!(event, GameEvent::GameStarted(info) if info.exe == valorant::EXE);
                self.calm = false;
                self.health = None;
                self.cue = false;
                self.dead_until = None;
                self.died = false;
                self.bomb_since = None;
                self.ambient_target = None;
                let pace = self.config.pace();
                for reaction in Reaction::ALL {
                    let slot = &mut self.pulses[reaction as usize];
                    if let Some(pulse) = slot.as_mut().filter(|p| p.left.is_none()) {
                        let level = pulse.level(reaction.envelope(pace), now);
                        pulse.left = level.map(|level| (now, level));
                    }
                }
            }
            GameEvent::Health(health) => {
                let health = health.filter(|h| h.is_finite()).map(|h| h.clamp(0.0, 1.0));
                if let (Some(old), Some(new)) = (self.health, health) {
                    let lost = old - new;
                    if lost >= HEALTH_STEP {
                        self.pulse(Reaction::Damage, 0.45 + lost * 1.5, now);
                        if self.beating {
                            self.rush = RUSH_FOR;
                        }
                    } else if lost <= -HEALTH_STEP && old > 0.0 {
                        self.pulse(Reaction::Heal, 1.0, now);
                    }
                }
                if health.is_some_and(|h| h > 0.0) {
                    self.dead_until = None;
                    self.died = false;
                }
                self.health = health;
            }
            GameEvent::LowHealthCue(on) => self.cue = *on,
            GameEvent::Flashed(strength) => self.pulse(Reaction::Flash, *strength, now),
            GameEvent::Kill => self.pulse(Reaction::Kill, 1.0, now),
            GameEvent::BombPlanted => self.bomb_since = Some(now),
            GameEvent::BombDefused => self.bomb_since = None,
            GameEvent::BombExploded => {
                self.bomb_since = None;
                self.pulse(Reaction::Bomb, 1.0, now);
            }
            GameEvent::RoundWon => {
                self.bomb_since = None;
                self.pulse(Reaction::RoundWin, 1.0, now);
            }
            GameEvent::RoundLost => {
                self.bomb_since = None;
                self.pulse(Reaction::RoundLoss, 1.0, now);
            }
            GameEvent::Death => {
                self.dead_until = Some(now + DEATH_FOR);
                self.died = true;
            }
            GameEvent::UltimateReady => self.pulse(Reaction::Ultimate, 1.0, now),
            GameEvent::BuyPhase(on) => self.calm = *on,
            GameEvent::MatchLost if self.config.round_loss.enabled => {
                self.start_pulse(Reaction::RoundLoss, 1.0, MATCH_STRETCH, now);
            }
            GameEvent::MatchLost => {}
            GameEvent::Achievement => self.pulse(Reaction::Achievement, 1.0, now),
            GameEvent::Ambient(color) => self.ambient_target = Some(*color),
            GameEvent::Test(reaction) => match reaction {
                Reaction::Heartbeat => {
                    self.tests[*reaction as usize] = Some(now + TEST_FOR);
                    self.rush = RUSH_FOR;
                }
                Reaction::Ambient | Reaction::LowHealth | Reaction::Bomb | Reaction::Death => {
                    self.tests[*reaction as usize] = Some(now + TEST_FOR);
                }
                other => self.start_pulse(*other, 1.0, 1.0, now),
            },
        }
        self.update_low();
        self.wake = Some(now);
    }

    fn update_low(&mut self) {
        let margin = if self.low { LOW_HYSTERESIS } else { 0.0 };
        self.low = !self.died
            && match self.health {
                Some(h) => h > 0.0 && h <= self.config.low_health_below + margin,
                None => self.cue,
            };
        let was = self.beating;
        let margin = if was { BEAT_HYSTERESIS } else { 0.0 };
        let limit = self.config.low_health_below * BEAT_BELOW + margin;
        self.beating = !self.died && self.health.is_some_and(|h| h > 0.0 && h <= limit);
        if self.beating && !was {
            self.rush = RUSH_FOR;
        }
    }

    fn pulse(&mut self, reaction: Reaction, peak: f32, now: Instant) {
        if self.config.get(reaction).enabled {
            self.start_pulse(reaction, peak, 1.0, now);
        }
    }

    fn start_pulse(&mut self, reaction: Reaction, peak: f32, stretch: f32, now: Instant) {
        // Retriggering continues from the current level, so rapid hits do not strobe.
        let envelope = reaction.envelope(self.config.pace());
        let slot = &mut self.pulses[reaction as usize];
        let from = slot.and_then(|p| p.level(envelope, now)).unwrap_or(0.0);
        let peak = if peak.is_finite() {
            peak.clamp(0.0, 1.0)
        } else {
            0.0
        };
        *slot = Some(Pulse {
            start: now,
            from,
            peak: peak.max(from),
            stretch,
            left: None,
        });
    }

    /// The colour to show instead of `base`, or `None` when nothing is active and the light
    /// is already back at `base`.
    pub fn tick(&mut self, base: [u8; 3], now: Instant) -> Option<[u8; 3]> {
        // After an idle pause the first step must stay small.
        let dt = self.last_tick.map_or(0.0, |t| {
            now.saturating_duration_since(t).as_secs_f32().min(0.1)
        });
        self.last_tick = Some(now);

        let pace = self.config.pace();
        let mut color = perceived(base);
        if self.shown.is_none() {
            self.base = Glide::new(color);
        } else {
            self.base.step(color, BASE_RATE, dt);
            color = self.base.at;
        }
        let mut active = false;
        let mut animating = false;
        self.leading = None;
        for reaction in Reaction::ALL {
            let expiry = &mut self.tests[reaction as usize];
            *expiry = expiry.filter(|&t| now < t);
            let testing = expiry.is_some();
            let cfg = *self.config.get(reaction);
            let on = cfg.enabled || testing;
            let own = perceived(cfg.color);
            let intensity = if cfg.intensity.is_finite() {
                cfg.intensity.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (layer, mut alpha, moving) = match reaction {
                Reaction::Ambient => self.ambient(on, testing, intensity, now, dt, pace),
                Reaction::LowHealth => self.low_health(own, on, testing, dt, pace),
                Reaction::Heartbeat => self.heartbeat(own, on, testing, dt),
                Reaction::Bomb => self.bomb(own, on, testing, now, dt, pace),
                Reaction::Death => {
                    self.dead_until = self.dead_until.filter(|&t| now < t);
                    let dead = on && (testing || self.dead_until.is_some());
                    self.death_level.step(f32::from(dead), 0.5 * pace, dt);
                    let level = self.death_level.0;
                    (own, level, dead || level > 0.0)
                }
                _ => (own, 0.0, false),
            };
            animating |= moving || testing;
            active |= moving || alpha > 0.0;
            let slot = &mut self.pulses[reaction as usize];
            let level = slot.and_then(|p| p.level(reaction.envelope(pace), now));
            *slot = slot.filter(|_| level.is_some());
            if let Some(level) = level {
                alpha = alpha.max(level);
                (active, animating) = (true, true);
            }
            // The lowest layer has its intensity in its level already.
            if reaction != Reaction::Ambient {
                alpha *= intensity;
            }
            if alpha > 0.02 {
                self.leading = Some(reaction);
            }
            color = mix(color, layer, alpha);
        }

        if !active {
            // The light engine fades to the base from whatever is shown.
            (self.shown, self.wake) = (None, None);
            return None;
        }
        if self.shown.is_none() {
            // The limiter has not seen the base colour while the overlay was off.
            self.limiter.commit(base, now);
        }
        let wanted = light(color);
        let allowed = self.limiter.allows(wanted, now);
        if allowed {
            self.limiter.commit(wanted, now);
        }
        #[cfg(test)]
        {
            self.held += usize::from(!allowed);
        }
        let out = if allowed {
            wanted
        } else {
            self.shown.unwrap_or(base)
        };
        self.shown = Some(out);
        let moving = animating || !allowed || self.base != Glide::new(perceived(base));
        self.wake = if moving {
            Some(now + TICK)
        } else {
            self.drift_since.map(|_| now + DRIFT_TICK)
        };
        self.shown
    }

    // The layers below return their colour, their opacity and whether they still move.

    /// The colour of the screen, or the look chosen for Valorant.
    fn ambient(
        &mut self,
        on: bool,
        testing: bool,
        intensity: f32,
        now: Instant,
        dt: f32,
        pace: f32,
    ) -> (Rgb, f32, bool) {
        let own = match self.config.valorant.look {
            look if self.valorant && !testing => look,
            _ => Look::Screen,
        };
        if (own, self.calm) != self.looked {
            (self.looked, self.turning) = ((own, self.calm), true);
        }
        if own != Look::Agent {
            self.drift_since = None;
        }
        let (target, full) = match own {
            Look::Screen if testing => (Some(perceived([0, 120, 255])), intensity),
            Look::Screen => {
                let source = self.ambient_target.filter(|_| on);
                (source.map(perceived), intensity)
            }
            Look::Agent => {
                let since = *self.drift_since.get_or_insert(now);
                let seconds = now.saturating_duration_since(since).as_secs_f32();
                let name = &self.config.valorant.agent;
                let light = valorant::agent_light(name, seconds, self.ambient_target);
                (Some(light), 1.0)
            }
            Look::Combat => (Some(valorant::combat_light(self.health)), 1.0),
        };
        let target = target.map(|c| {
            if self.calm {
                c.map(|v| v * CALM_LEVEL)
            } else {
                c
            }
        });
        let (fade, near) = match own {
            Look::Screen => {
                // By what is left of the way, so the speed never jumps while it slows down.
                let left = target.map_or(0.0, |goal| distance(goal, self.ambient_color));
                self.turning &= left > CUT.0;
                let cut = if self.turning {
                    0.0
                } else {
                    ((left - CUT.0) / (CUT.1 - CUT.0)).clamp(0.0, 1.0)
                };
                let fade = AMBIENT_FADE + (CUT_FADE - AMBIENT_FADE) * cut;
                (fade * pace, 0.002)
            }
            Look::Agent => (AGENT_FADE, AGENT_NEAR),
            Look::Combat => (COMBAT_FADE * pace, 0.002),
        };
        let mut arrived = true;
        if let Some(goal) = target {
            if self.ambient_level.0 == 0.0 {
                self.ambient_color = goal;
            }
            let moved = mix(self.ambient_color, goal, 1.0 - (-dt / fade).exp());
            arrived = distance(goal, moved) < near;
            let snap = arrived && own != Look::Agent;
            self.ambient_color = if snap { goal } else { moved };
        }
        let level = if target.is_some() { full } else { 0.0 };
        self.ambient_level.step(level, AMBIENT_FADE * pace, dt);
        let settled = self.ambient_level.0 == level && arrived;
        (self.ambient_color, self.ambient_level.0, !settled)
    }

    fn low_health(
        &mut self,
        color: Rgb,
        on: bool,
        testing: bool,
        dt: f32,
        pace: f32,
    ) -> (Rgb, f32, bool) {
        let low = on && (testing || self.low);
        if low {
            let limit = self.config.low_health_below.clamp(0.01, 1.0);
            let severity = match self.health.filter(|_| !testing) {
                Some(h) => ((limit - h) / limit).clamp(0.0, 1.0),
                None => CUE_SEVERITY,
            };
            self.severity.step(severity, 0.6 * pace, dt);
        }
        let severity = self.severity.0;
        let target = if low { 0.55 + 0.45 * severity } else { 0.0 };
        self.low_level.step(target, 0.35 * pace, dt);
        if self.low_level.0 == 0.0 {
            self.breath = 0.0;
        }
        self.breath = (self.breath + dt * (0.15 + 0.4 * severity)).fract();
        let dim = 0.35 * (0.5 - 0.5 * (self.breath * TAU).cos());
        let level = self.low_level.0;
        (color.map(|c| c * (1.0 - dim)), level, low || level > 0.0)
    }

    fn heartbeat(&mut self, color: Rgb, on: bool, testing: bool, dt: f32) -> (Rgb, f32, bool) {
        let alive = on && (testing || self.beating);
        let limit = (self.config.low_health_below * BEAT_BELOW).clamp(0.01, 1.0);
        let danger = match self.health.filter(|_| !testing) {
            Some(h) => (1.0 - h / limit).clamp(0.0, 1.0),
            None => CUE_SEVERITY,
        };
        self.rush = (self.rush - dt).max(0.0);
        let (calm, dying) = BEAT_PERIOD;
        let (period, strength) = if self.rush > 0.0 {
            (RUSH_PERIOD, 1.0)
        } else {
            let weaker = 1.0 - (1.0 - DYING_STRENGTH) * danger;
            (calm + (dying - calm) * danger, weaker)
        };
        if alive && self.beat_level.0 == 0.0 {
            // The light before it goes dark first.
            (self.beat_at, self.beat_light) = (-2.0 * BEAT_FADE, 0.0);
            self.beat_strength = strength;
        }
        self.beat_level.step(f32::from(alive), BEAT_FADE, dt);
        self.beat_at += dt;
        if alive {
            // A new period or strength waits for the next double beat, so none is cut.
            if self.beat_at >= period {
                (self.beat_at, self.beat_strength) = (0.0, strength);
            }
            self.beat_light = beat(self.beat_at, self.beat_strength);
        } else {
            // What has begun falls at once, so the light below cannot lift a held beat.
            let fall = beat(self.beat_at, self.beat_strength);
            self.beat_light = self.beat_light.min(fall) * (-dt / BEAT_FALL[0]).exp();
        }
        let level = self.beat_level.0;
        let light = color.map(|c| c * self.beat_light);
        (light, level, alive || level > 0.0)
    }

    fn bomb(
        &mut self,
        color: Rgb,
        on: bool,
        testing: bool,
        now: Instant,
        dt: f32,
        pace: f32,
    ) -> (Rgb, f32, bool) {
        let since = |t: Instant| now.saturating_duration_since(t);
        self.bomb_since = self.bomb_since.filter(|&t| since(t) < BOMB_MAX);
        let ticking = on && (testing || self.bomb_since.is_some());
        self.bomb_level.step(f32::from(ticking), 0.4 * pace, dt);
        if self.bomb_level.0 == 0.0 {
            self.bomb_phase = 0.0;
        }
        let elapsed = self.bomb_since.map_or(0.0, |t| since(t).as_secs_f32());
        let hz = 0.8 + 0.8 * (elapsed / BOMB_FUSE).min(1.0);
        self.bomb_phase = (self.bomb_phase + dt * hz).fract();
        let wave = 0.5 - 0.5 * (self.bomb_phase * TAU).cos();
        let level = self.bomb_level.0;
        (color, wave * level, ticking || level > 0.0)
    }
}

#[cfg(test)]
mod tests;
