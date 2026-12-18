//! Prints what the light shows for made-up music. Arguments: song, ballad, fast or speech, and
//! optionally the smoothing in percent.

#[path = "../tests/chain/mod.rs"]
mod chain;
#[path = "../tests/synth/mod.rs"]
mod synth;

use lantern_audio::AudioConfig;

fn main() {
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap_or_else(|| "song".into());
    let samples = match name.as_str() {
        "ballad" => synth::ballad(60.0),
        "fast" => synth::fast(40.0),
        "speech" => synth::speech(40.0),
        _ => synth::song(),
    };
    let mut config = AudioConfig::default();
    if let Some(percent) = args.next().and_then(|p| p.parse::<f32>().ok()) {
        config.smoothing = percent / 100.0;
    }
    let started = std::time::Instant::now();
    let shown = chain::play(&samples, config);
    let busy = started.elapsed().as_secs_f32() / (samples.len() as f32 / synth::RATE);
    println!("sec  perceived level in percent, 20 frames, * = beat known          low-high colour");
    for second in shown.chunks(20) {
        let levels = second.iter().map(|s| format!("{:3.0}", s.level * 100.0));
        let low = second.iter().fold(1.0, |a: f32, s| a.min(s.level)) * 100.0;
        let high = second.iter().fold(0.0, |a: f32, s| a.max(s.level)) * 100.0;
        let [r, g, b] = second
            .iter()
            .max_by(|a, b| a.level.total_cmp(&b.level))
            .unwrap()
            .color;
        println!(
            "{:3.0}{}{} {low:3.0}-{high:3.0} {r:02X}{g:02X}{b:02X}{}",
            second[0].time,
            if second[0].locked { '*' } else { ' ' },
            levels.collect::<String>(),
            if second.iter().any(|s| s.held) {
                " held"
            } else {
                ""
            },
        );
    }
    let step = |w: &[chain::Shown]| (w[1].level - w[0].level).abs();
    println!(
        "largest step {:.0}, flashes per second {}, tempo {:?}, {:.3}% of one core",
        shown.windows(2).map(step).fold(0.0, f32::max) * 100.0,
        chain::flashes(&shown),
        shown.last().and_then(|s| s.bpm),
        busy * 100.0,
    );
}
