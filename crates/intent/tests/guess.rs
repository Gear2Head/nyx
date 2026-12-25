use nyx_intent::{Guess, Intents, Slot};

fn t() -> Intents {
    let mut t = Intents::builtin();
    t.set_query_values("scene.apply", &["gece".into()]).unwrap();
    t
}

fn name(g: &Guess) -> String {
    let slot = g.found.slots.values().next().map(|s| match s {
        Slot::Color(c) => format!(":{},{},{}", c[0], c[1], c[2]),
        Slot::Level(l) => format!(":{l}"),
        Slot::Text(q) => format!(":{q}"),
    });
    format!("{}{}", g.found.intent, slot.unwrap_or_default())
}

/// What was heard and what must come first; two names when both are as likely.
const HEARD: &[(&str, &[&str])] = &[
    ("ışıkları ka", &["light.off"]),
    ("kları kapat", &["light.off"]),
    ("şıkları aç", &["light.on"]),
    ("ışıkları", &["light.on", "light.off"]),
    ("lambayı", &["light.on", "light.off"]),
    ("ışıkları söndü", &["light.off"]),
    ("kları söndür", &["light.off"]),
    ("ışıları kapa", &["light.off"]),
    ("işığı kapay", &["light.off"]),
    ("ışıkları kırmı yap", &["light.color:255,0,0"]),
    ("ışıkları mavi ya", &["light.color:0,0,255"]),
    ("kları yeşil yap", &["light.color:0,255,0"]),
    ("ışıkları turunç yap", &["light.color:255,128,0"]),
    ("ışıkları pem yap", &["light.color:255,105,180"]),
    ("ışığı bez yap", &["light.color:255,255,255"]),
    ("parlaklığı yüzde elli", &["light.brightness:50"]),
    ("laklığı yüzde otuz yap", &["light.brightness:30"]),
    ("parlaklığı art", &["light.up"]),
    ("parlaklığı azal", &["light.down"]),
    ("ekran parlaklığını art", &["screen.up"]),
    ("kran parlaklığını azalt", &["screen.down"]),
    ("ekran parlaklığı yüzde kırk y", &["screen.brightness:40"]),
    ("sesi yüz elli y", &["volume.set:50"]),
    ("sesi yüzde yirmi ya", &["volume.set:20"]),
    ("esi yüzde seksen yap", &["volume.set:80"]),
    ("sesi artı", &["volume.up"]),
    ("sesi aza", &["volume.down"]),
    ("müziği dur", &["media.pause"]),
    ("üziği durdur", &["media.pause"]),
    ("müziği devam et", &["media.play"]),
    ("sonraki şar", &["media.next"]),
    ("raki şarkı", &["media.next"]),
    ("önceki şar", &["media.prev"]),
    ("oyun mo", &["mode.game"]),
    ("müzik modunu a", &["mode.music"]),
    ("ekran modu a", &["mode.screen"]),
    ("saat ka", &["assistant.time"]),
    ("at kaç oldu", &["assistant.time"]),
    ("bluetooth'u a", &["bluetooth.on"]),
    ("wifi'yi a", &["wifi.on"]),
    ("spotify a", &["app.open:spotify"]),
    ("discord'u a", &["app.open:discord"]),
    ("gece sahnesi a", &["scene.apply:gece"]),
    ("ece sahnesini aç", &["scene.apply:gece"]),
    ("ledleri kap", &["light.off"]),
];

/// Whole orders the table does not know, which a model or the cloud may: none is asked about first
/// as if it were another one heard wrongly.
const OTHERS: &[&str] = &[
    "oyunu kapat",
    "oyunu başlat",
    "bilgisayarın sesini sustur",
    "videoyu aç",
    "aramayı durdur",
    "saati kur",
    "ekranı kur",
    "spotify'ı kur",
];

const TALK: &[&str] = &[
    "şu niçin",
    "defterini dolduruyoruz",
    "bugün çok yoruldum",
    "yarın ne yapsak",
    "hava çok güzel",
    "ne haber",
    "iyi geceler",
    "müzik çok güzel",
    "akşam ne yemek yapalım",
    "ben biraz dışarı çıkıyorum",
    "annem yarın geliyormuş",
    "bu filmi daha önce izlemiştim",
    "kapıyı kim çaldı",
    "çayı ocağa koydum",
    "toplantı saat üçte başlayacak",
    "sen de gelecek misin",
    "vallahi hiç haberim yok",
    "tamam o zaman görüşürüz",
    "bir saniye bekler misin",
    "kitabı masanın üstüne bıraktım",
    "çocuklar uyudu mu",
    "bence bu iş olmaz",
    "geçen hafta çok yağmur yağdı",
    "arabayı servise götürmem lazım",
    "faturaları ödemeyi unuttum",
    "bu akşam maç var",
    "şimdi nereden çıktı bu",
    "sana bir şey söyleyeceğim",
    "karnım çok acıktı",
    "hafta sonu pikniğe gidelim",
    "ödevini bitirdin mi",
    "dün gece hiç uyuyamadım",
    "o kadar da değil canım",
    "kahve ister misin",
    "bilgisayar yine dondu",
    "sesin çok güzel çıkıyor",
    "ışıl bugün gelmedi",
    "renkli kalemlerim nerede",
    "kapalı havuza gittik",
    "açık söylemek gerekirse",
    "saatlerce seni bekledim",
    "yeşil elmaları severim",
    "mavi gömleğimi ütüledin mi",
    "parkta yürüyüş yaptık",
    "sonra konuşuruz",
    "şarkı söylemeyi çok seviyor",
    "oyun oynamaktan sıkıldım",
    "ekrana bakmaktan gözüm ağrıdı",
    "yani demek istediğim şu",
    "hadi bakalım kolay gelsin",
];

fn comes_first(got: &[Guess], want: &[&str]) -> bool {
    let first: Vec<String> = got.iter().take(want.len()).map(name).collect();
    want.iter().all(|w| first.iter().any(|f| f == w))
}

#[test]
fn what_was_heard_in_part_is_guessed() {
    let t = t();
    let missed: Vec<String> = HEARD
        .iter()
        .filter_map(|(heard, want)| {
            let got = t.guesses(heard, &[]);
            let got_names: Vec<_> = got.iter().map(name).collect();
            (!comes_first(&got, want)).then(|| format!("{heard:?}: {got_names:?}"))
        })
        .collect();
    assert!(missed.is_empty(), "{missed:#?}");
}

#[test]
fn talk_is_not_guessed() {
    #[derive(serde::Deserialize)]
    struct Row {
        text: String,
        intent: Option<String>,
    }
    let corpus: Vec<Row> =
        serde_json::from_str(include_str!("../testdata/test_utterances.tr.json")).unwrap();
    let nulls = corpus.into_iter().filter(|r| r.intent.is_none());
    let t = t();
    let (mut strong, mut weak) = (Vec::new(), Vec::new());
    for text in TALK
        .iter()
        .map(|s| (*s).to_owned())
        .chain(nulls.map(|r| r.text))
    {
        for guess in t.guesses(&text, &[]).into_iter().take(1) {
            let line = format!("{text:?} -> {:?}", guess.text);
            if guess.strong { &mut strong } else { &mut weak }.push(line);
        }
    }
    assert!(strong.is_empty(), "{strong:#?}");
    assert!(weak.is_empty(), "{weak:#?}");
}

#[test]
fn another_order_is_not_taken_for_one_heard_in_part() {
    let t = t();
    let strong: Vec<_> = OTHERS
        .iter()
        .flat_map(|text| t.guesses(text, &[]).into_iter().map(move |g| (text, g)))
        .filter(|(_, guess)| guess.strong)
        .collect();
    assert!(strong.is_empty(), "{strong:#?}");
    let louder = t.guesses("bilgisayarın sesini sustur", &[]);
    assert!(louder.iter().all(|g| g.found.intent != "volume.up"));
    // What was cut or slipped still is.
    for text in [
        "ışıkları ka",
        "kları kapat",
        "ışıları kapa",
        "saat ka",
        "sesi aza",
    ] {
        assert!(t.guesses(text, &[])[0].strong, "{text}");
    }
}

#[test]
fn what_is_refused_or_cut_is_never_guessed() {
    let t = t();
    let long = "ışıkları ".repeat(40);
    for text in [
        "",
        "  ",
        &long,
        "ışıkları kapatma",
        "ışıkları kapatm",
        "sakın ışıkları ka",
        "spotify sesini kıs",
        "bebek ışığı kapa",
        "telefonun sesini kı",
        "ışıkları ka ve müziği dur",
        "ışıkları ka ama",
        "ışıkları mavi kırmızı yap",
        "wifi kapa",
        "bluetooth'u kapa",
        "zamanlayıcıyı ipta",
        "dosya oluşt",
    ] {
        assert_eq!(t.guesses(text, &[]), [], "{text:?}");
    }
    // Nor what only the history holds.
    let history = [
        ("wifi kapat".to_owned(), 9),
        ("belge oluştur".to_owned(), 9),
    ];
    assert_eq!(t.guesses("wifi kapa", &history), []);
}

#[test]
fn the_history_orders_equals_and_holds_titles() {
    let t = t();
    let first = |history: &[(String, u32)]| name(&t.guesses("ışıkları", history)[0]);
    assert_eq!(first(&[]), "light.on");
    assert_eq!(first(&[("ışıkları kapat".to_owned(), 5)]), "light.off");
    let history = [("spotify'da duman çal".to_owned(), 1)];
    let got = t.guesses("tifayda duman çal", &history);
    assert_eq!(got.first().map(name).as_deref(), Some("spotify.play:duman"));
}

#[test]
fn a_second_hearing_backs_a_guess_but_is_never_sure_alone() {
    let t = t();
    let both = t.guesses_with("ışıkları", "ışıkları kapa", &[]);
    assert_eq!(name(&both[0]), "light.off");
    let alone = t.guesses_with("zırva", "ışıkları ka", &[]);
    assert!(
        alone.is_empty() || alone.iter().all(|g| !g.strong),
        "{alone:?}"
    );
    assert_eq!(t.guesses_with("ışıkları", "ışıkları kapatma", &[]), []);
}

#[test]
fn a_heard_verb_keeps_the_opposite_out() {
    let t = t();
    for (heard, never) in [
        ("sesi biaz artır", "volume.down"),
        ("seviyesini azalt", "volume.up"),
        ("an parlaklığını artır", "screen.down"),
        ("müzikmodunu kapat", "mode.music"),
        ("müzikmodunu başlat", "mode.off"),
        ("müzii başlat", "media.pause"),
        ("aki şarkıyı kapat", "media.play"),
    ] {
        let found = t.guesses(heard, &[]);
        assert!(found.iter().all(|g| g.found.intent != never), "{heard}");
    }
    // Nor another thing's command, one about what was said before, or a name nobody said.
    let found = t.guesses("sesi yüzde 10 düşür", &[]);
    assert!(found.iter().all(|g| !g.found.intent.starts_with("light.")));
    for heard in [
        "onu kapat",
        "uygulamasını açar mısın",
        "yedekleme programını çalıştır",
    ] {
        assert_eq!(t.guesses(heard, &[]), [], "{heard}");
    }
    // Also when only the second hearing points at it.
    let found = t.guesses_with("ışıkları kapat hmm", "ışıkları aç", &[]);
    assert!(found.iter().all(|g| g.found.intent != "light.on"));
    for no in [
        "ışıkları kapamayın",
        "sakın açmayın ışıkları",
        "ışığı yakma",
    ] {
        assert!(t.guesses(no, &[]).is_empty(), "{no}");
    }
}

#[test]
fn an_app_is_guessed_by_the_way_its_name_is_said() {
    let t = t();
    for heard in ["lihnos a", "liknos gös", "lychnos a"] {
        let found = t.guesses(heard, &[]);
        assert_eq!(
            found.first().map(name).as_deref(),
            Some("app.open:lychnos"),
            "{heard}"
        );
    }
    for talk in [
        "lokmayı göster",
        "limonu göster",
        "bana yolu göster",
        "yakınlarda bir lokanta aç",
        "dün lihnos güzeldi",
    ] {
        assert_eq!(t.guesses(talk, &[]), [], "{talk}");
    }
}

#[test]
fn a_name_put_into_a_phrase_is_no_search() {
    let t = t();
    let found = t.guesses("YouTube'daç", &[]);
    assert!(
        found.iter().all(|g| g.found.intent == "app.open"),
        "{found:?}"
    );
}
