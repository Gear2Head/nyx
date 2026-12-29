//! A project's Git branch and the ports its programs listen on.

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

/// A network path would reach out to another computer.
pub(crate) fn remote(path: &Path) -> bool {
    // Windows takes either slash, mixed too.
    let slash = |c: u8| c == b'\\' || c == b'/';
    path.to_str()
        .is_none_or(|p| matches!(p.as_bytes(), [a, b, ..] if slash(*a) && slash(*b)))
}

/// The first line of a small file; `None` for anything bigger than Git would write there.
pub(crate) fn line(path: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(4096)
        .read_to_string(&mut text)
        .ok()?;
    Some(text.lines().next()?.trim().to_owned())
}

/// The folder of the repository `dir` lies in.
pub fn top(dir: &Path) -> Option<&Path> {
    if remote(dir) {
        return None;
    }
    // A link there is not followed: it may lead to another computer.
    dir.ancestors()
        .find(|d| d.join(".git").symlink_metadata().is_ok())
}

/// Where Git keeps the repository of the work tree `top`; a linked one's `.git` is a file that
/// names it.
pub(crate) fn folder(top: &Path) -> Option<PathBuf> {
    let dot = top.join(".git");
    let folder = if dot.is_file() {
        top.join(line(&dot)?.strip_prefix("gitdir: ")?)
    } else {
        dot
    };
    (!remote(&folder)).then_some(folder)
}

/// The branch `dir` is on; `None` outside a repository. Read from Git's own files: running
/// `git` in a folder of unknown origin could start a program its settings name.
pub fn git(dir: &Path) -> Option<String> {
    let folder = folder(top(dir)?)?;
    let head = line(&folder.join("HEAD"))?;
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.to_owned(),
        None => format!("{} (dalsız)", head.get(..7)?),
    })
}

/// The listening TCP ports and their process ids, from `netstat -ano`. A listener is told by
/// its empty far end, as the state's name is translated.
pub fn ports(netstat: &str) -> Vec<(u16, u32)> {
    let mut ports: Vec<(u16, u32)> = netstat
        .lines()
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let ["TCP", local, "0.0.0.0:0" | "[::]:0", .., pid] = words.as_slice() else {
                return None;
            };
            Some((local.rsplit_once(':')?.1.parse().ok()?, pid.parse().ok()?))
        })
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// Opens a terminal of its own with a new Claude Code session in `dir`. Only a click starts one.
pub fn begin(dir: &Path) -> Result<(), String> {
    // `cmd` knows no network folder.
    if !dir.is_absolute() || dir.to_string_lossy().starts_with(r"\\") || !dir.is_dir() {
        return Err(format!("{} klasörü açılamıyor.", dir.display()));
    }
    let root = std::env::var_os("SystemRoot").ok_or("Windows klasörü bulunamadı.")?;
    let mut command = Command::new(Path::new(&root).join("System32").join("cmd.exe"));
    command
        .args(["/k", "claude"])
        .current_dir(dir)
        // A program of that name in the project is not the one that is meant.
        .env("NoDefaultCurrentDirectoryInExePath", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        command.creation_flags(CREATE_NEW_CONSOLE);
    }
    command
        .spawn()
        .map(drop)
        .map_err(|e| format!("Yeni oturum açılamadı: {e}"))
}

pub fn listening() -> Vec<(u16, u32)> {
    let mut command = Command::new("netstat");
    command.arg("-ano");
    output(command).map_or_else(Vec::new, |text| ports(&text))
}

fn output(mut command: Command) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// No console window flashes up.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_begins_only_in_a_folder_that_is_there() {
        for dir in [
            "",
            "src",
            r"\\\\server\share",
            "/no/such/folder",
            r"C:\no\such\folder",
        ] {
            assert!(begin(Path::new(dir)).is_err(), "{dir}");
        }
    }

    #[test]
    fn the_branch_is_read_without_running_git() {
        let root = std::env::temp_dir().join(format!("nyx-cards-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/gece/temel\n").unwrap();
        assert_eq!(git(&root.join("src")).unwrap(), "gece/temel");
        std::fs::write(root.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git(&root).unwrap(), "0123456 (dalsız)");
        // A work tree's `.git` is a file that names the real folder.
        let tree = root.join("tree");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join(".git"), "gitdir: ../.git\n").unwrap();
        assert_eq!(git(&tree).unwrap(), "0123456 (dalsız)");
        std::fs::write(tree.join(".git"), "gitdir: //server/share\n").unwrap();
        assert_eq!(git(&tree), None);
        for share in [
            r"\\server\share",
            r"//server/share",
            r"/\server\share",
            r"\/server/share",
        ] {
            assert!(remote(Path::new(share)), "{share}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_listeners_are_ports() {
        let text = "
  TCP    0.0.0.0:3000      0.0.0.0:0        DİNLİYOR     42
  TCP    [::]:3000         [::]:0           LISTENING    42
  TCP    127.0.0.1:5000    127.0.0.1:6000   ESTABLISHED  7
  UDP    0.0.0.0:53        *:*                           9
";
        assert_eq!(ports(text), [(3000, 42)]);
    }
}
