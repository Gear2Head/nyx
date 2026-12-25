//! "Sınav modu": walks through what was never tried on the real desktop, one item at a time, and
//! keeps the user's "geçti" or "kaldı" in `%LOCALAPPDATA%\GearTech\Nyx\exam.json`. Only the user's
//! own words or buttons move it; nothing of it is logged, remembered or handed to a model.

mod items;

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs, io,
    path::PathBuf,
    time::{Duration, Instant},
};

use nyx_light::ui::Exam;
use slint::{ModelRc, SharedString, VecModel};

use items::{ITEMS, Item};

/// `true` is "geçti". Ids no longer in the list are kept as they are.
type Answers = BTreeMap<String, bool>;

thread_local! {
    /// Until when it runs: a forgotten exam must not take a "geçti" said hours later.
    static RUNNING: Cell<Option<Instant>> = const { Cell::new(None) };
    /// The answer that can be taken back.
    static LAST: Cell<Option<&'static str>> = const { Cell::new(None) };
    /// Passed over until the next start.
    static SKIPPED: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    /// Why the last button did nothing, for the page.
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// How long it waits for the next answer.
const IDLE: Duration = Duration::from_secs(30 * 60);

fn running() -> bool {
    RUNNING.get().is_some_and(|until| Instant::now() < until)
}

const NOT_RUNNING: &str = "Sınav açık değil; \"sınav modu\" de.";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ask {
    Start,
    Failed,
    Pass,
    Fail,
    Skip,
    Undo,
    Stop,
}

/// Only whole sentences, as their words are common ones; the answers only while the exam runs.
fn parse(text: &str) -> Option<Ask> {
    let words: Vec<String> = text
        .split_whitespace()
        .take(8)
        .map(|w| nyx_intent::fold(w.trim_matches(|c: char| !c.is_alphanumeric())))
        .collect();
    let ask = match words.join(" ").as_str() {
        "sinav modu"
        | "sinav modunu ac"
        | "sinav modunu baslat"
        | "sinavi baslat"
        | "sinava basla"
        | "neleri hic denemedim"
        | "neleri denemedim" => Ask::Start,
        "sinavda neler kaldi" | "sinavdan kalanlar neler" | "sinavda kalanlar" => Ask::Failed,
        "sinavi bitir" | "sinavi durdur" | "sinav modunu kapat" | "sinavdan cik" => Ask::Stop,
        "sinavda geri al" | "sinav cevabini geri al" => Ask::Undo,
        answer if running() => match answer {
            "gecti" | "bu gecti" => Ask::Pass,
            "kaldi" | "bu kaldi" => Ask::Fail,
            "atla" | "bunu atla" => Ask::Skip,
            _ => return None,
        },
        _ => return None,
    };
    Some(ask)
}

/// Whether `text` is for the exam.
pub fn asked(text: &str) -> bool {
    parse(text).is_some()
}

/// Does what `text` asks and answers with the line for the island; `None` when it asks for
/// something else. It is shown and not spoken, as her voice would say the commands to try.
pub fn heard(text: &str) -> Option<Result<String, String>> {
    let ask = parse(text)?;
    let done = act(ask);
    // Unit tests have no window to open.
    #[cfg(not(test))]
    if matches!(ask, Ask::Start | Ask::Failed) && done.is_ok() {
        crate::shell::open(Some(crate::shell::SYSTEM_PAGE));
    }
    crate::shell::exam_changed();
    Some(done)
}

fn act(ask: Ask) -> Result<String, String> {
    NOTE.take();
    if ask == Ask::Stop {
        let was = running();
        RUNNING.set(None);
        return if was {
            Ok("Sınavı kapattım; cevapların kayıtlı.".into())
        } else {
            Err(NOT_RUNNING.into())
        };
    }
    let mut answers = load()?;
    match ask {
        Ask::Start => {
            if !running() {
                SKIPPED.take();
            }
            RUNNING.set(Some(Instant::now() + IDLE));
        }
        Ask::Failed => return Ok(failed_line(&answers)),
        Ask::Pass | Ask::Fail | Ask::Skip => {
            let item = current(&answers).filter(|_| running()).ok_or(NOT_RUNNING)?;
            RUNNING.set(Some(Instant::now() + IDLE));
            if ask == Ask::Skip {
                SKIPPED.with_borrow_mut(|s| s.push(item.id));
            } else {
                answers.insert(item.id.to_owned(), ask == Ask::Pass);
                save(&answers)?;
                LAST.set(Some(item.id));
            }
        }
        Ask::Undo => {
            let id = LAST.get().ok_or("Geri alınacak cevap yok.")?;
            answers.remove(id);
            save(&answers)?;
            LAST.set(None);
            SKIPPED.with_borrow_mut(|s| s.retain(|skipped| *skipped != id));
            if !running() {
                return Ok(format!("Son cevabı geri aldım. {}", summary(&answers)));
            }
        }
        Ask::Stop => unreachable!("answered above"),
    }
    Ok(match current(&answers) {
        Some(item) => format!(
            "Sınav {}. Dene: {} Beklenen: {}",
            place(item),
            item.task,
            item.expect
        ),
        None => {
            RUNNING.set(None);
            format!("Sınavda sorulacak madde kalmadı. {}", summary(&answers))
        }
    })
}

/// The first item neither answered nor skipped.
fn current(answers: &Answers) -> Option<&'static Item> {
    SKIPPED.with_borrow(|skipped| {
        ITEMS
            .iter()
            .find(|i| !answers.contains_key(i.id) && !skipped.contains(&i.id))
    })
}

fn place(item: &Item) -> String {
    let at = ITEMS.iter().position(|i| i.id == item.id).unwrap_or(0);
    format!("{}/{}", at + 1, ITEMS.len())
}

fn failed(answers: &Answers) -> impl Iterator<Item = &'static Item> {
    ITEMS.iter().filter(|i| answers.get(i.id) == Some(&false))
}

fn summary(answers: &Answers) -> String {
    let passed = ITEMS.iter().filter(|i| answers.get(i.id) == Some(&true));
    let (passed, failed) = (passed.count(), failed(answers).count());
    let open = ITEMS.len() - passed - failed;
    format!("{passed} geçti, {failed} kaldı, {open} denenmedi.")
}

fn failed_line(answers: &Answers) -> String {
    let tasks: Vec<&str> = failed(answers).map(|i| i.task).collect();
    match tasks.len() {
        0 => format!("Kalan madde yok. {}", summary(answers)),
        n => format!(
            "{n} madde kaldı, hepsi Sistem sayfasında. İlki: {}",
            tasks[0]
        ),
    }
}

/// Takes back the "kaldı" at `index` of the page's list, so that it is asked again.
fn retry(index: usize) -> Result<(), String> {
    let mut answers = load()?;
    let Some(item) = failed(&answers).nth(index) else {
        return Ok(());
    };
    answers.remove(item.id);
    SKIPPED.with_borrow_mut(|s| s.retain(|id| *id != item.id));
    save(&answers)
}

/// The answers so far. A file that is not such a record is set aside, never written over.
fn load() -> Result<Answers, String> {
    let fail = |e: io::Error| format!("Sınav kaydını okuyamadım: {e}");
    let path = file().map_err(fail)?;
    let bytes = match fs::read(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Answers::new()),
        read => read.map_err(fail)?,
    };
    serde_json::from_slice(&bytes).or_else(|_| {
        let mut bad = path.clone().into_os_string();
        bad.push(".bad");
        fs::rename(&path, bad).map_err(fail)?;
        Err("Sınav kaydı bozuktu; exam.json.bad adıyla sakladım. Yeniden dene.".into())
    })
}

fn save(answers: &Answers) -> Result<(), String> {
    let write = || {
        let bytes = serde_json::to_vec_pretty(answers)?;
        lantern_core::store::write_atomic(&file()?, &bytes)
    };
    write().map_err(|e: io::Error| format!("Cevabı kaydedemedim: {e}"))
}

#[cfg(not(test))]
fn file() -> io::Result<PathBuf> {
    let base = nyx_voice::local_app_data().map_err(|e| io::Error::other(e.to_string()))?;
    Ok(base.join(r"GearTech\Nyx\exam.json"))
}

#[cfg(test)]
use tests::file;

/// The page's buttons and what it shows.
pub fn bind(page: &Exam<'_>) {
    let button = |ask| {
        move || {
            if let Err(why) = act(ask) {
                NOTE.set(why);
            }
            crate::shell::exam_changed();
        }
    };
    let (start, stop) = (button(Ask::Start), button(Ask::Stop));
    page.on_start(start);
    page.on_stop(stop);
    page.on_undo(button(Ask::Undo));
    page.on_pass(button(Ask::Pass));
    page.on_fail(button(Ask::Fail));
    page.on_skip(button(Ask::Skip));
    page.on_retry(|index| {
        NOTE.set(
            usize::try_from(index)
                .map_or(Ok(()), retry)
                .err()
                .unwrap_or_default(),
        );
        crate::shell::exam_changed();
    });
    fill(page);
}

pub fn fill(page: &Exam<'_>) {
    let mut note = NOTE.with_borrow(String::clone);
    let answers = load().unwrap_or_else(|why| {
        note = why;
        Answers::new()
    });
    let item = current(&answers).filter(|_| running());
    page.set_running(item.is_some());
    page.set_line(
        match item {
            Some(item) => format!("Madde {}. {}", place(item), summary(&answers)),
            None => summary(&answers),
        }
        .into(),
    );
    page.set_task(item.map_or("", |i| i.task).into());
    page.set_expect(item.map_or("", |i| i.expect).into());
    page.set_note(note.into());
    let rows: Vec<SharedString> = failed(&answers).map(|i| i.task.into()).collect();
    page.set_failed(ModelRc::new(VecModel::from(rows)));
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// The file of the running test; no test ever meets the user's own.
        static FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    pub(super) fn file() -> io::Result<PathBuf> {
        FILE.with_borrow(Clone::clone)
            .ok_or_else(|| io::Error::other("no file in this test"))
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-exam-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        FILE.set(Some(dir.join("exam.json")));
        RUNNING.set(None);
        LAST.set(None);
        dir
    }

    #[test]
    fn the_list_has_unique_ids_and_no_empty_text() {
        let mut ids: Vec<&str> = ITEMS.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ITEMS.len());
        for item in ITEMS {
            assert!(!item.id.is_empty() && !item.task.is_empty() && !item.expect.is_empty());
        }
    }

    #[test]
    fn answers_are_words_of_the_exam_only_while_it_runs() {
        RUNNING.set(None);
        for text in ["geçti", "kaldı", "atla"] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert_eq!(parse("Sınav modu."), Some(Ask::Start));
        assert_eq!(parse("neleri hiç denemedim?"), Some(Ask::Start));
        assert_eq!(parse("sınavda kopya var mı"), None);
        assert_eq!(parse("sınav modu nedir"), None);
        RUNNING.set(Some(Instant::now() + IDLE));
        assert_eq!(parse("Geçti."), Some(Ask::Pass));
        assert_eq!(parse("kaldı"), Some(Ask::Fail));
        assert_eq!(parse("atla"), Some(Ask::Skip));
        assert_eq!(parse("maç kaç kaç kaldı"), None);
        // Left alone too long, it is over.
        RUNNING.set(Some(Instant::now()));
        assert_eq!(parse("geçti"), None);
        RUNNING.set(None);
    }

    #[test]
    fn answers_stay_and_the_next_run_asks_only_the_open_ones() {
        let dir = folder("run");
        assert!(act(Ask::Start).unwrap().contains(ITEMS[0].task));
        assert!(act(Ask::Pass).unwrap().contains(ITEMS[1].task));
        assert!(act(Ask::Fail).unwrap().contains(ITEMS[2].task));
        assert!(act(Ask::Skip).unwrap().contains(ITEMS[3].task));
        act(Ask::Stop).unwrap();
        assert!(act(Ask::Pass).is_err());
        // The skipped one comes back first.
        assert!(act(Ask::Start).unwrap().contains(ITEMS[2].task));
        assert!(act(Ask::Failed).unwrap().contains(ITEMS[1].task));
        retry(0).unwrap();
        assert!(act(Ask::Start).unwrap().contains(ITEMS[1].task));
        for _ in 1..ITEMS.len() {
            act(Ask::Pass).unwrap();
        }
        assert!(!running());
        assert_eq!(current(&load().unwrap()).map(|i| i.id), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_broken_record_is_set_aside_and_a_failed_write_is_told() {
        let dir = folder("broken");
        fs::write(dir.join("exam.json"), "{half").unwrap();
        assert!(act(Ask::Start).is_err());
        assert!(dir.join("exam.json.bad").exists());
        act(Ask::Start).unwrap();
        // A folder in the file's place cannot be read or written.
        fs::create_dir(dir.join("exam.json")).unwrap();
        assert!(act(Ask::Pass).is_err());
        RUNNING.set(None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_last_answer_can_be_taken_back_once() {
        let dir = folder("undo");
        act(Ask::Start).unwrap();
        act(Ask::Pass).unwrap();
        assert!(act(Ask::Undo).unwrap().contains(ITEMS[0].task));
        assert!(load().unwrap().is_empty());
        assert!(act(Ask::Undo).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
