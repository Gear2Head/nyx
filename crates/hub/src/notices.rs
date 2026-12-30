//! Windows' notifications on the island: those of the programs the user picked, for a moment.
//!
//! Off until asked for, and only with Windows' own permission, which `UserNotificationListener`
//! asks for. There is no other way in: the file Windows keeps its notifications in is never opened.
//! What a notification says is read only for a picked program, stays in memory while the island
//! shows it and goes to no file, no log, no model and not to Nyx's memory. A one-time code in it is
//! copied by a click alone, marked so that no clipboard history keeps it.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::{
        Mutex, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use slint::{Timer, TimerMode};
use windows::{
    UI::Notifications::{
        KnownNotificationBindings,
        Management::{UserNotificationListener, UserNotificationListenerAccessStatus as Access},
        NotificationKinds, UserNotification,
    },
    Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
};

use crate::{command, gate, island, island::clock, shell, system, voice, watch};

/// How often Windows is asked for what is new. Its own event needs a packaged program.
const EVERY: Duration = Duration::from_secs(2);
/// How long a notification stays, and one with a code to copy.
const STAYS: Duration = Duration::from_secs(7);
const STAYS_CODE: Duration = Duration::from_secs(20);
/// How long "Kopyalandı" stays.
const COPIED: Duration = Duration::from_millis(1500);
/// The island fades what it showed before the words are taken out of it.
const FADE: Duration = Duration::from_millis(500);
/// The most of a title or a text that is taken, in characters.
const MOST: usize = 200;

const DENIED: &str = "Windows bildirimleri okuma izni vermedi. İzni Windows ayarlarındaki Gizlilik ve güvenlik, Bildirimler bölümünden verip burayı yeniden aç.";
const NONE_YET: &str = "Windows'tan henüz bildirim almadım. Bildirim merkezinde bildirim varken burada hiç program çıkmıyorsa Windows, paket olarak kurulmayan Nyx'e bildirimleri vermiyordur.";

/// What of this is kept in `hub.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notices {
    pub on: bool,
    /// The programs whose notifications are shown: Windows' name for each and the one it shows.
    pub programs: BTreeMap<String, String>,
}

/// A notification of a picked program. No `Debug`, so its words cannot end up in a log.
struct Notice {
    program: String,
    title: String,
    text: String,
}

enum News {
    /// The programs that have notifications, and what came from the picked ones.
    Read(BTreeMap<String, String>, Vec<Notice>),
    /// Windows takes no more questions, and why.
    Lost(String),
}

#[derive(Default)]
struct State {
    kept: Notices,
    /// The reader ends once this is dropped.
    reader: Option<Sender<()>>,
    /// Counts the readers, so a late word of an older one is left out.
    turn: u64,
    /// The programs seen since the start.
    seen: BTreeMap<String, String>,
    note: String,
    /// The code the island offers now.
    code: Option<String>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static CLEAR: Timer = Timer::default();
}

/// The picked programs, for the thread that reads: of all others it never asks for the words.
static PICKED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

/// Goes on with what was chosen. It never brings up Windows' question; only the switch does.
pub fn start(kept: Notices) {
    keep(kept);
    if on() {
        let access = gate::pass("notifications").and_then(|()| {
            UserNotificationListener::Current()
                .and_then(|listener| listener.GetAccessStatus())
                .map_err(|e| e.message())
        });
        answered(access);
    }
}

pub fn stop() {
    CLEAR.with(Timer::stop);
    with(|s| *s = State::default());
}

fn keep(kept: Notices) {
    *PICKED.lock().unwrap_or_else(PoisonError::into_inner) =
        kept.programs.keys().cloned().collect();
    with(|s| s.kept = kept);
}

pub fn on() -> bool {
    with(|s| s.kept.on)
}

/// The rows of the settings page: Windows' name, the shown one and whether it is picked.
pub fn programs() -> Vec<(String, String, bool)> {
    with(|s| {
        let mut all = s.seen.clone();
        all.extend(s.kept.programs.clone());
        let mut rows: Vec<_> = all
            .into_iter()
            .map(|(id, name)| {
                let picked = s.kept.programs.contains_key(&id);
                (id, name, picked)
            })
            .collect();
        rows.sort_by_key(|(_, name, _)| name.to_lowercase());
        rows
    })
}

/// What the settings page says under the switch.
pub fn note() -> String {
    with(|s| {
        if !s.kept.on {
            String::new()
        } else if !s.note.is_empty() {
            s.note.clone()
        } else if s.seen.is_empty() {
            NONE_YET.into()
        } else if s.kept.programs.is_empty() {
            "Adada görmek istediğin programları seç.".into()
        } else {
            String::new()
        }
    })
}

fn save(change: impl FnOnce(&mut Notices)) -> bool {
    let mut kept = with(|s| s.kept.clone());
    change(&mut kept);
    if let Err(e) = island::write(|prefs| prefs.notices = kept.clone()) {
        with(|s| s.note = format!("Ayar kaydedilemedi: {e}"));
        return false;
    }
    keep(kept);
    true
}

pub fn set_on(on: bool) {
    if save(|kept| kept.on = on) {
        with(|s| {
            s.reader = None;
            s.note.clear();
        });
        if on {
            ask();
        } else {
            forget();
            with(|s| s.seen.clear());
        }
    }
    shell::notices_changed();
}

pub fn pick(id: &str, picked: bool) {
    let name = programs().into_iter().find(|row| row.0 == id);
    save(|kept| match name {
        Some((id, name, _)) if picked => {
            kept.programs.insert(id, name);
        }
        _ => {
            kept.programs.remove(id);
        }
    });
    shell::notices_changed();
}

/// Has Windows ask the user; it does so once and remembers the answer.
fn ask() {
    let asked = gate::pass("notification access").and_then(|()| {
        UserNotificationListener::Current()
            .and_then(|listener| listener.RequestAccessAsync())
            .and_then(|asked| {
                asked.when(|access| {
                    let access = access.map_err(|e| e.message());
                    // Fails only while the app quits.
                    let _ = slint::invoke_from_event_loop(move || {
                        answered(access);
                        shell::notices_changed();
                    });
                })
            })
            .map_err(|e| e.message())
    });
    if let Err(why) = asked {
        answered(Err(why));
    }
}

fn answered(access: Result<Access, String>) {
    if !on() {
        return;
    }
    let note = match access {
        Ok(Access::Allowed) => read().err().unwrap_or_default(),
        Ok(_) => DENIED.into(),
        Err(why) => format!("Windows bildirimleri okutmuyor: {why}"),
    };
    with(|s| s.note = note);
}

/// Opens Windows' own switch.
pub fn open_settings() {
    // It may wait for the settings' window.
    let _ = std::thread::Builder::new()
        .name("nyx-notices-open".into())
        .spawn(|| command::open_url("ms-settings:privacy-notifications"));
}

// --- Reading --------------------------------------------------------------------------------

fn read() -> Result<(), String> {
    let (stop, stopped) = channel();
    let turn = with(|s| {
        s.turn += 1;
        s.reader = Some(stop);
        s.turn
    });
    std::thread::Builder::new()
        .name("nyx-notices".into())
        .spawn(move || listen(turn, &stopped))
        .map(drop)
        .map_err(|e| e.to_string())
}

fn listen(turn: u64, stopped: &Receiver<()>) {
    // SAFETY: joins this thread, which ends with this function, to the multithreaded apartment.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut known = None;
    let mut programs = BTreeMap::new();
    loop {
        let news = match look(&mut known) {
            Ok((now, notices)) => {
                let same = now.keys().all(|id| programs.contains_key(id));
                programs.extend(now);
                (!same || !notices.is_empty()).then(|| News::Read(programs.clone(), notices))
            }
            Err(why) => Some(News::Lost(why)),
        };
        let lost = matches!(news, Some(News::Lost(_)));
        if let Some(news) = news {
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || took(turn, news));
        }
        if lost || stopped.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout) {
            return;
        }
    }
}

/// Asks Windows once. What was there at the first look is old and only names its programs.
fn look(
    known: &mut Option<BTreeSet<u32>>,
) -> Result<(BTreeMap<String, String>, Vec<Notice>), String> {
    let failed =
        |e: windows::core::Error| format!("Windows bildirimleri okutmuyor: {}", e.message());
    let listener = UserNotificationListener::Current().map_err(failed)?;
    // Taken back in Windows' settings, it would only give an empty list.
    if listener.GetAccessStatus().map_err(failed)? != Access::Allowed {
        return Err(DENIED.into());
    }
    let all = listener
        .GetNotificationsAsync(NotificationKinds::Toast)
        .and_then(|asked| asked.join())
        .map_err(failed)?;
    let picked = PICKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let mut programs = BTreeMap::new();
    let mut notices = Vec::new();
    let mut ids = BTreeSet::new();
    for one in all {
        let Ok(id) = one.Id() else { continue };
        ids.insert(id);
        // One whose program Windows does not name cannot be picked.
        let Some((program, name)) = sender(&one) else {
            continue;
        };
        let new = known.as_ref().is_some_and(|known| !known.contains(&id));
        if new
            && picked.contains(&program)
            && let Ok(lines) = words(&one)
        {
            let mut lines = lines.into_iter();
            notices.push(Notice {
                program: name.clone(),
                title: lines.next().unwrap_or_default(),
                text: lines.collect::<Vec<_>>().join(" "),
            });
        }
        programs.insert(program, name);
    }
    *known = Some(ids);
    Ok((programs, notices))
}

fn sender(one: &UserNotification) -> Option<(String, String)> {
    let app = one.AppInfo().ok()?;
    let id = app.AppUserModelId().ok()?.to_string_lossy();
    let name = app.DisplayInfo().and_then(|shown| shown.DisplayName());
    let name = name.map(|name| clean(&name.to_string_lossy()));
    let name = name.unwrap_or_default();
    (!id.is_empty()).then(|| (id.clone(), if name.is_empty() { id } else { name }))
}

fn words(one: &UserNotification) -> windows::core::Result<Vec<String>> {
    let generic = KnownNotificationBindings::ToastGeneric()?;
    let shown = one.Notification()?.Visual()?.GetBinding(&generic)?;
    shown
        .GetTextElements()?
        .into_iter()
        .map(|line| Ok(clean(&line.Text()?.to_string_lossy())))
        .collect()
}

/// `text` on one line, without what is not to be seen, at most [`MOST`] characters.
fn clean(text: &str) -> String {
    let hidden = |c: char| {
        matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !hidden(*c))
        .take(MOST)
        .collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

// --- Showing --------------------------------------------------------------------------------

fn took(turn: u64, news: News) {
    if with(|s| s.turn != turn || s.reader.is_none()) {
        return;
    }
    match news {
        News::Read(programs, notices) => {
            let more = with(|s| std::mem::replace(&mut s.seen, programs.clone()) != programs);
            if more {
                shell::notices_changed();
            }
            if !notices.is_empty() && free() {
                show(notices);
            }
        }
        News::Lost(why) => {
            with(|s| {
                s.reader = None;
                s.note = why;
            });
            shell::notices_changed();
        }
    }
}

/// Whether the island may show one now. One that comes at another time is not kept for later:
/// Windows has it in its own list.
fn free() -> bool {
    island::enabled()
        && !watch::alerts().hushed(clock::now().hour)
        && system::locked() != Some(true)
        && !voice::occupied()
        && !voice::game_playing()
        && !island::covered_now()
}

/// Shows the newest; one with a code goes before the others that came with it.
fn show(notices: Vec<Notice>) {
    let coded = notices
        .iter()
        .rposition(|one| code(&one.title, &one.text).is_some());
    let at = coded.unwrap_or(notices.len() - 1);
    let Some(one) = notices.into_iter().nth(at) else {
        return;
    };
    let code = code(&one.title, &one.text);
    let stays = if code.is_some() { STAYS_CODE } else { STAYS };
    if island::notice(&one.program, &one.title, &one.text, code.is_some(), stays) {
        with(|s| s.code = code);
        forget_after(stays);
    }
}

fn forget_after(stays: Duration) {
    CLEAR.with(|clear| clear.start(TimerMode::SingleShot, stays + FADE, forget));
}

/// Takes the words of the last notification out of memory.
fn forget() {
    with(|s| s.code = None);
    island::notice_gone();
}

/// The pointer rests on the code's button, so it stays.
pub fn held() {
    if with(|s| s.code.is_some()) {
        island::notice_stays(STAYS_CODE);
        forget_after(STAYS_CODE);
    }
}

/// The user clicked "Kodu kopyala".
pub fn copy_code() {
    let Some(code) = with(|s| s.code.take()) else {
        return;
    };
    let copied = gate::pass("copy a code").and_then(|()| nyx_clip::copy_unkept(&code));
    island::notice_copied(copied.is_ok(), COPIED);
    forget_after(COPIED);
}

/// Words that say a number is a code, as [`nyx_intent::fold`] writes them.
const CALLED: &[&str] = &[
    "kod",
    "kodu",
    "kodun",
    "kodunu",
    "kodunuz",
    "kodunuzu",
    "kodumuz",
    "sifre",
    "sifresi",
    "sifren",
    "sifreniz",
    "parola",
    "parolan",
    "parolaniz",
    "dogrulama",
    "pin",
    "otp",
    "code",
    "codes",
    "passcode",
    "password",
    "verification",
];
/// What follows a number that is money, or the last digits of a card.
const NO_CODE: &[&str] = &["tl", "try", "usd", "eur", "lira", "₺", "$", "€", "ile"];

/// The one-time code in a notification: 4 to 8 digits, also as "123-456", "123 456" or
/// "G-123456", near a word that calls it one. Of several it is the nearest to that word.
fn code(title: &str, text: &str) -> Option<String> {
    let words: Vec<&str> = title
        .split_whitespace()
        .chain(text.split_whitespace())
        .collect();
    let bare = |word: &str| -> String {
        word.trim_matches(|c: char| !c.is_alphanumeric() && !"₺$€".contains(c))
            .to_owned()
    };
    let named: Vec<usize> = (0..words.len())
        .filter(|&at| {
            // "kodunuz:123456" is both.
            let word = nyx_intent::fold(words[at]);
            word.split(|c: char| !c.is_alphanumeric())
                .any(|part| CALLED.contains(&part))
        })
        .collect();
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let mut found: Option<(usize, String)> = None;
    let mut at = 0;
    while at < words.len() {
        let word = bare(words[at].rsplit(':').next().unwrap_or_default());
        let next = words.get(at + 1).map(|next| bare(next)).unwrap_or_default();
        let word = word.strip_prefix("G-").unwrap_or(&word).to_owned();
        let mut taken = 1;
        let number = if digits(&word) && word.len() == 3 && digits(&next) && next.len() == 3 {
            taken = 2;
            format!("{word}{next}")
        } else {
            match word.split_once('-') {
                Some((a, b)) if a.len() == b.len() && digits(a) && digits(b) => format!("{a}{b}"),
                _ => word,
            }
        };
        let after = words
            .get(at + taken)
            .map(|after| nyx_intent::fold(&bare(after)));
        let is_code = digits(&number)
            && (4..=8).contains(&number.len())
            && after.is_none_or(|after| !NO_CODE.contains(&&*after));
        if is_code
            && let Some(far) = named.iter().map(|name| name.abs_diff(at)).min()
            && found.as_ref().is_none_or(|(best, _)| far < *best)
        {
            found = Some((far, number));
        }
        at += taken;
    }
    found.map(|(_, number)| number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_found_only_where_it_is_called_one() {
        for (text, found) in [
            ("Doğrulama kodunuz: 482913", "482913"),
            ("Doğrulama kodunuz:482913.", "482913"),
            ("G-482913 is your Google verification code.", "482913"),
            ("Your code is 123-456", "123456"),
            ("Your login code: 123 456. Don't share it.", "123456"),
            ("Tek kullanımlık şifre 4821, kimseyle paylaşma", "4821"),
            (
                "1500 TL tutarındaki işlemin şifresi 774411, sonu 1234 ile biten kart",
                "774411",
            ),
            ("2026 kampanyası başladı! İndirim kodu 55667788", "55667788"),
        ] {
            assert_eq!(code("Banka", text).as_deref(), Some(found), "{text}");
        }
        assert_eq!(code("Kodun", "9911").as_deref(), Some("9911"));
        for text in [
            "",
            "482913",
            "Toplantı 1430'da, oda 2210",
            "1500 TL hesabına geçti",
            "Kod incelemesi bekliyor",
            "Kodunuz 123",
            "Kodunuz için 05321234567 numarasını ara",
            "Kod 30.12.2026 tarihine kadar geçerli",
        ] {
            assert_eq!(code("Haber", text), None, "{text}");
        }
    }

    #[test]
    fn words_of_a_notification_are_made_harmless() {
        assert_eq!(clean(" a\u{202e}b\r\n\tc \u{200b}"), "ab c");
        assert_eq!(clean(&"ı".repeat(999)).chars().count(), MOST);
    }

    #[test]
    fn it_is_off_until_asked_and_asks_windows_then() {
        start(Notices::default());
        assert!(!on() && note().is_empty());
        assert!(gate::held().is_empty(), "nothing is asked while it is off");
        set_on(true);
        assert_eq!(gate::held(), ["notification access"]);
        assert!(note().starts_with("Windows bildirimleri okutmuyor"));
        set_on(false);
        assert!(gate::held().is_empty() && note().is_empty());
        stop();
    }

    #[test]
    fn programs_are_picked_by_the_user_and_late_news_is_left_out() {
        start(Notices::default());
        with(|s| {
            s.kept.on = true;
            s.reader = Some(channel().0);
            s.turn = 2;
        });
        let seen = || BTreeMap::from([("b".to_owned(), "Posta".to_owned())]);
        took(1, News::Read(seen(), Vec::new()));
        assert!(programs().is_empty() && note() == NONE_YET);
        took(2, News::Read(seen(), Vec::new()));
        assert_eq!(programs(), [("b".into(), "Posta".into(), false)]);
        assert!(note().contains("seç"));
        pick("b", true);
        assert_eq!(programs(), [("b".into(), "Posta".into(), true)]);
        assert!(PICKED.lock().unwrap().contains("b") && note().is_empty());
        pick("yok", true);
        assert_eq!(programs().len(), 1, "one that was never seen");
        took(2, News::Lost(DENIED.into()));
        assert_eq!(note(), DENIED);
        pick("b", false);
        assert!(!programs()[0].2);
        stop();
    }

    #[test]
    fn a_code_is_copied_once_and_only_when_asked() {
        gate::held();
        with(|s| s.code = Some("1234".into()));
        assert!(gate::held().is_empty());
        copy_code();
        copy_code();
        assert_eq!(gate::held(), ["copy a code"]);
        stop();
    }
}
