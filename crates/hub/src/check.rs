//! Nyx looks at herself: what works, what does not, and one thing to do about it. What the other
//! parts already know is read on the main thread; files, the microphone and the graphics memory
//! are looked at on a thread. Nothing is started, heard or sent for it, and a look that fails is
//! told as such, never as good.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    time::Duration,
};

use nyx_voice::{SCREEN_MODEL, SCREEN_MODEL_SMALL, SCREEN_VRAM_MARGIN, WHISPER_VRAM};

use crate::{
    bar,
    command::{self, Outcome},
    gate, hold, island, paths, screen, shell, speech, spotify, system, talk,
    voice::{self, Ear, Ears, Files},
    win,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// How old the last sound may be and still count; the engine takes none in for the seconds it
/// writes a sentence down.
const RECENT: Duration = Duration::from_secs(15);
/// The most problems a spoken answer names.
const NAMED: usize = 3;
const UNSTARTED: &str = "Kontrol başlatılamadı; birazdan yeniden bak.";
const MICROPHONE: &str = "Mikrofon";
const LISTENING: &str = "Dinleme";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Good,
    Care,
    Broken,
    Off,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Good => "iyi",
            State::Care => "dikkat",
            State::Broken => "çalışmıyor",
            State::Off => "kapalı",
        }
    }
}

/// What a row's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    Download,
    /// Windows' privacy settings of the microphone.
    Privacy,
    Assistant,
    Media,
    Settings,
}

impl Fix {
    pub fn label(self) -> &'static str {
        match self {
            Fix::Download => "Modelleri indir",
            Fix::Privacy => "Mikrofon izni",
            Fix::Assistant => "Asistan sayfası",
            Fix::Media => "Medya sayfası",
            Fix::Settings => "Ayarlar sayfası",
        }
    }
}

/// One part of Nyx. The line names no folder, site, account or sentence, as the report is meant
/// to be passed on.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: &'static str,
    pub state: State,
    pub line: String,
    pub fix: Option<Fix>,
}

/// What the Sistem page shows.
pub struct Shown {
    pub rows: Vec<Row>,
    pub line: String,
    pub report: String,
    pub busy: bool,
}

/// A hotkey of Nyx.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hotkey {
    Ours,
    Taken,
    /// What it belongs to is on but could not start.
    Dead,
    /// What it belongs to is off, or its own row says why it does not run.
    Off,
}

/// What the main thread knows.
#[derive(Clone, Debug)]
struct Here {
    ears: Ears,
    /// Since the microphone's last frame and its last sound.
    heard: (Option<Duration>, Option<Duration>),
    whisper_loaded: bool,
    whisper_failed: bool,
    agent_loaded: bool,
    speak: bool,
    speaker: bool,
    speak_note: bool,
    voice: String,
    talk: bool,
    keys: [(String, Hotkey); 5],
    island: bool,
    guarded: bool,
    spotify_set: bool,
    spotify: bool,
    folders: usize,
}

/// What has to be looked for, which may take a moment.
#[derive(Clone, Debug)]
struct There {
    /// Whether there is a microphone; `None` when Windows would not say.
    microphone: Option<bool>,
    allowed: Option<bool>,
    /// `None` when the models' folder is unknown.
    files: Option<Files>,
    commands: bool,
    brain: bool,
    /// The chosen voice's files are there; `None` when the voices' folder is unknown.
    voice: Option<bool>,
    agent: bool,
    /// The VRAM the agent's model needs, when its files are there.
    agent_needs: Option<u64>,
    /// llama-server, which the agent shares with the talk and command models.
    server: bool,
    /// NVIDIA's driver is there, without which Whisper and the agent do not run.
    cuda: bool,
    free: Option<u64>,
    online: Option<bool>,
}

fn key(on: bool, taken: bool) -> Hotkey {
    match (on, taken) {
        (false, _) => Hotkey::Off,
        (true, true) => Hotkey::Taken,
        (true, false) => Hotkey::Ours,
    }
}

fn clip_key(clip: &nyx_clip::Status, name: &str) -> Hotkey {
    if clip.on && !clip.listening {
        Hotkey::Dead
    } else {
        key(clip.on, clip.taken.contains(&name))
    }
}

fn here() -> Here {
    let ears = voice::ears();
    let ready = ears.ear == Ear::Ready;
    let clip = nyx_clip::status();
    Here {
        ears,
        heard: nyx_voice::mic_heard(),
        whisper_loaded: nyx_voice::whisper_loaded(),
        whisper_failed: nyx_voice::whisper_failed(),
        agent_loaded: screen::loaded(),
        speak: speech::enabled(),
        speaker: speech::able(),
        speak_note: !speech::note().is_empty(),
        voice: speech::chosen(),
        talk: voice::talk_on(),
        keys: [
            (
                crate::keys::talk().to_string(),
                key(ready, ears.faults.hotkey),
            ),
            (
                nyx_clip::HISTORY_HOTKEY.into(),
                clip_key(&clip, nyx_clip::HISTORY_HOTKEY),
            ),
            (
                nyx_clip::OCR_HOTKEY.into(),
                clip_key(&clip, nyx_clip::OCR_HOTKEY),
            ),
            (
                "Win+Alt+I".into(),
                island::toggle_key().map_or(Hotkey::Off, |ours| key(true, !ours)),
            ),
            ("Win+Alt+Boşluk".into(), key(true, bar::hotkey_taken())),
        ],
        island: island::enabled(),
        guarded: hold::guarded(),
        spotify_set: !spotify::client_id().is_empty(),
        spotify: nyx_spotify::connected(),
        folders: paths::roots().len(),
    }
}

fn there(voice: &str) -> There {
    let models = nyx_voice::local_app_data().map(|local| local.join(r"GearTech\Nyx\models"));
    let models = models.ok();
    let llm = models.as_deref().map(nyx_voice::llm::Paths::under);
    let server = llm.as_ref().is_some_and(|paths| paths.server.is_file());
    There {
        microphone: system::microphone().ok(),
        allowed: win::microphone_allowed(),
        files: nyx_voice::Config::new().ok().map(|c| Files::of(&c)),
        commands: llm.is_some_and(|paths| paths.present()),
        brain: talk::present(),
        voice: nyx_tts::Paths::new()
            .ok()
            .map(|paths| nyx_tts::voices(&paths).iter().any(|v| v.id == voice)),
        agent: screen::program().is_ok_and(|exe| exe.is_file()),
        agent_needs: models.and_then(|m| agent_needs(&m)),
        server,
        cuda: win::cuda(),
        free: nyx_voice::free_vram(),
        online: system::online(),
    }
}

/// The VRAM the screen agent gets by with. It takes the smaller model only when the first does not
/// fit, so without the first there is none.
fn agent_needs(models: &Path) -> Option<u64> {
    let size = |files: [&str; 2]| {
        let sizes = files.map(|file| {
            let path: PathBuf = models.join(file);
            std::fs::metadata(path).ok().filter(|m| m.is_file())
        });
        let [weights, projector] = sizes;
        Some(weights?.len() + projector?.len() + SCREEN_VRAM_MARGIN)
    };
    let first = size(SCREEN_MODEL)?;
    Some(size(SCREEN_MODEL_SMALL).map_or(first, |small| small.min(first)))
}

/// "7,2 GB"
fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / f64::from(1 << 30)).replace('.', ",")
}

fn row(name: &'static str, state: State, line: impl Into<String>, fix: Option<Fix>) -> Row {
    Row {
        name,
        state,
        line: line.into(),
        fix,
    }
}

fn rows(here: &Here, there: &There) -> Vec<Row> {
    vec![
        microphone(here, there),
        listening(here, there),
        recognition(here, there),
        graphics(here, there),
        speaking(here, there),
        thinking(here, there),
        agent(there),
        hotkeys(here),
        island_row(here),
        internet(there),
        spotify_row(here),
        folders(here),
    ]
}

fn microphone(here: &Here, there: &There) -> Row {
    use State::*;
    let recent = |at: Option<Duration>| at.is_some_and(|ago| ago < RECENT);
    let (frame, sound) = here.heard;
    let (state, line, fix) = if here.ears.ear == Ear::Off {
        (Off, "Sesli komut kapalı, denenmedi.", None)
    } else if there.allowed == Some(false) {
        (
            Broken,
            "Windows mikrofon kullanımına izin vermiyor.",
            Some(Fix::Privacy),
        )
    } else if there.microphone == Some(false) {
        (
            Broken,
            "Takılı ya da açık bir mikrofon yok; bir tane tak, sonra yeniden bak.",
            None,
        )
    } else if here.ears.ear != Ear::Ready {
        (Care, "Ses motoru çalışmıyor, ses denenemedi.", None)
    } else if recent(sound) {
        (Good, "Açık, ses geliyor.", None)
    } else if recent(frame) {
        (
            Care,
            "Açık ama hiç ses gelmiyor; sessize alınmış olabilir.",
            Some(Fix::Privacy),
        )
    } else if frame.is_some() || here.ears.faults.mic {
        (
            Broken,
            "Mikrofondan ses alınamıyor; başka bir program tutuyor olabilir.",
            Some(Fix::Privacy),
        )
    } else {
        (
            Care,
            "Henüz ses gelmedi, denetlenemedi; birazdan yeniden bak.",
            None,
        )
    };
    row(MICROPHONE, state, line, fix)
}

fn listening(here: &Here, there: &There) -> Row {
    use State::*;
    let Ears { ear, faults, .. } = here.ears;
    let (state, line, fix) = match ear {
        Ear::Off => (Off, "Sesli komut kapalı.", Some(Fix::Assistant)),
        Ear::Missing | Ear::Failed if here.ears.downloading => {
            (Care, "Modeller iniyor; bitince kendiliğinden başlar.", None)
        }
        Ear::Missing => (
            Broken,
            "Ses modeli yok, Nyx seni duyamaz.",
            Some(Fix::Download),
        ),
        Ear::Failed => (
            Broken,
            "Ses motoru başlamadı; nedeni Asistan sayfasında.",
            Some(Fix::Assistant),
        ),
        Ear::Starting => (
            Care,
            "Ses motoru daha açılıyor; birazdan yeniden bak.",
            None,
        ),
        Ear::Ready if microphone(here, there).state == Broken => (
            Broken,
            "Mikrofon çalışmadığı için seni duyamaz; Mikrofon satırına bak.",
            None,
        ),
        Ear::Ready if faults.wake => (
            Broken,
            "Model uyandırma sözünü tanımıyor; yalnız kısayolla dinler.",
            Some(Fix::Assistant),
        ),
        Ear::Ready if microphone(here, there).state == Care => (
            Care,
            "Hazır ama mikrofondan ses gelmiyor; Mikrofon satırına bak.",
            None,
        ),
        Ear::Ready => (Good, "\"Nyx\" demeni bekliyor.", None),
    };
    row(LISTENING, state, line, fix)
}

/// The free VRAM when it is too little for whisper, which is not loaded.
fn no_room(here: &Here, there: &There) -> bool {
    !here.whisper_loaded && there.free.is_some_and(|free| free < WHISPER_VRAM)
}

fn recognition(here: &Here, there: &There) -> Row {
    use State::*;
    const NAME: &str = "Konuşma tanıma";
    let Some(files) = there.files else {
        return row(NAME, Care, "Model klasörü bulunamadı, denetlenemedi.", None);
    };
    let english = crate::english::on();
    let spare = match (files.seda, english) {
        (true, false) => "seda",
        (true, true) => "İngilizce yedek model",
        (false, _) => "Vosk",
    };
    let (state, line, fix) = if here.ears.ear == Ear::Off {
        (Off, "Sesli komut kapalı.".to_owned(), None)
    } else if here.ears.downloading {
        (Care, "Modeller iniyor.".to_owned(), None)
    } else if !files.vosk {
        (
            Broken,
            "Konuşma modeli yok.".to_owned(),
            Some(Fix::Download),
        )
    } else if english && !files.seda {
        // Vosk's model is Turkish, so nothing hears English while whisper cannot.
        let line = if files.whisper {
            "İngilizce yedek model eksik; Whisper çalışmazken İngilizce duyulmaz."
        } else {
            "İngilizce konuşmayı tanıyacak model eksik."
        };
        (Care, line.to_owned(), Some(Fix::Download))
    } else if english && !files.whisper {
        (
            Care,
            "Whisper eksik; İngilizceyi daha az isabetli yedek model tanıyor.".to_owned(),
            Some(Fix::Download),
        )
    } else if !files.whisper {
        (
            Care,
            "Whisper eksik; komutları daha az isabetli Vosk tanıyor.".to_owned(),
            Some(Fix::Download),
        )
    } else if here.ears.ear != Ear::Ready {
        (
            Care,
            "Modeller yerinde ama ses motoru çalışmıyor; Dinleme satırına bak.".to_owned(),
            None,
        )
    } else if !there.cuda {
        // Mostly lasting, and commands are heard all the same, so it is told but no problem.
        let line = format!("{spare} tanıyor; Whisper NVIDIA ekran kartı ve sürücüsü ister.");
        (Good, command::sentence(&line), None)
    } else if here.whisper_failed {
        let line = format!(
            "Whisper son denemede çalışmadı; şimdi {spare} tanıyor. Sürerse Nyx'i yeniden başlat."
        );
        (Care, line, None)
    } else if !here.ears.gpu {
        let line = format!("Oyun ya da tam ekran açık; şimdi {spare} tanıyor.");
        (Good, line, None)
    } else if no_room(here, there) {
        let line = format!(
            "Ekran kartında yer az; şimdi {spare} tanıyor. Bir oyunu ya da programı kapat."
        );
        (Care, line, None)
    } else if here.whisper_loaded {
        (Good, "Whisper, ekran kartında.".to_owned(), None)
    } else {
        (
            Good,
            "Whisper hazır; ilk komutta yüklenir.".to_owned(),
            None,
        )
    };
    row(NAME, state, line, fix)
}

fn graphics(here: &Here, there: &There) -> Row {
    use State::*;
    const NAME: &str = "Ekran kartı";
    let whisper = here.ears.ear != Ear::Off && there.files.is_some_and(|f| f.whisper);
    let agent = there.agent_needs.filter(|_| there.agent && there.server);
    if !whisper && agent.is_none() {
        return row(NAME, Off, "Onu kullanacak bir model açık değil.", None);
    }
    if !there.cuda {
        let line =
            "NVIDIA sürücüsü yok, modeller kartı kullanmaz. Kartın NVIDIA ise sürücüsünü kur.";
        return row(NAME, Off, line, None);
    }
    let whisper_said = match (whisper, here.whisper_loaded) {
        (false, _) => None,
        (true, true) => Some("Whisper yüklü"),
        (true, false) => Some("Whisper'a yer var"),
    };
    let agent_said = agent.map(|_| {
        if here.agent_loaded {
            "ekran ajanı açık"
        } else {
            "ekran ajanına yer var"
        }
    });
    let said: Vec<_> = whisper_said.into_iter().chain(agent_said).collect();
    let said = command::sentence(&said.join(", "));
    if (!whisper || here.whisper_loaded) && (agent.is_none() || here.agent_loaded) {
        return row(NAME, Good, said, None);
    }
    let Some(free) = there.free else {
        let line = "Boş belleği okunamadı; ekran kartının sürücüsünü güncelle.";
        return row(NAME, Care, line, None);
    };
    let room = gigabytes(free);
    if whisper && no_room(here, there) {
        let needs = gigabytes(WHISPER_VRAM);
        let line =
            format!("Yaklaşık {room} boş, Whisper {needs} ister; bir oyunu ya da programı kapat.");
        return row(NAME, Care, line, None);
    }
    if let Some(needs) = agent.filter(|needs| !here.agent_loaded && free < *needs) {
        let needs = gigabytes(needs);
        let line = format!(
            "Yaklaşık {room} boş, ekran ajanı {needs} ister; bir oyunu ya da programı kapat."
        );
        return row(NAME, Care, line, None);
    }
    row(NAME, Good, format!("{said} Yaklaşık {room} boş."), None)
}

fn speaking(here: &Here, there: &There) -> Row {
    use State::*;
    let assistant = Some(Fix::Assistant);
    let (state, line, fix) = if !here.speak {
        (Off, "Nyx yanıtlarını yalnız yazar.", assistant)
    } else if !here.speaker {
        (
            Broken,
            "Konuşma başlatılamadı; Nyx yalnız yazar.",
            assistant,
        )
    } else {
        match there.voice {
            None => (Care, "Ses klasörü bulunamadı, denetlenemedi.", None),
            Some(false) => (
                Care,
                "Seçili sesin dosyaları eksik; başka bir ses konuşur.",
                assistant,
            ),
            Some(true) if here.speak_note => (
                Care,
                "Seçili ses yerinde ama bir sorun çıktı; ayrıntı Asistan sayfasında.",
                assistant,
            ),
            Some(true) => (Good, "Seçili ses yerinde.", None),
        }
    };
    row("Sesli yanıt", state, line, fix)
}

fn thinking(here: &Here, there: &There) -> Row {
    use State::*;
    let missing = !there.commands || (here.talk && !there.brain);
    let (state, line, fix) = if missing && here.ears.downloading {
        (Care, "Modeller iniyor.", None)
    } else if here.talk && !there.brain {
        (Broken, "Sohbet modeli yok.", Some(Fix::Download))
    } else if !there.commands {
        (
            Care,
            "Serbest cümle modeli yok; yalnız bilinen komutlar anlaşılır.",
            Some(Fix::Download),
        )
    } else if here.talk {
        (Good, "Sohbet ve serbest cümle modelleri yerinde.", None)
    } else {
        (
            Off,
            "Sohbet kapalı; serbest cümle modeli yerinde.",
            Some(Fix::Assistant),
        )
    };
    row("Yapay zekâ", state, line, fix)
}

fn agent(there: &There) -> Row {
    use State::*;
    // Few have its model, which only a command of its own fetches, so without it the agent is off.
    let (state, line, fix) = if there.agent_needs.is_none() {
        (
            Off,
            "Modeli kurulu değil ve Nyx onu kendisi indirmez; öbür komutlar onsuz çalışır.",
            None,
        )
    } else if !there.cuda {
        (Off, "NVIDIA ekran kartı ve sürücüsü ister.", None)
    } else if !there.agent {
        (Broken, "Programı eksik; Nyx'i yeniden kur.", None)
    } else if !there.server {
        (
            Broken,
            "Modeli yerinde ama onu çalıştıran program eksik.",
            Some(Fix::Download),
        )
    } else {
        (Good, "Program ve modeli yerinde.", None)
    };
    row("Ekran ajanı", state, line, fix)
}

fn hotkeys(here: &Here) -> Row {
    use State::*;
    let names = |state: Hotkey| {
        let found = here.keys.iter().filter(|(_, key)| *key == state);
        found
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let (taken, dead, off) = (
        names(Hotkey::Taken),
        names(Hotkey::Dead),
        names(Hotkey::Off),
    );
    let (state, mut said) = match (taken.is_empty(), dead.is_empty()) {
        (true, true) if off.is_empty() => (Good, vec!["Hepsi Nyx'te.".to_owned()]),
        (true, true) => (Good, vec!["Açık olanlar Nyx'te.".to_owned()]),
        _ => (Care, Vec::new()),
    };
    if !taken.is_empty() {
        said.push(format!(
            "Başka program kullanıyor: {taken}; o programı kapat ya da kısayolunu değiştir."
        ));
    }
    if !dead.is_empty() {
        said.push(format!(
            "Pano başlayamadı: {dead}; Pano sayfasından kapatıp aç."
        ));
    }
    if !off.is_empty() {
        said.push(format!("Kullanımda değil: {off}."));
    }
    row("Kısayollar", state, said.join(" "), None)
}

fn island_row(here: &Here) -> Row {
    use State::*;
    let settings = Some(Fix::Settings);
    let (state, line, fix) = match (here.island, here.guarded) {
        (false, _) => (
            Off,
            "Onaylar adada sorulur; kapalıyken onay isteyen işler yapılmaz.",
            settings,
        ),
        (true, false) => (
            Care,
            "Açık, ama son onayda düğmesi korunamadı, yalnız iptal edilebildi; sürerse Nyx'i yeniden başlat.",
            None,
        ),
        (true, true) => (Good, "Açık; onaylar orada sorulur.", None),
    };
    row("Dinamik ada", state, line, fix)
}

fn internet(there: &There) -> Row {
    let (state, line) = match there.online {
        Some(true) => (State::Good, "Bağlı."),
        Some(false) => (
            State::Broken,
            "Bağlantı yok; hava, bulut ve Spotify çalışmaz.",
        ),
        None => (State::Care, "Windows durumunu söylemedi, denetlenemedi."),
    };
    row("İnternet", state, line, None)
}

fn spotify_row(here: &Here) -> Row {
    let media = Some(Fix::Media);
    let (state, line, fix) = match (here.spotify, here.spotify_set) {
        (true, _) => (State::Good, "Hesap bağlı.", None),
        (false, true) => (State::Care, "Hesap bağlı değil.", media),
        (false, false) => (State::Off, "Kurulmadı.", media),
    };
    row("Spotify", state, line, fix)
}

fn folders(here: &Here) -> Row {
    match here.folders {
        0 => row(
            "Klasörler",
            State::Off,
            "Klasör seçilmedi; dosya komutları çalışmaz.",
            Some(Fix::Assistant),
        ),
        n => row(
            "Klasörler",
            State::Good,
            format!("{n} klasör seçili."),
            None,
        ),
    }
}

/// What is wrong in one or two sentences, the broken first and at most [`NAMED`] by name.
fn summary(rows: &[Row]) -> String {
    let named = |state: State| {
        let found = rows.iter().filter(move |row| row.state == state);
        found.map(|row| row.name)
    };
    let (broken, care) = (named(State::Broken), named(State::Care));
    let count = broken.clone().count() + care.clone().count();
    if count == 0 {
        return match named(State::Off).count() {
            0 => "Baktığım her şey çalışıyor.".to_owned(),
            n => format!("Açık olan her şey çalışıyor. {n} bölüm kapalı."),
        };
    }
    let broken: Vec<_> = broken.take(NAMED).collect();
    let care: Vec<_> = care.take(NAMED - broken.len()).collect();
    let more = count - broken.len() - care.len();
    let mut parts = Vec::new();
    if !broken.is_empty() {
        parts.push(format!("Çalışmayan: {}", broken.join(", ")));
    }
    if !care.is_empty() {
        parts.push(format!("Dikkat isteyen: {}", care.join(", ")));
    }
    let more = if more > 0 {
        format!("; {more} sorun daha var")
    } else {
        String::new()
    };
    format!("{}{more}.", parts.join(". "))
}

fn report(rows: &[Row]) -> String {
    let mut text = format!("Nyx {VERSION} kontrolü");
    for row in rows {
        text += &format!("\n{}: {}. {}", row.name, row.state.word(), row.line);
    }
    text
}

/// What Nyx lacks to work as it is set up, for the bar; empty when nothing is missing.
fn lacks(rows: &[Row]) -> String {
    let missing = rows.iter().filter(|row| {
        row.state == State::Broken && (row.fix == Some(Fix::Download) || row.name == MICROPHONE)
    });
    let names: Vec<_> = missing.map(|row| row.name).take(NAMED).collect();
    if names.is_empty() {
        String::new()
    } else {
        format!("Eksik var: {}. Sistem sayfasına bak.", names.join(", "))
    }
}

#[derive(Default)]
struct Last {
    rows: Vec<Row>,
    /// Why there are no newer rows.
    failed: &'static str,
    busy: bool,
    /// Asked again during a look, so what that one finds may be old already.
    again: bool,
}

thread_local! {
    static LAST: RefCell<Last> = RefCell::default();
}

/// Looks at everything once; asked during a look, it looks once more after it.
pub fn run() {
    if gate::pass("check").is_err() {
        return;
    }
    let busy = LAST.with_borrow_mut(|last| {
        last.again = last.busy;
        std::mem::replace(&mut last.busy, true)
    });
    if busy {
        return;
    }
    let here = here();
    let spawned = std::thread::Builder::new()
        .name("nyx-check".into())
        .spawn(move || {
            let rows = rows(&here, &there(&here.voice));
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || done(Ok(rows)));
        });
    if spawned.is_err() {
        done(Err(UNSTARTED));
    } else {
        shell::check_changed();
    }
}

fn done(found: Result<Vec<Row>, &'static str>) {
    let (again, lacks) = LAST.with_borrow_mut(|last| {
        last.busy = false;
        // Old rows would pass for what is so now.
        (last.rows, last.failed) = match found {
            Ok(rows) => (rows, ""),
            Err(why) => (Vec::new(), why),
        };
        let again = std::mem::take(&mut last.again) && last.failed.is_empty();
        (again, lacks(&last.rows))
    });
    bar::lacks(lacks);
    shell::check_changed();
    if again {
        run();
    }
}

/// The places of the rows with something wrong, the broken ones first.
pub fn worst(rows: &[Row]) -> Vec<usize> {
    let of = |state: State| (0..rows.len()).filter(move |&at| rows[at].state == state);
    of(State::Broken).chain(of(State::Care)).collect()
}

pub fn shown() -> Shown {
    LAST.with_borrow(|last| Shown {
        rows: last.rows.clone(),
        line: if !last.failed.is_empty() {
            last.failed.to_owned()
        } else if last.rows.is_empty() {
            "Bakılıyor…".to_owned()
        } else {
            summary(&last.rows)
        },
        report: if last.rows.is_empty() {
            String::new()
        } else {
            report(&last.rows)
        },
        busy: last.busy,
    })
}

/// Does what the button of row `index` says.
pub fn act(index: i32) {
    let fix = LAST.with_borrow(|last| {
        let row = last.rows.get(usize::try_from(index).ok()?)?;
        row.fix
    });
    match fix {
        None => {}
        Some(Fix::Download) => {
            voice::download();
            run();
        }
        Some(Fix::Privacy) => privacy(),
        Some(Fix::Assistant) => shell::open(Some(shell::ASSISTANT_PAGE)),
        Some(Fix::Media) => shell::open(Some(shell::MEDIA_PAGE)),
        Some(Fix::Settings) => shell::open(Some(shell::SETTINGS_PAGE)),
    }
}

/// Opens Windows' settings on a thread, as that may wait for their window.
fn privacy() {
    let failed = || {
        LAST.with_borrow_mut(|last| {
            last.failed = "Windows ayarları açılamadı; Gizlilik, Mikrofon bölümünü sen aç.";
        });
        shell::check_changed();
    };
    let spawned = std::thread::Builder::new()
        .name("nyx-check-open".into())
        .spawn(move || {
            if command::open_url("ms-settings:privacy-microphone").is_err() {
                // Fails only while the app quits.
                let _ = slint::invoke_from_event_loop(failed);
            }
        });
    if spawned.is_err() {
        failed();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Said {
    Check,
    Version,
}

/// What `text` asks of this module. Only these whole sentences do, as their words are common ones.
pub(crate) fn parse(text: &str) -> Option<Said> {
    let words: Vec<String> = text
        .split_whitespace()
        .take(8)
        .map(|w| nyx_intent::fold(w.trim_matches(|c: char| !c.is_alphanumeric())))
        .collect();
    match words.join(" ").as_str() {
        "kendini kontrol et"
        | "kendini bir kontrol et"
        | "kendini kontrol eder misin"
        | "neler calismiyor"
        | "ne calismiyor"
        | "calismayan bir sey var mi"
        | "calismayan ne var"
        | "her sey calisiyor mu"
        | "hersey calisiyor mu" => Some(Said::Check),
        "hangi surumsun" | "hangi surumdesin" | "kacinci surumsun" | "surumun ne"
        | "surumun kac" => Some(Said::Version),
        _ => None,
    }
}

/// Answers what [`parse`] takes; the look comes back under `ticket`.
pub fn heard(text: &str, ticket: u64) -> Option<Outcome> {
    Some(match parse(text)? {
        Said::Version => Outcome::Done(format!("Sürümüm {VERSION}.")),
        Said::Check => {
            let here = here();
            command::later(ticket, move || {
                Ok(summary(&rows(&here, &there(&here.voice))))
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use nyx_light::ui::Theme;
    use slint::{
        ComponentHandle, PhysicalSize, PlatformError, Rgb8Pixel, SharedString,
        platform::{
            Clipboard, Key, Platform, WindowAdapter, WindowEvent,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        },
    };

    use super::*;

    const GB: u64 = 1 << 30;

    /// Everything is on and in its place.
    fn well() -> (Here, There) {
        let here = Here {
            ears: Ears {
                ear: Ear::Ready,
                gpu: true,
                ..Ears::default()
            },
            heard: (Some(Duration::ZERO), Some(Duration::from_secs(1))),
            whisper_loaded: false,
            whisper_failed: false,
            agent_loaded: false,
            speak: true,
            speaker: true,
            speak_note: false,
            voice: "nyx-light".into(),
            talk: true,
            keys: [
                "Win+Alt+N",
                "Win+Alt+V",
                "Win+Alt+O",
                "Win+Alt+I",
                "Win+Alt+Boşluk",
            ]
            .map(|name| (name.to_owned(), Hotkey::Ours)),
            island: true,
            guarded: true,
            spotify_set: true,
            spotify: true,
            folders: 2,
        };
        let there = There {
            microphone: Some(true),
            allowed: Some(true),
            files: Some(Files {
                vosk: true,
                whisper: true,
                seda: true,
            }),
            commands: true,
            brain: true,
            voice: Some(true),
            agent: true,
            agent_needs: Some(4 * GB),
            server: true,
            cuda: true,
            free: Some(7 * GB),
            online: Some(true),
        };
        (here, there)
    }

    fn state(here: &Here, there: &There, name: &str) -> (State, String) {
        let rows = rows(here, there);
        let row = rows.into_iter().find(|row| row.name == name).unwrap();
        (row.state, row.line)
    }

    #[test]
    fn all_is_good_only_when_everything_was_seen() {
        let (here, there) = well();
        let all = rows(&here, &there);
        assert!(all.iter().all(|r| r.state == State::Good), "{all:?}");
        assert_eq!(summary(&all), "Baktığım her şey çalışıyor.");
        assert_eq!(lacks(&all), "");
        // Nothing could be looked at.
        let blind = There {
            microphone: None,
            allowed: None,
            files: None,
            voice: None,
            free: None,
            online: None,
            ..there
        };
        let deaf = Here {
            heard: (None, None),
            ..here
        };
        let looked = [
            MICROPHONE,
            "Konuşma tanıma",
            "Ekran kartı",
            "Sesli yanıt",
            "İnternet",
        ];
        for name in looked {
            let (state, line) = state(&deaf, &blind, name);
            assert_eq!(state, State::Care, "{name}: {line}");
        }
    }

    #[test]
    fn the_microphone_is_good_only_with_a_sound_from_it() {
        let (mut here, mut there) = well();
        let old = Some(Duration::from_secs(60));
        let now = Some(Duration::ZERO);
        for (heard, mic, expected) in [
            ((now, now), true, State::Good),
            ((now, None), false, State::Care),
            ((now, old), false, State::Care),
            ((old, old), false, State::Broken),
            ((None, None), true, State::Broken),
            ((None, None), false, State::Care),
        ] {
            here.heard = heard;
            here.ears.faults.mic = mic;
            assert_eq!(state(&here, &there, MICROPHONE).0, expected, "{heard:?}");
        }
        for (heard, expected) in [
            ((now, now), State::Good),
            ((now, old), State::Care),
            ((None, None), State::Care),
        ] {
            here.heard = heard;
            assert_eq!(state(&here, &there, LISTENING).0, expected, "{heard:?}");
        }
        here.ears.faults.mic = true;
        assert_eq!(state(&here, &there, LISTENING).0, State::Broken);
        there.microphone = Some(false);
        assert_eq!(state(&here, &there, MICROPHONE).0, State::Broken);
        assert_eq!(state(&here, &there, LISTENING).0, State::Broken);
        there.allowed = Some(false);
        let denied = microphone(&here, &there);
        assert_eq!(
            (denied.state, denied.fix),
            (State::Broken, Some(Fix::Privacy))
        );
        // Nobody listens, so nothing is wrong with it.
        here.ears.ear = Ear::Off;
        assert_eq!(state(&here, &there, MICROPHONE).0, State::Off);
        assert_eq!(state(&here, &there, LISTENING).0, State::Off);
    }

    #[test]
    fn a_missing_english_model_is_told_and_can_be_downloaded() {
        crate::language::test(nyx_lang::Language::English);
        let (here, mut there) = well();
        const NAME: &str = "Konuşma tanıma";
        assert_eq!(state(&here, &there, NAME).0, State::Good);
        for (whisper, part) in [(true, "Whisper çalışmazken"), (false, "tanıyacak model")] {
            there.files = Some(Files {
                seda: false,
                whisper,
                ..there.files.unwrap()
            });
            let row = recognition(&here, &there);
            assert!(row.line.contains(part), "{}", row.line);
            assert_eq!((row.state, row.fix), (State::Care, Some(Fix::Download)));
        }
    }

    #[test]
    fn whisper_is_good_only_while_it_works() {
        let (mut here, mut there) = well();
        const NAME: &str = "Konuşma tanıma";
        assert_eq!(
            state(&here, &there, NAME),
            (State::Good, "Whisper hazır; ilk komutta yüklenir.".into())
        );
        here.whisper_failed = true;
        let (failed, line) = state(&here, &there, NAME);
        assert_eq!(failed, State::Care);
        assert!(line.contains("şimdi seda tanıyor"), "{line}");
        here.whisper_failed = false;
        there.cuda = false;
        there.files = Some(Files {
            seda: false,
            ..there.files.unwrap()
        });
        let (without, line) = state(&here, &there, NAME);
        assert_eq!(without, State::Good);
        assert!(line.starts_with("Vosk tanıyor; Whisper NVIDIA"), "{line}");
        assert_eq!(state(&here, &there, "Ekran kartı").0, State::Off);
        assert_eq!(state(&here, &there, "Ekran ajanı").0, State::Off);
        // The user cannot clear it, so it is no problem to speak of.
        let all = rows(&here, &there);
        assert_eq!(
            summary(&all),
            "Açık olan her şey çalışıyor. 2 bölüm kapalı."
        );
        assert_eq!(lacks(&all), "");
    }

    #[test]
    fn the_screen_agent_is_off_until_its_model_is_there() {
        let (here, mut there) = well();
        let row = |there: &There| (agent(there).state, agent(there).fix);
        assert_eq!(row(&there), (State::Good, None));
        there.server = false;
        assert_eq!(row(&there), (State::Broken, Some(Fix::Download)));
        there.agent = false;
        assert_eq!(row(&there), (State::Broken, None));
        there.agent_needs = None;
        assert_eq!(row(&there), (State::Off, None));
        assert!(!summary(&rows(&here, &there)).contains("Ekran ajanı"));
    }

    #[test]
    fn little_graphics_memory_is_told_unless_the_model_already_has_it() {
        let (mut here, mut there) = well();
        there.free = Some(GB);
        assert_eq!(state(&here, &there, "Ekran kartı").0, State::Care);
        assert!(state(&here, &there, "Konuşma tanıma").1.contains("seda"));
        here.whisper_loaded = true;
        assert_eq!(state(&here, &there, "Konuşma tanıma").0, State::Good);
        let (short, line) = state(&here, &there, "Ekran kartı");
        assert_eq!(short, State::Care);
        assert!(
            line.contains("Yaklaşık 1,0 GB boş, ekran ajanı 4,0 GB"),
            "{line}"
        );
        here.agent_loaded = true;
        there.free = None;
        assert_eq!(
            state(&here, &there, "Ekran kartı"),
            (State::Good, "Whisper yüklü, ekran ajanı açık.".into())
        );
        there.agent_needs = None;
        there.files = Some(Files::default());
        assert_eq!(state(&here, &there, "Ekran kartı").0, State::Off);
    }

    #[test]
    fn a_clipboard_that_is_on_but_did_not_start_is_no_choice_of_the_user() {
        let mut clip = nyx_clip::Status::default();
        assert_eq!(clip_key(&clip, "Win+Alt+V"), Hotkey::Off);
        clip.on = true;
        assert_eq!(clip_key(&clip, "Win+Alt+V"), Hotkey::Dead);
        clip.listening = true;
        clip.taken = vec!["Win+Alt+V"];
        assert_eq!(clip_key(&clip, "Win+Alt+V"), Hotkey::Taken);
        assert_eq!(clip_key(&clip, "Win+Alt+O"), Hotkey::Ours);
    }

    #[test]
    fn each_hotkey_is_told_when_another_program_has_it() {
        let (mut here, there) = well();
        here.keys[1].1 = Hotkey::Taken;
        here.keys[3].1 = Hotkey::Off;
        let (state, line) = state(&here, &there, "Kısayollar");
        assert_eq!(state, State::Care);
        assert_eq!(
            line,
            "Başka program kullanıyor: Win+Alt+V; o programı kapat ya da kısayolunu değiştir. Kullanımda değil: Win+Alt+I."
        );
        here.keys[1].1 = Hotkey::Dead;
        let (state, line) = self::state(&here, &there, "Kısayollar");
        assert_eq!(state, State::Care);
        assert!(line.contains("Pano başlayamadı: Win+Alt+V"), "{line}");
    }

    #[test]
    fn a_new_computer_is_told_what_is_missing() {
        let (mut here, mut there) = well();
        here.ears.ear = Ear::Missing;
        there.files = Some(Files::default());
        there.brain = false;
        there.online = Some(false);
        there.agent_needs = None;
        let all = rows(&here, &there);
        assert_eq!(
            summary(&all),
            "Çalışmayan: Dinleme, Konuşma tanıma, Yapay zekâ; 2 sorun daha var."
        );
        assert_eq!(
            lacks(&all),
            "Eksik var: Dinleme, Konuşma tanıma, Yapay zekâ. Sistem sayfasına bak."
        );
        // On its way it is no longer missing.
        here.ears.downloading = true;
        assert_eq!(lacks(&rows(&here, &there)), "");

        there.microphone = Some(false);
        assert!(lacks(&rows(&here, &there)).contains(MICROPHONE));
        here.ears = Ears::default();
        there.brain = true;
        assert_eq!(lacks(&rows(&here, &there)), "");
    }

    #[test]
    fn what_is_off_is_no_problem() {
        let (mut here, there) = well();
        here.ears.ear = Ear::Off;
        here.speak = false;
        here.folders = 0;
        let all = rows(&here, &there);
        assert_eq!(
            summary(&all),
            "Açık olan her şey çalışıyor. 5 bölüm kapalı."
        );
        here.spotify = false;
        assert_eq!(summary(&rows(&here, &there)), "Dikkat isteyen: Spotify.");
    }

    #[test]
    fn the_report_has_a_line_for_each_part_and_nothing_private() {
        let (here, there) = well();
        let text = report(&rows(&here, &there));
        assert_eq!(text.lines().count(), 13);
        assert!(text.starts_with(&format!("Nyx {VERSION} kontrolü\nMikrofon: iyi. ")));
        assert!(!text.contains(['\\', '/', '@']), "{text}");
        assert!(!text.contains(&here.voice), "{text}");
    }

    #[test]
    fn only_a_question_about_nyx_herself_is_taken() {
        for text in [
            "Kendini kontrol et.",
            "neler çalışmıyor?",
            "Her şey çalışıyor mu?",
        ] {
            assert_eq!(parse(text), Some(Said::Check), "{text}");
        }
        assert_eq!(parse("Hangi sürümsün?"), Some(Said::Version));
        for text in [
            "",
            "kendini kontrol et dedim ona",
            "kendini kontrol edemiyor",
            "her şey çalışıyor mu diye sordu",
            "çamaşır makinesi çalışmıyor",
            "neler çalışmıyor biliyor musun",
            "hangi sürümü indireyim",
            "telefonun sürümü ne",
            "her şey yolunda mı",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    thread_local! {
        static COPIED: RefCell<String> = const { RefCell::new(String::new()) };
    }

    struct Offscreen(Rc<MinimalSoftwareWindow>);

    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }

        fn set_clipboard_text(&self, text: &str, _: Clipboard) {
            COPIED.set(text.to_owned());
        }
    }

    fn press(screen: &MinimalSoftwareWindow, key: Key) {
        let text = SharedString::from(key);
        screen.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        screen.dispatch_event(WindowEvent::KeyReleased { text });
    }

    fn draw(screen: &MinimalSoftwareWindow, width: u32, height: u32) -> image::RgbImage {
        screen.set_size(PhysicalSize::new(width, height));
        let mut px = vec![Rgb8Pixel::default(); (width * height) as usize];
        // Conditional parts settle their layout over a few rounds.
        for _ in 0..4 {
            slint::platform::update_timers_and_animations();
            screen.request_redraw();
            screen.draw_if_needed(|r| {
                r.render(&mut px, width as usize);
            });
        }
        let bytes = px.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        image::ImageBuffer::from_raw(width, height, bytes).unwrap()
    }

    /// The Sistem page by keyboard alone; draws it and writes PNGs when `CHECK_SHOTS=<folder>` is
    /// set.
    #[test]
    fn the_page_shows_the_rows_and_copies_them() {
        let out = std::env::var_os("CHECK_SHOTS").map(PathBuf::from);
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        shell::open(Some(shell::SYSTEM_PAGE));
        let window = shell::window().unwrap();
        let (mut here, mut there) = well();
        let good = rows(&here, &there);
        here.ears.ear = Ear::Missing;
        here.keys[0].1 = Hotkey::Off;
        here.keys[1].1 = Hotkey::Taken;
        here.spotify = false;
        here.folders = 0;
        there.files = Some(Files::default());
        there.brain = false;
        there.free = Some(3 * GB);
        for (name, rows) in [
            ("looking", Vec::new()),
            ("good", good),
            ("bad", rows(&here, &there)),
        ] {
            LAST.with_borrow_mut(|last| last.rows = rows);
            shell::check_changed();
            for (theme, dark) in [("light", false), ("dark", true)] {
                window.global::<Theme>().set_dark(dark);
                for (width, height) in [(981, 700), (1240, 900)] {
                    let picture = draw(&screen, width, height);
                    if let Some(out) = &out {
                        std::fs::create_dir_all(out).unwrap();
                        picture
                            .save(out.join(format!("{name}-{width}-{theme}.png")))
                            .unwrap();
                    }
                }
            }
        }
        screen.dispatch_event(WindowEvent::WindowActiveChanged(true));
        // Past the search, the ten pages, "Sınava başla" and "Yeniden bak".
        for _ in 0..14 {
            press(&screen, Key::Tab);
        }
        press(&screen, Key::Return);
        assert_eq!(COPIED.take(), shown().report);
        assert!(shown().report.lines().count() == 13);
        // The next button is the first row's with one.
        press(&screen, Key::Tab);
        gate::held();
        press(&screen, Key::Return);
        assert_eq!(gate::held(), ["download", "check"]);
        shell::close();
    }

    /// Reads this computer without starting anything; run with `--nocapture` to see it.
    #[test]
    fn a_look_at_this_computer_answers() {
        let here = here();
        let all = rows(&here, &there(&here.voice));
        assert_eq!(all.len(), 12);
        println!("{}\n{}", report(&all), summary(&all));
    }
}
