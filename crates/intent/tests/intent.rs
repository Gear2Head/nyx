use nyx_intent::{Intents, Slot, color, fold, key, level, normalize};
use serde::Deserialize;
use std::time::Instant;

fn t() -> Intents {
    Intents::builtin()
}

fn intent(s: &str) -> Option<String> {
    t().match_text(s).map(|m| m.intent)
}

#[test]
fn normalize_turkish_case() {
    assert_eq!(normalize("İSTANBUL Işık"), "istanbul ışık");
    assert_eq!(normalize("IŞIKLARI AÇ!"), "ışıkları aç");
    assert_eq!(normalize("  ışıkları,   aç?? "), "ışıkları aç");
    assert_eq!(normalize("i\u{307}ç"), "iç");
    assert_eq!(normalize("youtube'da lofi aç"), "youtube lofi aç");
    assert_eq!(normalize("%50"), "yüzde 50");
}

#[test]
fn fold_and_keys() {
    assert_eq!(fold("ışıkları"), "isiklari");
    assert_eq!(key("ışıkları aç"), key("isiklari ac"));
    assert_eq!(key("ışığı aç"), key("ışıkları aç"));
    assert_eq!(key("ışıkları açar mısın"), "isik ac");
    assert_eq!(key("ışıkları açarmısın"), "isik ac");
    assert_eq!(key("açsana"), "ac");
    assert_eq!(key("açın"), "ac");
    assert_eq!(key("kapatır mısın"), "kapat");
    assert_eq!(key("kapatırmısın"), "kapat");
    assert_eq!(key("yapar"), "yap");
    assert_eq!(key("lambayı"), "lamb");
    assert_eq!(key("dur"), "dur");
}

#[test]
fn color_parser() {
    assert_eq!(color("kırmızı"), Some([255, 0, 0]));
    assert_eq!(color("maviye çevir"), Some([0, 0, 255]));
    assert_eq!(color("sıcak beyaz"), Some([255, 180, 107]));
    assert_eq!(color("beyaz"), Some([255, 255, 255]));
    assert_eq!(color("lacivert"), Some([0, 0, 128]));
    assert_eq!(color("turkuaz"), Some([0, 229, 238]));
    assert_eq!(color("masa"), None);
}

#[test]
fn level_parser() {
    assert_eq!(level("yüzde elli"), Some(50));
    assert_eq!(level("%75"), Some(75));
    assert_eq!(level("yarıya"), Some(50));
    assert_eq!(level("full"), Some(100));
    assert_eq!(level("yetmiş beş"), Some(75));
    assert_eq!(level("30"), Some(30));
    assert_eq!(level("yüzde yüz"), Some(100));
    assert_eq!(level("101"), None);
    assert_eq!(level("merhaba"), None);
}

#[test]
fn exact_and_slots() {
    let m = t().match_text("ışıkları aç").unwrap();
    assert_eq!((m.intent.as_str(), m.score), ("light.on", 1.0));
    let m = t().match_text("ışığı sıcak beyaz yap").unwrap();
    assert_eq!(m.intent, "light.color");
    assert_eq!(m.slots["color"], Slot::Color([255, 180, 107]));
    let m = t().match_text("parlaklığı yüzde elli yap").unwrap();
    assert_eq!(
        (m.intent.as_str(), &m.slots["level"]),
        ("light.brightness", &Slot::Level(50))
    );
    assert!(m.reply.is_some());
    let m = t().match_text("Spotify'da Tarkan çal").unwrap();
    assert_eq!(m.intent, "spotify.play");
    assert_eq!(m.slots["query"], Slot::Text("tarkan".into()));
    for (text, name) in [
        ("sabah kahvesi çalma listemi çal", "sabah kahvesi"),
        ("çalma listemi çal yolculuk", "yolculuk"),
        ("Spotify'da rock listemi çal", "rock"),
        ("spor playlistimi aç", "spor"),
    ] {
        let m = t().match_text(text).unwrap();
        assert_eq!(
            (m.intent.as_str(), &m.slots["query"]),
            ("spotify.playlist", &Slot::Text(name.into())),
            "{text}"
        );
    }
    let m = t().match_text("youtube'da lofi hip hop aç").unwrap();
    assert_eq!(
        (m.intent.as_str(), &m.slots["query"]),
        ("youtube.search", &Slot::Text("lofi hip hop".into()))
    );
    let m = t().match_text("krom aç").unwrap();
    assert_eq!(
        (m.intent.as_str(), &m.slots["query"]),
        ("app.open", &Slot::Text("chrome".into()))
    );
    assert_eq!(intent("youtube aç").as_deref(), Some("app.open"));
    let mut tb = t();
    assert_eq!(tb.match_text("gece sahnesini aç"), None);
    tb.set_query_values("scene.apply", &["gece".into()])
        .unwrap();
    assert_eq!(
        tb.match_text("gece sahnesini aç").unwrap().intent,
        "scene.apply"
    );
}

#[test]
fn fuzzy_and_ascii() {
    assert_eq!(intent("ışıkları açarmısın").as_deref(), Some("light.on"));
    assert_eq!(intent("isiklari ac").as_deref(), Some("light.on"));
    assert_eq!(intent("ISIKLARI KAPAT").as_deref(), Some("light.off"));
    let m = t().match_text("kırmızı yap ışığı").unwrap();
    assert_eq!(m.intent, "light.color");
    assert_eq!(m.slots["color"], Slot::Color([255, 0, 0]));
    let m = t().match_text("ışıkları kapt").unwrap();
    assert!(m.intent == "light.off" && m.score < 1.0);
}

/// What whisper wrote for spoken commands, with its capitals, apostrophes, digits and full stops.
#[test]
fn whisper_transcripts() {
    for (s, want) in [
        ("Işığı Maviye Al.", "light.color"),
        ("Işığı Mavi'ye al.", "light.color"),
        ("Işığı kapat.", "light.off"),
        ("Parlaklığı %50 yap.", "light.brightness"),
        ("Müziği durdur.", "media.pause"),
        ("Işıkları aç.", "light.on"),
    ] {
        assert_eq!(intent(s).as_deref(), Some(want), "{s:?}");
    }
    for (s, level) in [
        ("Parlaklığı %50 yap.", 50),
        ("Parlaklığı %50'ye al.", 50),
        ("parlaklığı yüzde elliye al", 50),
        ("ışığı yüzde yirmiye getir", 20),
        ("Işıkları %80'e çek.", 80),
    ] {
        let m = t().match_text(s).expect(s);
        assert_eq!(m.intent, "light.brightness", "{s:?}");
        assert_eq!(m.slots["level"], Slot::Level(level), "{s:?}");
    }
    assert_eq!(intent("ışığı al"), None);
    // A command cut short by the end of speech.
    assert_eq!(intent("Dur dur."), None);
}

/// Levels, misheard verbs and half sentences that must reach the right device or none.
#[test]
fn misheard_sentences_map_to_the_right_device() {
    for (s, want, level) in [
        ("Ses seviyesini %70 yapın.", "volume.set", 70),
        ("ses seviyesini yüzde kırk yap", "volume.set", 40),
        ("Sesi %45 yap.", "volume.set", 45),
        ("Ses yüzde 60 olsun.", "volume.set", 60),
        ("Parlaklı yüzde 35 yap.", "light.brightness", 35),
        ("Parlaklığı yüzde 35 yap.", "light.brightness", 35),
    ] {
        let m = t().match_text(s).expect(s);
        assert_eq!(m.intent, want, "{s:?}");
        assert_eq!(m.slots["level"], Slot::Level(level), "{s:?}");
    }
    // whisper writes "kız" for "kıs"; only after "ses" is it read as the verb
    for s in ["Sesi kız.", "sesi biraz kız", "ses seviyesini kız"] {
        assert_eq!(intent(s).as_deref(), Some("volume.down"), "{s:?}");
    }
    // and after the screen or the light
    for (s, want) in [
        ("Ekranın parlaklığını kız.", "screen.down"),
        ("ışıkları kız", "light.down"),
    ] {
        assert_eq!(intent(s).as_deref(), Some(want), "{s:?}");
    }
    for s in [
        // a timer is split off by the hub before the table sees the command
        "Lambaları 15 saniye sonra söndürmeye ayarlı.",
        "caz isimli çalman gerekmiyor.",
        "kızı çağır",
        // a step up or down is not a level to set
        "sesi yüzde 20 çıkar",
        // words said while she listened by mistake
        "rafın üstünde ayrı bir kutuda saklayalım",
        "toplayabileceğimize dair. Gerekirse trenle gidelim.",
        "defterini dolduruyoruz.",
        "şu niçin",
        "ve çiçekler aç.",
    ] {
        assert_eq!(intent(s), None, "{s:?}");
    }
}

#[test]
fn an_amount_is_a_step_and_a_target_is_a_level() {
    for (s, want, level) in [
        ("sesi yüzde on artır", "volume.up", 10),
        ("sesi yüzde 10 düşür", "volume.down", 10),
        ("sesi 20 artır", "volume.up", 20),
        ("Işığı yüzde 20 kıs.", "light.down", 20),
        ("parlaklığı yüzde 20 düşür", "light.down", 20),
        ("ışığı yirmi beş artır", "light.up", 25),
        ("ekran parlaklığını %30 azalt", "screen.down", 30),
        ("ekran parlaklığını 30 artırır mısın", "screen.up", 30),
        ("parlaklığı yüzde 20'ye düşür", "light.brightness", 20),
        ("parlaklığı yirmiye düşür", "light.brightness", 20),
        (
            "parlaklığı yüzde 20 seviyesine düşür",
            "light.brightness",
            20,
        ),
        ("ışığı 30 yap", "light.brightness", 30),
    ] {
        let m = t().match_text(s).expect(s);
        assert_eq!(m.intent, want, "{s:?}");
        assert_eq!(m.slots["level"], Slot::Level(level), "{s:?}");
    }
    for s in [
        "ışığı 20 artırma",
        "klimayı 2 artır",
        "ışığı 20 30 artır",
        "fiyatı yüzde 20 düşür",
    ] {
        assert_eq!(intent(s), None, "{s:?}");
    }
    assert_eq!(
        intent("youtube'da sesi 20 artır ara").as_deref(),
        Some("youtube.search")
    );
}

#[test]
fn radios_the_screen_and_light_steps() {
    for (s, want) in [
        ("interneti kapat", "wifi.off"),
        ("Wi-Fi'yi kapatır mısın?", "wifi.off"),
        ("kablosuzu kapat", "wifi.off"),
        ("wifi'yi aç", "wifi.on"),
        ("interneti aç", "wifi.on"),
        ("bluetooth'u aç", "bluetooth.on"),
        ("Bluetooth'u kapat.", "bluetooth.off"),
        ("ekranı karart", "screen.down"),
        ("ekran parlaklığını kıs", "screen.down"),
        ("ekranın parlaklığını biraz azalt", "screen.down"),
        ("ekran parlaklığını artır", "screen.up"),
        ("ışıkları kıs", "light.down"),
        ("biraz karart", "light.down"),
        ("parlaklığı artır", "light.up"),
        ("zamanlayıcıyı iptal et", "timer.cancel"),
    ] {
        assert_eq!(intent(s).as_deref(), Some(want), "{s:?}");
    }
    let m = t().match_text("ekran parlaklığını yüzde 40 yap").unwrap();
    assert_eq!(
        (m.intent.as_str(), &m.slots["level"]),
        ("screen.brightness", &Slot::Level(40))
    );
    let m = t().match_text("ekranın parlaklığını yüzde kırk olarak değiştir");
    assert!(
        m.as_ref().is_none_or(|m| m.intent.starts_with("screen")),
        "{m:?}"
    );
    assert_eq!(
        intent("parlaklığı yüzde 40 yap").as_deref(),
        Some("light.brightness")
    );
    for s in [
        "interneti kapatma",
        "bluetooth'u kapatma",
        "wifi şifresi ne",
        "ekranın parlaklığı kaç",
        "ekran parlaklığını kapatma",
        "zamanlayıcı kur",
        "aydınlatma nasıl",
        "aç",
        // a question or a statement about a radio never cuts it
        "wifi kapalı mı",
        "bluetooth kapalı mı",
        "wifi kapalı",
        "interneti kesti",
    ] {
        assert_eq!(intent(s), None, "{s:?}");
    }
    let m = intent("ekranı kapat");
    assert!(
        m.as_deref()
            .is_none_or(|m| !m.starts_with("screen") && !m.starts_with("light")),
        "{m:?}"
    );
}

#[test]
fn no_match() {
    for s in [
        "bugün hava nasıl olacak",
        "",
        "   ",
        "kapat",
        "x".repeat(300).as_str(),
        "{color} {query}",
    ] {
        assert_eq!(intent(s), None, "{s:?}");
    }
}

fn safe(tb: &Intents, s: &str) {
    let m = tb.match_text(s);
    assert!(m.is_none(), "{s:?} -> {m:?}");
}

#[test]
fn probes_never_act() {
    let mut tb = t();
    tb.set_query_values("scene.apply", &["gece".into(), "film".into()])
        .unwrap();
    for s in [
        "saniye bekle",
        "bu filmdeki aşk sahnesi",
        "sahne rm -rf / yap",
        "san bekle",
        "sahneyi yap",
        "sahne kırmızı yap",
        "ışıkları kapatma",
        "sakın ışıkları kapatma",
        "ışıkları kapatmasana",
        "ışıkları kapatmayın",
        "ışıkları kapatmak istemiyorum",
        "sesi kısma",
        "şarkıyı geçme",
        "oyunu kapat",
        "ışıkları ac\u{327}ma",
        "ışık aç'ma",
        "spotify'da çal",
        "parlaklığı yüzde yap",
        "ışığı yüzde elli kırmızı yap",
        "rengi değiştir",
    ] {
        safe(&tb, s);
    }
    let m = tb.match_text("şey bi saniye şarkıyı duraklatır mısın");
    assert!(m.is_none_or(|m| m.intent == "media.pause"));
    let m = tb.match_text("sahnede ışıkları kapat");
    assert!(m.is_none_or(|m| m.intent == "light.off"));
    let m = tb.match_text("hadi normal sabit ışığa geri dönelim");
    assert!(m.is_none_or(|m| m.intent == "mode.off"));
    let m = tb.match_text("sesi yüzde otuz yap");
    assert!(m.is_none_or(|m| m.intent.starts_with("volume")));
}

#[test]
fn negation_cannot_be_bypassed() {
    let mut tb = t();
    for s in [
        "ışıkları kapatmaa",
        "ışıkları kapatmmaa",
        "sesi kısmaa",
        "ışıkları yakmaa",
        "şarkıyı geçmee",
        "müziği çalma",
        "müzik çalma",
        "şarkı çalma",
        "müziği oynatma",
        "ekranı yansıtma",
        "ışıkları kapatmasak",
        "ışıkları kapatmadan",
        "ışıklar kapanmasınlar",
        "ışıklar kapanmasın",
        "ışıkları kapatmasınlar",
        "ışıkları kapatmaya",
        "ışıkları kapatmaya gerek yok",
        "ışıkları kapamta",
        "ışıkları kapatmamk",
    ] {
        safe(&tb, s);
    }
    // a user phrase never turns a negation into a command
    tb.merge_json(r#"[{"intent":"x.y","phrases":["müziği çalma"]}]"#)
        .unwrap();
    assert_ne!(
        tb.match_text("müziği çalma").map(|m| m.intent).as_deref(),
        Some("media.play")
    );
    for s in [
        "ekran yansıtma modunu aç",
        "ekran yansıtmayı başlat",
        "ışıkları kapatmayı bırak",
    ] {
        let m = t().match_text(s);
        assert!(m.is_none_or(|m| m.intent != "light.off"), "{s}");
    }
    assert_eq!(
        t().match_text("ekran yansıtma modunu aç").unwrap().intent,
        "mode.screen"
    );
    assert_eq!(
        t().match_text("spotify'da rock çalma listesini aç")
            .map(|m| m.intent)
            .as_deref(),
        Some("spotify.play")
    );
    let m = t().match_text("ışıkları kapatmak istiyorum");
    assert!(m.is_none_or(|m| m.intent == "light.off"));
}

#[test]
fn per_app_volume_and_compound() {
    let tb = t();
    for s in [
        "spotify sesini kıs",
        "discord sesini kıs",
        "bebeğin sesini kıs",
        "ışığı yüzde elli yap ve sesi kıs",
        "ışığı mavi kırmızı yap",
        "ışıkları aç ama sesi kıs",
        "ışığı yüzde yirmi yüzde elli yap",
    ] {
        safe(&tb, s);
    }
    assert_eq!(tb.match_text("sesi kıs").unwrap().intent, "volume.down");
    assert_eq!(
        tb.match_text("bilgisayarın sesini kıs").unwrap().intent,
        "volume.down"
    );
}

#[test]
fn owner_words_before_light_nouns() {
    let tb = t();
    for s in [
        "bebek ışığı kapat",
        "komşu ışığı kapat",
        "sokak ışıklarını kapat",
        "annemin ışığını aç",
    ] {
        safe(&tb, s);
    }
    assert_eq!(tb.match_text("ışıkları kapat").unwrap().intent, "light.off");
    assert_eq!(
        tb.match_text("parlaklık yüzde elli").unwrap().intent,
        "light.brightness"
    );
    assert_eq!(
        tb.match_text("odanın ışığını aç").unwrap().intent,
        "light.on"
    );
    assert_eq!(
        tb.match_text("mavi ışık yak").unwrap().intent,
        "light.color"
    );
}

#[derive(Deserialize)]
struct Row {
    intent: String,
    phrases: Vec<String>,
}

#[test]
fn every_table_phrase_matches_its_own_intent() {
    let rows: Vec<Row> = serde_json::from_str(include_str!("../data/phrases.tr.json")).unwrap();
    let mut tb = t();
    tb.set_query_values("scene.apply", &["gece".into()])
        .unwrap();
    let mut bad = Vec::new();
    for r in &rows {
        for p in &r.phrases {
            let q = match r.intent.as_str() {
                "scene.apply" => "gece",
                // "göster" shows Lychnos alone.
                "app.open" if p.contains("göster") => "lychnos",
                "app.open" => "chrome",
                _ => "lofi",
            };
            let text = p
                // A bare number before these is an amount, not a level.
                .replace("{level} düşür", "50'ye düşür")
                .replace("{level} artır", "50'ye artır")
                .replace("{color}", "mavi")
                .replace("{level}", "50")
                .replace("{query}", q);
            let got = tb.match_text(&text).map(|m| m.intent);
            if got.as_deref() != Some(r.intent.as_str()) {
                bad.push(format!("{p:?} -> {got:?} (want {})", r.intent));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} phrases fail:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn query_values_are_bounded() {
    let mut tb = t();
    let many: Vec<String> = (0..513).map(|i| format!("sahne{i}")).collect();
    assert!(tb.set_query_values("scene.apply", &many).is_err());
    assert!(tb.set_query_values("scene.apply", &many[..512]).is_ok());
    assert_eq!(
        tb.match_text("sahne7 sahnesini aç").unwrap().intent,
        "scene.apply"
    );
}

#[test]
fn near_miss_nulls() {
    let mut tb = t();
    tb.set_query_values("scene.apply", &["gece".into()])
        .unwrap();
    for s in [
        "ışıkları kapatma lütfen",
        "lambayı açma",
        "sesi artırma",
        "müziği durdurma",
        "şarkıyı atlama",
        "oyun modunu açma",
        "ekran modunu kapatma",
        "kırmızı yapma ışığı",
        "sakın sus",
        "asla dur",
        "sakın modu kapat",
        "sakın notlar dosyası oluştur",
        "sakın gizli klasörünü aç",
        "televizyonu aç",
        "klimayı kapat",
        "kapıyı kilitle",
        "ocağı yak",
        "arabanın sesini aç",
        "telefonun ışığını yak",
        "hava durumu nasıl",
        "bana bir fıkra anlat",
        "şu an dışarıda hava kaç derece",
        "kaç saat uyudum acaba",
        "ışık hızı kaç km",
        "yarın saat kaçta toplantı var",
        "çamaşır makinesini çalıştır",
        "youtube'dan para kazanmak istiyorum",
        "spotify abonelik ücreti kaç",
        "sesli mesaj gönder",
        "gece sahnesini ekle",
        "sahneye çık",
        "rk",
        "?!",
    ] {
        safe(&tb, s);
    }
}

#[test]
fn query_limits() {
    let tb = t();
    let long = "bir iki üç dört beş altı yedi sekiz";
    let m = tb.match_text(&format!("spotify'da {long} çal")).unwrap();
    assert_eq!(m.slots["query"], Slot::Text(long.into()));
    let longer = format!("spotify'da {long} dokuz çal");
    assert_eq!(tb.match_text(&longer), None);
    assert!(
        tb.match_text(&format!("spotify'da {} çal", "a".repeat(70)))
            .is_none()
    );
    let m = tb.match_text("spotify'da rock'n'roll çal").unwrap();
    assert_eq!(m.slots["query"], Slot::Text("rock'n'roll".into()));
    let m = tb.match_text("youtube'da kedi videoları aç").unwrap();
    assert_eq!(m.slots["query"], Slot::Text("kedi videoları".into()));
}

#[test]
fn override_missing_vs_broken() {
    assert!(Intents::load(Some(std::path::Path::new("Z:/does/not/exist.json"))).is_ok());
    let dir = std::env::temp_dir().join("nyx_intent_dir_test");
    std::fs::create_dir_all(&dir).unwrap();
    assert!(Intents::load(Some(&dir)).is_err());
}

#[test]
fn override_wins() {
    let mut tb = t();
    tb.merge_json(r#"[{"intent":"custom.x","phrases":["ışıkları aç","disko"],"reply":"hop"}]"#)
        .unwrap();
    let m = tb.match_text("ışıkları aç").unwrap();
    assert_eq!(
        (m.intent.as_str(), m.reply.as_deref()),
        ("custom.x", Some("hop"))
    );
    assert_eq!(tb.match_text("disko").unwrap().intent, "custom.x");
    assert_eq!(tb.match_text("ışıkları kapat").unwrap().intent, "light.off");
    assert!(
        tb.merge_json(r#"[{"intent":"a","phrases":["{bogus} aç"]}]"#)
            .is_err()
    );
    assert!(tb.merge_json("not json").is_err());
}

#[test]
fn speed() {
    let tb = t();
    println!(
        "intents {} phrases {}",
        tb.intent_count(),
        tb.phrase_count()
    );
    let n = 2000;
    let s = Instant::now();
    for _ in 0..n {
        std::hint::black_box(tb.match_text("bugün hava durumu nasıl olacak acaba"));
        std::hint::black_box(tb.match_text("ışıkları kapt"));
    }
    let per = s.elapsed() / (2 * n);
    println!("match avg {per:?}");
    let limit = if cfg!(debug_assertions) { 5000 } else { 1000 };
    assert!(per.as_micros() < limit, "{per:?}");
}

#[derive(Deserialize)]
struct Case {
    text: String,
    intent: Option<String>,
}

#[test]
fn corpus() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../testdata/test_utterances.tr.json")).unwrap();
    let mut tb = t();
    tb.set_query_values(
        "scene.apply",
        &[
            "gece".into(),
            "gün batımı".into(),
            "çalışma".into(),
            "dinlenme".into(),
            "odaklanma".into(),
            "sinema".into(),
            "film".into(),
        ],
    )
    .unwrap();
    let (mut pos, mut hit, mut fp) = (0, 0, 0);
    for c in &cases {
        let got = tb.match_text(&c.text).map(|m| m.intent);
        match &c.intent {
            Some(want) => {
                pos += 1;
                if got.as_ref() == Some(want) {
                    hit += 1;
                } else {
                    println!("MISS {:?} want {want} got {got:?}", c.text);
                }
            }
            None if got.is_some() => {
                fp += 1;
                println!("FALSE+ {:?} got {got:?}", c.text);
            }
            None => {}
        }
    }
    println!("accuracy {hit}/{pos} false positives {fp}");
    assert!(hit * 10 >= pos * 9, "accuracy {hit}/{pos}");
    assert_eq!(fp, 0);
}

#[test]
fn file_commands_carry_what_was_said() {
    for (said, intent, query) in [
        (
            "src içindeki dashboard css dosyasını aç",
            "file.open",
            "src içindeki dashboard css",
        ),
        ("nyx klasörünü açar mısın", "folder.open", "nyx"),
        (
            "masaüstünde raporlar klasörü oluştur",
            "folder.create",
            "masaüstünde raporlar",
        ),
        (
            "masaüstünde raporlar adında bir klasör aç",
            "folder.create",
            "masaüstünde raporlar",
        ),
        (
            "src içinde notlar md dosyası oluştur",
            "file.create",
            "src içinde notlar md",
        ),
    ] {
        let m = t().match_text(said).unwrap_or_else(|| panic!("{said}"));
        assert_eq!(m.intent, intent, "{said}");
        assert_eq!(m.slots["query"], Slot::Text(query.into()), "{said}");
    }
    assert_eq!(intent("notlar klasörü oluşturma"), None);
    assert_eq!(intent("notlar dosyasını açma"), None);
    assert_eq!(intent("notlar dosyasını sil"), None);
    assert_eq!(intent("dosya gezgini aç").as_deref(), Some("app.open"));
}

#[test]
fn a_title_is_looked_for_only_when_there_is_one() {
    let tb = t();
    for (said, title) in [
        ("Kolaj çal.", "kolaj"),
        ("Skapova çal", "skapova"),
        ("Bana biraz Duman çal", "duman"),
        ("Mor ve Ötesi çalar mısın?", "mor ve ötesi"),
        ("Sertab Erener Aşk şarkısını çal", "sertab erener aşk"),
        ("Müslüm Gürses çalsana", "müslüm gürses"),
        ("Yüksek Sadakat çal", "yüksek sadakat"),
        ("Romantik bir şeyler çal", "romantik bir şeyler"),
        ("Barış Manço çal", "barış manço"),
        ("Sezen Aksu çal", "sezen aksu"),
        ("Deli Mavi çal", "deli mavi"),
        ("Tarkan'dan Yolla çal", "tarkan'dan yolla"),
        ("Hadi bana Leyla çal", "leyla"),
        ("Elveda çal", "elveda"),
        ("Salonda Dans çal", "salonda dans"),
        ("mutfakta şarkısını çal", "mutfakta"),
        ("Yıldızların Altında çal", "yıldızların altında"),
        (
            "Müslüm Gürses'in Affet'ini çal",
            "müslüm gürses'in affet'ini",
        ),
        ("Sezen Aksu'dan çal", "sezen aksu'dan"),
    ] {
        assert_eq!(tb.match_text(said), None, "{said}");
        assert_eq!(tb.song(said).as_deref(), Some(title), "{said}");
    }
    for said in [
        "",
        "çal",
        "mısın",
        "bir şey çal",
        "bir şeyler çal",
        "bana bir şarkı çal",
        "onu çal",
        "kapıyı çal",
        "kapının zilini çal",
        "gitarı çal",
        "ıslık çal",
        "baştan çal",
        "en baştan çal",
        "yeniden çal",
        "tekrar çal",
        "devam et çal",
        "karışık çal",
        "aynısını çal",
        "aynı şarkıyı çal",
        "hepsini çal",
        "favorilerimi çal",
        "beğendiklerimi çal",
        "şarkıları çal",
        "parçaları çal",
        "daha yüksek çal",
        "daha kısık çal",
        "kısık sesle çal",
        "yüksek sesle çal",
        "hoparlörden çal",
        "mutfakta çal",
        "salonda çal",
        "odada müzik çal",
        "yatak odasında biraz müzik çalar mısın",
        "bana bahçede bir şeyler çal",
        "arka planda çal",
        "güzel bir şeyler çal",
        "başka bir şarkı çal",
        "zili çal",
        "alarmı çal",
        "telefonu çal",
        "sakın Duman çal",
        "Duman çalma",
        "Duman çaldı",
        "çalma listemi çal",
        "yeni listemi çal",
        "bebeğin sesini çal",
        "a b c d e f g h i çal",
        "spıt fayda çal",
    ] {
        assert_eq!(tb.song(said), None, "{said}");
    }
}

#[test]
fn searches_name_their_site_and_lists_their_name() {
    for (said, intent, query) in [
        (
            "Google üzerinden Radiohead arat.",
            "google.search",
            "radiohead",
        ),
        ("Google'da hava durumu ara", "google.search", "hava durumu"),
        (
            "YouTube üzerinden Radiohead arat",
            "youtube.search",
            "radiohead",
        ),
        ("Dev isimli çalma listemi çal", "spotify.playlist", "dev"),
        (
            "Belki başka bir biz isimli çalma listemi çal",
            "spotify.playlist",
            "belki başka bir biz",
        ),
    ] {
        let m = t().match_text(said).unwrap_or_else(|| panic!("{said}"));
        assert_eq!(m.intent, intent, "{said}");
        assert_eq!(m.slots["query"], Slot::Text(query.into()), "{said}");
    }
    for (said, want) in [
        ("Şarkı değiş.", "media.next"),
        ("Şarkıyı değiştir.", "media.next"),
        ("Bluetooth aç, aç.", "bluetooth.on"),
        ("Sıradakini çal", "media.next"),
        ("Sıradaki şarkıyı çal.", "media.next"),
        ("Bir sonrakini çal", "media.next"),
        ("Bir öncekini çal", "media.prev"),
        ("Sesi kısmı.", "volume.down"),
        ("Parlaklığı kısım.", "light.down"),
    ] {
        assert_eq!(intent(said).as_deref(), Some(want), "{said}");
    }
}

/// What a sentence put right by ear comes to, and whether it may run without a question.
fn by_ear(said: &str) -> Option<(String, String, bool)> {
    assert_eq!(t().match_text(said), None, "{said} needs no repair");
    let (found, repair) = t().match_sound(said)?;
    let query = match found.slots.get("query") {
        Some(Slot::Text(query)) => query.clone(),
        _ => String::new(),
    };
    Some((found.intent, query, repair.sure))
}

#[test]
fn a_name_written_by_ear_is_put_right() {
    for (said, intent, query) in [
        ("Bülü tutaç.", "bluetooth.on", ""),
        ("Bülü tutu aç", "bluetooth.on", ""),
        ("Bulu tut aç.", "bluetooth.on", ""),
        ("Bluetooth touch", "bluetooth.on", ""),
        ("Fifi aç.", "wifi.on", ""),
        ("Epic Arch", "app.open", "epic"),
        ("Epic Game Chart.", "app.open", "epic"),
        ("Epic Games Match", "app.open", "epic"),
        ("Epik geymsi aç", "app.open", "epic"),
        ("Stime aç.", "app.open", "steam"),
        ("Hroma aç.", "app.open", "chrome"),
        ("Hat sapı aç", "app.open", "whatsapp"),
        ("Diskordu aç", "app.open", "discord"),
        ("Duman spıt fayda çal", "spotify.play", "duman"),
        ("Hat sapı aç, aç.", "app.open", "whatsapp"),
        ("Yutupta kedi videosu ara", "youtube.search", "kedi"),
        ("Karlaklığı kız.", "light.down", ""),
        ("YouTube'da Cem Adrianaç", "youtube.search", "cem adrian"),
        ("Duman Spotify'da şal", "spotify.play", "duman"),
    ] {
        assert_eq!(
            by_ear(said),
            Some((intent.into(), query.into(), true)),
            "{said}"
        );
    }
    // The verb is whole, and only what was glued to it is wrong.
    for said in [
        "Spotify'açi.",
        "Spotify’açı",
        "Spotify'aç",
        "Spotify'yaç",
        "Spotify'ıaç",
    ] {
        assert_eq!(
            by_ear(said),
            Some(("app.open".into(), "spotify".into(), true)),
            "{said}"
        );
    }
    // An ending is not broken because it is no plain case.
    for said in [
        "Spotify'daki",
        "Discord'um",
        "Discord'umdan",
        "Steam'imiz",
        "Chrome'dakini",
    ] {
        assert!(!nyx_intent::glued(said), "{said}");
    }
    for said in ["Spotify'açi", "YouTube'daç", "Google'ıç", "Steam'dat"] {
        assert!(nyx_intent::glued(said), "{said}");
    }
    // The verb is broken as well, so it may have been another name or another wish.
    for said in [
        "YouTube'daç.",
        "YouTube'dç",
        "YouTube'daaç",
        "YouTube'taç",
        "YouTube'umdaaç",
        "Spotify'larındanaç",
    ] {
        assert_eq!(t().match_text(said), None, "{said}");
        let found = t().match_sound(said);
        assert!(found.is_none_or(|(_, repair)| !repair.sure), "{said}");
    }
    // Far enough off to ask first; so is what no light could be told from by ear.
    for said in ["Vışılır pembe yap", "Saçları pembe yap"] {
        assert_eq!(
            by_ear(said),
            Some(("light.color".into(), String::new(), false)),
            "{said}"
        );
    }
}

#[test]
fn an_ordinary_sentence_is_never_put_right() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../testdata/test_utterances.tr.json")).unwrap();
    let table = cases
        .iter()
        .filter(|c| c.intent.is_none())
        .map(|c| c.text.as_str());
    let said = [
        // Radios, stops and the like stay with what was really said.
        "Bu lütutu kapat",
        "Bulu tut, kapat",
        "Bülü tutu kapat",
        "Fifi kapat",
        "Bluetooth kapatsız",
        "Bülü tutu açma",
        "Stimi kapat",
        "Bilgisayarı kapat",
        // Turkish that sounds a little like a name.
        "Bulutu aç",
        "Bulut aç",
        "Bulutları göster",
        "Bütün kutuları aç",
        "Sistemi aç",
        "Stili aç",
        "Şimdi aç",
        "Kremi aç",
        "Kapıyı aç",
        "Kutuyu aç",
        "Hesabı aç",
        "Kitabı aç",
        "Mesajı aç",
        "Vitesi aç",
        "Vanayı aç",
        "Sayfayı aç",
        "Kaşıkları aç",
        "Ayakları aç",
        "Bir araç",
        "Kırmızı şal",
        "Buna ihtiyaç var",
        "Epey aç",
        "Etek al",
        "Pencereyi aç",
        "Kahveyi aç",
        "Dosyayı aç",
        "Defteri aç",
        "Çok aç",
        "Karnım aç",
        "Tüpü aç",
        "Süt al",
        "Gram altın kaç",
        "Yazıyı kırmızı yap",
        "Arka planı mavi yap",
        "Başlığı kırmızı yap",
        "Duvarı beyaz yap",
        "Yemeği sıcak yap",
        "Bardakları kır",
        "Aşkları anlat",
        "Bana bir hikaye anlat",
        "Bugün hava nasıl",
        "Yarın ne yapacağız",
        "Telefonu aç",
        "Televizyonu aç",
        "Bunu Türkçeye çevir",
        "Ne kadar kaldı",
        "Sana ne",
    ];
    let bad: Vec<String> = said
        .into_iter()
        .chain(table)
        .filter_map(|said| Some(format!("{said}: {:?}", t().match_sound(said)?)))
        .collect();
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn a_room_asks_only_for_playback() {
    for said in [
        "mutfakta çal",
        "odada müzik çal",
        "yatak odasında müzik çal",
    ] {
        assert_eq!(nyx_intent::playback(said), Some(true), "{said}");
    }
    for said in ["Salonda Dans çal", "mutfakta kapıyı çal"] {
        assert_eq!(nyx_intent::playback(said), Some(false), "{said}");
    }
}

#[test]
fn lychnos_opens_by_the_ways_it_is_said() {
    let t = t();
    let opened = |text: &str| {
        let found = t.match_text(text);
        found.is_some_and(|m| {
            m.intent == "app.open" && m.slots["query"] == Slot::Text("lychnos".into())
        })
    };
    for name in [
        "lychnos", "lihnos", "lüknos", "luknos", "liknos", "lyknos", "lichnos", "lihnoz", "lüknoz",
        "likhnos", "Lihnos'u", "lüknosu",
    ] {
        for verb in ["aç", "göster"] {
            let text = format!("{name} {verb}");
            assert!(opened(&text), "{text}");
        }
    }
    for text in [
        "lychnos açar mısın",
        "lüknos uygulamasını aç",
        "lihnos'u gösterir misin",
    ] {
        assert!(opened(text), "{text}");
    }
    // A slip of the ear is put right like other app names.
    let (found, _) = t.match_sound("lihnus aç").unwrap();
    assert_eq!(found.slots["query"], Slot::Text("lychnos".into()));
}

#[test]
fn ordinary_words_do_not_open_lychnos() {
    let t = t();
    let lychnos = Slot::Text("lychnos".into());
    for word in [
        "limonu",
        "lokumu",
        "likörü",
        "lüksü",
        "linki",
        "listeyi",
        "lastiği",
        "lisansı",
        "kinoyu",
        "piknik",
        "tekniği",
        "klinik",
        "ligi",
        "lokmayı",
        "likiti",
        "ışıkları",
        "müziği",
        "görev yöneticisini",
        "görev yöneticisi",
    ] {
        for verb in ["aç", "göster", "başlat"] {
            let text = format!("{word} {verb}");
            let found = t
                .match_text(&text)
                .or_else(|| t.match_sound(&text).map(|(m, _)| m));
            assert!(
                found.is_none_or(|m| m.slots.get("query") != Some(&lychnos)),
                "{text}"
            );
        }
    }
    assert_eq!(intent("lihnos'u açma"), None);
    assert_eq!(intent("lihnos gösterme"), None);
    // Only Lychnos is opened by "göster".
    assert_eq!(intent("spotify göster"), None);
}

#[test]
fn what_took_place_or_is_asked_is_no_order() {
    let tb = t();
    for s in [
        "interneti kapattın mı",
        "interneti kapattı",
        "wifi'yi kapattılar",
        "bluetooth'u kapattın mı",
        "kapattın mı interneti",
        "interneti kapatalım mı",
        "bluetooth'u kapatsak mı",
        "zamanlayıcıyı iptal ettin mi",
        "zamanlayıcıyı sildin mi",
        "ışıkları kapattın mı acaba",
        "sesi kıstın mı",
        "müziği başlattı",
        "spotify'ı başlattın mı",
        "şarkıyı geçtin mi",
        "durdun mu",
        // complaints about what went the same way already
        "ses kısıldı",
        "parlaklık azaldı",
        "oda karardı",
        // how something is
        "ses açık mı",
        "parlaklık yüzde elli mi",
        "daha yüksek ses istemiyorum",
        "ışıkları kapatıp açtın mı",
        // about a song, not a wish to hear it
        "bir sonraki şarkı ne",
        "bir sonraki şarkı hangisi",
        "bir sonraki şarkı ne zaman başlıyor",
        "bir önceki şarkı neydi",
        "bir önceki şarkı çok güzeldi",
        "bir sonraki şarkıyı kim söylüyor",
        "bir önceki şarkıyı beğenmedim",
        "bir sonraki şarkı çok güzel",
        // the order hangs on what is asked first
        "hava karardı mı ışıkları aç",
        "güneş doğdu mu ışıkları kapat",
        "bebek uyudu mu sesi kıs",
        "annem geldi mi ışıkları aç",
    ] {
        safe(&tb, s);
    }
    for (s, want) in [
        ("saat kaçtı", "assistant.time"),
        ("efekt modunu kapatsana gözüm yoruldu", "mode.off"),
        ("geç oldu mu saati öğrenebilir miyim", "assistant.time"),
        ("saat kaç oldu", "assistant.time"),
        ("ışıkları kapatalım mı", "light.off"),
        ("interneti kapatır mısın", "wifi.off"),
        ("şarkıyı atlayalım mı", "media.next"),
        ("sonraki şarkıya atlayalım mı", "media.next"),
        ("oynatmaya başlayalım mı", "media.play"),
        ("ışıklar mavi olsun mu", "light.color"),
        ("bir sonraki şarkı", "media.next"),
        ("bir sonraki şarkı gelsin", "media.next"),
        ("bir sonraki şarkı lütfen", "media.next"),
        ("bir sonraki şarkıya geçiversene", "media.next"),
        ("bir sonraki şarkıya geçiniz", "media.next"),
        ("bir sonraki şarkıya geçebilirmisin", "media.next"),
        ("bir sonraki şarkıya geçsen", "media.next"),
        ("bir sonraki şarkıya gidelim", "media.next"),
        ("bir sonraki şarkıyı çalsan", "media.next"),
        ("bir sonraki şarkı lütfen Nyx", "media.next"),
        ("ne olur bir sonraki şarkıya geç", "media.next"),
        ("bir sonraki şarkı ne olur", "media.next"),
        ("sesi biraz daha kıs duydun mu", "volume.down"),
        ("önceki şarkıya dön oldu mu", "media.prev"),
        ("oda ışıklarını kapat çıktım", "light.off"),
        ("oyun modunu iptal et film bitti", "mode.off"),
        ("bir önceki şarkıyı açınız", "media.prev"),
        ("bir önceki şarkıya dönebilirmisin", "media.prev"),
        ("bu şarkıyı istemiyorum sonraki şarkıya geç", "media.next"),
        ("artık istemiyorum müziği durdur", "media.pause"),
        ("istemiyorum kapat ışıkları", "light.off"),
        ("spotify'da gitti gideli çal", "spotify.play"),
        ("google'da maçı kim kazandı ara", "google.search"),
    ] {
        assert_eq!(intent(s).as_deref(), Some(want), "{s:?}");
    }
}

#[test]
fn a_name_may_be_calm_or_forbid() {
    let mut tb = t();
    tb.set_query_values("scene.apply", &["Sakin".to_string()])
        .unwrap();
    for (s, want, name) in [
        ("sakin çalma listemi çal", "spotify.playlist", "sakin"),
        ("sakin sahnesini aç", "scene.apply", "Sakin"),
        (
            "sakin şarkılar spotifyda çal",
            "spotify.play",
            "sakin şarkılar",
        ),
        ("sakin klasörünü aç", "folder.open", "sakin"),
        ("Sakın Gelme spotify'da çal", "spotify.play", "sakın gelme"),
        (
            "asla vazgeçme youtube'da aç",
            "youtube.search",
            "asla vazgeçme",
        ),
    ] {
        let m = tb.match_text(s).unwrap_or_else(|| panic!("{s}"));
        assert_eq!(m.intent, want, "{s}");
        assert_eq!(m.slots["query"], Slot::Text(name.into()), "{s}");
    }
    for title in ["Seni İstemiyorum", "Para İstemem", "Sezen Aksu İstemem"] {
        assert!(tb.song(&format!("{title} çal")).is_some(), "{title}");
    }
}

#[test]
fn an_order_for_tomorrow_does_not_run_now() {
    let tb = t();
    for s in [
        "yarın ışıkları aç",
        "ışıkları yarın mavi yap",
        "yarın müziği durdur",
        "parlaklığı yarın düşür",
        "sesi yarın yap",
        "yarın ışıklarım açılsın",
        "yarın müziği çal",
        "yarın uyanacağım zaman oda ışıklarını mavi yap",
        "yarın uyanacağım zaman sesi yüzde elli yap",
        "yarın kalkacağım saatte ışıkları mavi yap",
        "yarın ışıkları kapatmam lazım",
        "yarın kalkıcam saatte ışıkları mavi yap",
        "yarın sabah misafirim var saat yedide oda ışıklarını yüzde elli yap",
    ] {
        safe(&tb, s);
    }
    for s in [
        "yarın müziği çal",
        "yarın sabah müziği çal",
        "yarın müzik çal",
    ] {
        assert_eq!(tb.song(s), None, "{s:?}");
    }
    assert!(tb.song("yeni yarın şarkısını çal").is_some());
    assert_eq!(tb.song("Yarın Yok çal").as_deref(), Some("yarın yok"));
    for (s, want) in [
        ("yarın erken kalkacağım oda ışıklarını kapat", "light.off"),
        (
            "yarın erken kalkmam lazım, oda ışıklarını kapat",
            "light.off",
        ),
        ("yarın erken kalkıcam, oda ışıklarını kapat", "light.off"),
        ("yarın sınavım var bir sonraki şarkıya geç", "media.next"),
        ("yarın görüşürüz müziği durdur", "media.pause"),
        ("yarın görüşürüz saat kaç", "assistant.time"),
        (
            "yarın işim var saat geç oldu oda ışıklarını kapat",
            "light.off",
        ),
        (
            "yarın işim var saat geç oldu bilgisayarın sesini kıs",
            "volume.down",
        ),
        (
            "yarın erken kalkacağım saat çok geç oda ışıklarını kapat",
            "light.off",
        ),
    ] {
        assert_eq!(intent(s).as_deref(), Some(want), "{s:?}");
    }
    assert_eq!(level("yarın"), None);
    assert_eq!(level("yarıya"), Some(50));
}

#[test]
fn every_level_is_heard_in_words_and_with_an_ending() {
    const TENS: [(&str, &str); 10] = [
        ("", ""),
        ("on", "ona"),
        ("yirmi", "yirmiye"),
        ("otuz", "otuza"),
        ("kırk", "kırka"),
        ("elli", "elliye"),
        ("altmış", "altmışa"),
        ("yetmiş", "yetmişe"),
        ("seksen", "seksene"),
        ("doksan", "doksana"),
    ];
    const UNITS: [(&str, &str); 10] = [
        ("", ""),
        ("bir", "bire"),
        ("iki", "ikiye"),
        ("üç", "üçe"),
        ("dört", "dörde"),
        ("beş", "beşe"),
        ("altı", "altıya"),
        ("yedi", "yediye"),
        ("sekiz", "sekize"),
        ("dokuz", "dokuza"),
    ];
    let tb = t();
    let check = |n: u8, said: &str| {
        let m = tb.match_text(said).unwrap_or_else(|| panic!("{said}"));
        assert_eq!(m.slots["level"], Slot::Level(n), "{said}");
    };
    for n in 0..=100 {
        let (bare, to) = match (n / 10, n % 10) {
            (0, 0) => ("sıfır".to_owned(), "sıfıra".to_owned()),
            (10, _) => ("yüz".to_owned(), "yüze".to_owned()),
            (tens, 0) => {
                let (bare, to) = TENS[usize::from(tens)];
                (bare.to_owned(), to.to_owned())
            }
            (tens, unit) => {
                let (tens, unit) = (TENS[usize::from(tens)].0, UNITS[usize::from(unit)]);
                (format!("{tens} {}", unit.0), format!("{tens} {}", unit.1))
            }
        };
        check(n, &format!("sesi yüzde {bare} yap"));
        check(n, &format!("sesi yüzde {to} getir"));
        check(n, &format!("parlaklık yüzde {bare}"));
        check(n, &format!("Parlaklığı %{n} yap."));
        // Without "yüzde" a lone "bir" or "ona" is mostly no number.
        if n > 10 {
            check(n, &format!("sesi {bare} yap"));
            check(n, &format!("sesi {to} getir"));
        }
    }
    let m = tb.match_text("ışıkları mora çevir").unwrap();
    assert_eq!(m.slots["color"], Slot::Color([128, 0, 255]));
}
