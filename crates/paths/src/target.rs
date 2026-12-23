//! What may be done with an entry: open it, or make a folder or file in it. Every path is made
//! real and checked against its chosen folder again right before use, as the index may be old.

use std::{
    fs,
    io::ErrorKind,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use nyx_kubra::root::{confine, inside, names, plain, real_root, recheck};

use crate::{Hit, unmoved};

/// Files that open in their own app. Anything whose app could run what is in it, a script, a
/// web page or a program, is left out and only shown in its folder; so are `xml`, which opens in
/// the browser and may hold a script, and `jsx`, which Adobe's apps run.
const OPENABLE: &[&str] = &[
    "txt", "md", "log", "csv", "json", "toml", "yaml", "yml", "ini", "css", "scss", "less", "rs",
    "ts", "tsx", "sql", "slint", "c", "h", "cpp", "hpp", "cs", "java", "kt", "go", "pdf", "docx",
    "xlsx", "pptx", "odt", "ods", "png", "jpg", "jpeg", "gif", "webp", "bmp", "mp3", "wav", "flac",
    "ogg", "m4a", "mp4", "mkv", "webm", "mov",
];
/// Files that are valid when empty and never run on a double click.
const CREATABLE: &[&str] = &[
    "txt", "md", "log", "csv", "json", "toml", "yaml", "yml", "css", "scss", "less", "rs", "ts",
    "tsx", "jsx", "sql",
];
/// Extensions a new file is refused for when they are said without a dot; any other word is
/// part of the name.
const RUNS: &[&str] = &[
    "exe", "bat", "cmd", "com", "ps1", "vbs", "js", "jse", "wsf", "hta", "msi", "scr", "lnk",
    "url", "reg", "py", "sh", "jar", "dll", "html", "htm", "svg",
];
/// The longest new name, in characters.
const MAX_NAME: usize = 100;

/// What Explorer is to be given.
#[derive(Debug, PartialEq, Eq)]
pub enum Opened {
    /// The entry itself.
    Entry(PathBuf),
    /// The folder of a file that does not open by voice.
    Folder(PathBuf),
}

/// The path to open for `hit`.
pub fn open(hit: &Hit) -> Result<Opened, String> {
    unmoved(&hit.root)?;
    // Links are resolved here, so the real file's extension counts, not the link's.
    let path = confine(&hit.root, &hit.rel)?;
    if path.is_dir() || listed(&path, OPENABLE) {
        return plain(&path).map(Opened::Entry);
    }
    let folder = path.parent().ok_or("Bu yol kabul edilmez.")?;
    plain(folder).map(Opened::Folder)
}

/// Makes a folder or an empty file called `name` in `parent` and answers its path. `name` may
/// hold folders to make on the way ("a/b"); nothing that exists is touched.
pub fn create(parent: &Hit, name: &str, folder: bool) -> Result<PathBuf, String> {
    let failed = |e: std::io::Error| match e.kind() {
        ErrorKind::AlreadyExists => format!("«{name}» zaten var, dokunmadım."),
        _ => format!("Oluşturamadım: {e}"),
    };
    let parts = names(name)?;
    let Some((last, before)) = parts.split_last() else {
        return Err("Bir ad söyle.".into());
    };
    if name.chars().count() > MAX_NAME {
        return Err("Bu ad çok uzun.".into());
    }
    // Hidden names such as ".ssh" and ".git" are settings of other programs.
    if parts.iter().any(|part| part.starts_with('.')) {
        return Err("Gizli dosya ya da klasör oluşturmam.".into());
    }
    if !folder && !listed(Path::new(last), CREATABLE) {
        return Err("Bu türde dosya oluşturmam.".into());
    }
    unmoved(&parent.root)?;
    let root = real_root(&parent.root)?;
    let mut at = confine(&parent.root, &parent.rel)?;
    let mut _held = hold(&parent.root, &at)?;
    for part in before {
        at.push(part);
        // One at a time, so a link on the way is resolved before anything is made behind it.
        fs::create_dir_all(&at).map_err(failed)?;
        at = fs::canonicalize(&at).map_err(failed)?;
        if !inside(&root, &at) {
            return Err("Kök klasörün dışına çıkılamaz.".into());
        }
        _held = hold(&parent.root, &at)?;
    }
    at.push(last);
    // Both fail on anything that exists, also when it appears just now.
    if folder {
        fs::create_dir(&at).map_err(failed)?;
    } else {
        fs::File::create_new(&at).map_err(failed)?;
    }
    recheck(&parent.root, &at)?;
    plain(&at)
}

/// [`held`] for the folder something is made in.
fn hold(root: &Path, dir: &Path) -> Result<fs::File, String> {
    held(root, dir, "Oluşturamadım")
}

/// Keeps the real entry `path` inside `root` where it is until the answer is dropped: neither it
/// nor a folder above it can be renamed, removed or swapped for a link between check and use.
/// `failed` begins what is said when it cannot be opened.
pub(crate) fn held(root: &Path, path: &Path, failed: &str) -> Result<fs::File, String> {
    const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_WRITE)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|e| format!("{failed}: {e}"))?;
    recheck(root, path)?;
    Ok(held)
}

/// Whether `word` is a file extension that may be opened or made.
pub(crate) fn known(word: &str) -> bool {
    OPENABLE.iter().chain(CREATABLE).any(|e| *e == word)
}

pub(crate) fn listed(path: &Path, list: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| list.iter().any(|l| e.eq_ignore_ascii_case(l)))
}

/// A spoken file name with its extension: "notlar nokta md" and "notlar md" are `notlar.md`, a
/// name without one is a text file.
pub(crate) fn file_name(words: &[&str]) -> String {
    if let [name @ .., ext] = words
        && !name.is_empty()
        && CREATABLE
            .iter()
            .chain(RUNS)
            .any(|e| ext.eq_ignore_ascii_case(e))
    {
        return format!("{}.{ext}", name.join(" "));
    }
    let name = words.join(" ");
    if name.contains('.') {
        name
    } else {
        format!("{name}.txt")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Temp, junction};

    fn hit(root: &Path, rel: &str) -> Hit {
        Hit {
            root: root.to_owned(),
            rel: rel.to_owned(),
        }
    }

    #[test]
    fn documents_open_and_programs_only_show_their_folder() {
        let temp = Temp::new("open");
        let root = temp.root(
            "kök",
            &["src/app.css", "src/kur.exe", "src/a.js", "src/b.html"],
        );
        let src = root.join("src");
        assert_eq!(open(&hit(&root, "src")), Ok(Opened::Entry(src.clone())));
        assert_eq!(
            open(&hit(&root, r"src\app.css")),
            Ok(Opened::Entry(src.join("app.css")))
        );
        for runs in ["kur.exe", "a.js", "b.html"] {
            assert_eq!(
                open(&hit(&root, &format!(r"src\{runs}"))),
                Ok(Opened::Folder(src.clone())),
                "{runs}"
            );
        }
        assert!(open(&hit(&root, r"src\yok.css")).is_err());
    }

    #[test]
    fn nothing_outside_the_root_is_opened_or_made() {
        let temp = Temp::new("escape");
        let outside = temp.root("dış", &["sır.txt"]);
        let root = temp.root("kök", &["src/"]);
        junction(&root.join("bağ"), &outside);
        for rel in [
            "..",
            r"..\dış\sır.txt",
            r"src\..\..\dış",
            "bağ",
            r"bağ\sır.txt",
            r"C:\Windows",
            r"\\server\share",
            r"\\?\C:\Windows",
            r"\\.\PhysicalDrive0",
        ] {
            assert!(open(&hit(&root, rel)).is_err(), "{rel}");
            assert!(create(&hit(&root, rel), "yeni", true).is_err(), "{rel}");
        }
        let top = hit(&root, "");
        for name in [
            "",
            "..",
            r"..\dış\yeni",
            "../yeni",
            r"bağ\yeni",
            r"C:\yeni",
            "C:yeni",
            r"\yeni",
            r"\\server\share\yeni",
            r"\\?\C:\yeni",
            r"\\.\pipe\yeni",
            "NUL",
            "con",
            "com1",
            "yeni.",
            "a:b",
            "a\u{0}b",
            ".ssh",
            r"src\.git",
        ] {
            assert!(create(&top, name, true).is_err(), "{name:?} as a folder");
            let file = format!("{name}.txt");
            if !["", "yeni.", ".."].contains(&name) {
                assert!(create(&top, &file, false).is_err(), "{file:?} as a file");
            }
        }
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
        // A root that is no root any more, such as one swapped for a system folder.
        let system = std::env::var("SystemRoot").unwrap();
        assert!(open(&hit(Path::new(&system), "")).is_err());
        assert!(create(&hit(Path::new(&system), ""), "yeni", true).is_err());
    }

    #[test]
    fn new_entries_never_touch_old_ones_and_never_run() {
        let temp = Temp::new("create");
        let root = temp.root("kök", &["not.txt", "src/"]);
        let top = hit(&root, "");
        assert_eq!(create(&top, "rapor", true), Ok(root.join("rapor")));
        assert!(root.join("rapor").is_dir());
        assert_eq!(
            create(&hit(&root, "src"), "a/b/c", true),
            Ok(root.join(r"src\a\b\c"))
        );
        assert_eq!(create(&top, "plan.md", false), Ok(root.join("plan.md")));
        for (name, folder) in [
            ("not.txt", false),
            ("NOT.TXT", false),
            ("not.txt", true),
            ("src", true),
            ("rapor", true),
        ] {
            let why = create(&top, name, folder).unwrap_err();
            assert!(why.contains("zaten var"), "{name}: {why}");
        }
        assert_eq!(fs::read_to_string(root.join("not.txt")).unwrap(), "x");
        for bad in [
            "a.exe",
            "a.BAT",
            "a.ps1",
            "a.js",
            "a.txt.lnk",
            "a.html",
            "a",
        ] {
            assert!(create(&top, bad, false).is_err(), "{bad}");
        }
        // A refused file leaves no folder behind, and a file is no folder on the way.
        assert!(create(&top, "x/y/a.exe", false).is_err() && !root.join("x").exists());
        assert!(create(&top, "not.txt/a", true).is_err());
        assert!(create(&top, &"a".repeat(MAX_NAME + 1), true).is_err());
    }

    #[test]
    fn a_spoken_file_name_gets_its_extension() {
        assert_eq!(file_name(&["notlar", "md"]), "notlar.md");
        assert_eq!(file_name(&["notlar.md"]), "notlar.md");
        assert_eq!(
            file_name(&["alışveriş", "listesi"]),
            "alışveriş listesi.txt"
        );
        assert_eq!(
            file_name(&["kur", "exe"]),
            "kur.exe",
            "refused, not renamed"
        );
        assert_eq!(file_name(&["md"]), "md.txt");
    }

    #[test]
    fn more_ways_out_of_the_root_are_closed() {
        let temp = Temp::new("ways-out");
        let outside = temp.root("dış", &["sır.txt"]);
        let root = temp.root("kök", &["not.txt", "kur.exe", "Uzun Klasör Adı/"]);
        let top = hit(&root, "");
        for name in [
            "a.txt:evil.exe",
            "a.txt::$DATA",
            "a.exe:b.txt",
            "C:foo.txt",
            "NUL.txt",
            "con.tar.txt",
            "AUX .txt",
            "COM¹.txt",
            "CONOUT$.txt",
            "a.exe.",
            "a.exe ",
            "a./b.txt",
            "a /b.txt",
            "//?/C:/yeni.txt",
            "//./NUL",
            r"\??\C:\yeni.txt",
            "\u{202e}txt.exe",
            "a.tхt",
            "a.txt\u{202e}exe",
        ] {
            assert!(create(&top, name, false).is_err(), "{name:?}");
        }
        // Look-alike dots and slashes are letters to Windows: the entry stays inside.
        for name in ["․․", "．．", "．．／dış", "..․", "…"] {
            if let Ok(made) = create(&top, name, true) {
                assert_eq!(
                    made.canonicalize().unwrap().parent(),
                    root.canonicalize().ok().as_deref()
                );
            }
        }
        // A Turkish I is another letter, not another case, so nothing is taken for the root.
        assert!(!inside(Path::new(r"C:\kIz"), Path::new(r"C:\kız\a")));
        assert!(!inside(Path::new(r"C:\kök"), Path::new(r"C:\kök2\a")));
        // A short name leads to its long one, or nowhere.
        if let Ok(made) = create(&top, "UZUNKL~1/a", true) {
            assert!(made.starts_with(&root), "{made:?}");
        }
        // A link made after the index was built, also as the entry itself.
        let old = Hit {
            root: root.clone(),
            rel: "sonra".into(),
        };
        fs::create_dir(root.join("sonra")).unwrap();
        fs::remove_dir(root.join("sonra")).unwrap();
        junction(&root.join("sonra"), &outside);
        assert!(open(&old).is_err());
        assert!(create(&old, "a", true).is_err());
        assert!(create(&top, "sonra/a", true).is_err());
        assert!(create(&top, "sonra", true).is_err());
        // A dangling link is an entry too: nothing is made where it points.
        let gone = outside.join("yok");
        fs::create_dir(&gone).unwrap();
        junction(&root.join("boş"), &gone);
        fs::remove_dir(&gone).unwrap();
        assert!(create(&top, "boş", true).is_err());
        assert!(create(&top, "boş/a", true).is_err());
        // Links to files need a right the tests may not have.
        if std::os::windows::fs::symlink_file(root.join("kur.exe"), root.join("masum.txt")).is_ok()
        {
            assert_eq!(
                open(&hit(&root, "masum.txt")),
                Ok(Opened::Folder(root.clone()))
            );
            std::os::windows::fs::symlink_file(outside.join("yeni.txt"), root.join("yeni.txt"))
                .unwrap();
            assert!(create(&top, "yeni.txt", false).is_err());
        }
        // Longer than Windows takes without its long form.
        let mut at = top.clone();
        for _ in 0..4 {
            let name = "u".repeat(60);
            create(&at, &name, true).unwrap();
            at.rel = if at.rel.is_empty() {
                name
            } else {
                format!("{}\\{name}", at.rel)
            };
        }
        let deep = create(&at, "a.txt", false);
        assert!(deep.as_ref().is_err() || deep.unwrap().starts_with(&root));
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    }

    #[test]
    fn a_root_swapped_for_a_link_is_no_root() {
        let temp = Temp::new("swapped-root");
        let outside = temp.root("dış", &["sır.txt"]);
        let root = temp.root("kök", &["sır.txt"]);
        fs::remove_dir_all(&root).unwrap();
        junction(&root, &outside);
        assert!(open(&hit(&root, "sır.txt")).is_err());
        assert!(create(&hit(&root, ""), "a", true).is_err());
        let finder = crate::Finder::new(std::slice::from_ref(&root));
        assert_eq!(finder.find("sır", crate::Want::Any), crate::Found::Nothing);
        // The same folder in other letters of case is still it.
        let lower = PathBuf::from(outside.to_string_lossy().to_ascii_lowercase());
        assert_eq!(crate::unmoved(&lower), Ok(outside));
    }

    #[test]
    fn what_a_browser_or_a_script_host_runs_only_shows_its_folder() {
        let temp = Temp::new("runs");
        let bad = [
            "exe",
            "bat",
            "cmd",
            "com",
            "ps1",
            "psm1",
            "vbs",
            "vbe",
            "js",
            "jse",
            "wsf",
            "wsh",
            "lnk",
            "url",
            "scr",
            "msi",
            "hta",
            "jar",
            "py",
            "pyw",
            "pif",
            "cpl",
            "msc",
            "reg",
            "chm",
            "html",
            "svg",
            "xml",
            "jsx",
            "appref-ms",
            "docm",
            "xlsm",
            "settingcontent-ms",
        ];
        let files: Vec<String> = bad.iter().map(|e| format!("rapor.txt.{e}")).collect();
        let root = temp.root("kök", &files.iter().map(String::as_str).collect::<Vec<_>>());
        for file in &files {
            assert_eq!(
                open(&hit(&root, file)),
                Ok(Opened::Folder(root.clone())),
                "{file}"
            );
        }
    }

    #[test]
    fn a_held_folder_cannot_be_swapped() {
        let temp = Temp::new("held");
        let root = temp.root("kök", &["a/b/"]);
        let real = root.canonicalize().unwrap();
        let held = hold(&root, &real.join(r"a\b")).unwrap();
        for part in [r"a\b", "a"] {
            assert!(
                fs::rename(root.join(part), root.join("x")).is_err(),
                "{part}"
            );
        }
        assert!(fs::remove_dir(root.join(r"a\b")).is_err());
        fs::File::create_new(root.join(r"a\b\c.txt")).unwrap();
        drop(held);
        fs::rename(root.join("a"), root.join("x")).unwrap();
        assert!(hold(&root, &real.join("a")).is_err(), "gone");
    }
}
