//! The one place where everything the strip shows is smoothed and flash-limited.
//!
//! Where each time constant lives: the audio mapper times swells and the game reactor times
//! reactions, so a live source is followed here within 25 to 50 ms, only to even out its samples. This
//! stage times what no source can: new solid colours, changes of source, power and effects.
//! Colours and brightness move in perceived lightness, so fades look even down to black.

use std::time::{Duration, Instant};

use lantern_flash::{FlashLimiter, Glide, distance, light, perceived};

use crate::{
    action::effect_swatch,
    color::Rgb,
    engine::OverlaySource,
    link::WRITE_GAP,
    protocol::{Frame, HardwareEffect},
};

/// Writes without response can be lost in the air, so a steady streamed colour is repeated.
const REFRESH: Duration = Duration::from_secs(1);
// Rates of `Glide`: the lag is 2 / rate seconds, 95 % of a step takes 4.7 / rate.
/// Samples of a moving source.
const LIVE: f32 = 40.0;
/// Music is shaped in time by its mapper. Here it only lags by half a frame, so beats stay beats.
const AUDIO: f32 = 80.0;
/// A picked colour: 150 ms behind a dragged finger, settled in about 0.4 s.
const QUICK: f32 = 13.3;
/// A change of source starts this slowly and reaches the normal rate after `SOFTEN`.
const SOFT: f32 = 6.0;
const SOFTEN: f32 = 0.8;
const BLACK: [f32; 3] = [0.0; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Solid,
    /// A software effect.
    Animation,
    Overlay(OverlaySource),
}

/// What the strip should show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Look {
    /// Nothing was asked for yet, so the colour is left alone.
    Unknown,
    Off,
    Color(Rgb, Source),
    Effect(&'static HardwareEffect, u8),
}

/// What the strip shows as far as this app knows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Strip {
    Unknown,
    Off,
    Color,
    Effect(&'static HardwareEffect),
}

pub(crate) struct Output {
    strip: Strip,
    color: Glide<3>,
    /// `None` until a brightness is known. Effects can only be faded with it.
    level: Option<Glide<1>>,
    level_goal: Option<u8>,
    source: Option<(Source, [f32; 3])>,
    /// When the last soft change began.
    softened: Option<Instant>,
    sent: Option<(Rgb, Instant)>,
    /// The solid colour or effect was sent as the final one.
    sealed: bool,
    sent_level: Option<u8>,
    limiter: FlashLimiter,
    last_frame: Option<Instant>,
    /// When [`Output::poll`] has work again.
    pub next: Option<Instant>,
    /// Nothing is left to fade.
    pub resting: bool,
    /// Skips the soft start, because the app is closing.
    pub hurry: bool,
    /// A strip is being measured, which also sets the brightness.
    measuring: bool,
}

fn to_level(percent: u8) -> [f32; 1] {
    let [level, ..] = perceived([(f32::from(percent.min(100)) * 2.55).round() as u8; 3]);
    [level]
}

fn to_percent(level: [f32; 1]) -> u8 {
    let [value, ..] = light([level[0]; 3]);
    (f32::from(value) / 2.55).round() as u8
}

impl Output {
    pub fn new() -> Self {
        Output {
            strip: Strip::Unknown,
            color: Glide::new(BLACK),
            level: None,
            level_goal: None,
            source: None,
            softened: None,
            sent: None,
            sealed: false,
            sent_level: None,
            limiter: FlashLimiter::default(),
            last_frame: None,
            next: None,
            resting: true,
            hurry: false,
            measuring: false,
        }
    }

    /// Takes a look as shown without sending anything: at the start, and while no controller
    /// could follow a fade.
    pub fn assume(&mut self, look: Look, brightness: Option<u8>, now: Instant) {
        self.level_goal = brightness;
        self.level = brightness.map(|b| Glide::new(to_level(b)));
        self.sent_level = brightness;
        (self.next, self.resting) = (None, true);
        match look {
            Look::Unknown => {}
            Look::Off => {
                self.strip = Strip::Off;
                self.color = Glide::new(BLACK);
            }
            Look::Color(color, source) => {
                self.strip = Strip::Color;
                self.color = Glide::new(perceived(color.into()));
                self.source = Some((source, self.color.at));
                self.sent = (source == Source::Solid).then_some((color, now));
                self.sealed = true;
            }
            Look::Effect(effect, _) => (self.strip, self.sealed) = (Strip::Effect(effect), true),
        }
    }

    /// The next change starts slowly.
    pub fn soften(&mut self, now: Instant) {
        self.softened = Some(now);
    }

    /// Sends the final values again, in case the strip forgot them.
    pub fn resend(&mut self) {
        self.sealed = false;
        self.sent_level = None;
    }

    /// The colour on the strip at this moment, mid-fade too, and its brightness when known.
    /// `None` while the strip is off, plays an effect or shows something unknown.
    pub fn shown(&self) -> Option<([u8; 3], Option<u8>)> {
        (self.strip == Strip::Color)
            .then(|| (light(self.color.at), self.sent_level.or(self.level_goal)))
    }

    pub fn is_off(&self) -> bool {
        self.strip == Strip::Off
    }

    pub fn plays(&self, effect: &HardwareEffect) -> bool {
        matches!(self.strip, Strip::Effect(e) if e == effect)
    }

    /// The commands due at `now`, at most one set per frame. Brightness changes below an overlay
    /// wait until it ends. `cut_off` switches off without a fade.
    pub fn poll(
        &mut self,
        look: Look,
        brightness: Option<u8>,
        cut_off: bool,
        now: Instant,
    ) -> Vec<Frame> {
        let overlay = matches!(look, Look::Color(_, Source::Overlay(_)));
        if let Look::Color(color, source) = look
            && self.strip == Strip::Color
        {
            self.track(perceived(color.into()), source, now);
        }
        let measuring = matches!(
            look,
            Look::Color(_, Source::Overlay(OverlaySource::Measure))
        );
        if !overlay || measuring || self.measuring {
            self.level_goal = brightness;
        }
        self.measuring = measuring;
        let done = self.done(look);
        self.resting = done
            || (self.strip == Strip::Color && matches!(look, Look::Color(_, Source::Animation)));
        if done {
            self.next = self.sent.filter(|_| overlay).map(|(_, at)| at + REFRESH);
            if self.next.is_none_or(|at| now < at) {
                return Vec::new();
            }
        }
        let due = self.last_frame.map_or(now, |at| at + WRITE_GAP);
        if now < due {
            self.next = Some(due);
            return Vec::new();
        }
        // Counts from the planned time, so that late wakes neither lower the rate nor bend a curve.
        let frame = if now - due < WRITE_GAP / 2 { due } else { now };
        let dt = match self.last_frame {
            Some(at) if frame - at <= 2 * WRITE_GAP => frame - at,
            _ => WRITE_GAP,
        };
        self.last_frame = Some(frame);
        self.next = Some(frame + WRITE_GAP);
        let mut frames = Vec::new();
        self.step(look, cut_off, frame, dt.as_secs_f32(), &mut frames);
        frames
    }

    fn done(&self, look: Look) -> bool {
        let level = self.level_goal.is_none_or(|goal| {
            self.level == Some(Glide::new(to_level(goal))) && self.sent_level == Some(goal)
        });
        match (self.strip, look) {
            (Strip::Off, Look::Off) => true,
            (_, Look::Unknown) => level,
            (Strip::Effect(a), Look::Effect(b, _)) => level && a == b && self.sealed,
            (Strip::Color, Look::Color(color, source)) => {
                level
                    && source != Source::Animation
                    && self.color == Glide::new(perceived(color.into()))
                    && self.sent.is_some_and(|(c, _)| c == color)
                    && (source != Source::Solid || self.sealed)
            }
            _ => false,
        }
    }

    fn step(&mut self, look: Look, cut_off: bool, now: Instant, dt: f32, out: &mut Vec<Frame>) {
        let off = look == Look::Off;
        let over_effect = match (self.strip, look) {
            // A reaction cannot wait for an effect to dim, so it starts at the effect's colour.
            (Strip::Effect(e), Look::Color(_, Source::Overlay(_))) => Some(e),
            (Strip::Effect(e), Look::Color(..)) if self.level.is_none() => Some(e),
            _ => None,
        };
        // What is shown now has to be dark before the strip can switch to something else.
        match (self.strip, look) {
            (Strip::Color, Look::Off | Look::Effect(..))
                if !(off && cut_off) && light(self.color.at) != [0; 3] =>
            {
                self.move_color(BLACK, QUICK, false, now, dt, out);
                return;
            }
            (Strip::Effect(a), _)
                if !(off && cut_off)
                    && over_effect.is_none()
                    && !matches!(look, Look::Unknown)
                    && !matches!(look, Look::Effect(b, _) if a == b)
                    && self.level.is_some_and(|level| to_percent(level.at) > 0) =>
            {
                self.move_level(0, now, dt, out);
                return;
            }
            _ => {}
        }
        match look {
            Look::Unknown => {}
            Look::Off => {
                if self.strip != Strip::Off {
                    out.push(Frame::power(false));
                }
                self.strip = Strip::Off;
                self.color = Glide::new(BLACK);
                return;
            }
            Look::Effect(effect, speed) => {
                let dark = !self.plays(effect)
                    && self.strip != Strip::Unknown
                    && self.level_goal.is_some();
                if dark {
                    self.level = Some(Glide::new([0.0]));
                    self.sent_level = Some(0);
                    out.push(Frame::brightness(0));
                }
                if !self.plays(effect) || !self.sealed {
                    (self.strip, self.sealed) = (Strip::Effect(effect), true);
                    out.extend([Frame::speed(speed), Frame::effect(effect)]);
                }
                if dark {
                    return;
                }
            }
            Look::Color(color, source) => {
                let target = perceived(color.into());
                match self.strip {
                    Strip::Color => {}
                    Strip::Off => {
                        self.color = Glide::new(BLACK);
                        self.sent_level = None;
                    }
                    Strip::Unknown | Strip::Effect(_) => {
                        // Nothing better is known, or the strip is dark.
                        self.color = Glide::new(
                            over_effect.map_or(target, |e| perceived(effect_swatch(e).into())),
                        );
                    }
                }
                if self.strip != Strip::Color {
                    self.strip = Strip::Color;
                    (self.sent, self.sealed) = (None, false);
                    self.source = None;
                    self.track(target, source, now);
                }
                let solid = source == Source::Solid;
                let rate = match source {
                    Source::Solid => QUICK,
                    Source::Overlay(OverlaySource::Audio) => AUDIO,
                    _ => LIVE,
                };
                self.move_color(target, rate, solid, now, dt, out);
            }
        }
        if let Some(goal) = self.level_goal {
            self.move_level(goal, now, dt, out);
        }
    }

    /// Notices a jump: a source that starts far from what is shown, or one that skips most of the
    /// range at once. A reaction that rises from the colour below it is neither, and the game
    /// reactor times its own rises: a heartbeat needs them as they are.
    fn track(&mut self, target: [f32; 3], source: Source, now: Instant) {
        let jumped = match self.source {
            Some((old, at)) if old == source => {
                !matches!(source, Source::Solid | Source::Overlay(OverlaySource::Game))
                    && distance(at, target) > 0.6
            }
            _ => distance(self.color.at, target) > 0.2,
        };
        if jumped {
            self.soften(now);
        }
        self.source = Some((source, target));
    }

    fn rate(&self, normal: f32, now: Instant) -> f32 {
        if self.hurry {
            return QUICK;
        }
        let k = self.softened.map_or(1.0, |at| {
            (now.saturating_duration_since(at).as_secs_f32() / SOFTEN).min(1.0)
        });
        SOFT + (normal - SOFT) * k * k
    }

    fn move_color(
        &mut self,
        target: [f32; 3],
        rate: f32,
        solid: bool,
        now: Instant,
        dt: f32,
        out: &mut Vec<Frame>,
    ) {
        let before = self.color.at;
        self.color.step(target, self.rate(rate, now), dt);
        let last = solid && self.color == Glide::new(target);
        let color = light(self.color.at);
        let repeated = self
            .sent
            .is_some_and(|(c, at)| c == color.into() && now < at + REFRESH);
        if repeated && (!last || self.sealed) {
            return;
        }
        if !self.limiter.allows(color, now) {
            // Waits here and then goes on softly, instead of jumping to where it would be by now.
            self.color = Glide::new(before);
            return;
        }
        self.limiter.commit(color, now);
        self.sent = Some((color.into(), now));
        self.sealed = last;
        out.push(if last {
            Frame::color(color.into())
        } else {
            Frame::color_stream(color.into())
        });
    }

    fn move_level(&mut self, goal: u8, now: Instant, dt: f32, out: &mut Vec<Frame>) {
        let target = to_level(goal);
        let rate = self.rate(QUICK, now);
        let level = self.level.get_or_insert(Glide::new(target));
        level.step(target, rate, dt);
        let percent = if *level == Glide::new(target) {
            goal
        } else {
            to_percent(level.at)
        };
        if self.sent_level != Some(percent) {
            self.sent_level = Some(percent);
            out.push(Frame::brightness(percent));
        }
    }
}
