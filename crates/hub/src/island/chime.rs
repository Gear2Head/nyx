//! The island's few short sounds. Each is made here from sine waves on its first use; none is a
//! recording. The user can turn them off, and none sounds while the microphone is open.

use std::{f32::consts::TAU, sync::OnceLock};

use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
    core::PCWSTR,
};

const RATE: u32 = 44_100;
/// How loud the loudest moment of each sound is, of the full scale.
const PEAK: f32 = 0.22;
/// The bytes before the samples.
const HEADER: usize = 44;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chime {
    /// The greeting: three soft bells going up.
    Hello,
    /// An approval is asked for: two short knocks, the second higher.
    Ask,
    /// The mascot is dizzy: one tone that wobbles down.
    Dizzy,
    /// A coding agent is done: two soft bells going up a fourth.
    Done,
    /// A coding agent failed: two low bells going down.
    Failed,
    /// A time is over: one long bell and its echo.
    Bell,
}

/// One bell: when it is struck and how long it rings, in seconds, its pitch in Hz when struck and
/// at its end, and how far the pitch wobbles, as a share.
struct Bell {
    at: f32,
    rings: f32,
    from: f32,
    to: f32,
    wobble: f32,
}

const fn bell(at: f32, rings: f32, pitch: f32) -> Bell {
    Bell {
        at,
        rings,
        from: pitch,
        to: pitch,
        wobble: 0.0,
    }
}

const HELLO: [Bell; 3] = [
    bell(0.0, 0.5, 392.0),
    bell(0.13, 0.6, 587.33),
    bell(0.28, 0.9, 880.0),
];
const ASK: [Bell; 2] = [bell(0.0, 0.22, 659.26), bell(0.12, 0.38, 987.77)];
const DONE: [Bell; 2] = [bell(0.0, 0.4, 523.25), bell(0.14, 0.7, 698.46)];
const FAILED: [Bell; 2] = [bell(0.0, 0.35, 392.0), bell(0.16, 0.6, 293.66)];
const BELL: [Bell; 2] = [bell(0.0, 1.1, 783.99), bell(0.35, 1.2, 523.25)];
const DIZZY: [Bell; 1] = [Bell {
    at: 0.0,
    rings: 0.8,
    from: 740.0,
    to: 294.0,
    wobble: 0.06,
}];

/// Starts `chime` over whichever still sounds and does not wait for it. Without a sound device it
/// is just silent.
pub fn play(chime: Chime) {
    let sound = wave(chime);
    // SAFETY: with SND_MEMORY the name is the address of a whole WAV file; this one is static, so
    // it outlives the sound that goes on after the call.
    let _ = unsafe {
        PlaySoundW(
            PCWSTR(sound.as_ptr().cast()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        )
    };
}

fn wave(chime: Chime) -> &'static [u8] {
    static HELLO_WAVE: OnceLock<Vec<u8>> = OnceLock::new();
    static ASK_WAVE: OnceLock<Vec<u8>> = OnceLock::new();
    static DIZZY_WAVE: OnceLock<Vec<u8>> = OnceLock::new();
    static DONE_WAVE: OnceLock<Vec<u8>> = OnceLock::new();
    static FAILED_WAVE: OnceLock<Vec<u8>> = OnceLock::new();
    static BELL_WAVE: OnceLock<Vec<u8>> = OnceLock::new();
    let (made, bells): (_, &[Bell]) = match chime {
        Chime::Hello => (&HELLO_WAVE, &HELLO),
        Chime::Ask => (&ASK_WAVE, &ASK),
        Chime::Dizzy => (&DIZZY_WAVE, &DIZZY),
        Chime::Done => (&DONE_WAVE, &DONE),
        Chime::Failed => (&FAILED_WAVE, &FAILED),
        Chime::Bell => (&BELL_WAVE, &BELL),
    };
    made.get_or_init(|| file(&samples(bells)))
}

/// The bells added up, as loud as [`PEAK`] at most.
fn samples(bells: &[Bell]) -> Vec<i16> {
    let rate = RATE as f32;
    let ends = bells.iter().map(|b| b.at + b.rings).fold(0.0, f32::max);
    let mut sum = vec![0.0_f32; (ends * rate) as usize];
    for bell in bells {
        let first = (bell.at * rate) as usize;
        let count = (bell.rings * rate) as usize;
        let mut turn = 0.0_f32;
        for (i, out) in sum.iter_mut().skip(first).take(count).enumerate() {
            let t = i as f32 / rate;
            let gone = t / bell.rings;
            let pitch = (bell.from + (bell.to - bell.from) * gone)
                * (1.0 + bell.wobble * (TAU * 7.0 * t).sin());
            turn = (turn + pitch / rate).fract();
            // A strike of 6 ms, then it dies away and is silent at its very end: no clicks.
            let loud = (t / 0.006).min(1.0) * (-4.5 * gone).exp() * (1.0 - gone);
            let tone = (TAU * turn).sin() + 0.22 * (TAU * 2.0 * turn).sin() * (1.0 - gone);
            *out += tone * loud;
        }
    }
    let highest = sum.iter().fold(f32::EPSILON, |most, s| most.max(s.abs()));
    sum.iter()
        .map(|s| (s / highest * PEAK * f32::from(i16::MAX)) as i16)
        .collect()
}

/// A WAV file of one channel with 16 bits a sample.
fn file(samples: &[i16]) -> Vec<u8> {
    let size = (samples.len() * 2) as u32;
    let mut file = Vec::with_capacity(HEADER + samples.len() * 2);
    file.extend(b"RIFF");
    file.extend((size + HEADER as u32 - 8).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    // PCM, one channel.
    file.extend(1_u16.to_le_bytes());
    file.extend(1_u16.to_le_bytes());
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 2).to_le_bytes());
    file.extend(2_u16.to_le_bytes());
    file.extend(16_u16.to_le_bytes());
    file.extend(b"data");
    file.extend(size.to_le_bytes());
    file.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chime_is_a_whole_short_quiet_wave_without_clicks() {
        for (chime, longest) in [
            (Chime::Hello, 1.3),
            (Chime::Ask, 0.6),
            (Chime::Dizzy, 0.9),
            (Chime::Done, 0.9),
            (Chime::Failed, 0.9),
            (Chime::Bell, 1.6),
        ] {
            let file = wave(chime);
            let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
            assert_eq!(&file[..4], b"RIFF");
            assert_eq!(number(4) as usize, file.len() - 8);
            assert_eq!(&file[36..40], b"data");
            assert_eq!(number(40) as usize, file.len() - HEADER);
            let samples: Vec<i32> = file[HEADER..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&two| i16::from_le_bytes(two).into())
                .collect();
            let seconds = samples.len() as f32 / RATE as f32;
            assert!((0.2..=longest).contains(&seconds), "{chime:?}: {seconds}");
            let peak = samples.iter().map(|s| s.abs()).max().unwrap();
            let wanted = PEAK * f32::from(i16::MAX);
            assert!((peak as f32 - wanted).abs() < 2.0, "{chime:?}: {peak}");
            assert!(samples[0].abs() < 10 && samples.last().unwrap().abs() < 10);
            let jump = samples.windows(2).map(|two| (two[1] - two[0]).abs()).max();
            assert!(jump.unwrap() < 2500, "{chime:?}: {jump:?}");
        }
    }
}
