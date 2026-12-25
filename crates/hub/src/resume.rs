//! "Lutheus'ta nerede kalmıştım?": where the work on a project stands, as [`nyx_bridge::repo`] reads
//! it. The project is one of those in the chosen folders or with an open agent, never a path from
//! speech. Only the user's own sentence starts it: it is no command of the rules, so no routine,
//! timer or model reaches it. What a repository says is private and others may have written it, so
//! the log, the memory and the models never get it.

use std::{
    any::Any,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use nyx_bridge::repo::{self, Git, Limit, Project};
use nyx_paths::Hit;
use nyx_voice::job;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::{agents, paths, voice::NEEDS_NAME};

/// The longest it all may take, and the most memory one call of Git gets.
const WAIT: Duration = Duration::from_secs(10);
const RAM: usize = 1 << 30;
/// The longest name looked for, in words; more is talk.
const MAX_NAME: usize = 4;
/// The most projects asked about at once; a pick takes no more.
const MAX_ASKED: usize = 3;

const NONE_KNOWN: &str = "Hiç proje bilmiyorum; Asistan sayfasından projelerinin klasörünü ekle.";
const NO_REPO: &str = "Bildiğim projelerin hiçbirinde git deposu yok.";
const UNKNOWN: &str = "Bu adda bir proje bilmiyorum; klasörü Asistan sayfasında ekli olmalı.";
const TOO_MANY: &str = "Bu ada çok proje uyuyor; tam adını söyle.";

/// The project asked about.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ask {
    /// The one worked on last.
    Last,
    Named {
        name: String,
        /// A project was named as one; else it may be about anything, "filmde nerede kalmıştım", and
        /// only a repository really called so is taken.
        sure: bool,
    },
    /// Picked from the ones Nyx asked about.
    Picked(PathBuf),
}

impl Ask {
    pub(crate) fn picked(hit: &Hit) -> Self {
        Self::Picked(hit.root.join(&hit.rel))
    }

    /// Whether a project is surely meant, whatever is in the chosen folders.
    pub(crate) fn sure(&self) -> bool {
        !matches!(self, Self::Named { sure: false, .. })
    }
}

/// What there is to know of the answer to a ticket besides its text.
#[derive(Debug, PartialEq)]
pub(crate) enum Note {
    /// The short of it, to be said.
    Aloud(String),
    /// The sentence is about no project.
    Pass,
    /// Nobody waited for it any more.
    Dropped,
}

/// The latest one, until [`note`] takes it.
static NOTE: Mutex<Option<(u64, Note)>> = Mutex::new(None);

/// Whether `text` asks where the work stands.
pub(crate) fn asked(text: &str) -> bool {
    ask(text).is_some()
}

/// Every word but the name, which ends as a place does, "lutheus'ta" or "lutheus projesinde", must belong to the question. "Nerede kalmıştık?" alone is about the talk.
pub(crate) fn ask(text: &str) -> Option<Ask> {
    const FILLER: &[&str] = &[
        "en", "son", "peki", "acaba", "hadi", "lutfen", "bana", "ben",
    ];
    const KIND: &[&str] = &[
        "proje",
        "projede",
        "projemde",
        "projesinde",
        "projelerde",
        "projelerimde",
        "repo",
        "repoda",
        "repomda",
        "reposunda",
    ];
    let folded = nyx_intent::fold(&text.replace(['\'', '’'], ""));
    let mut words: Vec<&str> = folded.split_whitespace().collect();
    if words.first() == Some(&"hey") {
        words.remove(0);
    }
    if words.first() == Some(&"nyx") {
        words.remove(0);
    }
    words.retain(|word| !FILLER.contains(word));
    let at = words.windows(2).position(|pair| {
        ["nerede", "nerde"].contains(&pair[0])
            && ["kalmistim", "kalmisim", "kalmistik"].contains(&pair[1])
    })?;
    let locative = |word: &str| {
        ["de", "da", "te", "ta"]
            .iter()
            .any(|end| word.ends_with(end))
    };
    let ours = words[at + 1] == "kalmistik";
    let named = match (&words[..at], &words[at + 2..]) {
        ([], []) => &[],
        // Neither "dün nerede kalmıştım" nor "nerede kalmıştım diye sorma".
        (name, []) | ([], name) if name.last().is_some_and(|w| locative(w)) => name,
        _ => return None,
    };
    let name: Vec<&str> = named
        .iter()
        .filter(|w| !KIND.contains(w))
        .copied()
        .collect();
    let sure = name.len() < named.len();
    // "Bu projede" is the one at hand.
    let this = sure && matches!(name.as_slice(), ["bu" | "su" | "o"]);
    if name.len() > MAX_NAME || ours && named.is_empty() {
        return None;
    }
    Some(if name.is_empty() || this {
        Ask::Last
    } else {
        Ask::Named {
            name: name.join(" "),
            sure,
        }
    })
}

/// Answers `ask` with what is shown; [`note`] has the rest for `ticket`. Several projects that fit
/// are an error whose text is the question, as in [`paths::run`]. Unless `called` by her name it is
/// only told that she needs it. Reads the disk and waits for Git until `stop` is set, so never on
/// the main thread.
pub(crate) fn run(
    ask: &Ask,
    ticket: u64,
    called: bool,
    stop: &AtomicBool,
) -> Result<String, String> {
    let limit = Limit {
        until: Instant::now() + WAIT,
        stop,
    };
    let roots: Vec<PathBuf> = paths::roots()
        .iter()
        .filter_map(|root| nyx_paths::unmoved(root).ok())
        .collect();
    let known = repo::projects(&roots, &agents::sessions(), limit);
    let result = answer(known, ask, ticket, called, limit);
    let (note, result) = match result {
        _ if stop.load(Ordering::Relaxed) => (Some(Note::Dropped), Ok(String::new())),
        Ok(Some((line, aloud))) => (Some(Note::Aloud(aloud)), Ok(line)),
        Ok(None) => (Some(Note::Pass), Ok(String::new())),
        Err(why) => (None, Err(why)),
    };
    let mut latest = NOTE.lock().unwrap_or_else(PoisonError::into_inner);
    // One that ends late takes nothing from a newer one.
    if latest.as_ref().is_none_or(|(newer, _)| *newer <= ticket) {
        *latest = note.map(|note| (ticket, note));
    }
    result
}

/// What is shown and what is said; `None` when `ask` is about none of the `known` projects.
fn answer(
    known: Result<Vec<Project>, String>,
    ask: &Ask,
    ticket: u64,
    called: bool,
    limit: Limit,
) -> Result<Option<(String, String)>, String> {
    let mut known = match known {
        Ok(known) => known,
        Err(_) if !ask.sure() => return Ok(None),
        Err(why) => return Err(why),
    };
    if !ask.sure() {
        known.retain(|project| project.touched.is_some());
    }
    let fit = chosen(&known, ask);
    if !ask.sure() && fit.as_ref().is_err_and(|why| why != TOO_MANY) {
        return Ok(None);
    }
    if !called {
        return Err(NEEDS_NAME.into());
    }
    match fit? {
        Fit::One(project) => told(project, std::env::var_os("PATH").as_deref(), limit).map(Some),
        Fit::Several(hits) => Err(paths::ask(ticket, paths::Choice::resuming(hits))),
    }
}

/// Where `project` stands by the Git in the folders of `path`: what is shown and what is said.
fn told(project: &Project, path: Option<&OsStr>, limit: Limit) -> Result<(String, String), String> {
    if project.touched.is_none() {
        return Err(format!("«{}» bir git deposu değil.", project.name()));
    }
    let git = Git {
        program: path.and_then(repo::program).ok_or(repo::NO_GIT)?,
        // The job ends what Git started as well.
        start: &|command| {
            job::spawn(command, CREATE_NO_WINDOW, RAM)
                .map(|(child, job)| (child, Box::new(job) as Box<dyn Any>))
                .map_err(|e| format!("Git başlatılamadı: {e}"))
        },
        limit,
    };
    let state = repo::look(&project.dir, &git)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs() as i64);
    Ok(repo::told(&project.name(), &state, now))
}

/// The [`Note`] on the answer to `ticket`, once.
pub(crate) fn note(ticket: u64) -> Option<Note> {
    NOTE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take_if(|(asked, _)| *asked == ticket)
        .map(|(_, note)| note)
}

#[derive(Debug, PartialEq)]
enum Fit<'a> {
    One(&'a Project),
    Several(Vec<Hit>),
}

/// The one of `known`, the last worked on first, that `ask` is about.
fn chosen<'a>(known: &'a [Project], ask: &Ask) -> Result<Fit<'a>, String> {
    if known.is_empty() {
        return Err(NONE_KNOWN.into());
    }
    let name = match ask {
        Ask::Last => {
            let last = known.iter().find(|p| p.touched.is_some());
            return last.map(Fit::One).ok_or_else(|| NO_REPO.into());
        }
        Ask::Picked(dir) => {
            let one = known.iter().find(|p| repo::same(&p.dir, dir));
            // The repository was picked, not one of its work trees.
            let of = known.iter().any(|p| repo::same(&p.main, dir));
            let one = if of { newest(known, dir) } else { one };
            return one.map(Fit::One).ok_or_else(|| UNKNOWN.into());
        }
        Ask::Named { name, .. } => name,
    };
    let fitting = |fits: fn(&Path, &str) -> bool| {
        let mut found: Vec<(&Path, &Project)> = Vec::new();
        for project in known {
            // The name of the repository is that of all its work trees: the last touched is meant.
            let one = if fits(&project.main, name) {
                newest(known, &project.main).map(|one| (project.main.as_path(), one))
            } else {
                fits(&project.dir, name).then_some((project.dir.as_path(), project))
            };
            found.extend(one.filter(|(at, _)| !found.iter().any(|(old, _)| repo::same(old, at))));
        }
        // One of its work trees is no other project beside the repository itself.
        let whole: Vec<PathBuf> = found.iter().map(|(at, _)| at.to_path_buf()).collect();
        found.retain(|(at, p)| {
            repo::same(at, &p.main) || !whole.iter().any(|main| repo::same(main, &p.main))
        });
        // A plain folder of that name is told of only when no repository has it.
        if found.iter().any(|(_, p)| p.touched.is_some()) {
            found.retain(|(_, p)| p.touched.is_some());
        }
        found
    };
    let mut found = fitting(whole);
    if found.is_empty() {
        found = fitting(partly);
    }
    match found.as_slice() {
        [] => Err(UNKNOWN.into()),
        [(_, one)] => Ok(Fit::One(one)),
        several if several.len() > MAX_ASKED => Err(TOO_MANY.into()),
        several => Ok(Fit::Several(
            several.iter().map(|(at, _)| hit(at)).collect(),
        )),
    }
}

/// The work tree of the repository made in `main` that Git changed last.
fn newest<'a>(known: &'a [Project], main: &Path) -> Option<&'a Project> {
    let mut trees = known.iter().filter(|p| repo::same(&p.main, main));
    let first = trees.next()?;
    Some(trees.fold(first, |new, tree| {
        if tree.touched > new.touched {
            tree
        } else {
            new
        }
    }))
}

/// `dir` with the folder it lies in, which tells two of one name apart.
fn hit(dir: &Path) -> Hit {
    Hit {
        root: dir.parent().unwrap_or(dir).to_owned(),
        rel: dir
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
    }
}

/// Whether `said` is the name of `dir`.
fn whole(dir: &Path, said: &str) -> bool {
    nyx_paths::named_root(&[dir.to_owned()], said).is_some()
}

/// Whether each word of `said` is one in the name of `dir`.
fn partly(dir: &Path, said: &str) -> bool {
    let name = nyx_intent::fold(&hit(dir).rel);
    said.split(' ')
        .all(|said| name.split(' ').any(|word| whole(Path::new(word), said)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_question_is_known_with_and_without_a_name() {
        for text in [
            "Nerede kalmıştım?",
            "Nyx, nerede kalmıştım",
            "en son nerde kalmıştım",
            "projede nerede kalmıştım",
            "Projede nerede kalmıştık?",
            "Bu projede nerede kalmıştım?",
            "nerede kalmıştık o projede",
        ] {
            assert_eq!(ask(text), Some(Ask::Last), "{text}");
        }
        for (text, name, sure) in [
            ("Lutheus'ta nerede kalmıştım?", "lutheusta", false),
            (
                "Hey Nyx, lantern core projesinde nerede kalmıştım",
                "lantern core",
                true,
            ),
            ("nerede kalmıştım lutheus’ta", "lutheusta", false),
            ("Nyx'te nerede kalmıştık?", "nyxte", false),
            ("report'ta nerede kalmıştım", "reportta", false),
            ("Bunda nerede kalmıştım", "bunda", false),
        ] {
            assert_eq!(ask(text), Some(named(name, sure)), "{text}");
        }
        for text in [
            "nerede kalmıştık",
            "nerede kaldın",
            "nerede",
            "kalmıştım",
            "otelde nerede kalmıştım geçen yaz",
            "dün akşam seninle konuşurken biz nerede kalmıştık",
            "nerede kalmıştım diye sorma",
            "dün nerede kalmıştım",
            "geçen yaz nerede kalmıştım",
        ] {
            assert_eq!(ask(text), None, "{text}");
        }
    }

    fn named(name: &str, sure: bool) -> Ask {
        Ask::Named {
            name: name.into(),
            sure,
        }
    }

    fn known(dirs: &[(&str, bool)]) -> Vec<Project> {
        let project = |(dir, repo): &(&str, bool)| Project {
            dir: PathBuf::from(dir),
            main: PathBuf::from(dir),
            touched: repo.then_some(UNIX_EPOCH),
        };
        dirs.iter().map(project).collect()
    }

    /// The names chosen from for `name`, or why there are none.
    fn fits(known: &[Project], name: &str) -> Result<Vec<String>, String> {
        chosen(known, &named(name, true)).map(|fit| match fit {
            Fit::One(one) => vec![one.name()],
            Fit::Several(hits) => hits.iter().map(Hit::label).collect(),
        })
    }

    #[test]
    fn a_name_finds_its_project_and_two_alike_are_asked_about() {
        let known = known(&[
            (r"C:\Projects\lutheus", true),
            (r"C:\Projects\lantern-core", true),
            (r"C:\Projects\lantern-web", true),
            (r"C:\Projects\musteri\app", true),
            (r"D:\Eski\app", true),
            (r"D:\Eski\notlar", false),
            (r"D:\Eski\lutheus", false),
        ]);
        let one = |name: &str| Ok(vec![name.to_owned()]);
        assert_eq!(fits(&known, "lutheusta"), one("lutheus"), "the repository");
        assert_eq!(fits(&known, "lantern webde"), one("lantern-web"));
        assert_eq!(fits(&known, "webde"), one("lantern-web"));
        assert_eq!(
            fits(&known, "lanternde").unwrap(),
            [r"Projects\lantern-core", r"Projects\lantern-web"]
        );
        assert_eq!(
            fits(&known, "appte").unwrap(),
            [r"musteri\app", r"Eski\app"]
        );
        assert_eq!(fits(&known, "notlarda"), one("notlar"));
        assert_eq!(fits(&known, "filmde"), Err(UNKNOWN.into()));
        // No path is taken from speech.
        for path in [r"c:\windows", "..", "projects"] {
            assert_eq!(fits(&known, path), Err(UNKNOWN.into()), "{path}");
        }
        let elsewhere = Ask::Picked(r"C:\Windows".into());
        assert_eq!(chosen(&known, &elsewhere), Err(UNKNOWN.into()));
        let hits = match chosen(&known, &named("app", true)) {
            Ok(Fit::Several(hits)) => hits,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            chosen(&known, &Ask::picked(&hits[1])),
            Ok(Fit::One(&known[4]))
        );
    }

    #[test]
    fn many_alike_or_none_at_all_is_said() {
        let many = known(&[("a-x", true), ("b-x", true), ("c-x", true), ("d-x", true)]);
        assert_eq!(fits(&many, "x"), Err(TOO_MANY.into()));
        assert_eq!(chosen(&[], &Ask::Last), Err(NONE_KNOWN.into()));
        assert_eq!(fits(&[], "x"), Err(NONE_KNOWN.into()));
        let plain = known(&[("notlar", false)]);
        assert_eq!(chosen(&plain, &Ask::Last), Err(NO_REPO.into()));
        let mixed = known(&[("notlar", false), ("yeni", true), ("eski", true)]);
        assert_eq!(chosen(&mixed, &Ask::Last), Ok(Fit::One(&mixed[1])));
    }

    #[test]
    fn a_project_is_told_by_the_git_there_is() {
        let dir = std::env::temp_dir().join(format!("nyx-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let project = |touched| Project {
            dir: dir.clone(),
            main: dir.clone(),
            touched,
        };
        let stop = AtomicBool::new(false);
        let limit = Limit {
            until: Instant::now() + WAIT,
            stop: &stop,
        };
        let path = std::env::var_os("PATH");
        let name = project(None).name();
        let why = told(&project(None), path.as_deref(), limit);
        assert_eq!(why, Err(format!("«{name}» bir git deposu değil.")));
        let repo = project(Some(UNIX_EPOCH));
        assert_eq!(
            told(&repo, Some(dir.as_os_str()), limit),
            Err(repo::NO_GIT.into())
        );
        let git = path
            .as_deref()
            .and_then(repo::program)
            .expect("this test needs Git");
        let made = std::process::Command::new(git)
            .args(["init", "-q", "-b", "ana"])
            .current_dir(&dir)
            .status();
        assert!(made.unwrap().success());
        let (line, aloud) = told(&repo, path.as_deref(), limit).unwrap();
        assert!(
            line.starts_with(&format!("{name} · ana · uzak dalı yok")),
            "{line}"
        );
        assert!(aloud.contains("Henüz commit yok."), "{aloud}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repository_s_name_means_the_work_tree_touched_last() {
        let tree = |dir: &str, main: &str, at: u64| Project {
            dir: dir.into(),
            main: main.into(),
            touched: Some(UNIX_EPOCH + Duration::from_secs(at)),
        };
        let known = [
            tree(r"C:\Projects\lutheus", r"C:\Projects\lutheus", 1),
            tree(r"D:\agac\lutheus-ses", r"C:\Projects\lutheus", 3),
            tree(r"D:\agac\deneme", r"C:\Projects\lutheus", 2),
            tree(r"C:\Projects\lantern", r"C:\Projects\lantern", 9),
            // Its repository is a bare one, which is no work tree.
            tree(r"C:\Projects\ana", r"C:\Depo\bifrost", 4),
        ];
        let one = |name: &str| match chosen(&known, &named(name, false)) {
            Ok(Fit::One(one)) => one.dir.to_str().unwrap().to_owned(),
            other => panic!("{name}: {other:?}"),
        };
        assert_eq!(one("lutheusta"), r"D:\agac\lutheus-ses");
        assert_eq!(one("denemede"), r"D:\agac\deneme", "named itself");
        assert_eq!(one("sesde"), r"D:\agac\lutheus-ses");
        assert_eq!(one("bifrostta"), r"C:\Projects\ana");
        let picked = |dir: &str| chosen(&known, &Ask::Picked(dir.into()));
        assert_eq!(picked(r"C:\Projects\lutheus"), Ok(Fit::One(&known[1])));
        assert_eq!(picked(r"D:\agac\deneme"), Ok(Fit::One(&known[2])));
        assert_eq!(picked(r"C:\Depo\bifrost"), Ok(Fit::One(&known[4])));
    }

    #[test]
    fn what_may_be_about_anything_is_answered_only_for_a_project_and_with_her_name() {
        let known = known(&[
            (r"C:\Projects\lutheus", true),
            (r"C:\Projects\film", false),
            (r"C:\Projects\dizi 1", false),
            (r"C:\Projects\dizi 2", false),
        ]);
        let stop = AtomicBool::new(false);
        let limit = Limit {
            until: Instant::now() + WAIT,
            stop: &stop,
        };
        let tell = |name: &str, sure: bool, called: bool| {
            answer(Ok(known.clone()), &named(name, sure), 1, called, limit)
        };
        for name in ["otelde", "kitapta", "dizide", "filmde", "konusmada"] {
            assert_eq!(tell(name, false, true), Ok(None), "{name}");
            assert_eq!(tell(name, false, false), Ok(None), "{name}");
        }
        assert_eq!(tell("otel", true, true), Err(UNKNOWN.into()));
        assert!(tell("film", true, true).unwrap_err().contains("git deposu"));
        assert_eq!(tell("lutheusta", false, false), Err(NEEDS_NAME.into()));
        // No such folder is there, so Git is what fails.
        let why = tell("lutheusta", false, true).unwrap_err();
        assert!(why != NEEDS_NAME && why != UNKNOWN, "{why}");
        // Nothing known, or not known in time.
        let ask = named("otelde", false);
        assert_eq!(answer(Ok(vec![]), &ask, 1, true, limit), Ok(None));
        assert_eq!(answer(Err("x".into()), &ask, 1, true, limit), Ok(None));
        let last = answer(Err("x".into()), &Ask::Last, 1, true, limit);
        assert_eq!(last, Err("x".into()));
    }

    #[test]
    fn a_look_nobody_waits_for_ends_without_a_word() {
        let stop = AtomicBool::new(true);
        assert_eq!(run(&Ask::Last, 987_654, true, &stop), Ok(String::new()));
        assert_eq!(note(987_654), Some(Note::Dropped));
        assert_eq!(note(987_654), None, "once");
        let newer = || Some((987_656, Note::Pass));
        *NOTE.lock().unwrap() = newer();
        assert_eq!(run(&Ask::Last, 987_655, true, &stop), Ok(String::new()));
        assert_eq!(note(987_656), Some(Note::Pass), "a newer one's is kept");
    }

    /// As if the thread had left `note` with the answer to `ticket`.
    #[cfg(feature = "fake-light")]
    pub(crate) fn leave(ticket: u64, note: Note) {
        *NOTE.lock().unwrap() = Some((ticket, note));
    }
}
