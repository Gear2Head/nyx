//! Turns the colour that is meant into the one a strip has to be sent to show it. This is the last
//! step before the radio: everything else, also the interface, works with the intended colour.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::protocol::{Frame, FrameKind};

/// Light below this level of 255 counts as black, however finely the strip dims.
const BLACK: f32 = 5.0;
/// How much lighter a dark strip has to get before it counts as lit again.
const WAKE: f32 = 1.4;
/// Darkness has to last this long before the strip is switched off for it.
const HOLD: Duration = Duration::from_millis(1500);
/// The highest lowest level, so a wrong measurement cannot light a dark room.
pub const MAX_FLOOR: u8 = 96;
const MIN_GAIN: u8 = 26;
/// Share of the strongest channel the weakest needs before a colour counts as pale, and from
/// which it counts fully. Between the two, the light blends evenly from one way to the other.
const PALE: (f32, f32) = (0.3, 0.45);
/// A pale colour is made at most this much brighter to lift its channels to their lowest level.
const MAX_RAISE: f32 = 2.0;

/// What the user measured on one strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StripProfile {
    /// White balance: the share of each channel that is used, 255 for all of it.
    pub gain: [u8; 3],
    /// The lowest value of each channel that shows its own colour, at full brightness.
    pub floor: [u8; 3],
    /// Black leaves this strip glowing, so darkness switches it off.
    pub dark_by_power: bool,
    /// This controller ignores its brightness command, so colours are dimmed instead.
    pub scale_brightness: bool,
}

impl Default for StripProfile {
    fn default() -> Self {
        StripProfile {
            gain: [255; 3],
            floor: [3; 3],
            dark_by_power: false,
            scale_brightness: false,
        }
    }
}

impl StripProfile {
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.gain.iter().any(|g| *g < MIN_GAIN) || self.floor.iter().any(|f| *f > MAX_FLOOR) {
            return Err("invalid strip profile");
        }
        Ok(())
    }
}

/// One connected strip. Holds the frames that were asked for, so a new profile or brightness
/// changes what is on show.
pub(crate) struct Strip {
    /// `None` sends colours as they are, while the user measures the strip.
    profile: Option<StripProfile>,
    brightness: Option<u8>,
    color: Option<Frame>,
    sent: Option<[u8; 3]>,
    dark: bool,
    dark_since: Option<Instant>,
    /// Switched off to show black. The switch of the user knows nothing of this.
    asleep: bool,
    /// The strip was told so on this connection.
    told: bool,
    /// The channel that was strongest before it got dark.
    strongest: usize,
}

impl Strip {
    /// A strip that may have been left switched off for darkness is taken for asleep, so the
    /// first light wakes it.
    pub fn new(profile: Option<StripProfile>) -> Self {
        Strip {
            profile,
            brightness: None,
            color: None,
            sent: None,
            dark: false,
            dark_since: None,
            asleep: profile.is_some_and(|p| p.dark_by_power),
            told: false,
            strongest: 0,
        }
    }

    /// The frames to send for `frame`.
    pub fn show(&mut self, frame: Frame, now: Instant) -> Vec<Frame> {
        match frame.kind {
            FrameKind::Color | FrameKind::ColorStream => {
                self.color = Some(frame);
                self.recolor(true, now)
            }
            FrameKind::Brightness => {
                self.brightness = Some(frame.value());
                let mut out = Vec::new();
                if !self.asleep {
                    out.extend(self.level());
                }
                out.extend(self.recolor(false, now));
                out
            }
            FrameKind::Power => {
                self.rest();
                self.asleep = false;
                vec![frame]
            }
            FrameKind::Effect => {
                self.rest();
                let mut out = self.wake();
                out.push(frame);
                out
            }
            _ => vec![frame],
        }
    }

    /// Switches off a strip that has been dark for a while.
    pub fn tick(&mut self, now: Instant) -> Option<Frame> {
        self.due().filter(|at| now >= *at)?;
        (self.asleep, self.told, self.sent) = (true, true, None);
        Some(Frame::power(false))
    }

    /// When [`Strip::tick`] has work.
    pub fn due(&self) -> Option<Instant> {
        self.dark_since.filter(|_| !self.asleep).map(|at| at + HOLD)
    }

    pub fn set_profile(&mut self, profile: Option<StripProfile>, now: Instant) -> Vec<Frame> {
        let by_power = |p: Option<StripProfile>| p.is_some_and(|p| p.dark_by_power);
        let scales = |p: Option<StripProfile>| p.is_some_and(|p| p.scale_brightness);
        let old = std::mem::replace(&mut self.profile, profile);
        if old == profile {
            return Vec::new();
        }
        let mut out = Vec::new();
        if !by_power(profile) {
            self.dark_since = None;
            out = self.wake();
        }
        if out.is_empty() && scales(old) != scales(profile) {
            out.extend(self.level());
        }
        out.extend(self.recolor(false, now));
        out
    }

    /// No colour of ours is on show any more.
    fn rest(&mut self) {
        (self.color, self.sent, self.dark_since) = (None, None, None);
        self.dark = false;
    }

    fn wake(&mut self) -> Vec<Frame> {
        if !std::mem::take(&mut self.asleep) {
            return Vec::new();
        }
        self.sent = None;
        [Some(Frame::power(true)), self.level()]
            .into_iter()
            .flatten()
            .collect()
    }

    fn level(&self) -> Option<Frame> {
        let scales = self.profile.is_some_and(|p| p.scale_brightness);
        self.brightness
            .map(|b| Frame::brightness(if scales { 100 } else { b }))
    }

    fn recolor(&mut self, repeat: bool, now: Instant) -> Vec<Frame> {
        let Some(frame) = self.color else {
            return Vec::new();
        };
        let mut color = self.adapt(frame.rgb());
        let mut out = Vec::new();
        if self.dark && self.profile.is_some_and(|p| p.dark_by_power) {
            self.dark_since.get_or_insert(now);
            if self.asleep {
                if !self.told {
                    self.told = true;
                    out.push(Frame::power(false));
                }
                return out;
            }
            // Until it is switched off, the faintest light of its last colour is darker than
            // what this strip makes of black.
            color[self.strongest] = self.floor(self.strongest).ceil() as u8;
        } else {
            self.dark_since = None;
            out = self.wake();
        }
        if repeat || self.sent != Some(color) {
            self.sent = Some(color);
            out.push(frame.with_rgb(color));
        }
        out
    }

    /// The lowest usable value at the brightness that is set. Assumes that a controller that
    /// obeys its brightness command multiplies the colour by it.
    fn floor(&self, channel: usize) -> f32 {
        let Some(profile) = self.profile else {
            return 0.0;
        };
        let floor = f32::from(profile.floor[channel]);
        let percent = match self.brightness {
            Some(b) if !profile.scale_brightness => f32::from(b.max(1)),
            _ => 100.0,
        };
        (floor * 100.0 / percent).min(MAX_FLOOR.into())
    }

    fn adapt(&mut self, color: [u8; 3]) -> [u8; 3] {
        let Some(profile) = self.profile else {
            self.dark = false;
            return color;
        };
        let brightness = self.brightness.unwrap_or(100);
        let scale = match brightness {
            0 => 0.0,
            b if profile.scale_brightness => f32::from(b) / 100.0,
            _ => 1.0,
        };
        let wanted: [f32; 3] = std::array::from_fn(|i| {
            f32::from(color[i]) * f32::from(profile.gain[i]) / 255.0 * scale
        });
        let strongest = (0..3).fold(0, |a, b| if wanted[b] > wanted[a] { b } else { a });
        let peak = wanted[strongest];
        let black = (self.floor(strongest) / 2.0).max(BLACK);
        self.dark = peak < if self.dark { black * WAKE } else { black };
        if self.dark {
            return [0; 3];
        }
        self.strongest = strongest;
        let dropped: [f32; 3] = std::array::from_fn(|i| {
            let floor = self.floor(i).ceil();
            if wanted[i] >= 0.9 * peak || wanted[i] >= floor {
                wanted[i].max(floor)
            } else {
                // Several channels near their lowest level would look white.
                0.0
            }
        });
        let weakest = wanted.iter().copied().fold(f32::MAX, f32::min);
        let pale = ((weakest / peak - PALE.0) / (PALE.1 - PALE.0)).clamp(0.0, 1.0);
        // Grey dropped to the channels above their lowest level would turn into one of them,
        // mostly blue. So pale colours rise together, a little brighter but the same tint. The
        // rise is capped, so a dimming colour never gets brighter on the strip.
        let raise = (0..3)
            .map(|i| self.floor(i).ceil() / wanted[i])
            .fold(1.0, f32::max)
            .min(MAX_RAISE);
        std::array::from_fn(|i| {
            let raised = wanted[i] * raise;
            (dropped[i] + pale * (raised - dropped[i]))
                .round()
                .min(255.0) as u8
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{color::rgb, protocol::effect_by_id};

    fn stream(r: u8, g: u8, b: u8) -> Frame {
        Frame::color_stream(rgb(r, g, b))
    }

    /// What a strip is sent for a colour at a brightness.
    fn sent(profile: StripProfile, brightness: u8, color: [u8; 3]) -> [u8; 3] {
        let mut strip = Strip::new(Some(profile));
        let now = Instant::now();
        strip.show(Frame::brightness(brightness), now);
        let [r, g, b] = color;
        let frames = strip.show(stream(r, g, b), now);
        frames.last().unwrap().rgb()
    }

    #[test]
    fn without_a_measurement_colours_stay_and_the_darkest_become_black() {
        let plain = StripProfile::default();
        for color in [[255, 120, 20], [46, 23, 17], [224, 235, 255], [0, 0, 60]] {
            assert_eq!(sent(plain, 26, color), color);
            assert_eq!(sent(plain, 100, color), color);
        }
        for color in [[4, 3, 2], [4, 4, 4], [0, 0, 0]] {
            assert_eq!(sent(plain, 26, color), [0; 3]);
            assert_eq!(sent(plain, 100, color), [0; 3]);
        }
        // Just above black the hue survives, and grey and pale colours keep their tint.
        assert_eq!(sent(plain, 26, [9, 4, 2]), [12, 0, 0]);
        assert_eq!(sent(plain, 26, [9, 6, 5]), [18, 12, 10]);
        assert_eq!(sent(plain, 26, [9, 9, 9]), [12; 3]);
        assert_eq!(sent(plain, 0, [255; 3]), [0; 3]);
        let mut strip = Strip::new(Some(plain));
        let frames = strip.show(stream(4, 3, 2), Instant::now());
        assert_eq!(frames[0].bytes(), &[0x7E, 7, 5, 3, 0, 0, 0, 0x20, 0xEF]);
    }

    #[test]
    fn dim_grey_never_becomes_a_lone_channel() {
        let plain = StripProfile::default();
        for brightness in [10, 24, 100] {
            for color in [[8, 9, 10], [7, 8, 10], [0, 0, 1], [9, 9, 10], [38, 27, 19]] {
                let [r, g, b] = sent(plain, brightness, color);
                let lit = [r, g, b].iter().filter(|&&c| c > 0).count();
                assert!(lit != 1, "{color:?} at {brightness}: {:?}", [r, g, b]);
            }
        }
        assert_eq!(sent(plain, 24, [8, 9, 10]), [13, 15, 16]);
        assert_eq!(sent(plain, 100, [8, 9, 10]), [8, 9, 10]);
        // A warm white keeps its tint where the strip is dimmed far.
        assert_eq!(sent(plain, 10, [38, 27, 19]), [60, 43, 30]);
    }

    #[test]
    fn a_dimming_colour_never_gets_brighter_and_ends_black() {
        let measured = StripProfile {
            gain: [255, 204, 128],
            floor: [20, 12, 30],
            ..StripProfile::default()
        };
        for profile in [StripProfile::default(), measured] {
            for brightness in [10, 24, 50, 100] {
                // Whole numbers, so every step keeps the tint exactly.
                for tint in [[2, 1, 1], [10, 7, 5], [18, 19, 20], [20, 7, 6], [9, 3, 1]] {
                    let mut strip = Strip::new(Some(profile));
                    let now = Instant::now();
                    strip.show(Frame::brightness(brightness), now);
                    let mut before = [255; 3];
                    for level in (0..=255 / tint.iter().max().unwrap()).rev() {
                        let [r, g, b] = tint.map(|t: u8| t * level);
                        let frames = strip.show(stream(r, g, b), now);
                        let now = frames.last().unwrap().rgb();
                        assert!(
                            (0..3).all(|i| now[i] <= before[i]),
                            "{tint:?} at {brightness}: {before:?} then {now:?}"
                        );
                        before = now;
                    }
                    assert_eq!(before, [0; 3]);
                }
            }
        }
    }

    #[test]
    fn the_light_blends_evenly_from_coloured_to_pale() {
        // A channel that reaches its lowest level still appears at once; these keep it apart
        // from the blend.
        for (brightness, strong) in [(10, 40), (10, 60), (50, 40), (100, 40)] {
            let mut before: Option<[u8; 3]> = None;
            for weak in 0..=strong / 2 {
                let now = sent(StripProfile::default(), brightness, [strong, weak, weak]);
                if let Some(before) = before {
                    let step = |i: usize| now[i].abs_diff(before[i]);
                    assert!((0..3).all(|i| step(i) <= 8), "{before:?} then {now:?}");
                }
                before = Some(now);
            }
        }
    }

    #[test]
    fn balance_lowest_levels_and_brightness_are_applied() {
        let measured = StripProfile {
            gain: [255, 204, 128],
            floor: [10, 4, 20],
            ..StripProfile::default()
        };
        assert_eq!(sent(measured, 100, [255; 3]), [255, 204, 128]);
        assert_eq!(sent(measured, 100, [8, 0, 0]), [10, 0, 0]);
        assert_eq!(sent(measured, 100, [200, 0, 30]), [200, 0, 0]);
        // At half the brightness the lowest usable value is twice as high.
        assert_eq!(sent(measured, 50, [15, 0, 0]), [20, 0, 0]);
        let scaled = StripProfile {
            scale_brightness: true,
            ..measured
        };
        assert_eq!(sent(scaled, 50, [200, 100, 200]), [100, 40, 50]);

        let mut strip = Strip::new(Some(scaled));
        let now = Instant::now();
        strip.show(stream(200, 100, 200), now);
        let dimmed = [Frame::brightness(100), stream(40, 16, 20)];
        assert_eq!(strip.show(Frame::brightness(20), now), dimmed);
        // The strip is shown as it is while it is measured, and then as before.
        let raw = [Frame::brightness(20), stream(200, 100, 200)];
        assert_eq!(strip.set_profile(None, now), raw);
        assert_eq!(strip.set_profile(Some(scaled), now), dimmed);
    }

    fn dark_by_power() -> StripProfile {
        StripProfile {
            floor: [10; 3],
            dark_by_power: true,
            ..StripProfile::default()
        }
    }

    #[test]
    fn lasting_darkness_switches_off_and_light_switches_on_again() {
        let mut strip = Strip::new(Some(dark_by_power()));
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        // It may be off since the last run, so the first light switches it on.
        strip.show(Frame::brightness(80), at(0));
        let first = strip.show(stream(200, 0, 0), at(0));
        let woken = [Frame::power(true), Frame::brightness(80)];
        assert_eq!(first, [woken[0], woken[1], stream(200, 0, 0)]);

        // A short darkness, such as the rest of a heartbeat, only dims it.
        for beat in 0..5 {
            let faint = strip.show(stream(0, 0, 0), at(1000 * beat + 100));
            assert_eq!(faint, [stream(13, 0, 0)]);
            assert!(strip.tick(at(1000 * beat + 900)).is_none());
            let lit = strip.show(stream(200, 0, 0), at(1000 * beat + 1000));
            assert_eq!(lit, [stream(200, 0, 0)]);
        }

        strip.show(stream(2, 2, 2), at(10_000));
        assert_eq!(strip.due(), Some(at(11_500)));
        strip.show(stream(0, 0, 0), at(11_000));
        assert_eq!(strip.tick(at(11_500)), Some(Frame::power(false)));
        assert!(strip.due().is_none() && strip.tick(at(20_000)).is_none());
        // Repeated and nearly black colours leave it off.
        for level in [0, 5, 7, 8, 6] {
            assert!(strip.show(stream(level, 0, 0), at(21_000)).is_empty());
        }
        assert!(strip.show(Frame::brightness(80), at(21_000)).is_empty());
        let back = strip.show(stream(0, 90, 0), at(22_000));
        assert_eq!(back, [woken[0], woken[1], stream(0, 90, 0)]);
    }

    #[test]
    fn the_switch_of_the_user_an_effect_and_a_new_profile_end_the_sleep() {
        let now = Instant::now();
        let later = now + HOLD;
        let asleep = || {
            let mut strip = Strip::new(Some(dark_by_power()));
            strip.show(stream(200, 0, 0), now);
            strip.show(stream(0, 0, 0), now);
            assert_eq!(strip.tick(later), Some(Frame::power(false)));
            strip
        };
        for on in [false, true] {
            let mut strip = asleep();
            let frames = strip.show(Frame::power(on), later);
            assert_eq!(frames, [Frame::power(on)]);
            assert!(strip.due().is_none());
            let lit = strip.show(stream(0, 200, 0), later);
            assert_eq!(
                lit,
                [stream(0, 200, 0)],
                "the user's command is not doubled"
            );
        }
        let effect = Frame::effect(effect_by_id("jump_3").unwrap());
        let frames = asleep().show(effect, later);
        assert_eq!(frames, [Frame::power(true), effect]);
        let frames = asleep().set_profile(Some(StripProfile::default()), later);
        assert_eq!(frames, [Frame::power(true), stream(0, 0, 0)]);
        // A connection that comes back in the dark is told once.
        let mut strip = Strip::new(Some(dark_by_power()));
        assert_eq!(strip.show(stream(0, 0, 0), now), [Frame::power(false)]);
        assert!(strip.show(stream(0, 0, 0), now).is_empty());
    }

    #[test]
    fn wild_profiles_are_refused() {
        assert!(StripProfile::default().validate().is_ok());
        let dark = StripProfile {
            gain: [0; 3],
            ..StripProfile::default()
        };
        let bright = StripProfile {
            floor: [200; 3],
            ..StripProfile::default()
        };
        assert!(dark.validate().is_err() && bright.validate().is_err());
    }
}
