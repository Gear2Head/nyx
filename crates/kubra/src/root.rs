//! The root folder Kübra works in, and the checks that keep every path inside it: only plain
//! names, no `..`, drive, UNC, device or stream path, and the real path after links and junctions
//! must still be inside the real root.

use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
};

/// Longest Windows path, as said or as a model may give it.
const MAX_REL: usize = 260;
/// How deep below the root a spoken name is looked for, and how many entries are read.
const FIND_DEPTH: usize = 2;
const FIND_ENTRIES: usize = 2_000;
/// How deep and how wide the root's default folder is looked for.
const LOCATE_DEPTH: usize = 3;
const LOCATE_DIRS: usize = 20_000;
const REPARSE: u32 = 0x400;
const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;

/// The kind of entry an action takes.
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Folder,
    /// A folder, or a file with one of these extensions.
    Openable(&'static [&'static str]),
    /// A file with one of these extensions; any file when empty.
    File(&'static [&'static str]),
}

/// The real root, `\\?\X:\...`; refuses UNC, device and missing paths, a drive's root, the
/// Windows, program and Users folders and the user's own profile folder and its AppData.
pub fn real_root(root: &Path) -> Result<PathBuf, String> {
    let real = real_dir(root)?;
    if real.parent().is_none() || forbidden(&real) {
        return Err("Kök klasör bir sürücünün kökü ya da sistem klasörü olamaz.".into());
    }
    Ok(real)
}

/// Folders whose inside belongs to Windows, programs or the profile itself, and folders whose
/// own root holds every user's or the whole profile's files.
fn forbidden(real: &Path) -> bool {
    let var = |name: &str| std::env::var_os(name).and_then(|v| real_dir(Path::new(&v)).ok());
    let profile = var("USERPROFILE");
    let below = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ]
    .into_iter()
    .filter_map(var)
    .chain(profile.as_ref().map(|p| p.join("AppData")))
    .any(|system| inside(&system, real));
    let exact = profile
        .iter()
        .chain(
            profile
                .as_ref()
                .and_then(|p| p.parent())
                .map(Path::to_path_buf)
                .iter(),
        )
        .any(|top| same(top, real));
    below || exact
}

/// A real, existing folder on a local drive, `\\?\X:\...`.
pub(crate) fn real_dir(root: &Path) -> Result<PathBuf, String> {
    if !on_disk(root) {
        return Err("Kök klasör yerel bir sürücüde, tam yol olarak olmalı.".into());
    }
    let real = fs::canonicalize(root).map_err(|_| "Kök klasör bulunamadı.".to_owned())?;
    let verbatim_disk = matches!(
        real.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_))
    );
    if !verbatim_disk || !real.is_dir() {
        return Err("Kök klasör yerel bir sürücüde olmalı.".into());
    }
    Ok(real)
}

/// An absolute path on a drive letter: no UNC share, device or `\\?\` path.
fn on_disk(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
}

/// The plain names `rel` holds, split by `\` or `/`; refuses `..`, drive, UNC, device and stream
/// paths, and names Windows reads as another one.
pub fn names(rel: &str) -> Result<Vec<&str>, String> {
    let rel = rel.trim();
    let bad = |c: char| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|');
    if rel.chars().count() > MAX_REL || rel.chars().any(bad) || rel.starts_with(['\\', '/']) {
        return Err("Bu yol kabul edilmez.".into());
    }
    let parts: Vec<&str> = rel
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    // Windows drops trailing dots and spaces, so "a." would reach "a"; names are taken as is.
    let odd =
        |part: &&str| *part == "." || *part == ".." || part.ends_with(['.', ' ']) || reserved(part);
    if parts.iter().any(odd) {
        return Err("Bu yol kabul edilmez.".into());
    }
    Ok(parts)
}

/// The real path of `rel` inside `root`. `rel` may only hold plain names, see [`names`]; the
/// path must exist and, after every link and junction, stay inside the real root.
pub fn confine(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let root = real_root(root)?;
    let mut joined = root.clone();
    joined.extend(names(rel)?);
    let real = fs::canonicalize(&joined).map_err(|_| "Kök klasörde bulunamadı.".to_owned())?;
    if !inside(&root, &real) {
        return Err("Kök klasörün dışına çıkılamaz.".into());
    }
    Ok(real)
}

/// Checks again, right before it is used, that `path` is still its own real path inside `root`:
/// nothing swapped a link in since the plan.
pub fn recheck(root: &Path, path: &Path) -> Result<(), String> {
    let root = real_root(root)?;
    let real = fs::canonicalize(path).map_err(|_| "Hedef artık yok.".to_owned())?;
    if !same(&real, path) || !inside(&root, &real) {
        return Err("Hedef değişti; işlem yapılmadı.".into());
    }
    Ok(())
}

/// A real `\\?\X:\...` path as the plain `X:\...` that Explorer and PowerShell take; refused
/// unless the plain one leads to the very same place.
pub fn plain(path: &Path) -> Result<PathBuf, String> {
    let text = path.to_string_lossy();
    let plain = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
    let same_place =
        on_disk(&plain) && fs::canonicalize(&plain).is_ok_and(|real| same(&real, path));
    if same_place {
        Ok(plain)
    } else {
        Err("Bu yol kabul edilmez.".into())
    }
}

/// Whether `path` is `root` or below it, compared without case, as Windows does.
pub fn inside(root: &Path, path: &Path) -> bool {
    let mut path = path.components();
    root.components()
        .all(|r| path.next().is_some_and(|p| eq(r, p)))
}

pub(crate) fn same(a: &Path, b: &Path) -> bool {
    a.components().count() == b.components().count() && inside(a, b)
}

fn eq(a: Component, b: Component) -> bool {
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

/// DOS device names, which open a device instead of a file in any folder.
fn reserved(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or(part)
        .trim()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        // Windows takes the superscript digits for ports too.
        .is_some_and(|n| {
            let mut n = n.chars();
            n.next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
                && n.next().is_none()
        })
}

/// `path` as the user sees it: relative to the root, or the root's own name.
pub fn shown(root: &Path, path: &Path) -> String {
    let root = real_root(root).unwrap_or_else(|_| root.to_owned());
    let rel = path.components().skip(root.components().count());
    let shown: PathBuf = rel.collect();
    if shown.as_os_str().is_empty() {
        root.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    } else {
        shown.to_string_lossy().into_owned()
    }
}

/// The entry of `kind` that `said` names inside `root`: a relative path, or a name matched
/// without case and Turkish suffixes against entries up to [`FIND_DEPTH`] deep. An empty name
/// is the root itself, for folders.
pub fn find(root: &Path, said: &str, kind: Kind) -> Result<PathBuf, String> {
    let said = said.trim();
    let path = if said.is_empty() {
        confine(root, "")?
    } else if said.contains(['\\', '/']) {
        confine(root, said)?
    } else {
        let real = real_root(root)?;
        let want = nyx_intent::key(said);
        let mut found = Vec::new();
        let mut seen = 0;
        let mut level = vec![real.clone()];
        for _ in 0..FIND_DEPTH {
            let mut next = Vec::new();
            for dir in level {
                let Ok(entries) = fs::read_dir(&dir) else {
                    continue;
                };
                for entry in entries.flatten().take(FIND_ENTRIES.saturating_sub(seen)) {
                    seen += 1;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let stem = name
                        .rsplit_once('.')
                        .map_or(name.as_str(), |(stem, _)| stem);
                    let path = entry.path();
                    if !want.is_empty()
                        && (nyx_intent::key(&name) == want || nyx_intent::key(stem) == want)
                    {
                        found.push(path.clone());
                    }
                    let plain_dir = entry
                        .metadata()
                        .is_ok_and(|m| m.is_dir() && m.file_attributes() & REPARSE == 0);
                    if plain_dir {
                        next.push(path);
                    }
                }
            }
            level = next;
        }
        found.retain(|path| fits(path, kind));
        match found.as_slice() {
            [] => return Err(format!("Kök klasörde «{said}» bulunamadı.")),
            [one] => {
                let rel = one
                    .strip_prefix(&real)
                    .map_err(|_| "Bu yol kabul edilmez.")?;
                confine(root, &rel.to_string_lossy())?
            }
            many => {
                let names: Vec<String> = many.iter().take(3).map(|p| shown(root, p)).collect();
                return Err(format!("Birden çok eşleşme var: {}.", names.join(", ")));
            }
        }
    };
    if fits(&path, kind) {
        Ok(path)
    } else {
        Err(match kind {
            Kind::Folder => "Bu bir klasör değil.",
            Kind::Openable(_) => "Bu dosya türü açılmaz.",
            Kind::File(_) => "Bu bir dosya değil ya da türü uygun değil.",
        }
        .into())
    }
}

fn fits(path: &Path, kind: Kind) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    let link = meta.file_attributes() & REPARSE != 0;
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ext_in = |list: &[&str]| list.contains(&ext.as_str());
    match kind {
        Kind::Folder => path.is_dir(),
        Kind::Openable(list) => path.is_dir() || (meta.is_file() && !link && ext_in(list)),
        Kind::File(list) => meta.is_file() && !link && (list.is_empty() || ext_in(list)),
    }
}

/// Looks for the "Lutheus Manage" folder under the user's folders and the root of every drive,
/// [`LOCATE_DEPTH`] deep, skipping links, hidden and system folders. The exact name wins over a
/// spelling without the space.
pub fn locate() -> Option<PathBuf> {
    let mut starts: Vec<PathBuf> = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    starts.extend(
        (b'C'..=b'Z')
            .map(|d| PathBuf::from(format!("{}:\\", d as char)))
            .filter(|p| p.is_dir()),
    );
    locate_in(&starts)
}

fn locate_in(starts: &[PathBuf]) -> Option<PathBuf> {
    let squash = |name: &str| -> String {
        nyx_intent::fold(name)
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect()
    };
    let mut close = None;
    let mut seen = 0;
    let mut level: Vec<PathBuf> = starts.to_vec();
    for _ in 0..LOCATE_DEPTH {
        let mut next = Vec::new();
        for dir in level {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                seen += 1;
                if seen > LOCATE_DIRS {
                    return close;
                }
                let Ok(meta) = entry.metadata() else { continue };
                let attributes = meta.file_attributes();
                if !meta.is_dir() || attributes & (REPARSE | HIDDEN_OR_SYSTEM) != 0 {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.eq_ignore_ascii_case("Lutheus Manage") {
                    return Some(entry.path());
                }
                if close.is_none() && squash(&name) == "lutheusmanage" {
                    close = Some(entry.path());
                }
                let skip = ["Windows", "AppData", "node_modules", "$Recycle.Bin"]
                    .iter()
                    .any(|s| name.eq_ignore_ascii_case(s))
                    || name.starts_with('.')
                    || name.starts_with("Program");
                if !skip {
                    next.push(entry.path());
                }
            }
        }
        level = next;
    }
    close
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = crate::test_dir(name);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn junction(link: &Path, target: &Path) {
        let done = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    #[test]
    fn paths_stay_inside_the_root() {
        let temp = Temp::new("confine");
        let root = temp.0.join("Lutheus Manage");
        fs::create_dir_all(root.join("Raporlar")).unwrap();
        fs::write(root.join("Raporlar").join("rapor.pdf"), b"x").unwrap();
        fs::write(temp.0.join("secret.txt"), b"x").unwrap();
        let ok = confine(&root, "Raporlar/rapor.pdf").unwrap();
        assert!(inside(&real_root(&root).unwrap(), &ok));
        // Case does not matter on Windows, but the real path is still inside.
        assert!(confine(&root, "RAPORLAR\\RAPOR.PDF").is_ok());
        for bad in [
            "..\\secret.txt",
            "Raporlar\\..\\..\\secret.txt",
            "Raporlar/../../secret.txt",
            "\\Windows",
            "/Windows",
            "C:\\Windows",
            "C:secret.txt",
            "\\\\server\\share\\x",
            "\\\\?\\C:\\Windows",
            "\\\\.\\PhysicalDrive0",
            "rapor.pdf:stream",
            "CON",
            "nul.txt",
            "COM1",
            "lpt².txt",
            "Raporlar.",
            "Raporlar \\rapor.pdf",
            "a\u{0}b",
            "missing.txt",
        ] {
            assert!(confine(&root, bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn a_junction_out_of_the_root_is_refused() {
        let temp = Temp::new("junction");
        let root = temp.0.join("root");
        let outside = temp.0.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("x.txt"), b"x").unwrap();
        junction(&root.join("link"), &outside);
        assert!(confine(&root, "link").is_err());
        assert!(confine(&root, "link\\x.txt").is_err());
        // A junction inside that stays inside is fine.
        fs::create_dir_all(root.join("real")).unwrap();
        junction(&root.join("alias"), &root.join("real"));
        assert!(confine(&root, "alias").is_ok());
        // The spoken search does not walk through the junction either.
        assert!(find(&root, "x", Kind::File(&[])).is_err());
    }

    #[test]
    fn the_root_must_be_a_local_folder() {
        assert!(real_root(Path::new("\\\\server\\share")).is_err());
        assert!(real_root(Path::new("\\\\?\\C:\\Windows")).is_err());
        assert!(real_root(Path::new("\\\\.\\C:\\Windows")).is_err());
        assert!(real_root(Path::new("relative")).is_err());
        assert!(real_root(Path::new("C:\\no such folder here")).is_err());
        assert!(real_root(Path::new("C:\\")).is_err(), "a drive's root");
        let profile = std::env::var("USERPROFILE").unwrap();
        for system in [
            std::env::var("SystemRoot").unwrap(),
            format!("{}\\System32", std::env::var("SystemRoot").unwrap()),
            std::env::var("ProgramFiles").unwrap(),
            std::env::var("ProgramData").unwrap(),
            profile.clone(),
            format!("{profile}\\AppData\\Local"),
            format!("{profile}\\.."),
            std::env::temp_dir().to_string_lossy().into_owned(),
        ] {
            assert!(real_root(Path::new(&system)).is_err(), "{system}");
        }
        assert!(real_root(&crate::test_dir("allowed")).is_ok());
    }

    #[test]
    fn spoken_names_find_one_entry_of_the_right_kind() {
        let temp = Temp::new("find");
        let root = temp.0.clone();
        fs::create_dir_all(root.join("Raporlar")).unwrap();
        fs::write(root.join("Raporlar").join("Bütçe.xlsx"), b"x").unwrap();
        fs::write(root.join("araç.exe"), b"x").unwrap();
        fs::write(root.join("not.txt"), b"x").unwrap();
        fs::write(root.join("Raporlar").join("not.md"), b"x").unwrap();
        let open = Kind::Openable(&["xlsx", "txt", "md"]);
        let found = find(&root, "bütçeyi", open).unwrap();
        assert!(found.ends_with("Bütçe.xlsx"));
        assert!(find(&root, "raporlar", Kind::Folder).is_ok());
        assert!(find(&root, "", Kind::Folder).is_ok(), "the root itself");
        assert!(find(&root, "araç", Kind::File(&["exe"])).is_ok());
        assert!(
            find(&root, "araç", open).is_err(),
            "a program is not opened"
        );
        let many = find(&root, "not", open).unwrap_err();
        assert!(many.contains("Birden çok"), "{many}");
        assert!(find(&root, "yok", open).is_err());
    }

    #[test]
    fn the_default_root_is_found_by_name() {
        let temp = Temp::new("locate");
        fs::create_dir_all(temp.0.join("a").join("lutheusmanage")).unwrap();
        let close = locate_in(std::slice::from_ref(&temp.0)).unwrap();
        assert!(close.ends_with("lutheusmanage"));
        fs::create_dir_all(temp.0.join("b").join("Lutheus Manage")).unwrap();
        let exact = locate_in(std::slice::from_ref(&temp.0)).unwrap();
        assert!(exact.ends_with("Lutheus Manage"));
    }
}
