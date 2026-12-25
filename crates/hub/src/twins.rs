//! "Kopya dosyaları bul": lists the files of the chosen folders that hold the same, on the page
//! and in a sentence. Nyx deletes and moves none of them. Only the user's own sentence or button
//! starts it: it is no command of the rules, so no routine, timer or model reaches it. The names
//! are private and stay out of the log, the memory and the cloud.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use nyx_light::ui::{Hub, NyxState, TwinRow};
use nyx_paths::{Hit, Limits, Report, Twins};
use slint::{Model, ModelRc, Timer, TimerMode, VecModel};

use crate::{gate, island, paths, shell, voice};

/// The most groups on the page.
const GROUPS: usize = 20;
/// How soon a game that starts ends the search.
const LOOK: Duration = Duration::from_secs(1);
const SEARCHING: &str = "Kopya dosyaları arıyorum, bitince söylerim.";
const BUSY: &str = "Kopya dosyaları zaten arıyorum.";
const PLAYING: &str = "Oyun ya da tam ekran bir uygulama açıkken kopya aramam.";
const GAME_CAME: &str = "Oyun ya da tam ekran bir uygulama açıldı, kopya aramasını bıraktım.";
const STOPPED: &str = "Kopya aramasını durdurdum.";
const NOT_CHOSEN: &str = "Bu klasör ekli değil; Asistan sayfasından ekleyip yeniden sor.";

thread_local! {
    /// The search under way: its number and what ends it.
    static SEARCH: RefCell<Option<(u64, Arc<AtomicBool>)>> = const { RefCell::new(None) };
    static COUNT: Cell<u64> = const { Cell::new(0) };
    static GAME: Timer = Timer::default();
    /// What the last search found, for the page.
    static FOUND: RefCell<Shown> = RefCell::default();
}

#[derive(Default)]
struct Shown {
    line: String,
    groups: Vec<Twins>,
}

/// What a sentence asks for.
#[derive(Debug, PartialEq, Eq)]
enum Ask {
    All,
    In(PathBuf),
    /// A folder the user has not chosen.
    Elsewhere,
    Stop,
}

/// Whether `text` asks for the copies among the files, or for the end of that search.
pub fn asked(text: &str) -> bool {
    parse(text, &paths::roots()).is_some()
}

/// Every word must belong to such a question, so "sınavda kopya var mı" is none.
fn parse(text: &str, roots: &[PathBuf]) -> Option<Ask> {
    const FILLER: &[&str] = &[
        "lutfen", "hadi", "simdi", "bana", "misin", "misiniz", "musun", "musunuz", "acaba", "peki",
        "tum", "butun",
    ];
    const FILE: &[&str] = &["dosya", "dosyalar", "dosyalari", "dosyayi"];
    const COPIES: &[&str] = &["kopyalari", "yinelenenleri"];
    const FIND: &[&str] = &[
        "bul",
        "bulur",
        "bulsana",
        "bulabilir",
        "listele",
        "listeler",
        "goster",
        "gosterir",
        "ara",
        "arar",
        "tara",
    ];
    /// Places that only say "among my files".
    const HERE: &[&str] = &[
        "bilgisayarda",
        "bilgisayarimda",
        "bilgisayardaki",
        "bilgisayarimdaki",
        "klasorlerde",
        "klasorlerimde",
        "klasorlerdeki",
        "klasorlerimdeki",
        "dosyalarimda",
        "icinde",
        "arasinda",
    ];
    let folded = nyx_intent::fold(&text.replace(['\'', '’'], ""));
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|w| !FILLER.contains(w))
        .collect();
    if let ["kopya", "arama" | "aramayi" | "aramasini", end @ ..] = words.as_slice() {
        return matches!(
            end,
            ["durdur" | "durdurur" | "birak" | "kes"] | ["iptal", "et" | "eder"]
        )
        .then_some(Ask::Stop);
    }
    let at = words.iter().position(|w| {
        COPIES.contains(w) || ["kopya", "yinelenen", "tekrarlanan", "ayni", "cift"].contains(w)
    })?;
    let (place, rest) = words.split_at(at);
    let (copy, rest) = rest.split_first()?;
    let (file, rest) = match rest {
        ["olan", file, rest @ ..] | [file, rest @ ..] if FILE.contains(file) => (true, rest),
        rest => (false, rest),
    };
    let there = rest == ["var", "mi"];
    if !there && !matches!(rest, [verb] if FIND.contains(verb)) {
        return None;
    }
    // "Aynı var mı" and a bare "kopya var mı" may be about anything.
    let sure = file || COPIES.contains(copy) || (*copy == "kopya" && !place.is_empty());
    if !sure {
        return None;
    }
    if place.iter().all(|w| HERE.contains(w)) {
        return Some(Ask::All);
    }
    let place = place.join(" ");
    if let Some(root) = nyx_paths::named_root(roots, &place) {
        return Some(Ask::In(root));
    }
    let usual = ["Desktop", "Documents", "Downloads", "Pictures", "Projects"].map(PathBuf::from);
    let folder = place.contains("klasorunde") || nyx_paths::named_root(&usual, &place).is_some();
    folder.then_some(Ask::Elsewhere)
}

/// Does what `text` asks for and answers what is said at once; `None` when it asks for something
/// else. What was found is told later.
pub fn heard(text: &str) -> Option<Result<String, String>> {
    let roots = paths::roots();
    Some(match parse(text, &roots)? {
        Ask::All => begin(roots),
        Ask::In(root) => begin(vec![root]),
        Ask::Elsewhere => Err(NOT_CHOSEN.into()),
        Ask::Stop => {
            if end(STOPPED) {
                Ok(STOPPED.into())
            } else {
                Err("Süren bir kopya araması yok.".into())
            }
        }
    })
}

/// Whether something is in front that a search would disturb.
fn playing() -> bool {
    voice::game_playing() || island::covered_now()
}

fn searching() -> bool {
    SEARCH.with_borrow(Option::is_some)
}

fn begin(roots: Vec<PathBuf>) -> Result<String, String> {
    if roots.is_empty() {
        return Err(paths::NO_ROOTS.into());
    }
    if searching() {
        return Err(BUSY.into());
    }
    if playing() {
        return Err(PLAYING.into());
    }
    gate::pass("twins")?;
    let id = COUNT.get() + 1;
    COUNT.set(id);
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    thread::Builder::new()
        .name("nyx-twins".into())
        .spawn(move || {
            let asked = roots.len();
            let limits = Limits {
                groups: GROUPS,
                ..Limits::default()
            };
            let report = nyx_paths::twins(&roots, &limits, &flag);
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || done(id, asked, report));
        })
        .map_err(|e| format!("Aramayı başlatamadım: {e}"))?;
    SEARCH.set(Some((id, stop)));
    GAME.with(|timer| {
        timer.start(TimerMode::Repeated, LOOK, || {
            if playing() && end(GAME_CAME) {
                voice::timed_result(NyxState::Happy, GAME_CAME.into());
            }
        });
    });
    show(String::new(), Vec::new());
    Ok(SEARCHING.into())
}

/// Ends the search under way without its result, with `line` on the page; whether there was one.
fn end(line: &str) -> bool {
    let Some((_, stop)) = SEARCH.take() else {
        return false;
    };
    stop.store(true, Ordering::Relaxed);
    GAME.with(Timer::stop);
    show(line.to_owned(), Vec::new());
    true
}

fn show(line: String, groups: Vec<Twins>) {
    FOUND.set(Shown { line, groups });
    shell::twins_changed();
}

/// The search `id` in `asked` folders came to its end; one that was ended before says nothing.
fn done(id: u64, asked: usize, report: Report) {
    if SEARCH
        .with_borrow_mut(|s| s.take_if(|s| s.0 == id))
        .is_none()
    {
        return;
    }
    GAME.with(Timer::stop);
    let (state, line) = if report.missing.len() < asked {
        (NyxState::Happy, told(&report))
    } else {
        let line = format!("Kopya aramadım: {}.", unreached(&report.missing));
        (NyxState::Error, line)
    };
    show(line.clone(), report.groups);
    if state == NyxState::Error {
        return voice::timed_failure(line);
    }
    voice::timed_result(state, line);
}

/// The chosen folders changed, or Nyx ends: what was found may lie in one no longer chosen.
pub fn forget() {
    if !end("") {
        show(String::new(), Vec::new());
    }
}

/// Which folders could not be looked at.
fn unreached(missing: &[PathBuf]) -> String {
    let names: Vec<String> = missing
        .iter()
        .map(|root| {
            let name = root.file_name().unwrap_or(root.as_os_str());
            format!("«{}»", name.to_string_lossy())
        })
        .collect();
    format!("{} klasörüne ulaşamadım", names.join(", "))
}

/// What was found, in two sentences.
fn told(report: &Report) -> String {
    let mut notes = vec!["1 MB'tan küçüklere bakmadım".to_owned()];
    if !report.missing.is_empty() {
        notes.push(unreached(&report.missing));
    }
    if report.left_out > 0 {
        notes.push(format!(
            "{} öğe okunamadığı ya da o sırada değiştiği için dışarıda kaldı",
            report.left_out
        ));
    }
    if report.partial {
        notes.push("sınıra geldiğim için hepsine bakamadım".to_owned());
    }
    let notes = notes.join(", ");
    let Some(largest) = report.groups.first() else {
        return format!("Kopya dosya bulamadım. {notes}.");
    };
    let name = largest.files.first().map_or("", |hit| {
        hit.rel.rsplit('\\').next().unwrap_or(hit.rel.as_str())
    });
    format!(
        "{} grup kopya buldum, birer tane kalsa en çok {} yer açılır; en büyük payı {} kopyayla «{name}» \
         alıyor. {notes}.",
        report.found,
        human(report.spare),
        largest.count,
    )
}

/// "6,1 GB" or "700 MB".
pub(crate) fn human(bytes: u64) -> String {
    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;
    if bytes >= GB {
        let tenths = (u128::from(bytes) * 10 + u128::from(GB) / 2) / u128::from(GB);
        format!("{},{} GB", tenths / 10, tenths % 10)
    } else if bytes >= MB {
        format!("{} MB", bytes / MB)
    } else {
        format!("{} KB", bytes.div_ceil(1 << 10))
    }
}

/// The page's rows, each with its file; the first of a group carries what the group is.
fn rows(groups: &[Twins]) -> Vec<(TwinRow, Hit)> {
    let mut rows = Vec::new();
    for twins in groups {
        for (n, hit) in twins.files.iter().enumerate() {
            let more = twins.count - twins.files.len();
            let head = match (n, more) {
                (0, 0) => format!("{} kopya, her biri {}", twins.count, human(twins.size)),
                (0, _) => format!(
                    "{} kopya, her biri {}; ilk {} tanesi",
                    twins.count,
                    human(twins.size),
                    twins.files.len()
                ),
                _ => String::new(),
            };
            let row = TwinRow {
                head: head.into(),
                path: hit.label().into(),
            };
            rows.push((row, hit.clone()));
        }
    }
    rows
}

pub fn bind(hub: &Hub) {
    fill(hub);
    hub.on_find_twins(|| {
        if !end(STOPPED)
            && let Err(why) = begin(paths::roots())
        {
            show(why, Vec::new());
        }
    });
    hub.on_show_twin(|index| {
        let hit = FOUND.with_borrow(|found| {
            let row = usize::try_from(index).ok()?;
            rows(&found.groups).into_iter().nth(row).map(|(_, hit)| hit)
        });
        let Some(hit) = hit else { return };
        // The disk may sleep. Without a thread nothing opens, which the user sees.
        let _ = thread::Builder::new()
            .name("nyx-twin-folder".into())
            .spawn(move || {
                let Err(why) = paths::show_folder(&hit) else {
                    return;
                };
                // Fails only while the app quits.
                let _ = slint::invoke_from_event_loop(move || {
                    FOUND.with_borrow_mut(|found| found.line = why);
                    shell::twins_changed();
                });
            });
    });
}

/// Shows the state of the search and what it found.
pub fn fill(hub: &Hub) {
    hub.set_twins_busy(searching());
    FOUND.with_borrow(|found| {
        let rows: Vec<TwinRow> = rows(&found.groups)
            .into_iter()
            .map(|(row, _)| row)
            .collect();
        // New rows would take the keyboard from the button in one.
        if !hub.get_twins().iter().eq(rows.iter().cloned()) {
            hub.set_twins(ModelRc::new(VecModel::from(rows)));
        }
        hub.set_twins_note(if searching() { SEARCHING } else { &found.line }.into());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_question_about_copies_of_files_starts_a_search() {
        let roots = [r"C:\u\Downloads", r"C:\u\Projects"].map(PathBuf::from);
        let of = |text: &str| parse(text, &roots);
        for text in [
            "kopya dosyaları bul",
            "Aynı dosyaları bul.",
            "yinelenen dosyaları listeler misin",
            "Kopyaları bul",
            "aynı olan dosyaları göster",
            "bilgisayarımda kopya dosya var mı?",
            "lütfen tüm kopya dosyaları bulur musun",
        ] {
            assert_eq!(of(text), Some(Ask::All), "{text}");
        }
        for text in [
            "indirilenlerde kopya var mı",
            "İndirilenler klasöründe kopya var mı?",
            "indirilenlerdeki aynı dosyaları bul",
            "İndirilenler'de kopya dosya var mı",
        ] {
            assert_eq!(of(text), Some(Ask::In(roots[0].clone())), "{text}");
        }
        for text in [
            "masaüstünde kopya var mı",
            "tatil klasöründe kopya dosya var mı",
        ] {
            assert_eq!(of(text), Some(Ask::Elsewhere), "{text}");
        }
        for text in ["kopya aramasını durdur", "kopya aramayı iptal et"] {
            assert_eq!(of(text), Some(Ask::Stop), "{text}");
        }
        for text in [
            "",
            "kopya",
            "kopya var mı",
            "aynı var mı",
            "sınavda kopya var mı",
            "kopya çektin mi",
            "aynı şarkıyı bul",
            "aynısını bul",
            "bu dosyayı kopyala",
            "kopya dosyaları sil",
            "kopya dosyaları bulma",
            "kopya dosyaları nasıl bulurum",
            "notlar dosyasını bul",
            "5 dakika sonra kopya dosyaları bul",
            "kopya dosyaları bul ve sil",
            "dün kopya dosyaları bul dedim",
        ] {
            assert_eq!(of(text), None, "{text}");
        }
    }

    fn twins(size: u64, count: usize, names: &[&str]) -> Twins {
        let hit = |rel: &&str| Hit {
            root: r"C:\u\Downloads".into(),
            rel: (*rel).to_owned(),
        };
        Twins {
            size,
            count,
            files: names.iter().map(hit).collect(),
        }
    }

    #[test]
    fn what_was_found_is_told_with_what_was_not_looked_at() {
        let none = Report::default();
        assert_eq!(
            told(&none),
            "Kopya dosya bulamadım. 1 MB'tan küçüklere bakmadım."
        );
        let report = Report {
            groups: vec![twins(700 << 20, 3, &[r"filmler\a.mkv", "b.mkv"])],
            found: 4,
            spare: 3 << 30,
            missing: vec![r"E:\Yedek".into()],
            left_out: 2,
            partial: true,
            stopped: false,
        };
        assert_eq!(
            told(&report),
            "4 grup kopya buldum, birer tane kalsa en çok 3,0 GB yer açılır; en büyük payı 3 kopyayla \
             «a.mkv» alıyor. 1 MB'tan küçüklere bakmadım, «Yedek» klasörüne ulaşamadım, 2 öğe okunamadığı ya da o sırada \
             değiştiği için dışarıda kaldı, sınıra geldiğim için hepsine bakamadım."
        );
        let rows = rows(&report.groups);
        let texts: Vec<(&str, &str)> = rows
            .iter()
            .map(|(r, _)| (r.head.as_str(), r.path.as_str()))
            .collect();
        assert_eq!(
            texts,
            [
                (
                    "3 kopya, her biri 700 MB; ilk 2 tanesi",
                    r"Downloads\filmler\a.mkv"
                ),
                ("", r"Downloads\b.mkv"),
            ]
        );
        assert_eq!(human(1), "1 KB");
        assert_eq!(human(1 << 30), "1,0 GB");
    }

    #[test]
    fn a_search_that_was_ended_says_nothing_more() {
        let search = |id| SEARCH.set(Some((id, Arc::default())));
        voice::tests::shown();
        search(7);
        done(6, 1, Report::default());
        assert!(searching(), "another one's end");
        let stop = SEARCH.with_borrow(|s| s.as_ref().unwrap().1.clone());
        assert!(end(GAME_CAME) && stop.load(Ordering::Relaxed));
        assert!(!end(STOPPED), "nothing left to end");
        done(7, 1, Report::default());
        assert_eq!(FOUND.with_borrow(|f| f.line.clone()), GAME_CAME);
        assert!(voice::tests::shown().is_empty());
        search(8);
        forget();
        assert!(!searching() && FOUND.take().line.is_empty());
        search(9);
        done(9, 1, Report::default());
        assert!(FOUND.take().line.starts_with("Kopya dosya bulamadım"));
        search(10);
        let none = Report {
            missing: vec![r"E:\Yedek".into()],
            ..Report::default()
        };
        done(10, 1, none);
        let line = FOUND.take().line;
        assert_eq!(line, "Kopya aramadım: «Yedek» klasörüne ulaşamadım.");
        // A test starts none.
        let _ = begin(vec![PathBuf::from(r"C:\yok")]);
        assert!(!searching());
        assert_eq!(begin(Vec::new()), Err(paths::NO_ROOTS.into()));
    }
}
