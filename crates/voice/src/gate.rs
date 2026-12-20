/// 20 ms at 16 kHz.
pub const FRAME: usize = 320;

const ATTACK: u32 = 2;
const HANGOVER: u32 = 25;
pub const HANGOVER_FRAMES: usize = HANGOVER as usize;
/// 8 s; a longer "speech" is steady noise, which then becomes the floor.
const MAX_SPEECH: u32 = 400;
const RATIO: f32 = 3.0;
const MIN_LEVEL: f32 = 200.0;
const MIN_FLOOR: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vad {
    Silence,
    Start,
    Speech,
    End,
}

/// RMS noise gate over an adaptive floor, with attack and hangover.
#[derive(Debug)]
pub struct Gate {
    floor: f32,
    active: bool,
    run: u32,
    length: u32,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            floor: MIN_LEVEL / RATIO,
            active: false,
            run: 0,
            length: 0,
        }
    }
}

impl Gate {
    pub fn push(&mut self, frame: &[i16]) -> Vad {
        let level = rms(frame);
        let loud = level > (self.floor * RATIO).max(MIN_LEVEL);
        if !self.active {
            // Falls fast so a quiet room is learnt quickly, rises slowly so speech onsets do not lift it.
            let rate = if level < self.floor { 0.1 } else { 0.01 };
            self.floor = (self.floor + (level - self.floor) * rate).max(MIN_FLOOR);
            self.run = if loud { self.run + 1 } else { 0 };
            if self.run < ATTACK {
                return Vad::Silence;
            }
            (self.active, self.run, self.length) = (true, 0, 0);
            return Vad::Start;
        }
        self.run = if loud { 0 } else { self.run + 1 };
        self.length += 1;
        if self.run >= HANGOVER || self.length >= MAX_SPEECH {
            if self.length >= MAX_SPEECH {
                self.floor = self.floor.max(level);
            }
            (self.active, self.run) = (false, 0);
            return Vad::End;
        }
        Vad::Speech
    }

    pub fn active(&self) -> bool {
        self.active
    }
}

/// A frame's RMS as 0 to 1 for the island's listening bars: -55 dBFS, a quiet room, is 0 and
/// -15 dBFS, close loud speech, is 1, evenly in decibels as the ear hears it.
pub(crate) fn loudness(rms: f32) -> f32 {
    const QUIET: f32 = -55.0;
    const LOUD: f32 = -15.0;
    if rms.is_nan() || rms <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * (rms / 32768.0).log10();
    ((db - QUIET) / (LOUD - QUIET)).clamp(0.0, 1.0)
}

pub(crate) fn rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f64 = frame.iter().map(|&sample| f64::from(sample).powi(2)).sum();
    (sum / frame.len() as f64).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amplitude: f32) -> [i16; FRAME] {
        std::array::from_fn(|i| (amplitude * (i as f32 * 0.3).sin()) as i16)
    }

    fn run(gate: &mut Gate, frame: &[i16], count: usize) -> Vec<Vad> {
        (0..count).map(|_| gate.push(frame)).collect()
    }

    #[test]
    fn silence_never_opens() {
        let mut gate = Gate::default();
        assert!(
            run(&mut gate, &tone(50.0), 500)
                .iter()
                .all(|&vad| vad == Vad::Silence)
        );
        assert!(
            run(&mut gate, &[0; FRAME], 50)
                .iter()
                .all(|&vad| vad == Vad::Silence)
        );
    }

    #[test]
    fn speech_opens_after_attack_and_closes_after_hangover() {
        let mut gate = Gate::default();
        run(&mut gate, &tone(30.0), 50);
        assert_eq!(
            run(&mut gate, &tone(3000.0), 3),
            [Vad::Silence, Vad::Start, Vad::Speech]
        );
        let tail = run(&mut gate, &tone(30.0), HANGOVER as usize);
        assert!(
            tail[..HANGOVER as usize - 1]
                .iter()
                .all(|&vad| vad == Vad::Speech)
        );
        assert_eq!(tail.last(), Some(&Vad::End));
        assert!(!gate.active());
    }

    #[test]
    fn single_click_is_ignored_and_short_pause_keeps_speech() {
        let mut gate = Gate::default();
        assert_eq!(gate.push(&tone(5000.0)), Vad::Silence);
        assert_eq!(gate.push(&tone(30.0)), Vad::Silence);
        run(&mut gate, &tone(3000.0), 2);
        assert!(
            run(&mut gate, &tone(30.0), 10)
                .iter()
                .all(|&vad| vad == Vad::Speech)
        );
        assert_eq!(gate.push(&tone(3000.0)), Vad::Speech);
    }

    #[test]
    fn loudness_runs_from_a_quiet_room_to_close_speech() {
        assert_eq!(loudness(0.0), 0.0);
        assert_eq!(loudness(f32::NAN), 0.0);
        assert_eq!(loudness(30.0), 0.0, "-71 dBFS is below the floor");
        assert_eq!(loudness(32767.0), 1.0);
        let middle = loudness(32768.0 * 10f32.powf(-35.0 / 20.0));
        assert!(
            (middle - 0.5).abs() < 1e-3,
            "-35 dBFS is half way: {middle}"
        );
        assert!(loudness(rms(&tone(3000.0))) > loudness(rms(&tone(300.0))));
    }

    #[test]
    fn floor_adapts_to_steady_noise() {
        let mut gate = Gate::default();
        let events = run(&mut gate, &tone(1000.0), 1000);
        assert_eq!(events.iter().filter(|&&vad| vad == Vad::Start).count(), 1);
        assert_eq!(events.iter().filter(|&&vad| vad == Vad::End).count(), 1);
        assert!(!gate.active());
        assert_eq!(gate.push(&tone(1000.0)), Vad::Silence);
        run(&mut gate, &tone(1000.0), 10);
        assert_eq!(run(&mut gate, &tone(8000.0), 2)[1], Vad::Start);
    }
}
