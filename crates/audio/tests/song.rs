//! Made-up music through the whole chain, judged by what the strip shows.

mod chain;
mod synth;

use chain::{FRAME, Shown, flashes, play};
use lantern_audio::AudioConfig;
use synth::SECTIONS;

/// Swells count as one when they rise by more than noise.
const RISE: f32 = 0.12;

fn within(shown: &[Shown], from: f32, to: f32) -> &[Shown] {
    let at = |t: f32| shown.partition_point(|s| s.time < t);
    &shown[at(from)..at(to)]
}

fn mean(shown: &[Shown]) -> f32 {
    shown.iter().map(|s| s.level).sum::<f32>() / shown.len() as f32
}

/// Typical difference between the darkest and the brightest moment of a second.
fn swing(shown: &[Shown]) -> f32 {
    let range = |s: &[Shown]| {
        let levels = || s.iter().map(|s| s.level);
        levels().fold(0.0, f32::max) - levels().fold(1.0, f32::min)
    };
    let mut all: Vec<f32> = shown.chunks(20).map(range).collect();
    all.sort_by(f32::total_cmp);
    all[all.len() / 2]
}

fn largest_step(shown: &[Shown]) -> f32 {
    let step = |w: &[Shown]| (w[1].level - w[0].level).abs();
    shown.windows(2).map(step).fold(0.0, f32::max)
}

/// Times of the brightest frame of every swell.
fn peaks(shown: &[Shown]) -> Vec<f32> {
    let (mut low, mut top, mut times) = (shown[0].level, shown[0], vec![]);
    let mut rising = false;
    for s in shown {
        if rising {
            if s.level > top.level {
                top = *s;
            } else if top.level - s.level > RISE / 2.0 {
                times.push(top.time);
                (rising, low) = (false, s.level);
            }
        } else if s.level - low > RISE {
            (rising, top) = (true, *s);
        } else {
            low = low.min(s.level);
        }
    }
    times
}

/// Mean and largest distance of the swells from a multiple of `period`.
fn misses(times: &[f32], period: f32) -> (f32, f32) {
    let off: Vec<f32> = times
        .iter()
        .map(|t| t - (t / period).round() * period)
        .collect();
    let worst = off.iter().fold(0.0, |a: f32, b| a.max(b.abs()));
    (off.iter().sum::<f32>() / off.len() as f32, worst)
}

/// Degrees between the hues of two colours.
fn turn(a: [u8; 3], b: [u8; 3]) -> f32 {
    let [a, b] = [a, b].map(|c| {
        let [r, g, b] = c.map(f32::from);
        (3f32.sqrt() * (g - b)).atan2(2.0 * r - g - b).to_degrees()
    });
    let off = (a - b).rem_euclid(360.0);
    off.min(360.0 - off)
}

#[test]
fn a_song_is_followed_through_its_sections() {
    let shown = play(&synth::song(), AudioConfig::default());
    let [_, build, drop, rest, again, outro, end, stop] = SECTIONS;
    let verse = within(&shown, 4.0, build);
    let chorus = within(&shown, drop + 1.0, rest);
    let second = within(&shown, again + 1.0, outro);
    let pause = within(&shown, rest + 3.0, again);

    // Brightness follows the song.
    assert!(mean(chorus) > mean(verse) + 0.15);
    assert!(mean(second) > mean(verse) + 0.15);
    assert!(mean(pause) < mean(verse) - 0.08);
    assert!(
        mean(within(&shown, drop - 3.0, drop)) > mean(within(&shown, build, build + 3.0)) + 0.1
    );
    assert!(mean(within(&shown, outro + 5.0, end)) < mean(pause) + 0.02);

    // A drop opens within a quarter of a second.
    for start in [drop, again] {
        let before = within(&shown, start - 0.2, start);
        let first = within(&shown, start, start + 0.25);
        let top = first.iter().map(|s| s.level).fold(0.0, f32::max);
        assert!(top > before[0].level + 0.35, "{start}: {top}");
    }

    // Beats are clear in the chorus, gentler in the verse and gone in the break.
    for loud in [chorus, second] {
        assert!((0.35..=0.6).contains(&swing(loud)), "{}", swing(loud));
    }
    assert!((0.1..0.28).contains(&swing(verse)), "{}", swing(verse));
    assert!(swing(pause) < 0.1, "{}", swing(pause));
    for part in [verse, chorus, second] {
        let times = peaks(part);
        let beats = part.len() as f32 * FRAME / 0.5;
        assert!(times.len() as f32 > 0.9 * beats, "{} {beats}", times.len());
        let (mean, worst) = misses(&times, 0.5);
        assert!(mean.abs() < 0.03 && worst < 0.07, "{mean} {worst}");
    }

    assert!(largest_step(&shown) < 0.45, "{}", largest_step(&shown));
    assert!(flashes(&shown) <= 3);
    assert!(
        !shown.iter().any(|s| s.held),
        "the flash limiter had to act"
    );

    // Both drops bring another colour. Elsewhere the hue only leans towards its neighbours.
    let color = |t: f32| within(&shown, t, t + 1.5 * FRAME)[0].color;
    for start in [drop, again] {
        let turned = turn(color(start - 0.5), color(start + 1.0));
        assert!(turned > 20.0, "{start}: {turned}");
    }
    for (from, to) in [
        (4.0, build),
        (build, drop),
        (drop + 2.0, rest),
        (again + 2.0, outro),
    ] {
        let colors = || within(&shown, from, to - 1.1).iter().map(|s| s.color);
        let jump = colors().zip(colors().skip(6)).map(|(a, b)| turn(a, b));
        let largest = jump.fold(0.0, f32::max);
        assert!(largest < 15.0, "{from}: {largest}");
    }

    // Silence glows, and takes a moment to get there.
    let last = shown.last().unwrap().level;
    assert!((0.1..0.25).contains(&last), "{last}");
    assert!(shown.last().unwrap().time > stop - 0.2);
}

#[test]
fn a_ballad_lives_without_invented_beats() {
    let shown = play(&synth::ballad(60.0), AudioConfig::default());
    let tail = &shown[60..];
    // It breathes over the phrases, but nothing strikes.
    let levels = || tail.iter().map(|s| s.level);
    let range = levels().fold(0.0, f32::max) - levels().fold(1.0, f32::min);
    assert!(range > 0.2, "{range}");
    assert!((0.02..0.15).contains(&swing(tail)), "{}", swing(tail));
    assert!(largest_step(&shown) < 0.3);
    assert!(flashes(&shown) <= 2);
    assert!(!shown.iter().any(|s| s.locked), "a beat without drums");
}

#[test]
fn fast_drums_are_followed_at_half_time() {
    let shown = play(&synth::fast(40.0), AudioConfig::default());
    let tail = within(&shown, 6.0, 40.0);
    let half = 2.0 * 60.0 / 174.0;
    let times = peaks(tail);
    let expected = 34.0 / half;
    assert!(
        (times.len() as f32 - expected).abs() < 2.0,
        "{}",
        times.len()
    );
    let gaps = times.windows(2).map(|w| w[1] - w[0]);
    assert!(
        gaps.clone().all(|g| (half - g).abs() < 0.11),
        "{:?}",
        gaps.collect::<Vec<_>>()
    );
    let (mean, worst) = misses(&times, half / 2.0);
    assert!(mean.abs() < 0.03 && worst < 0.07, "{mean} {worst}");
    assert!((0.35..=0.6).contains(&swing(tail)), "{}", swing(tail));
    assert!(flashes(&shown) <= 2 && !shown.iter().any(|s| s.held));
    let bpm = shown.last().unwrap().bpm.unwrap();
    assert!((bpm - 174.0).abs() < 2.0, "{bpm}");
}

#[test]
fn speech_has_no_beat_and_does_not_flicker() {
    let shown = play(&synth::speech(40.0), AudioConfig::default());
    assert!(!shown.iter().any(|s| s.locked));
    assert!(largest_step(&shown) < 0.3);
    assert!(flashes(&shown) <= 3);
}

#[test]
fn silence_fades_to_an_ember_and_stays_there() {
    let mut samples = synth::song();
    samples.truncate((30.0 * synth::RATE) as usize);
    samples.resize((40.0 * synth::RATE) as usize, 0.0);
    let shown = play(&samples, AudioConfig::default());
    let level = |t: f32| within(&shown, t, t + 0.2)[0].level;
    let (ember, loud) = (level(39.0), level(29.9));
    assert!(level(30.4) > ember + 0.1, "cut off: {}", level(30.4));
    assert!(level(33.0) < ember + 0.05);
    assert!(
        loud > ember + 0.2 && (0.1..0.25).contains(&ember),
        "{loud} {ember}"
    );
    assert!(shown.last().unwrap().color.iter().any(|c| *c > 3));
}

#[test]
fn smoothing_and_sensitivity_change_the_beat() {
    let mut samples = synth::song();
    samples.drain(..(24.0 * synth::RATE) as usize);
    samples.truncate((14.0 * synth::RATE) as usize);
    let chorus = |sensitivity, smoothing| {
        let config = AudioConfig {
            sensitivity,
            smoothing,
            ..AudioConfig::default()
        };
        let shown = play(&samples, config);
        let tail = within(&shown, 5.0, 14.0);
        (swing(tail), largest_step(tail), flashes(&shown))
    };
    let (punchy, flowing) = (chorus(0.6, 0.0), chorus(0.6, 1.0));
    assert!(
        punchy.0 > flowing.0 + 0.05 && punchy.1 > flowing.1 + 0.03,
        "{punchy:?} {flowing:?}"
    );
    assert!(chorus(1.0, 0.5).0 > chorus(0.0, 0.5).0 + 0.05);
    assert!(chorus(1.0, 0.0).2 <= 3);
}

/// The first drop, repeated.
fn chorus(seconds: f32, gain: f32) -> Vec<f32> {
    let song = synth::song();
    let at = |t: f32| (t * synth::RATE) as usize;
    let drop = &song[at(SECTIONS[2])..at(SECTIONS[3])];
    let repeated = drop.iter().cycle().take(at(seconds));
    repeated.map(|s| s * gain).collect()
}

#[test]
fn a_quieter_song_after_a_loud_one_finds_its_own_range() {
    // With a pause between the songs, and straight into the next one.
    for (gain, pause, after) in [
        (0.2, 6.0, 22.0),
        (0.2, 0.0, 28.0),
        (0.1, 6.0, 14.0),
        (0.1, 0.0, 18.0),
    ] {
        let mut samples = chorus(40.0, 1.0);
        samples.resize(samples.len() + (pause * synth::RATE) as usize, 0.0);
        samples.extend(chorus(44.0, gain));
        let shown = play(&samples, AudioConfig::default());
        let start = 40.0 + pause;
        let loud = mean(within(&shown, 30.0, 40.0));
        let quiet = mean(within(&shown, start + after, start + after + 6.0));
        assert!(quiet > loud - 0.09, "{gain} {pause}: {loud} {quiet}");
    }
}

#[test]
fn a_short_gap_or_a_break_does_not_turn_a_verse_into_a_chorus() {
    let verse = &synth::song()[..(14.0 * synth::RATE) as usize];
    for pause in [0.0, 1.5] {
        let mut samples = chorus(30.0, 1.0);
        samples.resize(samples.len() + (pause * synth::RATE) as usize, 0.0);
        samples.extend(verse);
        let shown = play(&samples, AudioConfig::default());
        let loud = mean(within(&shown, 20.0, 30.0));
        let calm = mean(within(&shown, 36.0 + pause, 44.0 + pause));
        assert!(calm < loud - 0.12, "{pause}: {loud} {calm}");
    }
}

#[test]
fn a_song_that_stops_takes_its_beat_and_tempo_along() {
    let mut samples = chorus(20.0, 1.0);
    samples.resize((30.0 * synth::RATE) as usize, 0.0);
    let shown = play(&samples, AudioConfig::default());
    let rises = |w: &[Shown]| w[1].level > w[0].level + 0.02;
    let after = within(&shown, 20.2, 30.0);
    assert!(!after.windows(2).any(rises), "beats in the silence");
    assert!(shown.iter().any(|s| s.bpm.is_some()));
    assert_eq!(shown.last().unwrap().bpm, None);
}
