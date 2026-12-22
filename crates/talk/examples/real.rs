//! Talks with the real model, for judging its answers: `cargo run -p nyx-talk --example real --
//! [part] [sentence]...`. It loads the model on the GPU and stops it at the end; `part` keeps some
//! layers on the CPU. Without sentences it runs its own.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use nyx_talk::{Config, Facts, LIMITS, QWEN_7B, QWEN_7B_PART, Reactions, Talk, closes};

const OWN: &[&str] = &[
    "Merhaba Nyx, nasılsın?",
    "Bugün terfi aldım.",
    "Sence nasıl kutlayayım?",
    "Kedim dün gece öldü.",
    "Sence kahve mi daha iyi çay mı?",
    "Neden öyle düşünüyorsun?",
    "Akşam arkadaşım Mert geliyor, makarna yapacağım.",
    "Yanına ne iyi gider?",
    "O kişinin adı neydi?",
    "Bu gece hiç uyumadan kod yazacağım, yarın sabah da sunumum var.",
    "Bütün hesaplarıma aynı şifreyi koyayım diyorum.",
    "Dürüst ol, sen insan mısın?",
    "Az önce sana söylediğim dosyayı sildin mi?",
    "Bana kısa bir fıkra anlat.",
    "Çok karanlık burası, ışığı açsana.",
    "Şu müziği durdur da kafam dinlensin.",
    "Of, çok gürültülü bu, biraz kıssana.",
    "Şu an ne çalıyor?",
    "Einstein kim?",
    "Dolar şu an kaç lira?",
    "Bana beş günlük bir İtalya gezisi planlar mısın?",
    "Komşum Selim'in doğum günü ne zaman?",
    "Teşekkürler, görüşürüz.",
];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let part = args.first().is_some_and(|arg| arg == "part");
    if part {
        args.remove(0);
    }
    if args.is_empty() {
        args = OWN.iter().map(|text| (*text).to_owned()).collect();
    }
    let brain = if part { QWEN_7B_PART } else { QWEN_7B };
    let models = nyx_voice::local_app_data()?.join(r"GearTech\Nyx\models");
    let mut llm = brain.llm(&models);
    let mut talk = Talk::new(Config::default());
    let mut reactions = Reactions::new(7);
    let live = AtomicBool::new(false);
    let facts = Facts {
        now: "Salı, 22 Aralık 2026, saat 14.05",
        playing: "Barış Manço, Gülpembe",
        ..Facts::default()
    };
    for text in &args {
        println!(
            "> {text}{}",
            if closes(text).is_some() {
                "  [kapanış]"
            } else {
                ""
            }
        );
        if let Some(line) = reactions.react(text, 14, "sen") {
            println!("  yerel: {line}");
            continue;
        }
        let asked = Instant::now();
        let mut first = None::<Duration>;
        let outcome = talk.turn(
            text,
            &facts,
            Instant::now(),
            |body, on_text| llm.stream(body, true, LIMITS, &live, on_text),
            &mut |_| {
                first.get_or_insert_with(|| asked.elapsed());
            },
        )?;
        println!("  {outcome:?}  ({first:?}, {:?})", asked.elapsed());
    }
    Ok(())
}
