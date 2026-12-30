//! Updates of Nyx: the "Güncelleme" window of the tray menu, the looks at GitHub's releases that are
//! off until asked for, and the installer. [`nyx_update`] has the rules; here is what reaches the
//! network and the computer.
//!
//! Nothing is loaded without a click and nothing is started without another. The installer comes
//! only from the hosts of [`Url::allowed`], redirects included, is compared with the size and the
//! SHA-256 that GitHub tells, and is compared once more at the click while nobody can change it.

use std::{
    cell::RefCell,
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use nyx_light::ui::NyxState;
use nyx_update::{
    Installer, Load, MAX_LIST, MAX_REDIRECTS, Release, Url, Version, ui::UpdateWindow,
};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Timer, TimerMode};

use crate::{
    command, commands_log, gate, interface::pick, island, island::clock, speech, system, voice,
    watch,
};

/// The first look after the start, and how often it is seen whether one is due.
const FIRST: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(10 * 60);
/// How long GitHub may say nothing, and how long an installer may take.
const SILENCE: Duration = Duration::from_secs(30);
const TOTAL: Duration = Duration::from_secs(60 * 60);
/// A share is told anew after this much more of it.
const STEP: f32 = 0.01;

const UNREACHED: &str = "GitHub'a ulaşılamadı; bağlantını denetle.";
const ELSEWHERE: &str = "Dosya izin verilmeyen bir adrese yönlendirildi; indirmedim.";

/// `update.json`, beside the other settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// Whether Nyx looks by itself; off until the user turns it on.
    on: bool,
    /// When GitHub last answered, in seconds since 1970.
    last: Option<u64>,
    /// The version that was told of, so each is told once.
    told: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    Checking,
    /// There is no newer one.
    Newest,
    /// [`State::release`] is newer.
    Found,
    Loading(f32),
    /// The installer is here and was compared.
    Ready(PathBuf),
    Starting(PathBuf),
    Failed(String),
}

#[derive(Default)]
struct State {
    file: Option<PathBuf>,
    kept: Kept,
    /// The newest release, when it is newer than this Nyx.
    release: Option<Release>,
    phase: Phase,
    /// The number of the last look or download, so a late answer to an older one is left out.
    ticket: u64,
    cancel: Arc<AtomicBool>,
    window: Option<UpdateWindow>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static TICK: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the version of Nyx is three numbers")
}

/// Uses the `update.json` beside `prefs`.
pub fn start(prefs: &Path) {
    load(prefs.with_file_name("update.json"));
    if gate::pass("old updates").is_ok()
        && let Some(dir) = folder()
    {
        // What the last update left; one that still runs is kept until the next start.
        let _ = fs::remove_dir_all(dir);
    }
    TICK.with(|t| {
        t.start(TimerMode::SingleShot, FIRST, || {
            tick();
            TICK.with(|t| t.start(TimerMode::Repeated, EVERY, tick));
        });
    });
}

fn load(file: PathBuf) {
    let kept = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    with(|s| {
        s.kept = kept;
        s.file = Some(file);
    });
}

pub fn stop() {
    TICK.with(Timer::stop);
    with(|s| s.cancel.store(true, Ordering::Release));
    // The window goes before the platform does.
    drop(with(|s| s.window.take()));
}

/// Whether Nyx looks by itself.
pub fn on() -> bool {
    with(|s| s.kept.on)
}

/// The line of the tray menu.
pub fn label() -> String {
    match with(|s| s.release.as_ref().map(|release| release.version)) {
        Some(version) => format!("{}: {version}", pick("Güncelleme var", "Update available")),
        None => pick("Güncelleme…", "Update…").into(),
    }
}

fn save() -> Result<(), String> {
    let (file, kept) = with(|s| (s.file.clone(), s.kept.clone()));
    let file = file.ok_or("ayar klasörü yok")?;
    let bytes = serde_json::to_vec_pretty(&kept).map_err(|e| e.to_string())?;
    lantern_core::store::write_atomic(&file, &bytes).map_err(|e| e.to_string())
}

fn set_on(on: bool) {
    let before = with(|s| std::mem::replace(&mut s.kept.on, on));
    if let Err(why) = save() {
        with(|s| s.kept.on = before);
        fail(format!("Ayar kaydedilemedi: {why}"));
    } else if on && !with(|s| matches!(s.phase, Phase::Ready(_))) {
        // A loaded installer stays ready.
        check();
    }
    push();
}

// --- Looking --------------------------------------------------------------------------------

fn tick() {
    let due = with(|s| s.kept.on && nyx_update::due(s.kept.last, commands_log::now()));
    if due {
        look(false);
    }
    tell();
}

/// A look the user asked for.
fn check() {
    look(true);
}

/// Something is under way that a look would disturb.
fn busy() -> bool {
    with(|s| {
        matches!(
            s.phase,
            Phase::Checking | Phase::Loading(_) | Phase::Starting(_)
        )
    })
}

fn look(asked: bool) {
    // One that nobody asked for leaves a loaded installer alone too.
    if busy() || !asked && with(|s| matches!(s.phase, Phase::Ready(_))) {
        return;
    }
    let ticket = with(|s| {
        s.ticket += 1;
        if asked {
            s.phase = Phase::Checking;
        }
        s.ticket
    });
    push();
    let begun = gate::pass("update check").and_then(|()| {
        spawn("nyx-update-check", move || {
            let found = newest();
            let _ = slint::invoke_from_event_loop(move || found_it(ticket, asked, found));
        })
    });
    if let Err(why) = begun {
        found_it(ticket, asked, Err(why));
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<(), String> {
    let thread = thread::Builder::new().name(name.into()).spawn(f);
    thread.map(drop).map_err(|e| e.to_string())
}

/// Asks GitHub; nothing of the user or this computer goes along.
fn newest() -> Result<Option<Release>, String> {
    let (host, path) = nyx_update::RELEASES;
    let headers = "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n";
    let answer =
        nyx_http::https("GET", host, path, headers, &[], MAX_LIST).map_err(|_| UNREACHED)?;
    match answer.status {
        200 => Ok(nyx_update::latest(&answer.body)?),
        403 | 429 => Err("GitHub şimdilik çok soru aldı; bir saat sonra yeniden dene.".into()),
        status => Err(format!("GitHub yanıt vermedi ({status}).")),
    }
}

fn found_it(ticket: u64, asked: bool, found: Result<Option<Release>, String>) {
    if with(|s| s.ticket != ticket) {
        return;
    }
    match found {
        Ok(release) => {
            let release = release.filter(|release| release.version > current());
            with(|s| {
                s.phase = if release.is_some() {
                    Phase::Found
                } else {
                    Phase::Newest
                };
                s.release = release;
                s.kept.last = Some(commands_log::now());
            });
            // Unsaved it only looks again sooner.
            let _ = save();
            if !asked {
                tell();
            }
        }
        // Nobody asked, so it is silent and tried again at the next tick.
        Err(_) if !asked => {}
        Err(why) => fail(why),
    }
    push();
}

fn fail(why: String) {
    with(|s| s.phase = Phase::Failed(why));
}

/// Says once that there is a newer one, when Nyx may speak up; asked for in the window it stands
/// there already.
fn tell() {
    let owed = with(|s| {
        let release = s.release.as_ref().filter(|_| s.kept.on)?;
        let version = release.version.to_string();
        (s.kept.told != version).then_some(version)
    });
    let Some(version) = owed else { return };
    let shown = with(|s| s.window.as_ref().is_some_and(|w| w.window().is_visible()));
    if !shown {
        let alerts = watch::alerts();
        let free = alerts.on
            && !alerts.hushed(clock::now().hour)
            && system::locked() != Some(true)
            && (island::enabled() || speech::enabled())
            && !voice::occupied()
            && !voice::game_playing()
            && !island::covered_now();
        if !free {
            return;
        }
        let line = format!("Nyx {version} çıktı. Bildirim alanındaki menüden güncelleyebilirsin.");
        voice::show(NyxState::Happy, &line, true);
    }
    with(|s| s.kept.told = version);
    // Unsaved it is told again after the next start.
    let _ = save();
}

// --- Loading --------------------------------------------------------------------------------

/// Where installers are; nothing else is ever kept there.
fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(r"GearTech\Nyx\updates"))
}

fn load_it() {
    if busy() {
        return;
    }
    let Some((version, want)) = with(|s| {
        let release = s.release.as_ref()?;
        Some((release.version, release.installer.clone()?))
    }) else {
        return;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let ticket = with(|s| {
        s.ticket += 1;
        s.phase = Phase::Loading(0.0);
        s.cancel = cancel.clone();
        s.ticket
    });
    push();
    let begun = gate::pass("update download").and_then(|()| {
        let dir = folder().ok_or("LOCALAPPDATA yok")?;
        spawn("nyx-update-load", move || {
            let to = dir.join(nyx_update::file_name(version));
            let mut told = 0.0;
            let mut on_share = |share: f32| {
                if share - told >= STEP {
                    told = share;
                    let _ = slint::invoke_from_event_loop(move || loading(ticket, share));
                }
            };
            let loaded = fetch(&want, &to, &cancel, &mut on_share, &mut get).map(|()| to);
            let _ = slint::invoke_from_event_loop(move || loaded_it(ticket, loaded));
        })
    });
    if let Err(why) = begun {
        loaded_it(ticket, Err(why));
    }
}

/// Gets a [`Url`]: hands on the head, then the body; as [`nyx_http::stream`].
type Get<'a> = &'a mut dyn FnMut(
    &Url,
    u64,
    &mut dyn FnMut(&nyx_http::Head) -> bool,
    &mut dyn FnMut(&[u8]) -> bool,
) -> Result<nyx_http::Head, String>;

fn get(
    url: &Url,
    most: u64,
    on_head: &mut dyn FnMut(&nyx_http::Head) -> bool,
    on_data: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<nyx_http::Head, String> {
    let limits = nyx_http::Limits {
        silence: SILENCE,
        total: TOTAL,
        body: most,
    };
    let (host, path) = (&url.host, &url.path);
    nyx_http::stream("GET", host, path, "", &[], limits, on_head, on_data)
}

/// Loads `want` to `to`, which is there afterwards only when it is what was wanted.
fn fetch(
    want: &Installer,
    to: &Path,
    cancel: &AtomicBool,
    on_share: &mut dyn FnMut(f32),
    get: Get<'_>,
) -> Result<(), String> {
    let written = |e: std::io::Error| format!("Dosya yazılamadı: {e}");
    let dir = to.parent().ok_or("klasör yok")?;
    // A fresh folder, so no file of another stands beside the installer when it runs.
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(written)?;
    }
    fs::create_dir_all(dir).map_err(written)?;
    let part = to.with_extension("part");
    let mut load = Load::new(File::create(&part).map_err(written)?, want);
    let mut url = want.url.clone();
    for _ in 0..=MAX_REDIRECTS {
        let mut broken = None;
        let head = get(
            &url,
            want.size,
            &mut |head| head.status == 200 && head.length.is_none_or(|length| length == want.size),
            &mut |piece| {
                match load.push(piece) {
                    Ok(share) => on_share(share),
                    Err(why) => broken = Some(why),
                }
                broken.is_none() && !cancel.load(Ordering::Acquire)
            },
        )
        .map_err(|_| UNREACHED)?;
        if cancel.load(Ordering::Acquire) {
            return Err("İndirme durduruldu.".into());
        }
        match head.status {
            200 => {
                let file = broken.map_or_else(|| load.finish(), Err);
                let file = file.map_err(|why| format!("Kurulum dosyası reddedildi: {why}."))?;
                file.sync_all().map_err(written)?;
                drop(file);
                // As a browser does, so Windows checks it as any file from the internet. A disk
                // without such marks only lacks the mark.
                let mut mark = part.clone().into_os_string();
                mark.push(":Zone.Identifier");
                let _ = fs::write(mark, "[ZoneTransfer]\r\nZoneId=3\r\n");
                return fs::rename(&part, to).map_err(written);
            }
            301 | 302 | 303 | 307 | 308 => {
                let next = head.location.as_deref().and_then(Url::allowed);
                url = next.ok_or(ELSEWHERE)?;
            }
            status => return Err(format!("GitHub dosyayı vermedi ({status}).")),
        }
    }
    Err("Dosya çok kez yönlendirildi; indirmedim.".into())
}

fn loading(ticket: u64, share: f32) {
    let ours = with(|s| {
        let ours = s.ticket == ticket && matches!(s.phase, Phase::Loading(_));
        if ours {
            s.phase = Phase::Loading(share);
        }
        ours
    });
    if ours {
        push();
    }
}

fn loaded_it(ticket: u64, loaded: Result<PathBuf, String>) {
    if with(|s| s.ticket != ticket) {
        return;
    }
    match loaded {
        Ok(path) => with(|s| s.phase = Phase::Ready(path)),
        Err(why) => fail(why),
    }
    push();
}

fn cancel() {
    with(|s| s.cancel.store(true, Ordering::Release));
}

// --- Installing -----------------------------------------------------------------------------

/// Compares the installer once more, starts it and ends Nyx; only from the button.
fn install() {
    let Some((path, want)) = with(|s| {
        let Phase::Ready(path) = &s.phase else {
            return None;
        };
        let ready = (path.clone(), s.release.as_ref()?.installer.clone()?);
        s.phase = Phase::Starting(ready.0.clone());
        Some(ready)
    }) else {
        return;
    };
    push();
    let begun = spawn("nyx-update-install", move || {
        let started = begin(&path, &want, &command::open_file);
        let _ = slint::invoke_from_event_loop(move || started_it(started));
    });
    if let Err(why) = begun {
        started_it(Err(why));
    }
}

/// Starts `path` with `open` while it is held as `want`.
fn begin(
    path: &Path,
    want: &Installer,
    open: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let held = nyx_update::hold(path, want)
        .map_err(|why| format!("Kurulum dosyası reddedildi: {why}. Yeniden indir."))?;
    let opened = open(path).map_err(|why| format!("Kurulum başlamadı: {why}"));
    drop(held);
    opened
}

fn started_it(started: Result<(), String>) {
    match started {
        // Nyx's own file must be free for the installer.
        Ok(()) => {
            let _ = slint::quit_event_loop();
        }
        Err(why) => {
            fail(why);
            push();
        }
    }
}

// --- The window -----------------------------------------------------------------------------

/// The "Güncelleme" window.
pub fn show() {
    let there = with(|s| s.window.as_ref().map(ComponentHandle::clone_strong));
    let shown = there.map_or_else(make, Ok).and_then(|window| {
        push();
        window.show()
    });
    if let Err(e) = shown {
        nyx_light::win::error_box(&format!("Güncelleme penceresi açılamadı: {e}"));
    }
}

fn make() -> Result<UpdateWindow, slint::PlatformError> {
    let window = UpdateWindow::new()?;
    window.set_current(current().to_string().into());
    window.on_set_auto(set_on);
    window.on_check(check);
    window.on_load(load_it);
    window.on_cancel(cancel);
    window.on_install(install);
    window.on_page(|| {
        let page = with(|s| s.release.as_ref().map(Release::page));
        let page = page.unwrap_or_else(|| nyx_update::PAGE.into());
        // The browser may take a while to come up.
        let _ = spawn("nyx-update-page", move || {
            let _ = command::open_url(&page);
        });
    });
    with(|s| s.window = Some(window.clone_strong()));
    Ok(window)
}

/// Shows where it stands, if the window was opened.
fn push() {
    let Some(window) = with(|s| s.window.as_ref().map(ComponentHandle::clone_strong)) else {
        return;
    };
    let (kept, phase, release) = with(|s| (s.kept.clone(), s.phase.clone(), s.release.clone()));
    let (status, detail) = lines(&phase, release.as_ref());
    window.set_status(status.into());
    window.set_detail(detail.into());
    window.set_auto(kept.on);
    window.set_busy(busy());
    window.set_share(if let Phase::Loading(share) = phase {
        share
    } else {
        -1.0
    });
    window.set_loading(matches!(phase, Phase::Loading(_)));
    let installer = release.as_ref().is_some_and(|r| r.installer.is_some());
    window.set_can_load(installer && matches!(phase, Phase::Found | Phase::Failed(_)));
    window.set_can_install(matches!(phase, Phase::Ready(_)));
    window.set_has_page(release.is_some());
}

/// The status and the line below it.
fn lines(phase: &Phase, release: Option<&Release>) -> (String, String) {
    let found = |detail: &str| {
        release.map(|r| (format!("Yeni sürüm var: {}", r.version), detail.to_owned()))
    };
    match phase {
        Phase::Idle => ("Henüz denetlenmedi.".into(), String::new()),
        Phase::Checking => ("Denetleniyor…".into(), String::new()),
        Phase::Newest => ("Nyx güncel.".into(), String::new()),
        Phase::Found => match release.and_then(|r| r.installer.as_ref()) {
            Some(installer) => found(&format!("Kurulum dosyası {}.", size(installer.size))),
            None => found(
                "Bu sürümde doğrulanabilir bir kurulum dosyası yok; sürüm sayfasından bakabilirsin.",
            ),
        }
        .unwrap_or_default(),
        Phase::Loading(share) => (format!("İndiriliyor: %{:.0}", share * 100.0), String::new()),
        Phase::Ready(_) => (
            "Kurulmaya hazır.".into(),
            "Boyutu ve SHA-256 özeti tuttu. Kurulum başlayınca Nyx kapanır.".into(),
        ),
        Phase::Starting(_) => ("Kurulum başlatılıyor…".into(), String::new()),
        Phase::Failed(why) => ("Olmadı.".into(), why.clone()),
    }
}

/// Such as "14,2 MB".
fn size(bytes: u64) -> String {
    let tenths = (bytes * 10).div_ceil(1 << 20);
    format!("{},{} MB", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use nyx_http::Head;
    use slint::{
        PhysicalSize, PlatformError, Rgb8Pixel,
        platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        },
    };

    use super::*;

    struct Offscreen(Rc<MinimalSoftwareWindow>);

    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
    }

    /// The window without a screen.
    fn opened() -> (Rc<MinimalSoftwareWindow>, UpdateWindow) {
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        show();
        let window = with(|s| s.window.as_ref().unwrap().clone_strong());
        (screen, window)
    }

    /// "kurulum" and its SHA-256.
    const BYTES: &[u8] = b"kurulum";
    const SUM: &str = "4f7a4b49de75771683883547025c3838af5ca7a5d723eb66b34d66c5465d2001";

    /// A release as GitHub tells it.
    fn release(version: &str) -> Release {
        let name = format!("Nyx-Setup-{version}-x64.exe");
        let list = serde_json::json!([{
            "tag_name": format!("v{version}"),
            "draft": false,
            "prerelease": false,
            "assets": [{
                "name": name,
                "browser_download_url":
                    format!("https://github.com/Gear2Head/nyx/releases/download/v{version}/{name}"),
                "size": BYTES.len(),
                "digest": format!("sha256:{SUM}"),
            }],
        }]);
        let release = nyx_update::latest(list.to_string().as_bytes()).unwrap();
        release.unwrap()
    }

    fn want() -> Installer {
        release("9.0.0").installer.unwrap()
    }

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let name = format!("nyx-hub-update-{name}-{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn phase() -> Phase {
        with(|s| s.phase.clone())
    }

    fn redirect(to: &str) -> Head {
        Head {
            status: 302,
            location: Some(to.into()),
            ..Head::default()
        }
    }

    fn whole(length: Option<u64>) -> Head {
        Head {
            status: 200,
            length,
            ..Head::default()
        }
    }

    /// Loads from a server that gives `answers` one after another; the hosts that were asked too.
    fn fetched(
        dir: &Dir,
        answers: &[(Head, &[&[u8]])],
        cancel: bool,
    ) -> (Result<PathBuf, String>, Vec<String>) {
        let to = dir.0.join("updates").join("Nyx-Setup-9.0.0-x64.exe");
        let mut asked = Vec::new();
        let mut left = answers.iter();
        let done = fetch(
            &want(),
            &to,
            &AtomicBool::new(cancel),
            &mut |_| {},
            &mut |url, most, on_head, on_data| {
                assert_eq!(most, BYTES.len() as u64);
                asked.push(url.host.clone());
                let (head, pieces) = left.next().expect("one more answer");
                if on_head(head) {
                    let _ = pieces.iter().all(|piece| on_data(piece));
                }
                Ok(head.clone())
            },
        );
        assert_eq!(to.exists(), done.is_ok(), "only a good one is there");
        (done.map(|()| to), asked)
    }

    const STORE: &str = "https://release-assets.githubusercontent.com/x?sig=1";

    #[test]
    fn an_installer_comes_through_github_s_storage_and_is_compared() {
        let dir = Dir::new("good");
        fs::create_dir_all(dir.0.join("updates")).unwrap();
        fs::write(dir.0.join("updates").join("version.dll"), "x").unwrap();
        let answers: [(Head, &[&[u8]]); 2] =
            [(redirect(STORE), &[]), (whole(Some(7)), &[b"kuru", b"lum"])];
        let (path, asked) = fetched(&dir, &answers, false);
        assert_eq!(
            asked,
            ["github.com", "release-assets.githubusercontent.com"]
        );
        let path = path.unwrap();
        assert_eq!(fs::read(&path).unwrap(), BYTES);
        let planted = path.with_file_name("version.dll");
        assert!(!planted.exists(), "nothing foreign stands beside it");
    }

    #[test]
    fn what_is_not_the_installer_is_never_kept() {
        let dir = Dir::new("bad");
        let one = |head: Head, pieces: &[&[u8]]| fetched(&dir, &[(head, pieces)], false).0;
        assert!(
            one(whole(None), &[b"kurulun"])
                .unwrap_err()
                .contains("SHA-256")
        );
        assert!(one(whole(None), &[b"kuru"]).unwrap_err().contains("boyutu"));
        assert!(
            one(whole(None), &[b"kurulum!"])
                .unwrap_err()
                .contains("boyutu")
        );
        assert!(one(whole(Some(8)), &[BYTES]).is_err(), "told to be longer");
        for elsewhere in [
            "https://evil.example/Nyx-Setup-9.0.0-x64.exe",
            "http://github.com/x",
            "/x",
        ] {
            assert_eq!(one(redirect(elsewhere), &[]), Err(ELSEWHERE.into()));
        }
        assert_eq!(
            one(
                Head {
                    status: 302,
                    ..Head::default()
                },
                &[]
            ),
            Err(ELSEWHERE.into())
        );
        assert!(
            one(
                Head {
                    status: 404,
                    ..Head::default()
                },
                &[]
            )
            .unwrap_err()
            .contains("404")
        );
        let round: Vec<(Head, &[&[u8]])> = vec![(redirect(STORE), &[]); MAX_REDIRECTS + 1];
        assert!(
            fetched(&dir, &round, false)
                .0
                .unwrap_err()
                .contains("çok kez")
        );
        let stopped = fetched(&dir, &[(whole(None), &[BYTES])], true).0;
        assert!(stopped.unwrap_err().contains("durduruldu"));
    }

    #[test]
    fn an_installer_changed_since_it_was_loaded_is_not_started() {
        let dir = Dir::new("start");
        let path = dir.0.join("a.exe");
        fs::write(&path, b"kurulun").unwrap();
        let never = |_: &Path| -> Result<(), String> { panic!("it must not start") };
        assert!(
            begin(&path, &want(), &never)
                .unwrap_err()
                .contains("SHA-256")
        );
        fs::write(&path, BYTES).unwrap();
        let open = |path: &Path| {
            assert!(fs::write(path, "x").is_err(), "it is held meanwhile");
            Ok(())
        };
        assert_eq!(begin(&path, &want(), &open), Ok(()));
        let refused = begin(&path, &want(), &|_| Err("hayır".into()));
        assert_eq!(refused, Err("Kurulum başlamadı: hayır".into()));
    }

    #[test]
    fn nothing_is_asked_until_it_is_turned_on_and_the_choice_is_kept() {
        let dir = Dir::new("kept");
        let file = dir.0.join("update.json");
        load(file.clone());
        gate::held();
        assert!(!on());
        tick();
        assert!(gate::held().is_empty(), "off by default");
        set_on(true);
        assert_eq!(gate::held(), ["update check"]);
        // As if GitHub had answered.
        let ticket = with(|s| s.ticket);
        found_it(ticket, false, Ok(None));
        tick();
        assert!(gate::held().is_empty(), "not due yet");
        load(file.clone());
        assert!(on());
        with(|s| s.kept.last = Some(1));
        tick();
        assert_eq!(gate::held(), ["update check"]);
        set_on(false);
        load(file);
        with(|s| s.kept.last = None);
        tick();
        assert!(!on() && gate::held().is_empty());
    }

    #[test]
    fn a_found_version_waits_for_a_click_and_an_older_one_is_none() {
        let (_, window) = opened();
        assert!(!window.get_can_load() && !window.get_has_page() && !window.get_auto());
        gate::held();
        for old in ["0.0.1", env!("CARGO_PKG_VERSION")] {
            found_it(with(|s| s.ticket), true, Ok(Some(release(old))));
            assert_eq!(phase(), Phase::Newest);
            assert!(!window.get_can_load());
        }
        assert_eq!(label(), "Güncelleme…");
        found_it(with(|s| s.ticket), true, Ok(Some(release("9.0.0"))));
        assert_eq!(phase(), Phase::Found);
        assert!(window.get_can_load() && window.get_has_page() && !window.get_can_install());
        assert_eq!(label(), "Güncelleme var: 9.0.0");
        assert!(gate::held().is_empty(), "nothing was loaded by itself");
        window.invoke_install();
        assert_eq!(phase(), Phase::Found, "there is nothing to install yet");
        window.invoke_load();
        assert_eq!(gate::held(), ["update download"]);
        assert!(window.get_can_load(), "it failed and can be tried again");
        // An answer to an older request changes nothing.
        let ticket = with(|s| s.ticket);
        loaded_it(ticket - 1, Ok("eski.exe".into()));
        assert!(matches!(phase(), Phase::Failed(_)));
        loaded_it(ticket, Ok("yeni.exe".into()));
        assert!(window.get_can_install() && !window.get_can_load());
        look(false);
        assert_eq!(phase(), Phase::Ready("yeni.exe".into()));
        // Nor does turning the automatic looks on take the installer away.
        let dir = Dir::new("ready");
        load(dir.0.join("update.json"));
        set_on(true);
        assert_eq!(phase(), Phase::Ready("yeni.exe".into()));
        assert!(gate::held().is_empty());
        // One without a file to compare only has its page.
        let mut bare = release("9.1.0");
        bare.installer = None;
        found_it(with(|s| s.ticket), true, Ok(Some(bare)));
        assert!(!window.get_can_load() && window.get_has_page());
        stop();
    }

    #[test]
    fn a_silent_failure_stays_silent_and_an_asked_one_is_shown() {
        gate::held();
        found_it(with(|s| s.ticket), false, Err(UNREACHED.into()));
        assert_eq!(phase(), Phase::Idle);
        assert_eq!(with(|s| s.kept.last), None, "so it is tried again soon");
        check();
        assert!(matches!(phase(), Phase::Failed(_)));
        assert_eq!(size(14_889_779), "14,2 MB");
    }

    /// Draws the window's states into the folder in `UPDATE_SHOTS`.
    #[test]
    fn update_shots() {
        let Some(out) = std::env::var_os("UPDATE_SHOTS").map(PathBuf::from) else {
            return;
        };
        fs::create_dir_all(&out).unwrap();
        let (screen, _window) = opened();
        with(|s| s.release = Some(release("9.0.0")));
        for (name, phase) in [
            ("found", Phase::Found),
            ("loading", Phase::Loading(0.42)),
            ("ready", Phase::Ready("a.exe".into())),
            ("failed", Phase::Failed(ELSEWHERE.into())),
        ] {
            with(|s| s.phase = phase);
            push();
            let (w, h) = (440, 300);
            screen.set_size(PhysicalSize::new(w, h));
            let mut px = vec![Rgb8Pixel::default(); (w * h) as usize];
            screen.request_redraw();
            screen.draw_if_needed(|r| {
                r.render(&mut px, w as usize);
            });
            let bytes = px.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
            let image: image::RgbImage = image::ImageBuffer::from_raw(w, h, bytes).unwrap();
            image.save(out.join(format!("{name}.png"))).unwrap();
        }
        stop();
    }
}
