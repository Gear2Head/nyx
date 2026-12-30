//! The Gizlilik page: every feature that can send something out of this computer, with what goes,
//! where to, when, and whether it is on now. That is read from the features themselves each time;
//! nothing is kept here. A test compares [`OUT`] with the addresses in the code, so a new one needs
//! a row.
//!
//! What stays here has no row: hearing, speaking, translating, summing up, the screen's text and
//! tasks, the calendar file, the light and the links to programs on this computer.

use nyx_light::ui::{AppWindow, OutRow, Privacy};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{chat, cloud, island, mcp, rain, saves, shell, sitewatch, voice, watch, weather};

/// Whether something goes out now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    On,
    Off,
    /// Nothing by itself; only for what the user asks at that moment.
    Asked,
}

/// Where the switch is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Switch {
    /// A page of the hub and its name.
    Page(i32, &'static str),
    /// The island's panel: the words of songs, or the sending of files.
    Songs,
    Files,
    /// There is none in the window: it is spoken, or it happens only when asked for.
    None,
}

struct Out {
    name: &'static str,
    what: &'static str,
    to: &'static str,
    when: &'static str,
    /// The addresses this is in the code; what a program of its own calls is not known here.
    #[cfg_attr(not(test), allow(dead_code))]
    hosts: &'static [&'static str],
    switch: Switch,
    /// The state, and what else there is to know of it now.
    now: fn() -> (State, String),
}

const ASSISTANT: Switch = Switch::Page(shell::ASSISTANT_PAGE, "Asistan");

const OUT: &[Out] = &[
    Out {
        name: "Bulut yardımı",
        what: "Söylediğin veya yazdığın cümle, son konuşma, komutların ve araçların adları; hafıza açıksa ilgili birkaç kayıt. Çok adımlı görevde ayrıca bakılan sistem durumu, çalan şarkı, bulunan dosya yolları ve onay verirsen araç yanıtları. Kübra'ya söylediğin de gider. Ses gitmez; şifreye veya anahtara benzeyen cümle ve kayıt da gitmez.",
        to: "Seçtiğin araçla Google (Agy) veya Anthropic (Claude)",
        when: "Açıkken, bilgisayardaki modelin yetmediği cümlelerde. Birkaç işi birden isteyen cümle ve bilgisayarınla ilgili soru doğrudan gider; sohbet kapalıysa veya modeli yoksa öteki sorular da. “Önce buluta sor” açıksa kendi hayatını anlatmayan her soru ve söz bilgisayardaki modele sorulmadan gider. Agy seçiliyken karşılama sohbetinde de.",
        hosts: &[],
        switch: ASSISTANT,
        now: cloud_now,
    },
    Out {
        name: "Yazılı sohbet",
        what: "Komut çubuğundaki sohbete yazdığın ileti ve o sohbette önce konuşulanlar; servise bir de kaydettiğin API anahtarı. Şifreye veya anahtara benzeyen ileti ve onu içeren eski konuşma gitmez.",
        to: "Sohbette seçtiğin: Google (Agy, Google AI), Anthropic (Claude), OpenAI, OpenRouter, Ollama'nın bulut modelleri veya yazdığın sunucu",
        when: "Sohbette böyle birini seçip ileti gönderince; listesi için de seçince. “Önce buluta sor” açıksa ve sohbette kimseyi seçmediysen bulut yardımındaki araca, özel görünenler dışında. Yerel modelle, Ollama'nın yerel modelleriyle ve LM Studio'yla bilgisayarda kalır.",
        hosts: &[
            "api.openai.com",
            "generativelanguage.googleapis.com",
            "openrouter.ai",
        ],
        switch: Switch::None,
        now: chat_now,
    },
    Out {
        name: "Toplantı özeti",
        what: "Yalnız o toplantının dökümü; ses hiç gitmez. Şifreye veya anahtara benzeyen bir şey varsa döküm de gitmez.",
        to: "Asistan'da seçtiğin: Google (Agy) veya Anthropic (Claude)",
        when: "Toplantı notları penceresinde o not için “Bulutta özetle”ye basıp onaylayınca. Döküm ve “Özetle” bilgisayarda kalır.",
        hosts: &[],
        switch: Switch::None,
        now: asked,
    },
    Out {
        name: "Bulut hesabı denetimi",
        what: "Cümle gitmez. Nyx kurulu bulut araçlarına yalnız giriş yapılmış mı diye sorar; araç bunun için kendi sunucusuna bağlanabilir.",
        to: "Kurulu araç: Google (Agy), Anthropic (Claude)",
        when: "Bu pencere ilk açılınca, yardım kapalıyken de. Yardım seçiliyken Nyx her açıldığında ve giriş yapınca.",
        hosts: &[],
        switch: Switch::None,
        now: account_now,
    },
    Out {
        name: "Kalan model kotası",
        what: "Cümle gitmez ve modele soru sorulmaz. Nyx kurulu bulut araçlarına kendi kullanım komutlarıyla kalan kotayı sorar; araç bunun için kendi sunucusuna bağlanır.",
        to: "Kurulu araç: Google (Agy), Anthropic (Claude)",
        when: "Ajanlar penceresi, adadaki ajan bölümü veya Kullanım sayfası açılınca, en çok beş dakikada bir; bir de Yenile'ye basınca.",
        hosts: &[],
        switch: Switch::None,
        now: quota_now,
    },
    Out {
        name: "Kendi araçların",
        what: "Bir görev için araca verilen bilgiler ve aracın istediği anahtar. Aracın neyi nereye gönderdiğini Nyx bilemez.",
        to: "Eklediğin aracın kendi sunucusu",
        when: "Bir görevde araç gerekince; değişiklik yapanlar önce onay ister.",
        hosts: &[],
        switch: ASSISTANT,
        now: tools_now,
    },
    Out {
        name: "Hava durumu",
        what: "Şehrinin veya sorduğun şehrin adı ve yaklaşık konumu.",
        to: "Open-Meteo",
        when: "Hava sorunca, özet isteyince ve şehrin yazılıysa ada açılınca.",
        hosts: &["geocoding-api.open-meteo.com", "api.open-meteo.com"],
        switch: ASSISTANT,
        now: weather_now,
    },
    Out {
        name: "Yağmur uyarısı",
        what: "Şehrinin adı ve yaklaşık konumu.",
        to: "Open-Meteo",
        when: "Açıkken 15 dakikada bir; sessiz saatlerde gitmez. Anahtarı sesli: “Yağmur uyarısını aç” veya “kapat” dersin.",
        hosts: &["geocoding-api.open-meteo.com", "api.open-meteo.com"],
        switch: Switch::None,
        now: rain_now,
    },
    Out {
        name: "Site nöbeti",
        what: "Seninle ilgili bir şey gitmez; sitenin sayfası bir tarayıcı gibi istenir.",
        to: "Asistan'da yazdığın kendi sitelerin",
        when: "Açıkken beş dakikada bir; uyarılar kapalıyken ve sessiz saatlerde gitmez.",
        hosts: &[],
        switch: ASSISTANT,
        now: sites_now,
    },
    Out {
        name: "Döviz kuru",
        what: "Seninle ilgili bir şey gitmez; günün kur listesi indirilir.",
        to: "Merkez Bankası (tcmb.gov.tr)",
        when: "Döviz sorunca.",
        hosts: &["www.tcmb.gov.tr"],
        switch: Switch::None,
        now: asked,
    },
    Out {
        name: "Şarkı tanıma",
        what: "Çalan sesin parmak izi; sesin kendisi gitmez.",
        to: "Shazam",
        when: "“Bu şarkı ne” deyince.",
        hosts: &["amp.shazam.com", "www.shazam.com"],
        switch: ASSISTANT,
        now: song_now,
    },
    Out {
        name: "Şarkı sözleri",
        what: "Çalan şarkının adı, sanatçısı ve süresi.",
        to: "LRCLIB",
        when: "Açıkken, adada şarkı bölümü görünürken.",
        hosts: &["lrclib.net"],
        switch: Switch::Songs,
        now: lyrics_now,
    },
    Out {
        name: "Spotify",
        what: "Çalma ve ses düzeyi komutları, aradığın şarkı ve listelerin adı, Spotify girişin.",
        to: "Spotify",
        when: "Bağlıyken, müzik veya ses düzeyi komutu verince ve Medya'da listeleri getirince.",
        hosts: &["accounts.spotify.com", "api.spotify.com"],
        switch: Switch::Page(shell::MEDIA_PAGE, "Medya"),
        now: spotify_now,
    },
    Out {
        name: "Yakındaki cihaza dosya",
        what: "Seçtiğin dosyalar, adları ve boyutları. Ararken yalnız “Nyx” adı ve “Windows” duyurulur.",
        to: "Arama bu ağdaki cihazlara, dosya yalnız seçtiğin cihaza (LocalSend)",
        when: "Açıkken cihaz ararken ve sen gönderince.",
        hosts: &[],
        switch: Switch::Files,
        now: files_now,
    },
    Out {
        name: "Oyun kayıtlarının yedeği",
        what: "Kayıtlar bu bilgisayarda kalır; Ludusavi oyun listesini indirir. Ludusavi'de kendin bulut ayarladıysan yedek oraya da gider.",
        to: "GitHub ve Ludusavi'de ayarladığın yer",
        when: "“Oyun kayıtlarımı yedekle” deyince; açıksa oyundan sonra da.",
        hosts: &["github.com"],
        switch: Switch::Page(shell::SETTINGS_PAGE, "Ayarlar"),
        now: saves_now,
    },
    Out {
        name: "Nyx güncellemesi",
        what: "Seninle ilgili bir şey gitmez; son sürümler sorulur, istersen kurulum dosyası indirilir.",
        to: "GitHub",
        when: "Açıkken 6 saatte bir ve “Şimdi denetle” deyince; indirme yalnız düğmesine basınca. Anahtarı bildirim alanı menüsündeki Güncelleme penceresinde.",
        hosts: &["api.github.com", "github.com", "githubusercontent.com"],
        switch: Switch::None,
        now: update_now,
    },
    Out {
        name: "Model ve ses indirme",
        what: "Seninle ilgili bir şey gitmez; yalnız dosya indirilir.",
        to: "GitHub, Hugging Face, Alpha Cephei",
        when: "Bir modeli veya sesi indirmesini isteyince.",
        hosts: &[
            "github.com",
            "media.githubusercontent.com",
            "huggingface.co",
            "alphacephei.com",
        ],
        switch: Switch::None,
        now: asked,
    },
    Out {
        name: "Oyun ve uygulama açma",
        what: "Nyx bir şey göndermez; oyunu Steam veya Epic'e açtırır. Açılan program kendi hesabınla internete bağlanabilir.",
        to: "Açtığın programın kendi sunucusu",
        when: "Bir oyunu veya uygulamayı aç deyince.",
        hosts: &[],
        switch: Switch::None,
        now: asked,
    },
    Out {
        name: "Toplantıya katılma",
        what: "Takvimindeki toplantı bağlantısı; tarayıcın kendi bilgilerini de gönderir.",
        to: "Toplantının sitesi: Google Meet, Zoom, Microsoft Teams veya Webex",
        when: "Yalnız adadaki “Katıl”a tıklayınca.",
        hosts: &[
            "meet.google.com",
            "zoom.us",
            "zoom.com",
            "teams.microsoft.com",
            "teams.cloud.microsoft",
            "teams.live.com",
            "webex.com",
        ],
        switch: Switch::None,
        now: asked,
    },
    Out {
        name: "Site ve arama açma",
        what: "Aradığın sözler ve açtığın adres; tarayıcın kendi bilgilerini de gönderir.",
        to: "Söylediğin site veya Google, YouTube",
        when: "“Google'da ara”, “YouTube'u aç” gibi bir komut verince.",
        hosts: &[
            "www.google.com",
            "www.youtube.com",
            "github.com",
            "open.spotify.com",
            "mail.google.com",
            "www.instagram.com",
            "www.twitch.tv",
            "www.netflix.com",
            "chatgpt.com",
            "tr.wikipedia.org",
            "lutheus.fun",
        ],
        switch: Switch::None,
        now: asked,
    },
];

fn asked() -> (State, String) {
    (State::Asked, String::new())
}

fn on(on: bool) -> (State, String) {
    let state = if on { State::On } else { State::Off };
    (state, String::new())
}

/// The slot of the chosen cloud in [`cloud::status`]; `None` while it is off.
fn cloud_slot() -> Option<usize> {
    usize::try_from(voice::cloud_index() - 1).ok()
}

fn cloud_now() -> (State, String) {
    cloud_slot().map_or_else(
        || on(false),
        |slot| {
            let name = ["Agy", "Claude"][slot];
            let first = if voice::cloud_first() {
                " Önce ona soruluyor."
            } else {
                ""
            };
            (State::On, format!("{name}: {}{first}", cloud::status(slot)))
        },
    )
}

fn chat_now() -> (State, String) {
    let (name, leaves) = chat::picked_now();
    if leaves {
        (State::Asked, format!("Seçili: {name}."))
    } else {
        (State::Off, format!("Seçili: {name}; bilgisayarda kalır."))
    }
}

fn account_now() -> (State, String) {
    let missing = cloud::accounts()
        .iter()
        .all(|a| *a == cloud::Account::Missing);
    if missing {
        (State::Off, "İki araç da kurulu değil.".into())
    } else {
        (
            State::On,
            "Anahtarı yok; araç kurulu değilse bir şey sorulmaz.".into(),
        )
    }
}

fn quota_now() -> (State, String) {
    match account_now() {
        (State::On, note) => (State::Asked, note),
        off => off,
    }
}

fn tools_now() -> (State, String) {
    let count = mcp::rows().0.iter().filter(|row| row.on).count();
    match (count, cloud_slot()) {
        (0, _) => on(false),
        (_, None) => (State::Off, "Araç açık ama bulut yardımı kapalı.".into()),
        (count, _) => (State::On, format!("{count} araç açık.")),
    }
}

fn weather_now() -> (State, String) {
    if weather::city().is_empty() {
        (State::Asked, "Şehir yazılı değil.".into())
    } else {
        on(true)
    }
}

fn rain_now() -> (State, String) {
    let waits = if weather::city().is_empty() {
        "Şehir yazılı değil."
    } else if !watch::alerts().on {
        "Uyarılar kapalı."
    } else {
        ""
    };
    match rain::on() {
        true if !waits.is_empty() => (State::Off, waits.into()),
        now => on(now),
    }
}

fn sites_now() -> (State, String) {
    match sitewatch::on() {
        true if !watch::alerts().on => (State::Off, "Uyarılar kapalı.".into()),
        now => on(now),
    }
}

fn song_now() -> (State, String) {
    on(voice::song::on())
}

fn lyrics_now() -> (State, String) {
    match island::outgoing().0 {
        true if !island::enabled() => (State::Off, "Ada kapalı.".into()),
        now => on(now),
    }
}

fn spotify_now() -> (State, String) {
    on(nyx_spotify::connected())
}

fn files_now() -> (State, String) {
    match island::outgoing().1 {
        true if !island::enabled() => (State::Off, "Ada kapalı.".into()),
        now => on(now),
    }
}

fn update_now() -> (State, String) {
    if crate::update::on() {
        on(true)
    } else {
        asked()
    }
}

fn saves_now() -> (State, String) {
    if saves::auto() { on(true) } else { asked() }
}

pub fn bind(window: &AppWindow) {
    let page = window.global::<Privacy>();
    let weak = window.as_weak();
    // Asked every few seconds while the page is open, so it follows a switch changed elsewhere.
    page.on_look(move || {
        if let Some(window) = weak.upgrade()
            && window.window().is_visible()
        {
            show(&window);
        }
    });
    let weak = window.as_weak();
    page.on_go(move |row| {
        let Some(window) = weak.upgrade() else { return };
        let row = usize::try_from(row).ok().and_then(|row| OUT.get(row));
        match row.map_or(Switch::None, |row| row.switch) {
            Switch::Page(page, _) => shell::go(&window, page),
            switch @ (Switch::Songs | Switch::Files) => {
                // Without the island its own switch comes first.
                if !island::show_switch(switch == Switch::Files) {
                    shell::go(&window, shell::SETTINGS_PAGE);
                }
            }
            Switch::None => {}
        }
    });
}

pub fn show(window: &AppWindow) {
    let page = window.global::<Privacy>();
    let rows: Vec<OutRow> = OUT.iter().map(row).collect();
    // New rows would take the focus from a button.
    if !page.get_rows().iter().eq(rows.iter().cloned()) {
        page.set_rows(ModelRc::new(VecModel::from(rows)));
    }
}

fn row(out: &Out) -> OutRow {
    let (state, note) = (out.now)();
    let told = match state {
        State::On => "Açık",
        State::Off => "Kapalı",
        State::Asked => "Yalnız isteyince",
    };
    OutRow {
        name: out.name.into(),
        what: out.what.into(),
        to: out.to.into(),
        when: out.when.into(),
        on: state == State::On,
        told: told.into(),
        note: note.into(),
        link: match out.switch {
            Switch::Page(_, name) => format!("{name} sayfasını aç").into(),
            Switch::Songs | Switch::Files => "Adada aç".into(),
            Switch::None => "".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        fs,
        path::{Path, PathBuf},
    };

    use super::*;

    /// Addresses in the code that nothing is ever sent to.
    const EXAMPLES: &[&str] = &[
        "127.0.0.1",
        "ornek-magaza.com",
        "hooks.slack.com",
        "discord.com",
    ];
    /// Endings by which a text is taken for a host.
    const ENDINGS: &[&str] = &[
        "com",
        "org",
        "net",
        "io",
        "co",
        "tr",
        "tv",
        "fun",
        "dev",
        "app",
        "ai",
        "cloud",
        "me",
        "sh",
        "info",
        "xyz",
        "de",
        "eu",
        "gg",
        "us",
        "microsoft",
    ];
    /// The marks of code that can reach another computer, and the only files that have them, each
    /// behind a row of [`OUT`].
    const WAYS: &[&str] = &[
        "nyx_http::",
        "curl.exe",
        "UdpSocket::bind",
        "WinHttpConnect",
    ];
    const WITH_WAYS: &[&str] = &[
        "hub/src/calc.rs",
        "hub/src/chat.rs",
        "hub/src/island/lyrics.rs",
        "hub/src/send.rs",
        "hub/src/sitewatch.rs",
        "hub/src/update.rs",
        "song/src/service.rs",
        "spotify/src/lib.rs",
        "voice/src/model.rs",
        "weather/src/lib.rs",
    ];

    /// The only files that start a program, which could reach out on its own. Those of the cloud, the
    /// user's tools, the backup and the downloads have a row; the others stay on this computer.
    const WITH_PROGRAMS: &[&str] = &[
        "bridge/src/cards.rs",
        // Git, with every way to the network closed.
        "bridge/src/repo.rs",
        // The user's own status line, which the coding agent ran itself before Nyx was connected.
        "bridge/src/setup.rs",
        "hub/src/cloud.rs",
        "hub/src/extract.rs",
        "hub/src/kubra.rs",
        "hub/src/lychnos.rs",
        "hub/src/paths.rs",
        "hub/src/saves.rs",
        "hub/src/screen.rs",
        "hub/src/voice.rs",
        "kubra/src/run.rs",
        "mcp/src/link.rs",
        "nyxfall/src/bench.rs",
        "nyxfall/src/daemon.rs",
        "nyxfall/src/server.rs",
        "paths/src/lib.rs",
        "tts/src/server.rs",
        "voice/src/llm.rs",
        "voice/src/model.rs",
        "voice/src/whisper.rs",
    ];
    /// The only files that open a connection themselves, all of them to this computer.
    const WITH_LOCAL: &[&str] = &[
        "bridge/src/wire.rs",
        "chat/src/local.rs",
        "game/src/cs2.rs",
        "nyxfall/src/server.rs",
        "tts/src/server.rs",
        "voice/src/llm.rs",
        "voice/src/whisper.rs",
    ];

    fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            if path.is_dir() && !["tests", "examples", "benches", "target"].contains(&&*name) {
                sources(&path, found);
            } else if name.ends_with(".rs")
                && !["tests.rs", "shots.rs", "build.rs"].contains(&&*name)
            {
                found.push(path);
            }
        }
    }

    /// The code of every crate without its comments and tests, by its path from `crates`.
    fn code() -> Vec<(String, String)> {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut found = Vec::new();
        sources(crates, &mut found);
        found
            .iter()
            .map(|path| {
                let text = fs::read_to_string(path).unwrap().replace('\r', "");
                let tests = ["\nmod tests {", "\npub(crate) mod tests {"];
                let end = tests.iter().filter_map(|tests| text.find(tests)).min();
                let text = &text[..end.unwrap_or(text.len())];
                let lines = text.lines().filter(|l| !l.trim_start().starts_with("//"));
                let name = path.strip_prefix(crates).unwrap().to_str().unwrap();
                (
                    name.replace('\\', "/"),
                    lines.collect::<Vec<_>>().join("\n"),
                )
            })
            .collect()
    }

    /// The hosts written in `code`: after `://`, or as a text that begins with one.
    fn hosts(code: &str) -> BTreeSet<String> {
        let inside = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
        let host = |rest: &str| -> String { rest.chars().take_while(|c| inside(*c)).collect() };
        let links = code
            .split("https://")
            .skip(1)
            .chain(code.split("http://").skip(1))
            .map(host);
        let bare = code.split('"').map(host).filter(|host| {
            let mut parts = host.rsplit('.');
            parts.next().is_some_and(|end| ENDINGS.contains(&end)) && parts.next().is_some()
        });
        links
            .chain(bare)
            .filter(|host| host.contains('.'))
            .collect()
    }

    #[test]
    fn hosts_are_found_in_code() {
        let code = r#"get("https://a.example.org/x?y"); const H: &str = "b.example.com"; "x.rs" "#;
        let found: Vec<_> = hosts(code).into_iter().collect();
        assert_eq!(found, ["a.example.org", "b.example.com"]);
    }

    /// Fails when an address is added to the code without a row on the page, or a row is left behind.
    #[test]
    fn every_address_in_the_code_has_a_row() {
        let told: BTreeSet<String> = OUT
            .iter()
            .flat_map(|out| out.hosts)
            .map(|host| (*host).to_owned())
            .collect();
        let mut used = BTreeSet::new();
        for (file, code) in code() {
            if file == "hub/src/privacy.rs" {
                continue;
            }
            for host in hosts(&code) {
                assert!(
                    told.contains(&host) || EXAMPLES.contains(&&*host),
                    "{file}: {host} için privacy.rs'teki OUT'a bir satır ekle"
                );
                used.insert(host);
            }
        }
        for host in &told {
            assert!(used.contains(host), "{host} is no longer in the code");
        }
    }

    /// Fails when another file gets a way out: see whether it needs a row before it is listed.
    #[test]
    fn only_known_files_reach_other_computers() {
        let code = code();
        for (ways, known) in [
            (WAYS, WITH_WAYS),
            (&["Command::new("], WITH_PROGRAMS),
            (&["TcpStream::connect"], WITH_LOCAL),
        ] {
            let mut found: Vec<&str> = code
                .iter()
                .filter(|(file, code)| {
                    !file.starts_with("http/")
                        && file != "hub/src/privacy.rs"
                        && ways.iter().any(|way| code.contains(way))
                })
                .map(|(file, _)| file.as_str())
                .collect();
            found.sort_unstable();
            assert_eq!(found, known, "{ways:?}");
        }
    }

    #[test]
    fn the_state_follows_the_real_settings() {
        let state = |name: &str| (OUT.iter().find(|o| o.name == name).unwrap().now)().0;
        weather::set_city(String::new());
        assert_eq!(state("Hava durumu"), State::Asked);
        assert_eq!(state("Yağmur uyarısı"), State::Off);
        weather::set_city("Iğdır".into());
        assert_eq!(state("Hava durumu"), State::On);
        weather::set_city(String::new());
        voice::song::set_on(false);
        assert_eq!(state("Şarkı tanıma"), State::Off);
        voice::song::set_on(true);
        assert_eq!(state("Şarkı tanıma"), State::On);
        voice::set_cloud(0);
        assert_eq!(state("Bulut yardımı"), State::Off);
        voice::set_cloud(2);
        assert_eq!(state("Bulut yardımı"), State::On);
        voice::set_cloud(0);
        assert_eq!(state("Döviz kuru"), State::Asked);
    }
}
