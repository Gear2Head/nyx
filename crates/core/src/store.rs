//! Settings in one JSON file. Nothing here is secret and nothing leaves the machine.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use crate::{
    action::{LightAction, PRESET_SCENES, Scene},
    ble::{Address, AddressType},
    lock,
    schedule::{Schedule, yes},
    strip::StripProfile,
};

const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_DEVICES: usize = 32;
pub const MAX_SCENES: usize = 256;
const MAX_SCHEDULES: usize = 128;
const DEBOUNCE: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownDevice {
    #[serde(rename = "id")]
    pub address: Address,
    pub name: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default = "yes")]
    pub auto_connect: bool,
    #[serde(default)]
    pub strip: StripProfile,
    /// Learnt from a scan; files written before it was kept have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_type: Option<AddressType>,
}

impl KnownDevice {
    fn validate(&self) -> Result<(), &'static str> {
        let alias = self.alias.as_deref().unwrap_or_default();
        if self.name.len() > 256 || alias.len() > 256 {
            return Err("name is too long");
        }
        self.strip.validate()
    }
}

/// The base look: what this app last asked for. Controllers report nothing back, so this is
/// never the confirmed state of the hardware. `None` means not known.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LightState {
    pub power: Option<bool>,
    pub brightness: Option<u8>,
    /// A colour, white, effect, gradient or fade action.
    pub look: Option<LightAction>,
}

impl LightState {
    fn validate(&self) -> Result<(), &'static str> {
        use LightAction::{Brightness, Power};
        if self.brightness.is_some_and(|b| b > 100)
            || matches!(self.look, Some(Power { .. } | Brightness { .. }))
        {
            return Err("invalid light state");
        }
        self.look.as_ref().map_or(Ok(()), LightAction::validate)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Settings {
    /// Switch the light on when the first controller is ready after the app starts.
    pub power_on_start: bool,
    pub devices: Vec<KnownDevice>,
    pub scenes: Vec<Scene>,
    pub schedules: Vec<Schedule>,
    pub light: LightState,
    /// Owned by the game, audio and UI crates. Stored as they are.
    pub game: Value,
    pub audio: Value,
    pub ui: Value,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            power_on_start: true,
            devices: Vec::new(),
            scenes: Vec::new(),
            schedules: Vec::new(),
            light: LightState::default(),
            game: Value::Null,
            audio: Value::Null,
            ui: Value::Null,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.devices.len() > MAX_DEVICES
            || self.scenes.len() > MAX_SCENES
            || self.schedules.len() > MAX_SCHEDULES
        {
            return Err("too many entries");
        }
        self.devices.iter().try_for_each(KnownDevice::validate)?;
        self.scenes.iter().try_for_each(Scene::validate)?;
        self.schedules.iter().try_for_each(Schedule::validate)?;
        self.light.validate()
    }

    /// Reads what is valid and names the rest in `problems`.
    fn from_json(mut root: Map<String, Value>, problems: &mut Vec<String>) -> Self {
        let mut take = |key: &str| root.remove(key).unwrap_or_default();
        let light = match take("light") {
            Value::Null => LightState::default(),
            value => parse(value, LightState::validate).unwrap_or_else(|e| {
                problems.push(format!("light: {e}"));
                LightState::default()
            }),
        };
        Settings {
            power_on_start: take("power_on_start").as_bool().unwrap_or(true),
            devices: devices(take("devices"), problems),
            scenes: list(
                "scenes",
                take("scenes"),
                MAX_SCENES,
                Scene::validate,
                problems,
            ),
            schedules: schedules(take("schedules"), problems),
            light,
            game: take("game"),
            audio: take("audio"),
            ui: take("ui"),
        }
    }

    /// The Flutter app stored every value as a JSON text under a `flutter.` key.
    fn from_legacy(root: &Map<String, Value>, problems: &mut Vec<String>) -> Self {
        let mut take = |key: &str| {
            let Some(value) = root.get(&format!("flutter.{key}")) else {
                return (Value::Null, false);
            };
            let parsed = value.as_str().and_then(|t| serde_json::from_str(t).ok());
            if parsed.is_none() {
                problems.push(format!("{key}: unreadable"));
            }
            (parsed.unwrap_or_default(), true)
        };
        let (known, _) = take("devices");
        let (scenes, has_scenes) = take("scenes");
        let (timed, _) = take("schedules");
        Settings {
            devices: devices(known, problems),
            scenes: if has_scenes {
                list("scenes", scenes, MAX_SCENES, Scene::validate, problems)
            } else {
                preset_scenes()
            },
            schedules: schedules(timed, problems),
            ..Settings::default()
        }
    }
}

fn preset_scenes() -> Vec<Scene> {
    serde_json::from_str(PRESET_SCENES).unwrap_or_default()
}

fn parse<T: DeserializeOwned>(
    value: Value,
    check: impl Fn(&T) -> Result<(), &'static str>,
) -> Result<T, String> {
    let item: T = serde_json::from_value(value).map_err(|e| e.to_string())?;
    check(&item)?;
    Ok(item)
}

fn list<T: DeserializeOwned>(
    label: &str,
    value: Value,
    max: usize,
    check: impl Fn(&T) -> Result<(), &'static str>,
    problems: &mut Vec<String>,
) -> Vec<T> {
    let items = match value {
        Value::Null => return Vec::new(),
        Value::Array(items) => items,
        _ => {
            problems.push(format!("{label}: not a list"));
            return Vec::new();
        }
    };
    if items.len() > max {
        problems.push(format!("{label}: only the first {max} entries were kept"));
    }
    let mut out = Vec::new();
    for (i, item) in items.into_iter().take(max).enumerate() {
        match parse(item, &check) {
            Ok(item) => out.push(item),
            Err(e) => problems.push(format!("{label} {}: {e}", i + 1)),
        }
    }
    out
}

fn devices(value: Value, problems: &mut Vec<String>) -> Vec<KnownDevice> {
    let check = KnownDevice::validate;
    let mut out = list("devices", value, MAX_DEVICES, check, problems);
    out.sort_by_key(|d| d.address);
    out.dedup_by_key(|d| d.address);
    out
}

fn schedules(value: Value, problems: &mut Vec<String>) -> Vec<Schedule> {
    let check = Schedule::validate;
    list("schedules", value, MAX_SCHEDULES, check, problems)
}

struct State {
    settings: Settings,
    revision: u64,
    flush_at: Option<Instant>,
    error: Option<String>,
}

pub struct Store {
    path: PathBuf,
    state: Mutex<State>,
}

fn app_data(parts: [&str; 3]) -> io::Result<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is not set"))?;
    Ok(parts
        .iter()
        .fold(PathBuf::from(base), |p, part| p.join(part)))
}

/// `%APPDATA%\GearTech\Lantern\settings.json`
pub fn default_path() -> io::Result<PathBuf> {
    app_data(["GearTech", "Lantern", "settings.json"])
}

/// Where the old Flutter app kept its preferences: company and product name from its version
/// resource under the roaming profile, UTF-8 JSON.
pub fn legacy_path() -> io::Result<PathBuf> {
    app_data(["GearTech", "Lantern of Magic", "shared_preferences.json"])
}

/// `Ok(None)` when there is no such file, `Ok(Some(Err))` when its content is not usable.
fn read_object(path: &Path) -> io::Result<Option<Result<Map<String, Value>, String>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Ok(Some(Err("file is too large".into())));
    }
    Ok(Some(
        serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
    ))
}

impl Store {
    /// Opens the settings, or on first run imports scenes, devices and schedules from `legacy`,
    /// which is only read. The returned list names everything that could not be used; in that case
    /// the original settings file is kept as `settings.json.bak`.
    ///
    /// Fails when the file exists but cannot be read or backed up, so good data is never replaced.
    pub fn open(path: PathBuf, legacy: Option<&Path>) -> io::Result<(Self, Vec<String>)> {
        let mut problems = Vec::new();
        let (settings, fresh) = match read_object(&path)? {
            Some(Ok(root)) => (Settings::from_json(root, &mut problems), false),
            Some(Err(e)) => {
                problems.push(format!("settings: {e}"));
                let scenes = preset_scenes();
                (
                    Settings {
                        scenes,
                        ..Settings::default()
                    },
                    false,
                )
            }
            None => {
                let root = match legacy.map(read_object) {
                    None | Some(Ok(None)) => Map::new(),
                    Some(Ok(Some(Ok(root)))) => root,
                    Some(Ok(Some(Err(e)))) => {
                        problems.push(format!("old settings: {e}"));
                        Map::new()
                    }
                    Some(Err(e)) => return Err(e),
                };
                (Settings::from_legacy(&root, &mut problems), true)
            }
        };
        if !fresh && !problems.is_empty() {
            backup(&path)?;
        }
        let flush_at = (fresh || !problems.is_empty()).then(Instant::now);
        let state = Mutex::new(State {
            settings,
            revision: 0,
            flush_at,
            error: None,
        });
        Ok((Store { path, state }, problems))
    }

    /// Keeps the file as `settings.json.bak`, for an owner of `game`, `audio` or `ui` that cannot
    /// read its part. Call it before the engine starts to save changes.
    pub fn backup(&self) -> io::Result<()> {
        backup(&self.path)
    }

    pub fn get(&self) -> Settings {
        lock(&self.state).settings.clone()
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&Settings) -> R) -> R {
        f(&lock(&self.state).settings)
    }

    /// Changes the settings in memory; the file follows about a second later. An invalid result
    /// is refused and nothing changes.
    pub(crate) fn update(&self, f: impl FnOnce(&mut Settings)) -> Result<(), &'static str> {
        let mut state = lock(&self.state);
        let mut next = state.settings.clone();
        f(&mut next);
        next.validate()?;
        if next != state.settings {
            state.settings = next;
            state.revision += 1;
            state.flush_at.get_or_insert(Instant::now() + DEBOUNCE);
        }
        Ok(())
    }

    pub(crate) fn revision(&self) -> u64 {
        lock(&self.state).revision
    }

    pub(crate) fn error(&self) -> Option<String> {
        lock(&self.state).error.clone()
    }

    pub(crate) fn flush_at(&self) -> Option<Instant> {
        lock(&self.state).flush_at
    }

    /// Writes pending changes. Only one thread may call this.
    pub(crate) fn flush(&self) -> Result<(), String> {
        let json = {
            let mut state = lock(&self.state);
            if state.flush_at.take().is_none() {
                return Ok(());
            }
            serde_json::to_vec_pretty(&state.settings)
        };
        let result = json
            .map_err(io::Error::from)
            .and_then(|json| write_atomic(&self.path, &json))
            .map_err(|e| e.to_string());
        let mut state = lock(&self.state);
        state.error = result.as_ref().err().cloned();
        if result.is_err() {
            state.flush_at = Some(Instant::now() + RETRY);
        }
        result
    }
}

fn backup(path: &Path) -> io::Result<()> {
    fs::copy(path, path.with_extension("json.bak")).map(|_| ())
}

/// Beside `path` with its whole name, so `mcp.json` and `mcp.bin` never share one.
fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    name.into()
}

/// Writes a whole new file and has it on the disk before it replaces `path`, so neither a broken-off
/// save nor a power cut costs the old one. The folder is made if it is not there.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() as u64 > MAX_FILE {
        return Err(io::Error::other("settings are too large"));
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let temp = temp_path(path);
    let mut file = File::create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    pub struct TempDir(pub PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("lantern-core-{}-{n}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        pub fn file(&self) -> PathBuf {
            self.0.join("settings.json")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn files_that_differ_only_in_extension_have_their_own_temp_file() {
        let temp = |name: &str| temp_path(Path::new(name));
        assert_eq!(temp("settings.json"), Path::new("settings.json.tmp"));
        assert_ne!(temp("mcp.json"), temp("mcp.bin"));
    }

    #[test]
    fn write_atomic_accepts_a_bare_file_name() {
        let dir = TempDir::new();
        let name = Path::new(dir.0.file_name().unwrap()).with_extension("json");
        // Relative to the working directory, which holds the test target.
        let result = write_atomic(&name, b"{}");
        let _ = fs::remove_file(&name);
        result.unwrap();
    }

    fn power_off() -> Value {
        json!([{"type": "power", "on": false}])
    }

    #[test]
    fn first_run_seeds_presets_and_survives_a_reopen() {
        let dir = TempDir::new();
        let (store, problems) = Store::open(dir.file(), None).unwrap();
        assert!(problems.is_empty());
        assert_eq!(store.get().scenes.len(), 8);
        store
            .update(|s| s.game = json!({"profile": "cs2"}))
            .unwrap();
        store.flush().unwrap();
        let (again, problems) = Store::open(dir.file(), None).unwrap();
        assert!(problems.is_empty());
        assert_eq!(again.get(), store.get());
        assert!(again.flush_at().is_none());
        assert!(!dir.0.join("settings.json.tmp").exists());
    }

    #[test]
    fn a_corrupt_file_is_backed_up_and_reported() {
        let dir = TempDir::new();
        for bad in ["{\"devices\": [", "[]", ""] {
            fs::write(dir.file(), bad).unwrap();
            let (_, problems) = Store::open(dir.file(), None).unwrap();
            assert_eq!(problems.len(), 1);
            let backup = fs::read_to_string(dir.0.join("settings.json.bak")).unwrap();
            assert_eq!(backup, bad);
        }
    }

    #[test]
    fn one_bad_entry_does_not_lose_the_others() {
        let dir = TempDir::new();
        let file = json!({
            "scenes": [
                {"id": "a", "name": "ok", "actions": power_off()},
                {"id": "b", "name": "bad", "actions": [{"type": "raw"}]},
            ],
            "devices": [{"id": "nonsense", "name": "x"}],
            "light": {"brightness": 200},
        });
        fs::write(dir.file(), file.to_string()).unwrap();
        let (store, problems) = Store::open(dir.file(), None).unwrap();
        assert_eq!(problems.len(), 3);
        assert_eq!(store.get().scenes.len(), 1);
        assert!(dir.0.join("settings.json.bak").exists());
    }

    #[test]
    fn imports_the_old_preferences_once_without_touching_them() {
        let dir = TempDir::new();
        let legacy = dir.0.join("shared_preferences.json");
        let device = json!([{"id": "be:58:e3:00:4f:84", "name": "ELK-BLEDOM", "alias": null,
                             "autoConnect": true}]);
        let schedule = json!([{"id": "s", "name": "Gece", "hour": 22, "minute": 0,
            "weekdayMask": 127, "actions": power_off(), "enabled": true, "onController": false}]);
        let scene = json!([{"id": "a", "name": "Işık", "actions": power_off()}]);
        let text = json!({
            "flutter.devices": device.to_string(),
            "flutter.schedules": schedule.to_string(),
            "flutter.scenes": scene.to_string(),
            "flutter.scenes_seeded": "true",
        })
        .to_string();
        fs::write(&legacy, &text).unwrap();

        let (store, problems) = Store::open(dir.file(), Some(&legacy)).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        let s = store.get();
        assert_eq!(s.devices[0].address, Address(0xBE58_E300_4F84));
        assert_eq!(s.devices[0].strip, StripProfile::default());
        assert_eq!(s.devices[0].address_type, None);
        assert_eq!(s.schedules[0].name, "Gece");
        assert_eq!(s.scenes[0].name, "Işık");
        store.update(|s| s.scenes.clear()).unwrap();
        store.flush().unwrap();

        let (again, _) = Store::open(dir.file(), Some(&legacy)).unwrap();
        assert!(again.get().scenes.is_empty());
        assert_eq!(fs::read_to_string(&legacy).unwrap(), text);
    }

    #[test]
    fn the_address_type_survives_a_reopen_and_old_files_load_without_it() {
        let dir = TempDir::new();
        let old = json!({"devices": [{"id": "be:58:e3:00:4f:84", "name": "ELK-BLEDOM"}]});
        fs::write(dir.file(), old.to_string()).unwrap();
        let (store, problems) = Store::open(dir.file(), None).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(store.get().devices[0].address_type, None);
        let random = Some(AddressType::Random);
        store
            .update(|s| s.devices[0].address_type = random)
            .unwrap();
        store.flush().unwrap();
        let (again, _) = Store::open(dir.file(), None).unwrap();
        assert_eq!(again.get().devices[0].address_type, random);
    }

    #[test]
    fn invalid_updates_are_refused() {
        let dir = TempDir::new();
        let (store, _) = Store::open(dir.file(), None).unwrap();
        let before = store.get();
        assert!(store.update(|s| s.scenes[0].name.clear()).is_err());
        assert_eq!(store.get(), before);
    }

    #[test]
    fn a_failed_write_is_reported_and_stays_pending() {
        let dir = TempDir::new();
        // A directory in place of the target makes the final rename fail.
        let path = dir.0.join("taken");
        let (store, _) = Store::open(path.clone(), None).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("x"), "").unwrap();
        assert!(store.flush().is_err());
        assert!(store.error().is_some() && store.flush_at().is_some());
    }
}
