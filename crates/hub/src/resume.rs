//! "Lutheus'ta nerede kalmıştım?": where the work on a project stands, as [`nyx_bridge::repo`] reads
//! it. The project is one of those in the chosen folders or with an open agent, never a path from
//! speech. Only the user's own sentence starts it: it is no command of the rules, so no routine,
//! timer or model reaches it. What a repository says is private and others may have written it, so
//! the log, the memory and the models never get it.

use std::{
    any::Any,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use nyx_bridge::repo::{self, Git, Project};
use nyx_paths::Hit;
use nyx_voice::job;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::{agents, paths};

/// The longest one call of Git may take, and the most memory it gets.
const WAIT: Duration = Duration::from_secs(8);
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
    Named(String),
    /// Picked from the ones Nyx asked about.
    Picked(PathBuf),
}

impl Ask {
    pub(crate) fn picked(hit: &Hit) -> Self {
        Self::Picked(hit.root.join(&hit.rel))
    }
}

/// What is said of the answer to a ticket, until [`aloud`] takes it.
static ALOUD: Mutex<Option<(u64, String)>> = Mutex::new(None);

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
    if name.len() > MAX_NAME || ours && named.is_empty() {
        return None;
    }
    Some(if name.is_empty() {
        Ask::Last
    } else {
        Ask::Named(name.join(" "))
    })
}

/// Answers `ask` with what is shown; [`aloud`] has the short of it for `ticket`. Several projects
/// that fit are an error whose text is the question, as in [`paths::run`]. Reads the disk and waits
/// for Git, so never on the main thread.
pub(crate) fn run(ask: &Ask, ticket: u64) -> Result<String, String> {
    let roots: Vec<PathBuf> = paths::roots()
        .iter()
        .filter_map(|root| nyx_paths::unmoved(root).ok())
        .collect();
    let known = repo::projects(&roots, &agents::sessions());
    let project = match chosen(&known, ask)? {
        Fit::One(project) => project,
        Fit::Several(hits) => return Err(paths::ask(ticket, paths::Choice::resuming(hits))),
    };
    let (line, aloud) = told(project, std::env::var_os("PATH").as_deref())?;
    *ALOUD.lock().unwrap_or_else(PoisonError::into_inner) = Some((ticket, aloud));
    Ok(line)
}

/// Where `project` stands by the Git in the folders of `path`: what is shown and what is said.
fn told(project: &Project, path: Option<&OsStr>) -> Result<(String, String), String> {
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
        wait: WAIT,
    };
    let state = repo::look(&project.dir, &git)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs() as i64);
    Ok(repo::told(&project.name(), &state, now))
}

/// What to say of the answer to `ticket`, once.
pub(crate) fn aloud(ticket: u64) -> Option<String> {
    ALOUD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take_if(|(asked, _)| *asked == ticket)
        .map(|(_, aloud)| aloud)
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
            let one = known.iter().find(|p| p.dir == *dir);
            return one.map(Fit::One).ok_or_else(|| UNKNOWN.into());
        }
        Ask::Named(name) => name,
    };
    let fitting = |fits: fn(&Path, &str) -> bool| {
        let mut found: Vec<&Project> = known.iter().filter(|p| fits(&p.dir, name)).collect();
        // A plain folder of that name is told of only when no repository has it.
        if found.iter().any(|p| p.touched.is_some()) {
            found.retain(|p| p.touched.is_some());
        }
        found
    };
    let mut found = fitting(whole);
    if found.is_empty() {
        found = fitting(partly);
    }
    match found.as_slice() {
        [] => Err(UNKNOWN.into()),
        [one] => Ok(Fit::One(one)),
        several if several.len() > MAX_ASKED => Err(TOO_MANY.into()),
        several => Ok(Fit::Several(several.iter().map(|p| hit(&p.dir)).collect())),
    }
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
        ] {
            assert_eq!(ask(text), Some(Ask::Last), "{text}");
        }
        for (text, name) in [
            ("Lutheus'ta nerede kalmıştım?", "lutheusta"),
            (
                "Hey Nyx, lantern core projesinde nerede kalmıştım",
                "lantern core",
            ),
            ("nerede kalmıştım lutheus’ta", "lutheusta"),
            ("Nyx'te nerede kalmıştık?", "nyxte"),
            ("report'ta nerede kalmıştım", "reportta"),
        ] {
            assert_eq!(ask(text), Some(Ask::Named(name.into())), "{text}");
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

    fn known(dirs: &[(&str, bool)]) -> Vec<Project> {
        let project = |(dir, repo): &(&str, bool)| Project {
            dir: PathBuf::from(dir),
            touched: repo.then_some(UNIX_EPOCH),
        };
        dirs.iter().map(project).collect()
    }

    /// The names chosen from for `name`, or why there are none.
    fn fits(known: &[Project], name: &str) -> Result<Vec<String>, String> {
        chosen(known, &Ask::Named(name.into())).map(|fit| match fit {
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
        let hits = match chosen(&known, &Ask::Named("app".into())) {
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
            touched,
        };
        let path = std::env::var_os("PATH");
        let name = project(None).name();
        let why = told(&project(None), path.as_deref());
        assert_eq!(why, Err(format!("«{name}» bir git deposu değil.")));
        let repo = project(Some(UNIX_EPOCH));
        assert_eq!(told(&repo, Some(dir.as_os_str())), Err(repo::NO_GIT.into()));
        let git = path
            .as_deref()
            .and_then(repo::program)
            .expect("this test needs Git");
        let made = std::process::Command::new(git)
            .args(["init", "-q", "-b", "ana"])
            .current_dir(&dir)
            .status();
        assert!(made.unwrap().success());
        let (line, aloud) = told(&repo, path.as_deref()).unwrap();
        assert!(
            line.starts_with(&format!("{name} · ana · uzak dalı yok")),
            "{line}"
        );
        assert!(aloud.contains("Henüz commit yok."), "{aloud}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// As if the thread had answered `ticket`.
    #[cfg(feature = "fake-light")]
    pub(crate) fn answer(ticket: u64, aloud: &str) {
        *ALOUD.lock().unwrap() = Some((ticket, aloud.to_owned()));
    }
}
