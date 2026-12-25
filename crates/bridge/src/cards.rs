//! A project's Git state and the ports its programs listen on.

use std::{path::Path, process::Command};

/// The branch and how many files changed, from `git status --porcelain=v2 --branch`.
pub fn git_line(status: &str) -> Option<String> {
    let branch = status
        .lines()
        .find_map(|l| l.strip_prefix("# branch.head "))?;
    let changed = status
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .count();
    let mut line = if changed == 0 {
        format!("{branch} · temiz")
    } else {
        format!("{branch} · {changed} değişiklik")
    };
    if let Some(ab) = status.lines().find_map(|l| l.strip_prefix("# branch.ab ")) {
        for (part, arrow) in ab.split(' ').zip(["↑", "↓"]) {
            let count = part.trim_start_matches(['+', '-']);
            if count != "0" {
                line += &format!(" {arrow}{count}");
            }
        }
    }
    Some(line)
}

/// The Git state of `dir`; `None` outside a repository.
pub fn git(dir: &Path) -> Option<String> {
    let text = dir.to_str()?;
    // A network path would reach out to another computer.
    if text.starts_with(r"\\") || text.starts_with("//") {
        return None;
    }
    let mut command = Command::new("git");
    // A repository's own settings must not start a program here.
    command
        .args(["-c", "core.fsmonitor=false", "--no-optional-locks", "-C"])
        .arg(dir)
        .args(["status", "--porcelain=v2", "--branch"]);
    git_line(&output(command)?)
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
    fn the_git_line_tells_branch_and_changes() {
        let status = "# branch.oid x\n# branch.head main\n# branch.ab +2 -0\n1 .M a\n? b\n";
        assert_eq!(git_line(status).unwrap(), "main · 2 değişiklik ↑2");
        assert_eq!(git_line("# branch.head x\n").unwrap(), "x · temiz");
        assert_eq!(git_line(""), None);
        assert_eq!(git(Path::new(r"\\server\share")), None);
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
