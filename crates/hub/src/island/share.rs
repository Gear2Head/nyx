//! The panel's file band: the shelf, the zones files are dropped on, converting, zipping, copying
//! a path, sending to another device, and the screen's text and QR code.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use nyx_light::ui::{Choice, Island};
use nyx_share::{
    convert,
    qr::{self, Qr},
    shelf::Shelf,
    zip,
    zones::{Zone, zones_for},
};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use windows::Win32::Foundation::POINT;

use super::{Band, Live, hover::Input, hover::IslandState};
use crate::{picture, send};

/// The most characters of a picture's text that are shown; copying takes all of it.
const MAX_GLIMPSE: usize = 160;
const SENDING: &str = "Gönderme sürüyor; yazıyı sonra oku.";

/// What the buttons under the status line do, in their order.
#[derive(Clone, Debug, PartialEq)]
enum Action {
    Zone(Zone),
    /// Reads the text in a picture file.
    Read,
    ClearShelf,
    /// Opens the link a QR code held, after the user saw its host.
    Open(String),
    Copy(String),
    Send,
    Cancel,
}

fn label(action: &Action) -> &'static str {
    match action {
        Action::Zone(Zone::Keep) => "Rafta tut",
        Action::Zone(Zone::Convert) => "Resmi dönüştür",
        Action::Zone(Zone::Zip) => "Zip yap",
        Action::Zone(Zone::CopyPath) => "Yolu kopyala",
        Action::Zone(Zone::Send) => "LocalSend",
        Action::Read => "Yazıyı oku",
        Action::ClearShelf => "Rafı boşalt",
        Action::Open(_) => "Bağlantıyı aç",
        Action::Copy(_) => "Kopyala",
        Action::Send => "Gönder",
        Action::Cancel => "Vazgeç",
    }
}

#[derive(Default)]
pub struct State {
    shelf: RefCell<Shelf>,
    /// The files under the pointer while a drag runs.
    dragged: RefCell<Vec<PathBuf>>,
    zones: RefCell<Vec<Action>>,
    actions: RefCell<Vec<Action>>,
    peers: RefCell<Vec<send::Receiver>>,
    picked: Cell<Option<usize>>,
    offer: RefCell<Offer>,
    sending: Cell<bool>,
    send_on: Cell<bool>,
    /// Counts the lines the band has told.
    told: Cell<u64>,
}

impl State {
    /// The band tells something new; answers which line it is.
    fn tells(&self) -> u64 {
        self.told.set(self.told.get().wrapping_add(1));
        self.told.get()
    }

    /// Whether the band still tells line `told`, so nothing else began or was opened since.
    fn still(&self, told: u64) -> bool {
        self.told.get() == told
    }
}

/// Which files a send is about.
#[derive(Default)]
struct Offer {
    /// The files of a drop meant for sending; `None` when the shelf itself is sent.
    dropped: Option<Vec<PathBuf>>,
    /// The device and the files the confirmation named; nothing else goes, and nowhere else,
    /// also after a PIN.
    confirmed: Option<(send::Receiver, Vec<PathBuf>)>,
    /// Grows when a confirmation dies, so a PIN typed late sends nothing.
    round: u64,
}

impl Offer {
    /// Answers the files to name; with none there is nothing to send.
    fn confirm(&mut self, to: send::Receiver, shelf: &[PathBuf]) -> Vec<PathBuf> {
        self.forget();
        let files = self.dropped.clone().unwrap_or_else(|| shelf.to_vec());
        self.confirmed = (!files.is_empty()).then(|| (to, files.clone()));
        files
    }

    fn forget(&mut self) {
        self.confirmed = None;
        self.round = self.round.wrapping_add(1);
    }
}

/// The first name, and how many more go with it.
fn named(files: &[PathBuf]) -> String {
    let Some(first) = files.first() else {
        return String::new();
    };
    let mut first = name(first);
    if let Some((end, _)) = first.char_indices().nth(40) {
        first.truncate(end);
        first.push('…');
    }
    match files.len() - 1 {
        0 => first,
        more => format!("{first} ve {more} dosya daha"),
    }
}

pub fn start(live: &Live) {
    let on = super::read_prefs().is_some_and(|p| p.localsend);
    live.share.send_on.set(on);
    live.window.global::<Island>().set_send_on(on);
    show_shelf(live);
}

pub fn set_send(live: &Live, on: bool) {
    if let Err(e) = super::write(|prefs| prefs.localsend = on) {
        return status(live, &format!("Seçim kaydedilemedi: {e}"));
    }
    live.share.send_on.set(on);
    live.window.global::<Island>().set_send_on(on);
    forget_peers(live);
    show_shelf(live);
    status(
        live,
        if on {
            "Dosyalar yalnız sen onaylayınca, bu ağdaki seçtiğin cihaza gider."
        } else {
            "Gönderme kapalı."
        },
    );
}

fn status(live: &Live, line: &str) {
    live.share.tells();
    live.window.global::<Island>().set_share_status(line.into());
}

/// Says that a job of this kind still runs. That is no new line of the band, so the running one
/// may still tell its result.
fn refuse(live: &Live) {
    live.window
        .global::<Island>()
        .set_share_status(STILL_AT_IT.into());
}

fn set_actions(live: &Live, actions: Vec<Action>) {
    let labels: Vec<SharedString> = actions.iter().map(|a| label(a).into()).collect();
    live.window
        .global::<Island>()
        .set_share_actions(ModelRc::new(VecModel::from(labels)));
    live.share.actions.replace(actions);
}

/// What can be done with `files`, in the order it is offered.
fn offers(files: &[PathBuf], send_on: bool) -> Vec<Action> {
    let mut offers: Vec<Action> = zones_for(files, send_on)
        .into_iter()
        .map(Action::Zone)
        .collect();
    if let [file] = files
        && !offers.is_empty()
        && picture::picture(file)
        && file.is_file()
    {
        // Beside what else is about the picture itself.
        offers.insert(1, Action::Read);
    }
    offers
}

/// The shelf's files and the buttons that act on them.
fn show_shelf(live: &Live) {
    let names: Vec<SharedString> = live
        .share
        .shelf
        .borrow()
        .list()
        .iter()
        .map(|p| name(p).into())
        .collect();
    live.window
        .global::<Island>()
        .set_shelf(ModelRc::new(VecModel::from(names)));
    let files = live.share.shelf.borrow().list().to_vec();
    let mut actions = offers(&files, live.share.send_on.get());
    actions.retain(|action| *action != Action::Zone(Zone::Keep));
    if !files.is_empty() {
        actions.push(Action::ClearShelf);
    }
    set_actions(live, actions);
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn keep(live: &Live, files: &[PathBuf]) {
    let mut shelf = live.share.shelf.borrow_mut();
    let failed = files.iter().filter_map(|f| shelf.add(f).err()).next();
    drop(shelf);
    show_shelf(live);
    status(live, failed.as_deref().unwrap_or(""));
}

/// Opens the panel with this band, whatever it showed.
fn open_band(live: &Live) {
    if super::view(live) == IslandState::Sheet || super::front::covered() {
        return;
    }
    if super::view(live) != IslandState::Panel {
        super::step(live, Input::Toggle);
    }
    if !live.window.global::<Island>().get_share_band() {
        super::toggle_sheet(live, Band::Share);
    }
}

/// A drag came over the island; answers whether it can be dropped here.
pub fn entered(files: Vec<PathBuf>) -> bool {
    let Some(live) = super::live() else {
        return false;
    };
    if files.is_empty() || super::view(&live) == IslandState::Sheet {
        return false;
    }
    let zones = offers(&files, live.share.send_on.get());
    live.share.dragged.replace(files);
    live.share.zones.replace(zones.clone());
    open_band(&live);
    let labels: Vec<SharedString> = zones.iter().map(|zone| label(zone).into()).collect();
    let island = live.window.global::<Island>();
    island.set_drop_zones(ModelRc::new(VecModel::from(labels)));
    island.set_dragging(true);
    true
}

pub fn dragging() -> bool {
    super::live().is_some_and(|live| {
        !live.share.dragged.borrow().is_empty() && super::view(&live) != IslandState::Sheet
    })
}

pub fn left() {
    super::with_live(|live| {
        live.share.dragged.borrow_mut().clear();
        live.window.global::<Island>().set_dragging(false);
    });
}

/// The zone at `x`, in DIP from the band's left edge, of `count` equal columns across 800.
fn column(x: f32, count: usize) -> usize {
    let each = 800.0 / count.max(1) as f32;
    ((x / each).max(0.0) as usize).min(count.saturating_sub(1))
}

/// The files were let go at `at`, a point of the screen.
pub fn dropped(at: POINT) {
    super::with_live(|live| {
        let files = live.share.dragged.take();
        live.window.global::<Island>().set_dragging(false);
        // A sheet may have opened since the drag came in: it takes no file.
        if super::view(live) == IslandState::Sheet {
            return;
        }
        let zones = live.share.zones.borrow().clone();
        let x = (at.x - live.layered.origin().0) as f32 / live.layered.scale();
        // The band starts 20 into the panel, which is 840 wide and centred.
        let left = (live.layered.width() - 840.0) / 2.0 + 20.0;
        let Some(zone) = zones.get(column(x - left, zones.len())) else {
            return;
        };
        if files.is_empty() {
            return;
        }
        keep(live, &files);
        match zone {
            Action::Zone(zone) => run(live, *zone, files),
            _ => read_picture(live, &files),
        }
    });
}

/// The one thread of its kind, until dropped, so repeated clicks do not pile threads up.
struct Turn(&'static AtomicBool);

impl Turn {
    fn take(busy: &'static AtomicBool) -> Option<Self> {
        (!busy.swap(true, Ordering::AcqRel)).then(|| Self(busy))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

static READING: AtomicBool = AtomicBool::new(false);
static WORKING: AtomicBool = AtomicBool::new(false);
static LOOKING: AtomicBool = AtomicBool::new(false);
static SCANNING: AtomicBool = AtomicBool::new(false);
const STILL_AT_IT: &str = "Önceki iş sürüyor; bitince yeniden dene.";

/// Shows the text in the one picture of `files`, which stays on this computer; only a click copies
/// it.
fn read_picture(live: &Live, files: &[PathBuf]) {
    let [file] = files else { return };
    if live.share.sending.get() {
        return status(live, SENDING);
    }
    let Some(turn) = Turn::take(&READING) else {
        return refuse(live);
    };
    status(live, "Resme bakıyorum…");
    let told = live.share.told.get();
    let file = file.clone();
    let spawned = std::thread::Builder::new()
        .name("island-picture".into())
        .spawn(move || {
            let _turn = turn;
            let read = picture::of_file(&file);
            let _ = slint::invoke_from_event_loop(move || {
                super::with_live(|live| match read {
                    // Its buttons would take the place of what the band shows by now, such as the
                    // devices to send to or a PIN.
                    _ if !live.share.still(told) => {}
                    Ok(text) => {
                        forget_peers(live);
                        status(live, &glimpse(&text));
                        set_actions(live, vec![Action::Copy(text), Action::Cancel]);
                    }
                    Err(e) => status(live, &e),
                });
            });
        });
    if spawned.is_err() {
        status(live, "Resim okunamadı.");
    }
}

/// The beginning of `text` on one line.
fn glimpse(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(MAX_GLIMPSE) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

fn run(live: &Live, zone: Zone, files: Vec<PathBuf>) {
    match zone {
        Zone::Keep => {}
        Zone::CopyPath => {
            let text: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
            copy(live, &text.join("\r\n"));
        }
        Zone::Convert | Zone::Zip => {
            status(live, "Hazırlanıyor…");
            work(live, move || {
                let Some(folder) = files.first().and_then(|f| f.parent()) else {
                    return Err("Dosyanın klasörü bulunamadı".into());
                };
                if zone == Zone::Zip {
                    return Ok(vec![zip::zip_paths(&files, folder)?]);
                }
                files
                    .iter()
                    .map(|f| convert::convert_image(f, folder))
                    .collect()
            });
        }
        Zone::Send => look_for_peers(live, Some(files)),
    }
}

/// Runs a file job off the UI thread and puts what it made on the shelf.
fn work(live: &Live, job: impl FnOnce() -> Result<Vec<PathBuf>, String> + Send + 'static) {
    let Some(turn) = Turn::take(&WORKING) else {
        return refuse(live);
    };
    let spawned = std::thread::Builder::new()
        .name("island-files".into())
        .spawn(move || {
            let _turn = turn;
            let made = job();
            let _ = slint::invoke_from_event_loop(move || {
                super::with_live(|live| match made {
                    Ok(made) => {
                        keep(live, &made);
                        let names: Vec<String> = made.iter().map(|p| name(p)).collect();
                        status(live, &format!("Hazır: {}", names.join(", ")));
                    }
                    Err(e) => status(live, &e),
                });
            });
        });
    if spawned.is_err() {
        status(live, "İş başlatılamadı");
    }
}

fn copy(live: &Live, text: &str) {
    let done = crate::gate::pass("clipboard").and_then(|()| nyx_clip::write_text(text));
    status(
        live,
        done.as_ref()
            .map_or_else(|e| e.as_str(), |()| "Kopyalandı."),
    );
}

pub fn act(live: &Live, index: i32) {
    let action = usize::try_from(index)
        .ok()
        .and_then(|i| live.share.actions.borrow().get(i).cloned());
    match action {
        None => {}
        Some(Action::Zone(Zone::Send)) => look_for_peers(live, None),
        Some(Action::Zone(zone)) => {
            let files = live.share.shelf.borrow().list().to_vec();
            run(live, zone, files);
        }
        Some(Action::Read) => {
            let files = live.share.shelf.borrow().list().to_vec();
            read_picture(live, &files);
        }
        Some(Action::ClearShelf) => {
            live.share.shelf.borrow_mut().clear();
            forget_peers(live);
            show_shelf(live);
            status(live, "");
        }
        Some(Action::Open(url)) => {
            if let Err(e) = crate::command::open_url(&url) {
                status(live, &e);
            }
        }
        Some(Action::Copy(text)) => copy(live, &text),
        Some(Action::Send) => send_now(live, None),
        Some(Action::Cancel) => {
            forget_peers(live);
            show_shelf(live);
            status(live, "");
        }
    }
}

pub fn unshelve(live: &Live, index: i32) {
    let path = usize::try_from(index)
        .ok()
        .and_then(|i| live.share.shelf.borrow().list().get(i).cloned());
    if let Some(path) = path {
        live.share.shelf.borrow_mut().remove(&path);
        show_shelf(live);
    }
}

fn forget_peers(live: &Live) {
    live.share.peers.borrow_mut().clear();
    live.share.picked.set(None);
    live.share.offer.borrow_mut().forget();
    live.window
        .global::<Island>()
        .set_send_peers(ModelRc::default());
}

fn show_peers(live: &Live) {
    let rows: Vec<Choice> = live
        .share
        .peers
        .borrow()
        .iter()
        .enumerate()
        .map(|(i, r)| Choice {
            name: r.info.alias.as_str().into(),
            picked: live.share.picked.get() == Some(i),
        })
        .collect();
    live.window
        .global::<Island>()
        .set_send_peers(ModelRc::new(VecModel::from(rows)));
}

/// Looks for devices to send to: the files of a drop, or with `None` the shelf.
fn look_for_peers(live: &Live, dropped: Option<Vec<PathBuf>>) {
    if !live.share.send_on.get() || live.share.sending.get() {
        return;
    }
    forget_peers(live);
    live.share.offer.borrow_mut().dropped = dropped;
    status(live, "Cihazlar aranıyor…");
    // A search under way answers this request too.
    let Some(turn) = Turn::take(&LOOKING) else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("island-discover".into())
        .spawn(move || {
            let _turn = turn;
            let found = send::discover();
            let _ = slint::invoke_from_event_loop(move || {
                super::with_live(|live| match found {
                    Ok(found) if found.is_empty() => status(
                        live,
                        "Cihaz bulunamadı. Diğer cihazda LocalSend açık ve aynı ağda olmalı.",
                    ),
                    Ok(found) => {
                        live.share.peers.replace(found);
                        // A mark from an earlier search would sit on another device.
                        live.share.picked.set(None);
                        show_peers(live);
                        set_actions(live, vec![Action::Cancel]);
                        status(live, "Cihazı seç.");
                    }
                    Err(e) => status(live, &e),
                });
            });
        });
    if spawned.is_err() {
        status(live, "Arama başlatılamadı");
    }
}

/// A device was chosen; nothing goes until "Gönder" confirms it.
pub fn pick_peer(live: &Live, index: i32) {
    // A running send keeps its own list for the PIN.
    if live.share.sending.get() {
        return;
    }
    let index = usize::try_from(index).ok();
    let Some(receiver) = index.and_then(|i| live.share.peers.borrow().get(i).cloned()) else {
        return;
    };
    live.share.picked.set(index);
    show_peers(live);
    let shelf = live.share.shelf.borrow().list().to_vec();
    let files = live
        .share
        .offer
        .borrow_mut()
        .confirm(receiver.clone(), &shelf);
    if files.is_empty() {
        return status(live, "Gönderilecek dosya yok.");
    }
    let bytes: u64 = files
        .iter()
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum();
    let secure = if receiver.info.protocol == nyx_share::localsend::Protocol::Http {
        " Bu cihaz şifresiz alıyor."
    } else {
        ""
    };
    status(
        live,
        &format!(
            "{} ({:.1} MB) «{}» ({}) cihazına gönderilsin mi?{secure}",
            named(&files),
            bytes as f64 / 1_048_576.0,
            receiver.info.alias,
            receiver.addr
        ),
    );
    set_actions(live, vec![Action::Send, Action::Cancel]);
}

fn send_now(live: &Live, pin: Option<String>) {
    let confirmed = live.share.offer.borrow().confirmed.clone();
    let Some((receiver, files)) = confirmed else {
        return;
    };
    if !live.share.send_on.get() || live.share.sending.replace(true) {
        return;
    }
    status(live, "Diğer cihazın onayı bekleniyor…");
    set_actions(live, Vec::new());
    let spawned = std::thread::Builder::new()
        .name("island-send".into())
        .spawn(move || {
            let mut told = -1;
            let sent = send::send(&receiver, &files, pin.as_deref(), &mut |share| {
                let percent = (share * 100.0) as i32;
                if percent != told {
                    told = percent;
                    let _ = slint::invoke_from_event_loop(move || {
                        super::with_live(|live| status(live, &format!("Gönderiliyor %{percent}")));
                    });
                }
            });
            let name = receiver.info.alias.clone();
            let _ = slint::invoke_from_event_loop(move || {
                super::with_live(|live| sent_done(live, &name, sent));
            });
        });
    if spawned.is_err() {
        live.share.sending.set(false);
        status(live, "Gönderim başlatılamadı");
    }
}

fn sent_done(live: &Live, name: &str, sent: Result<usize, send::Failed>) {
    live.share.sending.set(false);
    match sent {
        Err(send::Failed::Pin) => {
            status(live, "PIN gerekli.");
            set_actions(live, vec![Action::Cancel]);
            let round = live.share.offer.borrow().round;
            let asked = crate::find::pin(name, move |pin| {
                super::with_live(|live| {
                    if live.share.offer.borrow().round == round {
                        send_now(live, Some(pin));
                    }
                });
            });
            if let Err(e) = asked {
                status(live, &e);
            }
        }
        done => {
            forget_peers(live);
            show_shelf(live);
            status(
                live,
                &match done {
                    Ok(n) => format!("{n} dosya «{name}» cihazına gönderildi."),
                    Err(send::Failed::Other(why)) => why,
                    Err(send::Failed::Pin) => String::new(),
                },
            );
        }
    }
}

/// Closes the panel and, once it is off the screen, does `then`.
fn after_closing(live: &Live, then: fn()) {
    super::step(live, Input::Escape);
    slint::Timer::single_shot(Duration::from_millis(600), then);
}

pub fn find_text(live: &Live) {
    after_closing(live, || {
        crate::find::text(|why| {
            super::with_live(|live| {
                open_band(live);
                status(live, &why);
            });
        });
    });
}

pub fn read_qr(live: &Live) {
    after_closing(live, || {
        // The one under way opens the band with what it finds.
        let Some(turn) = Turn::take(&SCANNING) else {
            return;
        };
        let shot = nyx_clip::capture().and_then(|shot| {
            let area = nyx_clip::Area {
                x: 0,
                y: 0,
                width: shot.width(),
                height: shot.height(),
            };
            nyx_clip::cut(&shot, area, 4096).ok_or_else(|| "Ekran okunamadı.".to_owned())
        });
        let spawned = std::thread::Builder::new()
            .name("island-qr".into())
            .spawn(move || {
                let _turn = turn;
                let found = shot.and_then(|(gray, w, h)| crate::extract::qr(&gray, w, h));
                let _ = slint::invoke_from_event_loop(move || {
                    super::with_live(|live| show_qr(live, found));
                });
            });
        if spawned.is_err() {
            super::with_live(|live| status(live, "QR okunamadı"));
        }
    });
}

/// Shows what the code holds. A link is only named here; it opens at the user's click alone.
fn show_qr(live: &Live, found: Result<Vec<String>, String>) {
    open_band(live);
    forget_peers(live);
    let text = match found {
        Ok(codes) => codes.into_iter().next(),
        Err(e) => return status(live, &e),
    };
    let Some(text) = text else {
        show_shelf(live);
        return status(live, "Ekranda QR kod bulunamadı.");
    };
    match qr::classify(&text) {
        Qr::Link { url, host } => {
            status(live, &format!("QR bağlantısı: {host}"));
            set_actions(
                live,
                vec![Action::Open(url.clone()), Action::Copy(url), Action::Cancel],
            );
        }
        Qr::Text(text) => {
            status(live, &format!("QR: {text}"));
            set_actions(live, vec![Action::Copy(text), Action::Cancel]);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use nyx_share::localsend::{DeviceInfo, Protocol};

    use super::{Action, MAX_GLIMPSE, Offer, State, Zone, column, glimpse, named, offers};
    use crate::send::Receiver;

    fn receiver(last: u8) -> Receiver {
        Receiver {
            addr: [192, 168, 1, last].into(),
            info: DeviceInfo {
                alias: "Telefon".into(),
                version: "2.1".into(),
                device_model: None,
                device_type: None,
                fingerprint: "f".into(),
                port: 53317,
                protocol: Protocol::Https,
                download: false,
            },
        }
    }

    #[test]
    fn one_thread_of_a_kind_runs_at_a_time() {
        static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let first = super::Turn::take(&BUSY);
        assert!(first.is_some());
        // A refused one leaves the mark of the one that runs.
        assert!(super::Turn::take(&BUSY).is_none());
        assert!(super::Turn::take(&BUSY).is_none());
        drop(first);
        assert!(super::Turn::take(&BUSY).is_some());
    }

    #[test]
    fn only_what_was_dropped_and_confirmed_goes() {
        let files = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let shelf = files(&["eski.txt", "tatil.jpg"]);
        let mut offer = Offer {
            dropped: Some(files(&["yeni.jpg"])),
            ..Offer::default()
        };
        assert_eq!(offer.confirm(receiver(2), &shelf), files(&["yeni.jpg"]));
        offer.dropped = None;
        assert_eq!(offer.confirm(receiver(2), &shelf), shelf);
        offer.forget();
        assert!(offer.confirmed.is_none());
        assert!(offer.confirm(receiver(2), &[]).is_empty() && offer.confirmed.is_none());
    }

    #[test]
    fn a_pin_sends_to_the_confirmed_device_alone() {
        let shelf = [PathBuf::from("a.txt")];
        let mut offer = Offer::default();
        offer.confirm(receiver(2), &shelf);
        let round = offer.round;
        // Nothing but another confirmation changes where it goes, not the list of devices.
        let (to, files) = offer.confirmed.clone().unwrap();
        assert_eq!((to.addr, files.as_slice()), (receiver(2).addr, &shelf[..]));
        offer.confirm(receiver(3), &shelf);
        assert_ne!(offer.round, round);
        assert_eq!(offer.confirmed.unwrap().0.addr, receiver(3).addr);
    }

    #[test]
    fn the_confirmation_names_the_files() {
        let files = ["C:/a/tatil.jpg", "b", "c"].map(PathBuf::from);
        assert_eq!(named(&files[..1]), "tatil.jpg");
        assert_eq!(named(&files), "tatil.jpg ve 2 dosya daha");
        assert_eq!(named(&[PathBuf::from("ş".repeat(60))]).chars().count(), 41);
    }

    #[test]
    fn the_text_is_offered_for_one_picture_file_alone() {
        let folder = std::env::temp_dir().join(format!("nyx-offers-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str| {
            let path = folder.join(name);
            std::fs::write(&path, b"").unwrap();
            path
        };
        let (png, jpg, txt) = (file("a.PNG"), file("b.jpg"), file("c.txt"));
        let reads = |files: &[PathBuf]| offers(files, false).contains(&Action::Read);
        assert!(reads(std::slice::from_ref(&png)) && reads(std::slice::from_ref(&jpg)));
        assert!(!reads(std::slice::from_ref(&txt)) && !reads(&[png.clone(), jpg]));
        assert!(!reads(&[folder.join("yok.png")]) && !reads(&[]));
        assert_eq!(offers(&[png], false)[0], Action::Zone(Zone::Keep));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_late_text_is_known_by_what_the_band_told_since() {
        let band = State::default();
        let reads = band.tells();
        assert!(band.still(reads));
        // "Cihazlar aranıyor…"
        let looks = band.tells();
        assert!(!band.still(reads) && band.still(looks));
    }

    #[test]
    fn a_long_text_is_only_shown_in_part() {
        assert_eq!(glimpse(" Toplam\r\n 42 TL "), "Toplam 42 TL");
        let long = glimpse(&"ş".repeat(500));
        assert_eq!(long.chars().count(), MAX_GLIMPSE + 1);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_drop_falls_into_the_column_under_it() {
        assert_eq!(column(-5.0, 4), 0);
        assert_eq!(column(199.0, 4), 0);
        assert_eq!(column(200.0, 4), 1);
        assert_eq!(column(900.0, 4), 3);
        assert_eq!(column(10.0, 0), 0);
    }
}
