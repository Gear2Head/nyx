//! The "live with the music" reaction: sections, melody and beat in one light. Everything here is
//! perceived lightness, 0 to 1.

use lantern_flash::{Glide, perceived};

use crate::analyzer::AudioFrame;

/// From the sound to the strip: 10 ms until a block is read, 15 ms in the output stage of the
/// engine, and an estimated 30 ms over Bluetooth. A known beat starts this much early.
const LATENCY: f32 = 0.055;
/// Silence leaves this glow.
const EMBER: f32 = 0.22;
/// Seconds between two swells. Keeps the light within three flashes per second by itself.
const MIN_GAP: f64 = 0.36;
/// Section levels are compared in quarters of a second, over the last four seconds.
const QUARTER: f32 = 0.25;
const QUARTERS: usize = 16;
/// How much the energy of one second differs from the seconds before when a section changes.
const SECTION_STEP: f32 = 0.15;
/// Bass that comes back after this long opens the light at once.
const BASS_OUT: f32 = 1.5;
/// The longest verse or break, in seconds at 10 dB below the loud parts. After a silence a song
/// has less time to get loud.
const CALM_PART: f32 = 25.0;
const SILENCE_COUNTS: f32 = 5.0;
/// Silence this long is the gap between two songs, not a break or a short pause inside one.
const SONG_GAP: f32 = 2.0;
/// Seconds before another section may bring another colour.
const COLOR_HOLD: f64 = 6.0;
/// A song without sections moves on to the next colour after this long.
const COLOR_TIRED: f64 = 40.0;

/// Where a level lies between the quiet and the loud parts of this song.
struct Range {
    low: f32,
    high: f32,
}

impl Range {
    /// Learns slowly, so that a verse stays calmer than a chorus. A constant level ends up at 0.7.
    fn place(&mut self, power: f32, floor: f32, quiet_song: bool, dt: f32) -> f32 {
        let (db, _) = self.find(power);
        let (high, low) = ((db + 4.0).max(floor), db - 10.0);
        let learn = if quiet_song {
            4.0
        } else if self.high - high > 15.0 {
            12.0
        } else {
            45.0
        };
        self.high = ease(
            self.high,
            high,
            if db > self.high { 1.5 } else { learn },
            dt,
        );
        self.low = ease(self.low, low, if db < self.low { 4.0 } else { learn }, dt);
        self.low = self.low.clamp(self.high - 30.0, self.high - 12.0);
        self.find(power).1.clamp(0.0, 1.0)
    }

    /// Decibels, and where they lie in the range.
    fn find(&self, power: f32) -> (f32, f32) {
        let db = 10.0 * power.max(1e-12).log10();
        (db, (db - self.low) / (self.high - self.low))
    }
}

fn ease(value: f32, target: f32, seconds: f32, dt: f32) -> f32 {
    let next = target + (value - target) * (-dt / seconds).exp();
    if (next - target).abs() < 1e-3 {
        target
    } else {
        next
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Seconds a swell takes to its top.
fn rise(smoothing: f32) -> f32 {
    0.045 + 0.04 * smoothing
}

/// One swell: a short rise and a fall in time with the music.
struct Swell {
    age: f32,
    from: f32,
    height: f32,
    /// What the height moves to when the beat was stronger or weaker than expected.
    goal: f32,
    fall: f32,
    at: f32,
}

impl Swell {
    fn start(&mut self, height: f32, fall: f32) {
        (self.age, self.from) = (0.0, self.at);
        (self.height, self.goal, self.fall) = (height, height, fall);
    }

    fn step(&mut self, rise: f32, dt: f32) {
        self.age += dt;
        self.height = ease(self.height, self.goal, 0.05, dt);
        self.at = if self.age < rise {
            self.from + (self.height - self.from) * smooth(self.age / rise)
        } else {
            let left = (1.0 - (self.age - rise) / self.fall).max(0.0);
            self.height * left * left
        };
    }
}

/// What the user set.
#[derive(Clone, Copy)]
pub struct Setting<'a> {
    pub palette: &'a [[u8; 3]],
    pub sensitivity: f32,
    pub smoothing: f32,
}

pub struct Live {
    power: [f32; 3],
    ranges: [Range; 3],
    /// Seconds for which the music stayed far below its loud parts, weighed by how far.
    dull: f32,
    /// Seconds of silence in a row.
    hushed: f32,
    /// Mean energy of every quarter of a second.
    quarters: [f32; QUARTERS],
    filled: usize,
    quarter: f32,
    elapsed: f32,
    /// Energy over about 1.5 and 6 seconds. Apart, they show a build-up.
    trend: [f32; 2],
    bass_out: f32,
    /// The bass was gone and has not come back in full.
    bass_missed: bool,
    bass_in: u8,
    /// In a loud section, and since when that is so or not.
    open: bool,
    changed: f64,
    colored: f64,
    /// The slow layer.
    feel: f32,
    tension: f32,
    middle: [f32; 2],
    center: [f32; 2],
    turn: f32,
    swell: Swell,
    /// When the last swells began, the newest first.
    swelled: [f64; 3],
    /// Seconds without sound while a beat is known.
    silence: f32,
    /// How strong the next beat will be, learnt from the last ones.
    expected: f32,
    heard: f32,
    judged: bool,
    index: usize,
    tint: Glide<3>,
    goal: [f32; 3],
    /// 0 in silence.
    presence: f32,
}

impl Live {
    pub fn new(palette: &[[u8; 3]]) -> Self {
        let range = |high| Range {
            low: high - 24.0,
            high,
        };
        let goal = deepen(pick(palette, 0), 0.0);
        Self {
            power: [0.0; 3],
            // The loud parts of ordinary recordings.
            ranges: [range(-12.0), range(-14.0), range(-32.0)],
            dull: 0.0,
            hushed: 0.0,
            quarters: [0.0; QUARTERS],
            filled: 0,
            quarter: 0.0,
            elapsed: 0.0,
            trend: [0.0; 2],
            bass_out: 0.0,
            bass_missed: false,
            bass_in: 0,
            open: false,
            changed: -10.0,
            colored: 0.0,
            feel: 0.0,
            tension: 0.0,
            middle: [0.0; 2],
            center: [0.0; 2],
            turn: 0.0,
            swell: Swell {
                age: 10.0,
                from: 0.0,
                height: 0.0,
                goal: 0.0,
                fall: 1.0,
                at: 0.0,
            },
            swelled: [-10.0; 3],
            silence: 0.0,
            expected: 0.0,
            heard: 0.0,
            judged: true,
            index: 0,
            tint: Glide::new(goal),
            goal,
            presence: 0.0,
        }
    }

    pub fn resting(&self) -> bool {
        self.presence == 0.0 && self.tint == Glide::new(self.goal)
    }

    pub fn map(&mut self, f: &AudioFrame, dt: f32, set: Setting) -> [f32; 3] {
        let energy = self.energy(f, dt, set.sensitivity);
        self.section(f, energy, dt, set.palette.len());
        self.beat(f, dt, set.smoothing);
        self.swell.step(rise(set.smoothing), dt);

        // Slower for a higher smoothing.
        let flow = 0.6 + 0.8 * set.smoothing;
        let fresh = f.time - self.changed;
        let (target, seconds) = match self.open {
            true => (
                energy.max(0.75),
                if fresh < 1.0 { 0.05 } else { 3.0 * flow },
            ),
            false => (energy.min(0.6), if fresh < 2.5 { 0.9 } else { 3.0 } * flow),
        };
        self.feel = ease(self.feel, target, seconds, dt);
        let rising = ((self.trend[0] - self.trend[1] - 0.04) / 0.15).clamp(0.0, 1.0);
        self.tension = match self.open {
            true => ease(self.tension, 0.0, 0.2, dt),
            false => ease(self.tension, rising, 1.0, dt),
        };

        let melody = self.melody(f, dt, flow);
        let depth =
            (0.1 + 0.5 * self.feel) * (1.15 - 0.4 * set.smoothing) * (0.7 + 0.5 * set.sensitivity);
        let body = 0.28
            + 0.24 * self.feel
            + 0.14 * self.tension
            // The melody carries the light where no beat does.
            + melody * (0.04 + 0.09 * (1.0 - self.expected))
            + depth * self.swell.at;
        let heard = if f.silent { 0.0 } else { 1.0 };
        let seconds = if f.silent { 0.65 } else { 0.3 };
        self.presence = ease(self.presence, heard, seconds, dt);
        let level = EMBER + (body.clamp(EMBER, 1.0) - EMBER) * self.presence;

        self.goal = self.color(set.palette);
        let rate = if self.open && fresh < 1.0 {
            14.0
        } else {
            3.5 / flow
        };
        self.tint.step(self.goal, rate, dt);
        let warm = 0.1 * self.feel * self.swell.at * self.presence;
        let mixed = mix(self.tint.at, [1.0, 0.86, 0.65], warm);
        mixed.map(|c| c * level)
    }

    /// The energy of the song now, between its own quiet and loud parts.
    fn energy(&mut self, f: &AudioFrame, dt: f32, sensitivity: f32) -> f32 {
        for (value, power) in self.power.iter_mut().zip(f.power) {
            *value += (power - *value) * (1.0 - (-dt / 0.4).exp());
        }
        if f.silent {
            self.hushed += dt;
            return 0.0;
        }
        // A calm part ends. What stays quiet is another, quieter song, and silence hints at one.
        if self.presence == 0.0 {
            self.dull = SILENCE_COUNTS;
        }
        // The next song may be far quieter, so it is taken for one until it proves loud.
        if std::mem::take(&mut self.hushed) >= SONG_GAP {
            self.dull = CALM_PART;
        }
        let quiet_song = self.dull > CALM_PART;
        let (db, _) = self.ranges[0].find(self.power[0]);
        let gap = self.ranges[0].high - (db + 4.0);
        self.dull = if gap > if quiet_song { 1.0 } else { 6.0 } {
            // The further below, the less it can be a part of the same song.
            self.dull + dt * (gap / 10.0).powi(2).max(0.4)
        } else {
            0.0
        };
        let [all, bass, treble] = std::array::from_fn(|i| {
            // Below these levels a band is missing, not quiet.
            let floor = [-45.0, -45.0, -60.0][i];
            self.ranges[i].place(self.power[i], floor, quiet_song, dt)
        });
        self.bass_out = if bass < 0.45 { self.bass_out + dt } else { 0.0 };
        self.bass_missed |= self.bass_out > BASS_OUT;
        (0.5 * all + 0.25 * bass + 0.25 * treble + 0.3 * (sensitivity - 0.6)).clamp(0.0, 1.0)
    }

    /// Notices when a loud section begins or ends, and picks the colours.
    fn section(&mut self, f: &AudioFrame, energy: f32, dt: f32, colors: usize) {
        self.trend[0] = ease(self.trend[0], energy, 1.5, dt);
        self.trend[1] = ease(self.trend[1], energy, 6.0, dt);
        if self.presence == 0.0 {
            self.filled = 0;
            (self.open, self.bass_missed, self.expected) = (false, false, 0.0);
        }
        if self.filled < 8 {
            // The start of a song is not a build-up.
            self.trend[1] = self.trend[0];
        }
        self.quarter += energy * dt;
        self.elapsed += dt;

        // A drop cannot wait for averages: the first full bass after a while without any opens.
        let full = |i: usize| self.ranges[i].find(f.power[i]).1 > 0.8;
        self.bass_in = if full(0) && full(1) {
            self.bass_in.saturating_add(1)
        } else {
            0
        };
        if self.bass_in >= 2 && self.bass_missed && !self.open {
            self.switch(true, f.time, colors);
            self.drop_in(f.time);
        }

        if self.elapsed < QUARTER {
            return;
        }
        self.quarters.rotate_right(1);
        self.quarters[0] = self.quarter / self.elapsed;
        self.filled = (self.filled + 1).min(QUARTERS);
        (self.quarter, self.elapsed) = (0.0, 0.0);
        if self.filled < 8 {
            return;
        }
        let mean = |q: &[f32]| q.iter().sum::<f32>() / q.len() as f32;
        let now = mean(&self.quarters[..4]);
        let before = mean(&self.quarters[4..self.filled]);
        // The seconds before a change must not speak for or against the section it began.
        let settled = f.time - self.changed > 3.0;
        if self.open {
            let ended = now < before - SECTION_STEP || self.bass_out > BASS_OUT;
            if settled && (ended || now < 0.35) {
                self.switch(false, f.time, 0);
            }
        } else if self.bass_out == 0.0 && settled {
            if now > 0.5 && now > before + SECTION_STEP {
                self.switch(true, f.time, colors);
            } else if now > 0.62 {
                self.switch(true, f.time, 0);
            }
        }
        if f.time - self.colored > COLOR_TIRED && !f.silent {
            self.next_color(f.time, colors);
        }
    }

    fn switch(&mut self, open: bool, time: f64, colors: usize) {
        (self.open, self.changed) = (open, time);
        self.bass_missed &= !open;
        if time - self.colored > COLOR_HOLD {
            self.next_color(time, colors);
        }
    }

    fn next_color(&mut self, time: f64, colors: usize) {
        if colors > 0 {
            (self.index, self.colored) = ((self.index + 1) % colors, time);
        }
    }

    fn start(&mut self, height: f32, fall: f32, time: f64) {
        self.swell.start(height, fall);
        self.swelled.rotate_right(1);
        self.swelled[0] = time;
    }

    /// The first beat of a drop may come sooner after the last swell than others, but not as the
    /// fourth in a second. Then, or while the last one still rises, it makes that one stronger.
    fn drop_in(&mut self, time: f64) {
        let [last, .., third] = self.swelled;
        if time - last >= 0.1 && time - third > 1.05 {
            self.start(1.0, 0.5, time);
        } else {
            (self.swell.goal, self.swell.fall) = (1.0, 0.5);
        }
    }

    fn beat(&mut self, f: &AudioFrame, dt: f32, smoothing: f32) {
        let ready = f.time - self.swelled[0] >= MIN_GAP;
        // Two thirds of a beat in the middle of the setting.
        let part = 0.5 + 0.3 * smoothing;
        let Some(beat) = f.beat else {
            if f.onset && ready {
                self.start(0.75 * f.hit, 0.45 * part / 0.65, f.time);
                self.expected += 0.5 * (f.hit - self.expected);
            } else if ready {
                self.expected *= 0.99;
            }
            return;
        };
        self.silence = if f.silent { self.silence + dt } else { 0.0 };
        if self.silence > 0.75 * beat.period {
            // Longer than the pause between two dry drum hits: the music stopped.
            self.expected = 0.0;
            return;
        }
        let since = beat.period - beat.until;
        let before = beat.until < 0.25 * beat.period;
        if before {
            self.judged = false;
        }
        if !self.judged {
            self.heard = self.heard.max(f.hit);
        }
        let shown = if before {
            // An off-beat just before the beat must not take its place.
            self.expected
        } else if self.swell.age < 0.3 {
            self.swell.goal
        } else {
            0.0
        };
        let least = if beat.tapped { 0.5 } else { 0.0 };
        let fall = part * beat.period;
        let early = LATENCY + rise(smoothing);
        if f.onset && ready && self.judged && self.expected < 0.2 {
            // The grid lost the music, or it plays against the beat.
            self.start(0.75 * f.hit, fall, f.time);
        } else if ready && beat.until <= early && self.expected.max(least) > 0.15 {
            self.start(self.expected.max(least), fall, f.time);
        } else if !self.judged && f.hit > shown + 0.25 {
            // Stronger than expected, as on the first beat after a break.
            if ready {
                self.start(f.hit, fall, f.time);
            } else {
                self.swell.goal = f.hit;
            }
        }
        if !self.judged && !before && since > 0.07 {
            let heard = if self.heard > 0.15 { self.heard } else { 0.0 };
            self.expected += 0.6 * (heard - self.expected);
            if heard == 0.0 {
                self.swell.goal = least;
            }
            (self.judged, self.heard) = (true, 0.0);
        }
    }

    /// Follows the voices: the hue turns with their pitch, and the result is how far they rise
    /// above the last seconds, -1 to 1.
    fn melody(&mut self, f: &AudioFrame, dt: f32, flow: f32) -> f32 {
        let (mut level, mut turn) = (0.0, 0.0);
        if !f.silent {
            let db = 10.0 * (f.power[0] - f.power[1] - f.power[2]).max(1e-9).log10();
            // The new sound of a new section is not a melody.
            let slow: f32 = if self.presence == 0.0 {
                1e-3
            } else if f.time - self.changed < 2.0 {
                0.5
            } else {
                4.0
            };
            for (i, seconds) in [slow.min(0.15), slow].into_iter().enumerate() {
                self.middle[i] = ease(self.middle[i], db, seconds, dt);
                self.center[i] = ease(self.center[i], f.center, 2.0 * seconds, dt);
            }
            level = ((self.middle[0] - self.middle[1]) / 6.0).tanh();
            turn = (8.0 * (self.center[0] - self.center[1])).clamp(-1.0, 1.0);
        }
        self.turn = ease(self.turn, turn, 0.3 * flow, dt);
        level
    }

    /// The colour of the section, turned towards its neighbours by the melody and, before a
    /// drop, towards the colour that will follow.
    fn color(&self, palette: &[[u8; 3]]) -> [f32; 3] {
        let len = palette.len().max(1);
        let neighbour = if self.turn > 0.0 { 1 } else { len - 1 };
        let own = pick(palette, self.index);
        let turned = mix(
            own,
            pick(palette, self.index + neighbour),
            0.3 * self.turn.abs(),
        );
        let next = mix(turned, pick(palette, self.index + 1), 0.12 * self.tension);
        deepen(next, self.feel)
    }
}

fn pick(palette: &[[u8; 3]], index: usize) -> [f32; 3] {
    match palette.len() {
        0 => [1.0; 3],
        len => perceived(palette[index % len]),
    }
}

fn mix(a: [f32; 3], b: [f32; 3], part: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part)
}

/// Quiet passages get a purer colour.
fn deepen(color: [f32; 3], feel: f32) -> [f32; 3] {
    let white = color.into_iter().fold(1.0, f32::min);
    color.map(|c| c - 0.3 * (1.0 - feel) * white)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_right_after_a_beat_strengthens_it_instead_of_adding_a_flash() {
        let set = Setting {
            palette: &[],
            sensitivity: 0.6,
            smoothing: 0.5,
        };
        let full = |time| AudioFrame {
            time,
            power: [0.1, 0.1, 0.001],
            ..AudioFrame::default()
        };
        for (last, third, restarts) in [(0.05, 5.0, false), (0.3, 1.0, false), (0.3, 1.2, true)] {
            let mut live = Live::new(&[]);
            live.presence = 1.0;
            live.bass_missed = true;
            live.swell.start(0.4, 0.3);
            live.swell.age = last as f32;
            live.swelled = [10.0 - last, 9.5, 10.0 - third];
            for i in 0..2 {
                live.map(&full(10.0 + f64::from(i) * 0.02), 0.02, set);
            }
            assert!(live.open && live.swell.goal == 1.0);
            assert_eq!(live.swelled[0] >= 10.0, restarts);
        }
    }

    const DT: f32 = 1024.0 / 44_100.0;
    const SET: Setting = Setting {
        palette: &[[255, 47, 0]],
        sensitivity: 1.0,
        smoothing: 0.5,
    };

    /// Thirty seconds of a loud song, a silence, and a song 15 dB quieter. The energy of the
    /// quiet one after `seconds`.
    fn after_a_gap(gap: f32, seconds: f32) -> f32 {
        let mut live = Live::new(SET.palette);
        let loud = [0.1, 0.05, 0.001];
        let parts = [
            (30.0, loud),
            (gap, [0.0; 3]),
            (seconds, loud.map(|p| p * 0.03)),
        ];
        let mut time = 0.0;
        for (part, power) in parts {
            for _ in 0..(part / DT) as u32 {
                time += f64::from(DT);
                let frame = AudioFrame {
                    time,
                    power,
                    silent: power == [0.0; 3],
                    ..AudioFrame::default()
                };
                live.map(&frame, DT, SET);
            }
        }
        live.ranges[0].high
    }

    #[test]
    fn a_quiet_song_after_a_gap_is_learnt_quickly_and_a_break_is_not_a_gap() {
        let next_song = after_a_gap(2.5, 8.0);
        let break_in_song = after_a_gap(0.8, 8.0);
        // The loud part of the song was at -6 dB, the quiet one is at -25 dB.
        assert!(next_song < -16.0, "{next_song}");
        assert!(break_in_song > -12.0, "{break_in_song}");
    }
}
