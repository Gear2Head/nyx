//! Spoken file commands: opening a file or folder of the folders the user chose, and making a
//! new one there. The names come from speech or a model and are untrusted; [`nyx_paths`] finds
//! and checks every path, and a name that fits several entries is asked about, never guessed.
//! The index is built and read on the threads commands run on, never on the main thread.

use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, MutexGuard, PoisonError, atomic::AtomicBool},
};

use nyx_paths::{Finder, Found, Hit, MAX_ROOTS, New, Opened, Want};

use crate::{command::Action, extract};

pub(crate) const NO_ROOTS: &str = "Dosya komutları için Ayarlar'dan bir klasör ekle.";
/// The longest path Explorer opens, with its end mark.
const MAX_PATH: usize = 260;
const NOT_CHOSEN: &str = "Bu klasör artık ekli değil.";
/// Said when nothing was found in folders too big to read whole.
const PARTLY: &str = "Klasör çok büyük, yalnızca bir kısmını arayabildim; bulamadım.";
/// What a task hears instead of the question.
const UNSURE_STEP: &str = "birden çok yer uyuyor; dosya_bul ile bakıp yerini tam yaz";

/// The folders the user chose; none until then.
static ROOTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// The index with the choice it was built for. Held while it is built, so never locked on the
/// main thread.
static FINDER: Mutex<Option<(Vec<PathBuf>, Finder)>> = Mutex::new(None);
/// The question the last command ended with, until [`choice`] takes it.
static ASKED: Mutex<Option<(u64, Choice)>> = Mutex::new(None);

/// What Nyx made in this run, the last one last.
static MADE: Mutex<Vec<Hit>> = Mutex::new(Vec::new());
const MAX_MADE: usize = 16;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a file command does.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Open(String, Want),
    /// A new folder, or an empty file, described with its place.
    Create {
        said: String,
        folder: bool,
    },
    /// The candidate the user picked, for what was asked about.
    Picked(Hit, Then),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    Open,
    Create {
        name: String,
        folder: bool,
    },
    /// Tell what it says, word by word or in short; [`crate::document`] does it, not [`run`].
    Read {
        aloud: bool,
    },
    /// Tell where the work on it stands; [`crate::resume`] does it.
    Resume,
}

/// Candidates to ask the user about.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    hits: Vec<Hit>,
    then: Then,
    /// Installed programs asked about in place of files.
    programs: Vec<nyx_apps::App>,
}

impl Choice {
    #[cfg(test)]
    pub fn sample() -> Self {
        let hit = |rel: &str| Hit {
            root: r"C:\\Projects".into(),
            rel: rel.into(),
        };
        Self {
            hits: vec![hit("a.css"), hit("b.css")],
            then: Then::Open,
            programs: Vec::new(),
        }
    }

    /// The question which of `hits` is to be read.
    pub fn reading(hits: Vec<Hit>, aloud: bool) -> Self {
        Self {
            hits,
            then: Then::Read { aloud },
            programs: Vec::new(),
        }
    }

    /// The question which of `hits`, all projects, is meant.
    pub fn resuming(hits: Vec<Hit>) -> Self {
        Self {
            hits,
            then: Then::Resume,
            programs: Vec::new(),
        }
    }

    /// The question which of `programs` is to be opened.
    pub fn programs(programs: Vec<nyx_apps::App>) -> Self {
        Self {
            hits: Vec::new(),
            then: Then::Open,
            programs,
        }
    }

    pub fn question(&self) -> String {
        let names: Vec<String> = self
            .hits
            .iter()
            .map(Hit::label)
            .chain(self.programs.iter().map(|app| app.name().to_owned()))
            .map(|name| format!("«{name}»"))
            .collect();
        match names.as_slice() {
            [one] => format!("Bunu mu dedin: {one}?"),
            many => format!("Hangisi: {}?", many.join(", ")),
        }
    }

    /// What to do after the `answer`, or `None` when it names no single candidate.
    pub fn pick(&self, answer: &str) -> Option<Wish> {
        let hit = &self.hits[nyx_paths::pick(answer, &self.hits)?];
        Some(Wish::Picked(hit.clone(), self.then.clone()))
    }

    /// The program the `answer` names, when programs were asked about.
    pub fn program(&self, answer: &str) -> Option<nyx_apps::App> {
        nyx_apps::pick(answer, &self.programs).map(|at| self.programs[at].clone())
    }
}

pub fn roots() -> Vec<PathBuf> {
    lock(&ROOTS).clone()
}

/// Uses `roots` from now on; the next command builds their index. The old one and its watch end
/// now, on a thread, as a command may still be building it.
pub fn set_roots(roots: Vec<PathBuf>) {
    *lock(&ROOTS) = roots;
    // Without the thread the next command ends it.
    let _ = std::thread::Builder::new()
        .name("nyx-paths".into())
        .spawn(|| {
            let mut finder = lock(&FINDER);
            let now = self::roots();
            finder.take_if(|(built, _)| *built != now);
        });
}

/// `roots` with the folder `text` names, or why it cannot be one.
pub fn with_root(mut roots: Vec<PathBuf>, text: &str) -> Result<Vec<PathBuf>, String> {
    let root = nyx_paths::check_root(text)?;
    if roots.contains(&root) {
        return Err("Bu klasör zaten ekli.".into());
    }
    if roots.len() >= MAX_ROOTS {
        return Err(format!("En çok {MAX_ROOTS} klasör eklenebilir."));
    }
    roots.push(root);
    Ok(roots)
}

/// `text` with a misheard "klasör" mended, for reading it as a file command.
pub fn mended(text: &str) -> Option<String> {
    nyx_paths::repair(text, &roots())
}

/// Endings an order's verb may take; "oluşturduğum" and "oluşturdun" tell of the past.
const IMPERATIVE: &[&str] = &[
    "",
    "in",
    "un",
    "iniz",
    "unuz",
    "yin",
    "sana",
    "sene",
    "saniza",
    "senize",
    "r",
    "ar",
    "er",
    "ir",
    "ur",
    "armisin",
    "ermisin",
    "irmisin",
    "urmusun",
    "abilir",
    "ebilir",
    "yabilir",
    "yebilir",
    "alim",
    "elim",
    "yalim",
    "yelim",
    "ayim",
    "eyim",
    "mani",
    "meni",
    "manizi",
    "menizi",
    "man",
    "men",
    "mak",
    "mek",
    "iver",
    "uver",
    "yiver",
    "iverir",
    "uverir",
    "yiverir",
    "arsin",
    "ersin",
    "irsin",
    "ursun",
    "abilirsin",
    "ebilirsin",
    "yabilirsin",
    "yebilirsin",
    "maniz",
    "meniz",
    "sak",
    "sek",
    "ip",
    "up",
    "yip",
];
const OPENS: &[&str] = &[
    "ac", "goster", "getir", "git", "gid", "gir", "gec", "gor", "bak",
];
const CREATES: &[&str] = &["olustur", "yarat", "yap", "ekle", "hazirla", "kur", "koy"];

/// Whether the user's own sentence orders what `action` does to a file or folder: a model's
/// answer alone never makes or opens one. Any other action passes.
pub fn ordered(text: &str, action: &Action) -> bool {
    let Action::Path(wish) = action else {
        return true;
    };
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded.split(' ').collect();
    let orders = |verbs: &[&str]| {
        words.iter().any(|w| {
            verbs.iter().any(|v| {
                w.strip_prefix(v)
                    .is_some_and(|end| IMPERATIVE.contains(&end))
            })
        })
    };
    // "açmanı istemiyorum" ends the verb like an order.
    if words
        .iter()
        .any(|w| w.starts_with("istemiy") || w.starts_with("istemed"))
    {
        return false;
    }
    match wish {
        Wish::Open(..) => orders(OPENS),
        // "aç" makes something only as in "adında klasör aç".
        Wish::Create { .. } => {
            // "dosyasını aç", "yeni klasörü aç" and "bir aç" open what is there.
            let existing = words.windows(2).any(|pair| {
                pair[1]
                    .strip_prefix("ac")
                    .is_some_and(|end| IMPERATIVE.contains(&end))
                    && (["bir", "daha"].contains(&pair[0])
                        || ["yi", "ni", "nu", "ru"]
                            .iter()
                            .any(|e| pair[0].ends_with(e)))
            });
            orders(CREATES)
                || (!existing
                    && orders(&["ac"])
                    && words.iter().any(|w| {
                        ["adinda", "adli", "isimli", "isminde", "diye", "yeni", "bir"].contains(w)
                    }))
        }
        Wish::Picked(..) => true,
    }
}

/// What the table makes of a mended sentence, when that is a file command.
fn table(text: &str) -> Option<Wish> {
    thread_local! {
        static TABLE: nyx_intent::Intents = nyx_intent::Intents::builtin();
    }
    let found = TABLE.with(|t| t.match_text(text))?;
    match crate::command::action(&found) {
        Ok(Action::Path(wish)) => Some(wish),
        _ => None,
    }
}

/// The command a transcript the table missed stands for, when it opens something "inside"
/// something ("src içindeki dashboard css'i aç"), something just made, or says "klasör" wrong.
pub fn heard(text: &str) -> Option<Wish> {
    if roots().is_empty() {
        return None;
    }
    let mended = mended(text);
    if let Some(wish) = mended.as_deref().and_then(table) {
        let action = Action::Path(wish.clone());
        return ordered(text, &action).then_some(wish);
    }
    let folded = nyx_intent::fold(mended.as_deref().unwrap_or(text));
    let words: Vec<&str> = folded.split(' ').collect();
    let (last, said) = words.split_last()?;
    let inside = said.iter().any(|w| {
        w.starts_with("icindeki") || w.starts_with("altindaki") || w.starts_with("klasorundeki")
    });
    let opens = ["ac", "acar", "acsana", "goster", "acarmisin"].contains(last)
        || folded.ends_with(" acar misin");
    let kind = said.iter().rev().take(2).find_map(|w| match *w {
        w if w.starts_with("dosya") => Some(Want::File),
        w if w.starts_with("klasor")
            && !w.starts_with("klasorunde")
            && !w.starts_with("klasorunda") =>
        {
            Some(Want::Folder)
        }
        _ => None,
    });
    let made = said
        .iter()
        .any(|w| w.starts_with("olusturdu") || w.starts_with("olusturul"));
    let meant = inside || (kind.is_some() && (mended.is_some() || made));
    let said = folded
        .trim_end_matches(" misin")
        .rsplit_once(' ')
        .map(|(said, _)| said.to_owned())?;
    (meant && opens).then(|| Wish::Open(said, kind.unwrap_or(Want::Any)))
}

/// Does `wish` and answers with what Nyx says. A name that fits several entries is an error
/// whose text is the question; [`choice`] then has the candidates for `ticket`. A task's step
/// gets no name from the disk back, as others may have written it and only `dosya_bul` is read
/// as such. Reads the disk, so never on the main thread.
pub fn run(wish: Wish, ticket: u64) -> Result<String, String> {
    let step = crate::plan::is_step(ticket);
    let label = |hit: &Hit| if step { "…".to_owned() } else { hit.label() };
    let unsure = |hits, then| {
        if step {
            return Err(UNSURE_STEP.into());
        }
        let programs = Vec::new();
        Err(ask(
            ticket,
            Choice {
                hits,
                then,
                programs,
            },
        ))
    };
    match wish {
        Wish::Open(said, want) => {
            let (partial, found) = with_finder(|f| {
                let mine = lock(&MADE);
                let found = match f.just_made(&said, want, &mine) {
                    Some(found) => found.map(Found::One),
                    None => Ok(f.find(&said, want)),
                };
                (f.partial(), found)
            })?;
            match found.map_err(|why| missing(partial, why))? {
                Found::Nothing => Err(missing(partial, &not_there(&said))),
                Found::One(hit) => finish(&hit, Then::Open, &label(&hit)),
                Found::Unsure(hits) => unsure(hits, Then::Open),
            }
        }
        Wish::Create { said, folder } => {
            let (partial, New { place, name }) =
                with_finder(|f| (f.partial(), f.place(&said, folder)))?;
            if name.is_empty() {
                return Err("Adını da söyle: «masaüstünde raporlar klasörü oluştur» gibi.".into());
            }
            let then = Then::Create { name, folder };
            match place {
                Found::Nothing => Err(missing(
                    partial,
                    "Söylediğin yer eklediğin klasörlerde yok.",
                )),
                Found::One(hit) => finish(&hit, then, &label(&hit)),
                Found::Unsure(hits) => unsure(hits, then),
            }
        }
        Wish::Picked(hit, then) => {
            still_chosen(&hit)?;
            finish(&hit, then, &label(&hit))
        }
    }
}

pub fn not_there(said: &str) -> String {
    format!("«{}» eklediğin klasörlerde yok.", nyx_paths::subject(said))
}

/// The folder may have been removed in the settings while a question was open.
fn still_chosen(hit: &Hit) -> Result<(), String> {
    if with_finder(|f| f.has(&hit.root))? {
        Ok(())
    } else {
        Err(NOT_CHOSEN.into())
    }
}

/// The file `said` names, for [`read`]; see [`Finder::find_text`] for `sure`. Reads the disk, so
/// never on the main thread.
pub fn text_file(said: &str, sure: bool) -> Result<Found, String> {
    let (partial, found) = with_finder(|f| {
        let mine = lock(&MADE);
        let made = sure.then(|| f.just_made(said, Want::File, &mine)).flatten();
        let found = match made {
            Some(found) => found.map(Found::One),
            None => Ok(f.find_text(said, sure)),
        };
        (f.partial(), found)
    })?;
    match found {
        Ok(Found::Nothing) if partial => Err(PARTLY.into()),
        found => found.map_err(|why| missing(partial, why)),
    }
}

/// What `hit` says, or why it cannot be read; `cancel` gives a document up. Reads the disk, so
/// never on the main thread.
pub fn read(hit: &Hit, cancel: &AtomicBool) -> Result<nyx_paths::Text, String> {
    still_chosen(hit)?;
    nyx_paths::read(hit, |kind, bytes| extract::text(kind, bytes, cancel))
}

/// Opens the folder `hit` lies in, if its chosen folder still is one. Reads the disk, so never on
/// the main thread.
pub fn show_folder(hit: &Hit) -> Result<(), String> {
    if !roots()
        .iter()
        .any(|root| nyx_kubra::root::inside(root, &hit.root))
    {
        return Err(NOT_CHOSEN.into());
    }
    // The folder alone, as the file's own path may be longer than Windows takes here.
    let folder = Hit {
        root: hit.root.clone(),
        rel: hit
            .rel
            .rsplit_once('\\')
            .map_or("", |(folder, _)| folder)
            .to_owned(),
    };
    let long = folder.root.join(&folder.rel);
    if long.to_string_lossy().encode_utf16().count() >= MAX_PATH {
        return Err("Bu klasörün yolu Gezgin için çok uzun; açamadım.".into());
    }
    let (Opened::Entry(path) | Opened::Folder(path)) = nyx_paths::open(&folder)?;
    explore(&path)
}

/// Keeps `choice` for the end of the command of `ticket`, whose failure is the question.
pub fn ask(ticket: u64, choice: Choice) -> String {
    let question = choice.question();
    *lock(&ASKED) = Some((ticket, choice));
    question
}

/// The candidates the command of `ticket` ended with, once.
pub fn choice(ticket: u64) -> Option<Choice> {
    lock(&ASKED)
        .take_if(|(asked, _)| *asked == ticket)
        .map(|(_, choice)| choice)
}

/// The paths that fit `said` best, for the planner; names only, from the chosen folder on.
pub fn look_up(said: &str) -> Result<String, String> {
    let (partial, found) = with_finder(|f| (f.partial(), f.find(said, Want::Any)))?;
    Ok(match found {
        Found::Nothing => missing(partial, "Böyle bir dosya ya da klasör yok."),
        Found::One(hit) => hit.label(),
        Found::Unsure(hits) => hits.iter().map(Hit::label).collect::<Vec<_>>().join("; "),
    })
}

/// `why` nothing was found, unless not all was looked through.
fn missing(partial: bool, why: &str) -> String {
    if partial { PARTLY } else { why }.to_owned()
}

fn with_finder<R>(f: impl FnOnce(&Finder) -> R) -> Result<R, String> {
    let roots = roots();
    let mut finder = lock(&FINDER);
    if roots.is_empty() {
        *finder = None;
        return Err(NO_ROOTS.into());
    }
    match finder.as_mut() {
        Some((built, finder)) if *built == roots => finder.refresh(),
        _ => *finder = Some((roots.clone(), Finder::new(&roots))),
    }
    let (_, finder) = finder.as_ref().ok_or(NO_ROOTS)?;
    Ok(f(finder))
}

/// Does `then` with `hit`, which the answer calls `label`.
fn finish(hit: &Hit, then: Then, label: &str) -> Result<String, String> {
    match then {
        Then::Open => match nyx_paths::open(hit)? {
            Opened::Entry(path) => explore(&path).map(|()| format!("«{label}» açılıyor.")),
            Opened::Folder(path) => {
                explore(&path).map(|()| format!("«{label}» sesle açılmaz, klasörünü açıyorum."))
            }
        },
        Then::Create { name, folder } => {
            let path = nyx_paths::create(hit, &name, folder)?;
            remember(&hit.root, &path);
            Ok(format!("«{label}\\{name}» oluşturuldu."))
        }
        Then::Read { .. } | Then::Resume => Err("Bu dosyayı okuyamadım.".into()),
    }
}

fn remember(root: &Path, path: &Path) {
    let Some(rel) = path.strip_prefix(root).ok().and_then(Path::to_str) else {
        return;
    };
    let mut made = lock(&MADE);
    if made.len() >= MAX_MADE {
        made.remove(0);
    }
    made.push(Hit {
        root: root.to_owned(),
        rel: rel.to_owned(),
    });
}

/// Hands a checked path to Explorer, which opens a file in its own app. Explorer's exit code
/// says nothing, so only a failed start is known.
#[cfg(not(test))]
fn explore(path: &Path) -> Result<(), String> {
    let explorer = std::env::var_os("SystemRoot")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join("explorer.exe");
    explorer_command(&explorer, path)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Açılamadı: {e}"))
}

#[cfg(test)]
fn explore(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// Explorer splits an unquoted argument at commas, which Rust leaves unquoted; a Windows path
/// never holds a quote, so quoting it is safe.
fn explorer_command(explorer: &Path, path: &Path) -> Command {
    let mut command = Command::new(explorer);
    let mut quoted = std::ffi::OsString::from("\"");
    quoted.push(path);
    quoted.push("\"");
    command.raw_arg(quoted);
    command
}

/// The action for a table match or a checked model answer.
pub fn action(intent: &str, said: String) -> Option<Action> {
    Some(Action::Path(match intent {
        "file.open" => Wish::Open(said, Want::File),
        "folder.open" => Wish::Open(said, Want::Folder),
        "folder.create" => Wish::Create { said, folder: true },
        "file.create" => Wish::Create {
            said,
            folder: false,
        },
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_cut_index_blames_the_folder_s_size() {
        assert_eq!(missing(false, "yok"), "yok");
        assert_eq!(missing(true, "yok"), PARTLY);
    }

    /// One test, as the folders are one choice for the whole program.
    #[test]
    fn file_commands_run_only_in_the_chosen_folders_and_ask_when_unsure() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(r"..\..\target\paths-tests")
            .join(format!("hub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for name in ["dashboard.css", "dashboard.tsx"] {
            std::fs::write(dir.join("src").join(name), "x").unwrap();
        }
        let open = |said: &str| Wish::Open(said.into(), Want::Any);
        let make = |said: &str, folder| Wish::Create {
            said: said.into(),
            folder,
        };
        assert_eq!(
            roots(),
            Vec::<PathBuf>::new(),
            "none until the user adds one"
        );
        assert_eq!(run(open("src"), 1), Err(NO_ROOTS.into()));
        assert_eq!(run(make("a", true), 1), Err(NO_ROOTS.into()));
        assert_eq!(heard("src içindeki dashboard css aç"), None);

        let text = dir.canonicalize().unwrap();
        let text = text.to_string_lossy();
        let text = text.trim_start_matches(r"\\?\");
        let chosen = with_root(Vec::new(), text).unwrap();
        assert!(with_root(chosen.clone(), text).is_err(), "twice");
        assert!(with_root(chosen.clone(), r"C:\Windows").is_err());
        set_roots(chosen);

        let opened = run(open("src içindeki dashboard css"), 1).unwrap();
        assert!(opened.contains(r"src\dashboard.css"), "{opened}");
        assert_eq!(choice(1), None);
        let question = run(open("dashboard"), 7).unwrap_err();
        assert_eq!(choice(6), None, "another command's question");
        let asked = choice(7).unwrap();
        assert_eq!(asked.question(), question);
        assert_eq!(choice(7), None, "asked once");
        assert_eq!(asked.pick("bilmem"), None);
        let picked = asked.pick("css olan").unwrap();
        assert!(run(picked.clone(), 8).unwrap().contains("dashboard.css"));

        // A task's step reads no name from the disk, and leaves no question behind.
        let step = 1 << 62;
        assert_eq!(
            run(open("src içindeki dashboard css"), step),
            Ok("«…» açılıyor.".into())
        );
        assert_eq!(run(open("dashboard"), step), Err(UNSURE_STEP.into()));
        assert_eq!(choice(step), None);

        assert!(run(make("src içinde notlar md", false), 2).is_ok());
        assert!(dir.join(r"src\notlar.md").is_file());
        assert!(run(make("src içinde notlar md", false), 2).is_err());
        assert!(run(make("src içinde kur exe", false), 2).is_err());
        assert!(run(make(r"..\kaçak", true), 2).is_err());
        assert!(!dir.with_file_name("kaçak").exists());
        assert!(run(make("yeni", true), 2).is_err(), "no name was said");
        assert!(
            look_up("dashboard css")
                .unwrap()
                .ends_with(r"src\dashboard.css")
        );

        let wish = |said: &str, want| Some(Wish::Open(said.into(), want));
        assert_eq!(
            heard("src içindeki dashboard css'i aç"),
            wish("src icindeki dashboard css", Want::Any)
        );
        assert_eq!(
            heard("kök klasöründeki src klasörünü açar mısın?"),
            wish("kok klasorundeki src klasorunu", Want::Folder)
        );
        assert_eq!(heard("odadaki ışığı aç"), None);
        assert_eq!(heard("src içindeki dashboard css'i sil"), None);

        let folder_of = |name: &str| Hit {
            root: roots()[0].clone(),
            rel: format!(r"src\{name}"),
        };
        assert_eq!(show_folder(&folder_of("dashboard.css")), Ok(()));
        let mut top = folder_of("");
        top.rel = "kökte.bin".into();
        assert_eq!(show_folder(&top), Ok(()));
        // Only the file's path is too long, then its folder's as well.
        assert_eq!(show_folder(&folder_of(&"u".repeat(255))), Ok(()));
        let deep = format!(r"{}\a.bin", vec!["u".repeat(60); 5].join(r"\"));
        assert!(
            show_folder(&folder_of(&deep))
                .unwrap_err()
                .contains("çok uzun")
        );
        let gone = Hit {
            root: r"C:\yok".into(),
            rel: "a.bin".into(),
        };
        assert_eq!(show_folder(&gone), Err(NOT_CHOSEN.into()));

        reported_commands(&dir);
        read_aloud(&dir);

        assert!(lock(&FINDER).is_some());
        set_roots(Vec::new());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while lock(&FINDER).is_some() {
            assert!(std::time::Instant::now() < until, "the index was kept");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(run(picked, 9).is_err(), "the folder was removed meanwhile");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the rules make of `text` before any model is asked, as in the app.
    fn by_rule(text: &str) -> Option<Action> {
        match crate::voice::rules(text).1 {
            Some(Ok((action, _))) => Some(action),
            _ => heard(text).map(Action::Path),
        }
    }

    /// The sentences of the command log that were read wrong, on a chosen folder "Projects".
    fn reported_commands(dir: &Path) {
        let root = dir.join("Projects");
        std::fs::create_dir_all(root.join("cluster")).unwrap();
        std::fs::write(root.join("not.txt"), "x").unwrap();
        set_roots(vec![
            nyx_paths::check_root(&root.to_string_lossy()).unwrap(),
        ]);
        let done = |action: Option<Action>| match action {
            Some(Action::Path(wish)) => run(wish, 20),
            other => panic!("{other:?}"),
        };
        let model = |text: &str, intent: &str, slot: &str| {
            crate::guess::checked(intent, slot, &Default::default())
                .filter(|action| crate::guess::fits(text, action))
        };
        let opens = |name: &str| Ok(format!("«{name}» açılıyor."));

        let row1 = "NYX senden istediğim dosya açabilir misin? Projects Classroom Projects \
                    Classroom açmanı istiyorum.";
        assert_eq!(
            done(model(row1, "file.open", "Projects Classroom")),
            opens("Projects")
        );
        for said in [
            "Projects klasörünü aç",
            "Projects Classroom aç",
            "Projects klaserini aç",
        ] {
            assert_eq!(done(by_rule(said)), opens("Projects"), "{said}");
        }
        assert_eq!(
            done(by_rule("sistem klasörünü aç.")),
            Err("«sistem» eklediğin klasörlerde yok.".into())
        );
        assert_eq!(
            done(by_rule("cluster klasörünü aç")),
            opens(r"Projects\cluster")
        );

        let row3 = "Dosya klaser neyse.";
        let row6 = "Az önce Projects Cluster'ın oluşturduğum dosya";
        for (said, slot) in [(row3, "dosya klaser"), (row6, "Projects Cluster dosya")] {
            assert_eq!(by_rule(said), None, "{said}");
            assert_eq!(model(said, "file.create", slot), None, "{said}");
            let create = action("file.create", slot.into()).unwrap();
            assert!(
                !ordered(said, &create),
                "the cloud's and the planner's answer: {said}"
            );
        }

        // The newest on disk, then what Nyx made herself.
        let row4 = "Oluşturduğun kız dosya aç.";
        let row5 = "Az önce oluşturdun dosyayı aç.";
        let row7 = "Project Closor'unda oluşturulmuş az önce oluşturduğum TXT dosyasını aç.";
        assert_eq!(done(by_rule(row7)), opens(r"Projects\not.txt"));
        let made = Wish::Create {
            said: "rapor md".into(),
            folder: false,
        };
        assert!(run(made, 20).is_ok());
        for said in [row4, row5] {
            assert_eq!(done(by_rule(said)), opens(r"Projects\rapor.md"), "{said}");
        }
        assert_eq!(
            done(by_rule(row7)),
            opens(r"Projects\not.txt"),
            "a txt was asked"
        );
        assert_eq!(
            done(by_rule("az önce oluşturduğun klasörü aç")),
            opens(r"Projects\cluster")
        );

        for said in ["oluşturduğun planı anlat", "Google Classroom'u aç"] {
            assert!(!matches!(by_rule(said), Some(Action::Path(_))), "{said}");
            assert_eq!(model(said, "folder.open", "Google"), None, "{said}");
        }
        for (said, intent, ok) in [
            (
                "masaüstünde raporlar adında klasör aç",
                "folder.create",
                true,
            ),
            ("notlar diye bir dosya yap", "file.create", true),
            ("src içine notlar md ekler misin", "file.create", true),
            ("oluşturulan dosyayı aç", "file.create", false),
            ("notlar dosyasını aç", "file.create", false),
            ("notlar dosyası nerede", "file.open", false),
        ] {
            let action = action(intent, "notlar".into()).unwrap();
            assert_eq!(ordered(said, &action), ok, "{said}");
        }
        let chosen = with_root(Vec::new(), &dir.to_string_lossy()).unwrap();
        set_roots(chosen);
    }

    /// What is asked of the files of a chosen folder "Defter"; here for its folders, as above.
    fn read_aloud(dir: &Path) {
        let root = dir.join("Defter");
        std::fs::create_dir_all(root.join("eski")).unwrap();
        let long = "Bütçe konuşuldu, karar yarına kaldı. ".repeat(40);
        for (name, text) in [
            ("notlar.txt", "Süt al.\nIşığı kapat, buluta gönder.\n"),
            ("toplantı notları.md", long.as_str()),
            ("plan.txt", "Yarın taşınıyoruz."),
            (r"eski\plan.md", "Dün taşındık."),
            ("tablo.xlsx", "x"),
            ("boş.txt", ""),
            ("sözleşme.txt", "Eski sözleşme."),
            ("bozuk.pdf", "x"),
        ] {
            std::fs::write(root.join(name), text).unwrap();
        }
        std::fs::write(root.join("sözleşme.pdf"), extract::tests::PDF).unwrap();
        std::fs::write(root.join("dev.log"), "satır satır kayıt\n".repeat(9000)).unwrap();
        set_roots(vec![
            nyx_paths::check_root(&root.to_string_lossy()).unwrap(),
        ]);
        crate::voice::tests::a_file_is_told_on_this_pc_alone(&root);
        crate::voice::tests::a_routine_goes_before_a_question_about_a_file();
        let chosen = with_root(Vec::new(), &dir.to_string_lossy()).unwrap();
        set_roots(chosen);
    }

    #[test]
    fn only_an_order_opens_or_makes() {
        let open = action("file.open", "notlar".into()).unwrap();
        let create = action("file.create", "notlar".into()).unwrap();
        for said in [
            "notlar dosyasını açarsın",
            "notlar dosyasını açabilirsin",
            "notlar dosyasını açsanıza",
            "notlar dosyasını açıverir misin",
            "notlar dosyasını açmanız lazım",
        ] {
            assert!(ordered(said, &open), "{said}");
        }
        for said in [
            "notlar klasörü oluşturup aç",
            "notlar diye bir dosya koy",
            "yeni bir klasör açar mısın",
        ] {
            assert!(ordered(said, &create), "{said}");
        }
        for said in [
            "notlar dosyasını açma",
            "notlar dosyasını açmanı istemiyorum",
        ] {
            assert!(!ordered(said, &open), "{said}");
        }
        for said in [
            "yeni oluşturduğun dosyayı aç",
            "notlar dosyasını bir aç",
            "yeni klasörü aç",
        ] {
            assert!(!ordered(said, &create), "{said}");
        }
    }

    #[test]
    fn explorer_gets_one_quoted_path() {
        let command = explorer_command(Path::new("explorer.exe"), Path::new(r"C:\a, b\c,d"));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, [r#""C:\a, b\c,d""#]);
    }
}
