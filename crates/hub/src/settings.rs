//! Where the light's settings live, and their one-time copy from Lantern.

use std::{
    cell::Cell,
    collections::BTreeMap,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use lantern_core::store::write_atomic;
use nyx_lang::Language;

pub enum Source {
    /// Given with `--settings`; nothing is imported.
    File(PathBuf),
    /// `%APPDATA%\GearTech\Nyx`, filled once from Lantern's folder.
    Nyx { nyx: PathBuf, lantern: PathBuf },
}

impl Source {
    /// The light's settings file. The hub's own settings lie next to it.
    pub fn file(&self) -> PathBuf {
        match self {
            Source::File(file) => file.clone(),
            Source::Nyx { nyx, .. } => nyx.join("settings.json"),
        }
    }
}

/// The hub's own choices, kept apart from the light so they work while Lantern holds it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HubPrefs {
    pub island: bool,
    /// Spoken commands: the wake word, push-to-talk and the mascot's listen button.
    pub voice: bool,
    /// The language Nyx is spoken to in and answers in. Only [`first_start`] looks at Windows for
    /// it: a file that does not tell is from when there was only Turkish.
    pub language: Language,
    pub mascot: Skin,
    /// How the hub looks.
    pub look: Look,
    /// The sentences pinned in the Sohbet look, by their names.
    #[serde(deserialize_with = "lenient_or_default")]
    pub pins: Vec<String>,
    /// Where the user left the desktop mate; `None` is under the island.
    #[serde(deserialize_with = "lenient")]
    pub mate_at: Option<MateSpot>,
    /// The user's own site names for spoken commands, such as "sitem", and their links.
    pub sites: BTreeMap<String, String>,
    /// How a dictated word is heard, and how the user wants it written.
    #[serde(deserialize_with = "lenient_or_default")]
    pub words: BTreeMap<String, String>,
    /// Spoken replies: on or off, the voice, its speed and pitch.
    pub speech: nyx_tts::Prefs,
    /// Which signed-in CLI helps with sentences Nyx cannot map; off unless the user chooses.
    pub cloud: crate::cloud::Provider,
    /// Whether that CLI is asked before any model of this computer; off unless the user chooses.
    #[serde(deserialize_with = "lenient_or_default")]
    pub cloud_first: bool,
    /// Spoken commands and how they were mapped, kept for training; off unless the user chooses.
    pub command_log: bool,
    /// What Nyx was asked for and could not do, kept in a file on this computer; off unless the
    /// user chooses.
    pub requests: bool,
    /// Whether Nyx remembers what is told and said, in a file on this computer; off unless the
    /// user chooses.
    pub memory: bool,
    /// Whether the other programs play more quietly while Nyx listens; off unless the user chooses.
    pub duck: bool,
    /// Whether Nyx talks about what is no command, with a model on this computer.
    pub talk: bool,
    /// How many minutes without a word that model stays loaded; see [`crate::talk::set_stay`].
    #[serde(deserialize_with = "lenient_or_default")]
    pub talk_stay: u16,
    /// Whether "bu şarkı ne" may have the sound of the PC recognised by Shazam.
    pub song: bool,
    /// The user was told what that sends.
    pub song_told: bool,
    /// Whether the microphone stays open for a moment after "ışığı kıs", for "biraz daha" without
    /// the wake word; off unless the user chooses, as it opens without being called.
    pub follow_up: bool,
    /// Whether Windows is asked to take the echo of the speakers out of the microphone; off unless
    /// the user chooses.
    pub echo: bool,
    /// The folders spoken file commands may look and make things in; none until the user adds one.
    pub folders: Vec<PathBuf>,
    /// The user's own phrases and the commands each stands for; none until the user adds one.
    #[serde(deserialize_with = "crate::voice::routines::lenient")]
    pub routines: Vec<crate::voice::routines::Routine>,
    /// The city whose weather is told; empty until given, and nothing is asked about it then.
    pub city: String,
    /// The calendar file (.ics) the user chose; empty until then. Only ever read.
    pub calendar: String,
    /// The Client ID of the user's own Spotify app; empty until given. Not a secret.
    pub spotify: String,
    /// Whether the words of the playing song are fetched from LRCLIB, which is sent its title and
    /// artist; off unless the user chooses.
    pub lyrics: bool,
    /// Whether files may be sent to devices on this network with LocalSend's protocol; off
    /// unless the user chooses.
    pub localsend: bool,
    /// Whether the end of a game has its saves backed up by Ludusavi; off unless the user chooses.
    pub saves_after_game: bool,
    /// The full path of ludusavi.exe; empty to look for it.
    pub ludusavi: String,
    /// Warnings Nyx gives on her own, their quiet hours and daily cap.
    #[serde(deserialize_with = "lenient_or_default")]
    pub alerts: crate::watch::Alerts,
    /// The last day with a warning and how many it had.
    #[serde(deserialize_with = "lenient")]
    pub alerted: Option<crate::watch::Count>,
    /// The reminder of a break, and how often.
    #[serde(deserialize_with = "lenient_or_default")]
    pub breaks: crate::breaks::Breaks,
    /// Whether the user's sites are opened now and then to tell when one is down; off unless the
    /// user chooses.
    pub watch_sites: bool,
    /// The user went through the welcome or put it off; until then it is offered. Only
    /// [`first_start`] says no: a file that does not tell is older than the welcome.
    pub welcomed: bool,
    /// The island makes its short sounds.
    pub sounds: bool,
    /// How the island looks and opens, as chosen under it in Ayarlar.
    #[serde(deserialize_with = "lenient_or_default")]
    pub island_choices: IslandChoices,
    /// Nyx said hello on the island once. As with `welcomed`, only [`first_start`] says no.
    pub greeted: bool,
    /// Why the file could not be read though it is there. These are then only the defaults, and
    /// [`HubPrefs::save`] refuses to put them in its place.
    #[serde(skip)]
    pub unread: Option<String>,
}

impl Default for HubPrefs {
    fn default() -> Self {
        Self {
            island: true,
            voice: true,
            language: Language::Turkish,
            mascot: Skin::Crescent,
            look: Look::Classic,
            pins: Vec::new(),
            mate_at: None,
            sites: crate::site::default_aliases(),
            words: BTreeMap::new(),
            speech: nyx_tts::Prefs::default(),
            cloud: crate::cloud::Provider::Off,
            cloud_first: false,
            command_log: false,
            requests: false,
            memory: false,
            duck: false,
            talk: true,
            talk_stay: 10,
            song: true,
            song_told: false,
            follow_up: false,
            echo: false,
            folders: Vec::new(),
            routines: Vec::new(),
            city: String::new(),
            calendar: String::new(),
            spotify: String::new(),
            lyrics: false,
            localsend: false,
            saves_after_game: false,
            ludusavi: String::new(),
            alerts: crate::watch::Alerts::default(),
            alerted: None,
            breaks: crate::breaks::Breaks::default(),
            watch_sites: false,
            welcomed: true,
            sounds: true,
            island_choices: IslandChoices::default(),
            greeted: true,
            unread: None,
        }
    }
}

/// Where the desktop mate was left: the monitor by its device name, and her window's share of the
/// free room across and down its work area, so it holds on any resolution and scale.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MateSpot {
    pub screen: String,
    pub share: (f32, f32),
}

/// The island's own choices; the defaults are how it was before there were any.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct IslandChoices {
    /// What the closed island tells while nothing else shows on it.
    #[serde(deserialize_with = "lenient_or_default")]
    pub closed: Closed,
    /// Only a click opens the panel, not a pointer that rests on the island.
    #[serde(deserialize_with = "lenient_or_default")]
    pub click: bool,
    /// The seconds the panel stays after the pointer left it; 0 lets the island choose.
    #[serde(deserialize_with = "lenient_or_default")]
    pub stay: u16,
    /// The device name of its monitor; empty, or one that is gone, is the primary one.
    #[serde(deserialize_with = "lenient_or_default")]
    pub screen: String,
    /// It moves a pixel now and then, so an OLED screen does not wear in one place.
    #[serde(deserialize_with = "lenient_or_default")]
    pub oled: bool,
    /// Screenshots and recordings never show the island and the clipboard history.
    #[serde(deserialize_with = "lenient_or_default")]
    pub hidden: bool,
    /// The blurred screen shows behind the open island.
    #[serde(deserialize_with = "lenient_or_default")]
    pub glass: bool,
}

/// What the closed island tells, in the order of the choice in Ayarlar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Closed {
    #[default]
    Off,
    Clock,
    /// What is left of Claude's quota.
    Quota,
    /// The focus timer, in place of its wide pill.
    Focus,
}

impl Closed {
    pub const ALL: [Closed; 4] = [Closed::Off, Closed::Clock, Closed::Quota, Closed::Focus];
}

/// How the hub looks, in the order of the choice in Ayarlar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    #[default]
    Classic,
    /// Gelişmiş
    Plus,
    /// Oda
    House,
    /// Gün
    Day,
    /// Konsol
    Desk,
    /// Sohbet
    Talk,
}

impl Look {
    pub const ALL: [Look; 6] = [
        Look::Classic,
        Look::Plus,
        Look::House,
        Look::Day,
        Look::Desk,
        Look::Talk,
    ];
}

/// Anything unknown is the classic look, so a hand-edited value never costs the other choices.
impl<'de> serde::Deserialize<'de> for Look {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        Ok(Look::ALL
            .into_iter()
            .find(|look| serde_json::to_value(look).is_ok_and(|name| name == value))
            .unwrap_or_default())
    }
}

/// How Nyx looks: the crescent, or the pixel girl who also comes down onto the desktop.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Skin {
    #[default]
    Crescent,
    Girl,
}

/// Anything but "girl" is the crescent, so a hand-edited value never costs the other choices.
impl<'de> serde::Deserialize<'de> for Skin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        Ok(if value.as_str() == Some("girl") {
            Skin::Girl
        } else {
            Skin::Crescent
        })
    }
}

/// A value of the wrong shape is none, so a hand-edited one never costs the other choices.
fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

/// As [`lenient`], for what has a default.
fn lenient_or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(lenient(d)?.unwrap_or_default())
}

impl HubPrefs {
    pub fn path(source: &Source) -> PathBuf {
        source.file().with_file_name("hub.json")
    }

    /// A missing or broken file gives the defaults; the hub's choices are not worth a stop. The
    /// user is told of a broken one, see [`take_broken`].
    pub fn load(path: &Path) -> Self {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                if BROKEN.get().is_none() {
                    BROKEN.set(Some(true));
                }
                Self::default()
            }),
            Err(e) => Self {
                unread: (e.kind() != io::ErrorKind::NotFound).then(|| e.to_string()),
                ..Self::default()
            },
        }
    }

    /// A file that is broken, or has routines that were left out, is kept as `hub.json.bad` before
    /// it is replaced, as what the user wrote in it was never loaded. Waits for the disk, so only
    /// for what the user changes or a few times a day.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(why) = &self.unread {
            return Err(io::Error::other(format!("hub.json okunamadı: {why}")));
        }
        if fs::read(path).is_ok_and(|old| Self::loses(&old)) {
            fs::copy(path, path.with_extension("json.bad"))?;
        }
        write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }

    /// Whether loading `file` leaves out something written in it.
    fn loses(file: &[u8]) -> bool {
        let Ok(read) = serde_json::from_slice::<Self>(file) else {
            return true;
        };
        serde_json::from_slice::<serde_json::Value>(file).is_ok_and(|raw| {
            raw.get("routines")
                .is_some_and(|all| all.as_array().map(Vec::len) != Some(read.routines.len()))
        })
    }
}

thread_local! {
    /// Whether the user has yet to hear that `hub.json` is broken; `None` while it was not. Every
    /// load is on the main thread.
    static BROKEN: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether to tell the user now that `hub.json` is broken: true once a run, as it is read again
/// and again.
pub fn take_broken() -> bool {
    let untold = BROKEN.get() == Some(true);
    if untold {
        BROKEN.set(Some(false));
    }
    untold
}

/// Makes `hub.json` at the very first start, so a later one can tell a new user, who may not have
/// been through the welcome, from one who `used` Nyx before there was any and never changed a
/// choice. A new user gets the language of their Windows, `system`; one from before stays with
/// Turkish. One that cannot be made is no reason to stop.
pub fn first_start(path: &Path, used: bool, system: Language) {
    if path.try_exists().is_ok_and(|there| !there) {
        let _ = HubPrefs {
            welcomed: used,
            greeted: used,
            language: if used { Language::default() } else { system },
            ..HubPrefs::default()
        }
        .save(path);
    }
}

/// What the light starts with.
pub struct Prepared {
    pub file: PathBuf,
    /// Neither Nyx nor Lantern had settings, so the old Flutter app's may be read.
    pub legacy: bool,
    /// Files that could not be copied; the light starts without them.
    pub problems: Vec<String>,
}

/// `%APPDATA%\GearTech\<name>`
pub fn app_folder(name: &str) -> io::Result<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is not set"))?;
    Ok(PathBuf::from(base).join("GearTech").join(name))
}

/// A Nyx folder that cannot be made, or Lantern settings that cannot be copied, stop the start:
/// the light would otherwise save empty settings and the copy would never be tried again.
pub fn prepare(source: &Source) -> Result<Prepared, String> {
    match source {
        Source::File(file) => Ok(Prepared {
            file: file.clone(),
            legacy: false,
            problems: Vec::new(),
        }),
        Source::Nyx { nyx, lantern } => import_lantern(nyx, lantern),
    }
}

/// Copies Lantern's settings and room photo once, before Nyx has settings of its own. Lantern's
/// files are only read.
fn import_lantern(nyx: &Path, lantern: &Path) -> Result<Prepared, String> {
    let file = nyx.join("settings.json");
    let mut prepared = Prepared {
        file: file.clone(),
        legacy: false,
        problems: Vec::new(),
    };
    let folder = |e: io::Error| {
        format!("Nyx ayar klasörü oluşturulamadı: {e}\n\nDiskte yer olduğunu kontrol et.")
    };
    if file.try_exists().map_err(folder)? {
        return Ok(prepared);
    }
    fs::create_dir_all(nyx).map_err(folder)?;
    let photo = lantern.join("room.png");
    if photo.is_file()
        && let Err(e) = fs::copy(&photo, nyx.join("room.png"))
    {
        prepared
            .problems
            .push(format!("Lantern'in oda fotoğrafı kopyalanamadı ({e})."));
    }
    let old = lantern.join("settings.json");
    if !old.is_file() {
        prepared.legacy = true;
        return Ok(prepared);
    }
    // The settings file comes last, so a copy that breaks off is tried again next time.
    let part = nyx.join("settings.json.import");
    File::open(&old)
        .and_then(|mut old| {
            let mut new = File::create(&part)?;
            io::copy(&mut old, &mut new)?;
            // Else a power cut could leave an empty file, and the copy is never tried again.
            new.sync_all()
        })
        .and_then(|()| fs::rename(&part, &file))
        .map_err(|e| {
            format!(
                "Lantern'in ayarları kopyalanamadı: {e}\n\nAyar dosyasını kullanan başka program varsa kapat ve Nyx'i yeniden aç. Lantern'in dosyaları değişmedi."
            )
        })?;
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nyx-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    /// The welcome is for a new user: one who updates has a file that never told of it.
    #[test]
    fn only_a_new_user_is_welcomed() {
        let dir = TempDir::new("welcomed");
        let path = dir.0.join("hub.json");
        first_start(&path, true, Language::English);
        let used = HubPrefs::load(&path);
        assert!(used.welcomed && used.greeted, "only the light's file was");
        fs::remove_file(&path).unwrap();
        first_start(&path, false, Language::English);
        let new = HubPrefs::load(&path);
        assert!(!new.welcomed && !new.greeted, "a new user");
        first_start(&path, true, Language::English);
        assert!(!HubPrefs::load(&path).welcomed, "closed in the middle");
        fs::write(&path, r#"{"island": true, "city": "Ankara"}"#).unwrap();
        let old = HubPrefs::load(&path);
        assert!(old.welcomed && old.city == "Ankara");
        fs::write(&path, "{").unwrap();
        assert!(
            HubPrefs::load(&path).welcomed,
            "a broken file is no new one"
        );
    }

    #[test]
    fn only_a_new_user_gets_the_language_of_windows() {
        let dir = TempDir::new("language");
        let path = dir.0.join("hub.json");
        let first = |used, system| {
            let _ = fs::remove_file(&path);
            first_start(&path, used, system);
            HubPrefs::load(&path).language
        };
        assert_eq!(first(false, Language::English), Language::English);
        assert_eq!(first(false, Language::Turkish), Language::Turkish);
        assert_eq!(first(true, Language::English), Language::Turkish);
        for old in ["{}", r#"{"city": "Ankara"}"#, "{", r#"{"language": "xx"}"#] {
            fs::write(&path, old).unwrap();
            first_start(&path, false, Language::English);
            assert_eq!(HubPrefs::load(&path).language, Language::Turkish, "{old}");
        }
        fs::write(&path, r#"{"language": 7, "island": false}"#).unwrap();
        let prefs = HubPrefs::load(&path);
        assert!(prefs.language == Language::Turkish && !prefs.island);
        let english = HubPrefs {
            language: Language::English,
            ..HubPrefs::default()
        };
        english.save(&path).unwrap();
        assert_eq!(HubPrefs::load(&path), english);
    }

    #[test]
    fn lantern_settings_are_copied_once_and_left_alone() {
        let dir = TempDir::new("import");
        let (nyx, lantern) = (dir.0.join("Nyx"), dir.0.join("Lantern"));
        fs::create_dir_all(&lantern).unwrap();
        fs::write(lantern.join("settings.json"), "{\"a\":1}").unwrap();
        fs::write(lantern.join("room.png"), "photo").unwrap();
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.problems.is_empty() && !prepared.legacy);
        assert_eq!(prepared.file, nyx.join("settings.json"));
        assert_eq!(read(nyx.join("settings.json")), "{\"a\":1}");
        assert_eq!(read(nyx.join("room.png")), "photo");
        assert!(!nyx.join("settings.json.import").exists());
        assert_eq!(read(lantern.join("settings.json")), "{\"a\":1}");
        assert_eq!(read(lantern.join("room.png")), "photo");

        // Nyx has its own settings now; later Lantern changes stay out.
        fs::write(lantern.join("settings.json"), "{\"a\":2}").unwrap();
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.problems.is_empty() && !prepared.legacy);
        assert_eq!(read(nyx.join("settings.json")), "{\"a\":1}");
    }

    #[test]
    fn without_any_settings_the_old_app_is_asked() {
        let dir = TempDir::new("import-none");
        let (nyx, lantern) = (dir.0.join("Nyx"), dir.0.join("Lantern"));
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.legacy && prepared.problems.is_empty());
        assert!(nyx.is_dir() && !nyx.join("settings.json").exists());

        // Only a photo: it is copied, and the old app is still asked.
        fs::create_dir_all(&lantern).unwrap();
        fs::write(lantern.join("room.png"), "photo").unwrap();
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.legacy && prepared.problems.is_empty());
        assert_eq!(read(nyx.join("room.png")), "photo");
    }

    #[test]
    fn a_broken_off_copy_is_replaced() {
        let dir = TempDir::new("import-stale");
        let (nyx, lantern) = (dir.0.join("Nyx"), dir.0.join("Lantern"));
        fs::create_dir_all(&nyx).unwrap();
        fs::create_dir_all(&lantern).unwrap();
        fs::write(nyx.join("settings.json.import"), "{\"half").unwrap();
        fs::write(lantern.join("settings.json"), "{\"a\":1}").unwrap();
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.problems.is_empty());
        assert_eq!(read(nyx.join("settings.json")), "{\"a\":1}");
        assert!(!nyx.join("settings.json.import").exists());
    }

    #[test]
    fn unreadable_lantern_files_stop_only_for_the_settings() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new("import-locked");
        let (nyx, lantern) = (dir.0.join("Nyx"), dir.0.join("Lantern"));
        fs::create_dir_all(&lantern).unwrap();
        fs::write(lantern.join("settings.json"), "{\"a\":1}").unwrap();
        fs::write(lantern.join("room.png"), "photo").unwrap();
        let open_locked = |name: &str| {
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(lantern.join(name))
                .unwrap()
        };
        let source = Source::Nyx {
            nyx: nyx.clone(),
            lantern: lantern.clone(),
        };
        // A photo that cannot be copied is only reported.
        let photo = open_locked("room.png");
        let settings = open_locked("settings.json");
        // Settings that cannot be copied stop the start, before the light could save empty ones.
        assert!(prepare(&source).is_err());
        assert!(!nyx.join("settings.json").exists());
        drop(settings);
        let prepared = prepare(&source).unwrap();
        assert_eq!(prepared.problems.len(), 1);
        assert!(!prepared.legacy);
        assert_eq!(read(nyx.join("settings.json")), "{\"a\":1}");
        drop(photo);
    }

    #[test]
    fn hub_prefs_survive_a_save_and_fall_back_when_broken() {
        let dir = TempDir::new("hub-prefs");
        let source = Source::File(dir.0.join("light").join("settings.json"));
        let path = HubPrefs::path(&source);
        assert_eq!(path, dir.0.join("light").join("hub.json"));
        assert!(HubPrefs::load(&path).island, "on by default");
        let old: HubPrefs = serde_json::from_str("{}").unwrap();
        assert!(old.talk && !old.saves_after_game && old.ludusavi.is_empty());
        assert!(!old.duck && !old.echo);
        let girl = HubPrefs {
            island: false,
            duck: true,
            mascot: Skin::Girl,
            mate_at: Some(MateSpot {
                screen: "\\\\.\\DISPLAY2".into(),
                share: (0.25, 1.0),
            }),
            ..HubPrefs::default()
        };
        girl.save(&path).unwrap();
        assert_eq!(HubPrefs::load(&path), girl);
        fs::write(&path, "{\"island\":false}").unwrap();
        assert_eq!(
            HubPrefs::load(&path),
            HubPrefs {
                island: false,
                voice: true,
                mascot: Skin::Crescent,
                ..HubPrefs::default()
            },
            "a file from before voice, skins and sites keeps their defaults"
        );
        fs::write(&path, "{broken").unwrap();
        assert!(HubPrefs::load(&path).island);
    }

    #[test]
    fn asking_the_cloud_first_is_off_until_it_is_chosen() {
        let read = |json: &str| {
            let prefs: HubPrefs = serde_json::from_str(json).unwrap();
            (prefs.cloud_first, prefs.talk_stay, prefs.talk)
        };
        assert_eq!(read("{}"), (false, 10, true), "a file from before it");
        assert_eq!(
            read(r#"{"cloud_first":true,"talk_stay":30}"#),
            (true, 30, true)
        );
        let odd = r#"{"cloud_first":"evet","talk_stay":-5,"talk":false}"#;
        assert_eq!(read(odd), (false, 0, false), "the rest is kept");
    }

    #[test]
    fn a_routine_that_was_left_out_is_kept_aside_by_a_save() {
        let dir = TempDir::new("hub-prefs-routines");
        let path = dir.0.join("hub.json");
        let bad = dir.0.join("hub.json.bad");
        fs::create_dir_all(&dir.0).unwrap();
        for (file, kept) in [
            (
                r#"{"routines":[{"phrase":"eve geldim","commands":"saat kaç"}]}"#,
                false,
            ),
            (r#"{"city":"Bursa"}"#, false),
            (
                r#"{"routines":[{"phrase":"eve geldim","comands":"saat kaç"}]}"#,
                true,
            ),
            (
                r#"{"routines":{"phrase":"eve geldim","commands":"saat kaç"}}"#,
                true,
            ),
        ] {
            let _ = fs::remove_file(&bad);
            fs::write(&path, file).unwrap();
            HubPrefs::load(&path).save(&path).unwrap();
            assert_eq!(bad.exists(), kept, "{file}");
            if kept {
                assert_eq!(read(bad.clone()), file);
            }
        }
    }

    #[test]
    fn a_save_never_wipes_choices_that_could_not_be_read() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new("hub-prefs-kept");
        let path = dir.0.join("hub.json");
        let bad = dir.0.join("hub.json.bad");
        BROKEN.set(None);
        HubPrefs::load(&path);
        assert!(!take_broken(), "no file is not a broken one");
        // Broken by hand: kept aside once a choice is saved over it, and only then.
        fs::write(&path, "{\"city\":\"Bursa\",}").unwrap();
        let mut prefs = HubPrefs::load(&path);
        assert!(!bad.exists());
        assert!(take_broken(), "told before any save");
        HubPrefs::load(&path);
        assert!(!take_broken(), "and only once");
        prefs.voice = false;
        prefs.save(&path).unwrap();
        assert_eq!(read(bad.clone()), "{\"city\":\"Bursa\",}");
        assert_eq!(HubPrefs::load(&path), prefs);
        // The good file that follows leaves the copy alone.
        prefs.city = "Bursa".into();
        prefs.save(&path).unwrap();
        assert_eq!(read(bad), "{\"city\":\"Bursa\",}");
        // Held by another program while it is read, free again when the choice is saved.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let blind = HubPrefs::load(&path);
        drop(held);
        assert!(blind.save(&path).is_err());
        assert_eq!(HubPrefs::load(&path).city, "Bursa");
    }

    #[test]
    fn an_unknown_skin_is_the_crescent_and_keeps_the_rest() {
        for skin in ["\"kedi\"", "5", "null", "[\"girl\"]", "\"Girl\""] {
            let json = format!("{{\"island\":false,\"mascot\":{skin}}}");
            let prefs: HubPrefs = serde_json::from_str(&json).unwrap();
            assert_eq!(prefs.mascot, Skin::Crescent, "{skin}");
            assert!(!prefs.island, "{skin}");
        }
        for spot in [
            "\"x\"",
            "[1]",
            "{\"share\":[1,2]}",
            "{\"screen\":1,\"share\":[1,2]}",
            "null",
        ] {
            let json = format!("{{\"island\":false,\"mate_at\":{spot}}}");
            let prefs: HubPrefs = serde_json::from_str(&json).unwrap();
            assert_eq!(prefs.mate_at, None, "{spot}");
            assert!(!prefs.island, "{spot}");
        }
        let json = "{\"mate_at\":{\"screen\":\"B\",\"share\":[0.5,1]}}";
        let prefs: HubPrefs = serde_json::from_str(json).unwrap();
        assert_eq!(
            prefs.mate_at,
            Some(MateSpot {
                screen: "B".into(),
                share: (0.5, 1.0)
            })
        );
        let json = serde_json::to_string(&HubPrefs::default()).unwrap();
        assert!(json.contains("\"mascot\":\"crescent\""), "{json}");
    }

    #[test]
    fn an_unknown_look_is_the_classic_one_and_keeps_the_rest() {
        for look in Look::ALL {
            let prefs = HubPrefs {
                look,
                pins: vec!["light".into()],
                ..HubPrefs::default()
            };
            let json = serde_json::to_string(&prefs).unwrap();
            assert_eq!(serde_json::from_str::<HubPrefs>(&json).unwrap(), prefs);
        }
        for look in ["\"mutfak\"", "3", "null", "\"Talk\""] {
            let json = format!("{{\"island\":false,\"look\":{look},\"pins\":5}}");
            let prefs: HubPrefs = serde_json::from_str(&json).unwrap();
            assert_eq!(prefs.look, Look::Classic, "{look}");
            assert!(prefs.pins.is_empty() && !prefs.island, "{look}");
        }
        assert_eq!(HubPrefs::default().look, Look::Classic);
    }

    #[test]
    fn a_wrong_choice_of_the_island_costs_only_itself() {
        let read = |text: &str| serde_json::from_str::<HubPrefs>(text).unwrap();
        let prefs = read(
            r#"{"welcomed":true,"island_choices":{"closed":"radio","click":"yes","stay":-3,"screen":7,"oled":true}}"#,
        );
        assert!(prefs.welcomed);
        let only_oled = IslandChoices {
            oled: true,
            ..IslandChoices::default()
        };
        assert_eq!(prefs.island_choices, only_oled);
        let prefs = read(r#"{"welcomed":true,"island_choices":[1]}"#);
        assert!(prefs.welcomed);
        assert_eq!(prefs.island_choices, IslandChoices::default());
    }

    #[test]
    fn a_nyx_folder_that_cannot_be_made_is_fatal() {
        let dir = TempDir::new("import-fatal");
        // A file where the folder should be.
        let nyx = dir.0.join("Nyx");
        fs::write(&nyx, "").unwrap();
        let source = Source::Nyx {
            nyx: nyx.join("inner"),
            lantern: dir.0.join("Lantern"),
        };
        assert!(prepare(&source).is_err());
    }
}
