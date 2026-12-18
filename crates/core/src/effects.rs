//! Pure colour functions of time, so animations are testable without a clock or a radio.

use std::f64::consts::PI;

use crate::{
    action::GradientStyle,
    color::{Hsv, Rgb, rgb},
};

/// Colour of a software effect after `t` seconds. An empty palette, which validation rejects,
/// gives black.
pub fn gradient_at(colors: &[Rgb], period_seconds: u16, style: GradientStyle, t: f64) -> Rgb {
    let Some(&first) = colors.first() else {
        return rgb(0, 0, 0);
    };
    let or = |i: usize, fallback: Rgb| colors.get(i).copied().unwrap_or(fallback);
    let phase = (t / f64::from(period_seconds.max(1))).fract();
    let pos = phase * colors.len() as f64;
    let index = pos as usize % colors.len();
    // The palette as a closed loop of gradients, at any position.
    let blend = |x: f64| {
        let x = x.rem_euclid(colors.len() as f64);
        let i = x as usize % colors.len();
        colors[i].lerp(colors[(i + 1) % colors.len()], ease(x.fract()))
    };
    match style {
        GradientStyle::Loop => {
            colors[index].lerp(colors[(index + 1) % colors.len()], ease(pos.fract()))
        }
        GradientStyle::Breathe => {
            let wave = 0.5 - 0.5 * (2.0 * PI * pos.fract()).cos();
            colors[index].scaled(0.08 + 0.92 * wave)
        }
        GradientStyle::Candle => {
            let n = 0.55 * (t * 2.3).sin()
                + 0.3 * (t * 5.1 + 1.3).sin()
                + 0.15 * (t * 11.7 + 0.4).sin();
            let k = 0.5 + 0.5 * n;
            first.lerp(or(1, first), k).scaled(0.72 + 0.28 * k)
        }
        GradientStyle::Fire => {
            let n =
                0.5 * (t * 3.7).sin() + 0.3 * (t * 7.9 + 2.1).sin() + 0.2 * (t * 17.3 + 0.8).sin();
            let blend = (0.5 + 0.5 * n).clamp(0.0, 1.0);
            let flame = or(1, rgb(255, 140, 25));
            let c = if blend < 0.6 {
                first.lerp(flame, blend / 0.6)
            } else {
                flame.lerp(or(2, rgb(255, 210, 40)), (blend - 0.6) / 0.4)
            };
            c.scaled(0.68 + 0.32 * blend)
        }
        GradientStyle::Ocean => {
            let wave = 0.5 - 0.5 * (2.0 * PI * phase).cos();
            let swell = 0.5 + 0.5 * (t * 0.45).sin();
            first
                .lerp(or(1, rgb(0, 200, 220)), wave)
                .lerp(or(2, rgb(120, 240, 255)), swell * 0.35)
                .scaled(0.40 + 0.60 * wave)
        }
        GradientStyle::Storm => {
            let cycle = t % 6.0;
            // Far lightning: a glow that swells and dies away, not a strobe.
            let strike = if cycle < 4.5 {
                ease(((cycle - 4.2) / 0.3).clamp(0.0, 1.0))
            } else {
                1.0 - ease((cycle - 4.5) / 1.5)
            };
            let rumble = 0.5 + 0.5 * (t * 1.8).sin();
            first
                .lerp(or(1, rgb(50, 40, 100)), rumble * 0.3)
                .scaled(0.20 + 0.15 * rumble)
                .lerp(rgb(255, 255, 255), strike.powi(3))
        }
        // A guided 4-7-8 breath with fixed colours; the palette is only its swatch.
        GradientStyle::Zen => {
            let amber = rgb(255, 160, 40);
            let turquoise = rgb(30, 220, 180);
            let blue = rgb(40, 140, 255);
            let cycle = t % 19.0;
            if cycle < 4.0 {
                let k = ease(cycle / 4.0);
                amber.lerp(turquoise, k).scaled(0.25 + 0.75 * k)
            } else if cycle < 11.0 {
                let k = (cycle - 4.0) / 7.0;
                turquoise.lerp(blue, k).scaled(0.94 + 0.06 * (k * PI).sin())
            } else {
                let k = ease((cycle - 11.0) / 8.0);
                blue.lerp(amber, k).scaled(1.0 - 0.75 * k)
            }
        }
        // A full hue circle each period; the palette is only its swatch.
        GradientStyle::Rainbow => Hsv {
            h: phase * 360.0,
            s: 1.0,
            v: 1.0,
        }
        .to_rgb(),
        // One pulse per colour each period, but never more than two a second.
        GradientStyle::Pulse => {
            let n = colors.len() as f64;
            let rate = (n / f64::from(period_seconds.max(1))).min(MAX_PULSES_PER_SECOND);
            let beat = t.max(0.0) * rate;
            let f = beat.fract();
            let k = if f < 0.15 {
                ease(f / 0.15)
            } else {
                (1.0 - (f - 0.15) / 0.85).powi(3)
            };
            colors[beat as usize % colors.len()].scaled(0.06 + 0.94 * k)
        }
        // Fixed at two flashes a second, below the limit of three; the output limiter still
        // holds anything faster.
        GradientStyle::Strobe => {
            let beat = t.max(0.0) * STROBE_PER_SECOND;
            if beat.fract() < 0.25 {
                colors[beat as usize % colors.len()]
            } else {
                rgb(0, 0, 0)
            }
        }
        GradientStyle::Aurora => {
            let drift = 0.35 * (t * 0.53).sin();
            let swell = 0.7 + 0.18 * (t * 0.31).sin() + 0.12 * (t * 0.77 + 1.1).sin();
            blend(pos + drift).scaled(swell)
        }
        GradientStyle::Plasma => {
            let n = ((2.0 * PI * phase).sin()
                + (t * 1.7 + 1.0).sin()
                + (t * 0.83 * std::f64::consts::SQRT_2 + 2.3).sin())
                / 3.0;
            let x = (0.5 + 0.5 * n) * colors.len() as f64;
            blend(x).scaled(0.85 + 0.15 * (t * 0.61).sin())
        }
        GradientStyle::Twinkle => {
            let base = first.scaled(0.55);
            let beat = t.max(0.0) * TWINKLE_SLOTS_PER_SECOND;
            let roll = mix(beat as u64);
            if !roll.is_multiple_of(3) {
                return base;
            }
            let spark = match colors.len() {
                1 => first.lerp(rgb(255, 255, 255), 0.5),
                n => colors[1 + (roll >> 8) as usize % (n - 1)],
            };
            base.lerp(spark, (PI * beat.fract()).sin().powi(2))
        }
    }
}

const STROBE_PER_SECOND: f64 = 2.0;
const MAX_PULSES_PER_SECOND: f64 = 2.0;
/// At most one sparkle per slot, so at most two a second.
const TWINKLE_SLOTS_PER_SECOND: f64 = 2.0;

/// SplitMix64: a well spread number from a slot index, so sparkles are random but repeatable.
fn mix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn ease(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// Colour and brightness at progress `k` (0..=1) of a fade.
pub fn fade_at(from: (Rgb, u8), to: (Rgb, u8), k: f64) -> (Rgb, u8) {
    let k = k.clamp(0.0, 1.0);
    let (a, b) = (f64::from(from.1), f64::from(to.1));
    (from.0.lerp(to.0, k), (a + (b - a) * k).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use GradientStyle::{
        Aurora, Breathe, Candle, Fire, Loop, Ocean, Plasma, Pulse, Rainbow, Storm, Strobe, Twinkle,
        Zen,
    };

    #[test]
    fn loop_passes_through_its_colours_gradually_and_wraps() {
        let colors = [rgb(255, 0, 0), rgb(0, 0, 255)];
        let at = |t| gradient_at(&colors, 10, Loop, t);
        assert_eq!(at(0.0), colors[0]);
        assert_eq!(at(5.0), colors[1]);
        assert_eq!(at(10.0), colors[0]);
        for i in 1..200 {
            let (a, b) = (at(f64::from(i - 1) * 0.05), at(f64::from(i) * 0.05));
            assert!(a.r.abs_diff(b.r) < 12);
        }
    }

    #[test]
    fn breathe_never_goes_dark_and_candle_moves() {
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..80 {
            let t = f64::from(i) * 0.1;
            assert!(gradient_at(&[rgb(200, 100, 0)], 4, Breathe, t).r > 10);
            let candle = [rgb(255, 120, 30), rgb(255, 180, 70)];
            let c = gradient_at(&candle, 10, Candle, t);
            assert!(c.r > 150);
            seen.insert(c.g);
        }
        assert!(seen.len() > 10);
    }

    #[test]
    fn nature_effects_animate() {
        let fire = [rgb(255, 45, 10), rgb(255, 140, 25)];
        let ocean = [rgb(10, 50, 190), rgb(0, 200, 220)];
        let dark = [rgb(25, 20, 50)];
        assert!(gradient_at(&fire, 10, Fire, 1.0).r > 100);
        assert!(gradient_at(&ocean, 10, Ocean, 1.0).b > 20);
        assert_eq!(gradient_at(&dark, 10, Storm, 4.5), rgb(255, 255, 255));
        assert!(gradient_at(&dark, 10, Storm, 4.2).b < 40);
        assert_ne!(
            gradient_at(&dark, 19, Zen, 2.0),
            gradient_at(&dark, 19, Zen, 9.0)
        );
    }

    #[test]
    fn fade_ends_exactly_on_target() {
        let (from, to) = ((rgb(0, 0, 0), 0), (rgb(255, 200, 100), 80));
        assert_eq!(fade_at(from, to, 0.0), from);
        assert_eq!(fade_at(from, to, 0.5).1, 40);
        assert_eq!(fade_at(from, to, 1.5), to);
    }

    const NEW: [GradientStyle; 6] = [Rainbow, Pulse, Strobe, Aurora, Plasma, Twinkle];

    #[test]
    fn new_styles_survive_odd_input() {
        let palette = [rgb(40, 255, 140), rgb(0, 190, 200), rgb(140, 60, 255)];
        for style in NEW {
            assert_eq!(gradient_at(&[], 10, style, 1.0), rgb(0, 0, 0));
            for i in 0..2000 {
                let t = f64::from(i) * 0.037;
                // A zero period, one colour and a full palette all give a colour without a panic.
                gradient_at(&palette[..1], 0, style, t);
                gradient_at(&palette, 0, style, t);
                gradient_at(&[rgb(255, 255, 255); 8], 7, style, t);
            }
        }
    }

    #[test]
    fn period_styles_repeat_each_period() {
        let palette = [rgb(255, 0, 80), rgb(0, 120, 255)];
        for style in [Rainbow, Pulse] {
            for i in 0..50 {
                let t = f64::from(i) * 0.21;
                let (a, b) = (
                    gradient_at(&palette, 6, style, t),
                    gradient_at(&palette, 6, style, t + 6.0),
                );
                // One step of rounding apart at most.
                let near =
                    a.r.abs_diff(b.r)
                        .max(a.g.abs_diff(b.g))
                        .max(a.b.abs_diff(b.b));
                assert!(near <= 1, "{style:?} {a:?} {b:?}");
            }
        }
        // Two flashes a second, whatever the period.
        assert_eq!(
            gradient_at(&palette, 6, Strobe, 0.1),
            gradient_at(&palette, 60, Strobe, 1.1)
        );
    }

    #[test]
    fn rainbow_ignores_the_palette_and_turns_the_hue() {
        let at = |t| gradient_at(&[rgb(9, 9, 9)], 12, Rainbow, t);
        assert_eq!(at(0.0), rgb(255, 0, 0));
        assert_eq!(at(4.0), rgb(0, 255, 0));
        assert_eq!(at(8.0), rgb(0, 0, 255));
    }

    #[test]
    fn pulse_rises_fast_and_decays_slowly() {
        let at = |t| gradient_at(&[rgb(255, 0, 0)], 10, Pulse, t).r;
        assert!(at(0.0) < 30);
        assert_eq!(at(1.5), 255);
        assert!(at(3.0) > at(6.0) && at(6.0) > at(9.5));
    }

    #[test]
    fn pulse_never_beats_more_than_twice_a_second() {
        let palette = [rgb(255, 255, 255); 8];
        for period in [1, 2] {
            // A pulse starts where the light was dark and gets bright.
            let mut pulses = 0;
            let mut dark = true;
            for i in 0..2000u32 {
                let c = gradient_at(&palette, period, Pulse, f64::from(i) * 0.005);
                if dark && c.r > 200 {
                    (pulses, dark) = (pulses + 1, false);
                } else if c.r < 40 {
                    dark = true;
                }
            }
            assert!(pulses <= 20, "period {period}: {pulses} in 10 s");
            assert!(pulses >= 19, "period {period}: {pulses} in 10 s");
        }
    }

    #[test]
    fn strobe_never_exceeds_the_flash_limit() {
        use lantern_flash::FlashLimiter;
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut limiter = FlashLimiter::default();
        let mut flashes = 0;
        let mut last = rgb(0, 0, 0);
        // Every frame the output could send, at 50 Hz, is allowed as it is.
        for i in 0..1000u32 {
            let c = gradient_at(
                &[rgb(255, 255, 255), rgb(255, 0, 0)],
                1,
                Strobe,
                f64::from(i) * 0.02,
            );
            let now = start + Duration::from_millis(u64::from(i) * 20);
            assert!(limiter.allows(c.into(), now), "frame {i}");
            limiter.commit(c.into(), now);
            flashes += usize::from(last == rgb(0, 0, 0) && c != last);
            last = c;
        }
        assert_eq!(flashes, 40);
    }

    #[test]
    fn twinkle_is_repeatable_and_mostly_steady() {
        let palette = [rgb(255, 170, 80), rgb(255, 240, 200)];
        let base = palette[0].scaled(0.55);
        let (mut steady, mut sparkles) = (0, std::collections::BTreeSet::new());
        for i in 0..4000 {
            let t = f64::from(i) * 0.05;
            let c = gradient_at(&palette, 10, Twinkle, t);
            assert_eq!(c, gradient_at(&palette, 99, Twinkle, t));
            if c == base {
                steady += 1;
            } else {
                sparkles.insert((t * TWINKLE_SLOTS_PER_SECOND) as u64);
            }
        }
        assert!(steady > 2000, "{steady}");
        assert!(sparkles.len() > 50, "{}", sparkles.len());
    }

    #[test]
    fn aurora_and_plasma_move_and_stay_lit() {
        let palette = [rgb(40, 255, 140), rgb(0, 190, 200), rgb(140, 60, 255)];
        for style in [Aurora, Plasma] {
            let mut seen = std::collections::BTreeSet::new();
            for i in 0..600 {
                let c = gradient_at(&palette, 20, style, f64::from(i) * 0.1);
                assert!(c.r.max(c.g).max(c.b) > 40, "{style:?} {c:?}");
                seen.insert(c.hex());
            }
            assert!(seen.len() > 100, "{style:?}");
        }
    }

    #[test]
    fn saved_styles_still_load() {
        let names = ["loop", "breathe", "candle", "fire", "ocean", "storm", "zen"];
        let old = [Loop, Breathe, Candle, Fire, Ocean, Storm, Zen];
        for (name, style) in names.into_iter().zip(old) {
            let read: GradientStyle = serde_json::from_str(&format!("\"{name}\"")).unwrap();
            assert_eq!(read, style);
        }
        for style in NEW {
            let text = serde_json::to_string(&style).unwrap();
            assert_eq!(serde_json::from_str::<GradientStyle>(&text).unwrap(), style);
        }
    }
}
