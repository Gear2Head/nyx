//! Spoken file commands: opening a file or folder of the folders the user chose, and making a
//! new one there. The names come from speech or a model and are untrusted; [`nyx_paths`] finds
//! and checks every path, and a name that fits several entries is asked about, never guessed.
//! The index is built and read on the threads commands run on, never on the main thread.

use std::{
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, MutexGuard, PoisonError},
};

use nyx_paths::{Finder, Found, Hit, MAX_ROOTS, New, Opened, Want};

use crate::command::Action;

const NO_ROOTS: &str = "Dosya komutları için Ayarlar'dan bir klasör ekle.";
/// What a task hears instead of the question.
const UNSURE_STEP: &str = "birden çok yer uyuyor; dosya_bul ile bakıp yerini tam yaz";

/// The folders the user chose; none until then.
static ROOTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// The index with the choice it was built for. Held while it is built, so never locked on the
/// main thread.
static FINDER: Mutex<Option<(Vec<PathBuf>, Finder)>> = Mutex::new(None);
/// The question the last command ended with, until [`choice`] takes it.
static ASKED: Mutex<Option<(u64, Choice)>> = Mutex::new(None);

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
    Create { name: String, folder: bool },
}

/// Candidates to ask the user about.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    hits: Vec<Hit>,
    then: Then,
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
        }
    }

    pub fn question(&self) -> String {
        let names: Vec<String> = self
            .hits
            .iter()
            .map(|hit| format!("«{}»", hit.label()))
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

/// The command a transcript the table missed stands for, when it opens something "inside"
/// something: "src içindeki dashboard css'i aç".
pub fn heard(text: &str) -> Option<Wish> {
    if roots().is_empty() {
        return None;
    }
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded.split(' ').collect();
    let (last, said) = words.split_last()?;
    let inside = said.iter().any(|w| {
        w.starts_with("icindeki") || w.starts_with("altindaki") || w.starts_with("klasorundeki")
    });
    let opens = ["ac", "acar", "acsana", "goster", "acarmisin"].contains(last)
        || folded.ends_with(" acar misin");
    let kind = said.iter().rev().take(2).find_map(|w| match *w {
        w if w.starts_with("dosya") => Some(Want::File),
        w if w.starts_with("klasorun") && !w.starts_with("klasorunde") => Some(Want::Folder),
        _ => None,
    });
    let said = folded
        .trim_end_matches(" misin")
        .rsplit_once(' ')
        .map(|(said, _)| said.to_owned())?;
    (inside && opens).then(|| Wish::Open(said, kind.unwrap_or(Want::Any)))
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
        let choice = Choice { hits, then };
        let question = choice.question();
        *lock(&ASKED) = Some((ticket, choice));
        Err(question)
    };
    match wish {
        Wish::Open(said, want) => match with_finder(|f| f.find(&said, want))? {
            Found::Nothing => Err(format!("«{said}» eklediğin klasörlerde yok.")),
            Found::One(hit) => finish(&hit, Then::Open, &label(&hit)),
            Found::Unsure(hits) => unsure(hits, Then::Open),
        },
        Wish::Create { said, folder } => {
            let New { place, name } = with_finder(|f| f.place(&said, folder))?;
            if name.is_empty() {
                return Err("Adını da söyle: «masaüstünde raporlar klasörü oluştur» gibi.".into());
            }
            let then = Then::Create { name, folder };
            match place {
                Found::Nothing => Err("Söylediğin yer eklediğin klasörlerde yok.".into()),
                Found::One(hit) => finish(&hit, then, &label(&hit)),
                Found::Unsure(hits) => unsure(hits, then),
            }
        }
        Wish::Picked(hit, then) => {
            // The folder may have been removed in the settings while the question was open.
            if !with_finder(|f| f.has(&hit.root))? {
                return Err("Bu klasör artık ekli değil.".into());
            }
            finish(&hit, then, &label(&hit))
        }
    }
}

/// The candidates the command of `ticket` ended with, once.
pub fn choice(ticket: u64) -> Option<Choice> {
    lock(&ASKED)
        .take_if(|(asked, _)| *asked == ticket)
        .map(|(_, choice)| choice)
}

/// The paths that fit `said` best, for the planner; names only, from the chosen folder on.
pub fn look_up(said: &str) -> Result<String, String> {
    Ok(match with_finder(|f| f.find(said, Want::Any))? {
        Found::Nothing => "Böyle bir dosya ya da klasör yok.".to_owned(),
        Found::One(hit) => hit.label(),
        Found::Unsure(hits) => hits.iter().map(Hit::label).collect::<Vec<_>>().join("; "),
    })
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
            nyx_paths::create(hit, &name, folder).map(|_| format!("«{label}\\{name}» oluşturuldu."))
        }
    }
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

        assert!(lock(&FINDER).is_some());
        set_roots(Vec::new());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while lock(&FINDER).is_some() {
            assert!(std::time::Instant::now() < until, "the index was kept");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(run(picked, 9).is_err(), "the folder was removed meanwhile");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explorer_gets_one_quoted_path() {
        let command = explorer_command(Path::new("explorer.exe"), Path::new(r"C:\a, b\c,d"));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, [r#""C:\a, b\c,d""#]);
    }
}
