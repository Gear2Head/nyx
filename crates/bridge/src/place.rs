//! The window an agent runs in, found from the processes that called its hook: only one that is
//! surely theirs, as a wrong window in front is worse than none.

use std::path::Path;

use serde_json::{Value, json};

use crate::{cards, sessions};

/// Under this key a hook's input carries the [`Place`].
pub const KEY: &str = "place";
/// The most callers looked at.
const MAX_CALLERS: usize = 24;
/// Programs that start others without being where they run: whatever window they have is not it.
const STARTERS: [&str; 2] = ["explorer.exe", "nyx.exe"];

/// A window, with its process to tell it from a later one of the same number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub window: i64,
    pub process: u32,
}

impl Place {
    pub fn of(input: &Value) -> Option<Self> {
        let place = &input[KEY];
        Some(Self {
            window: place["window"].as_i64().filter(|w| *w != 0)?,
            process: u32::try_from(place["process"].as_u64()?).ok()?,
        })
    }

    pub fn json(self) -> Value {
        json!({"window": self.window, "process": self.process})
    }
}

/// Whether the hook of `input` looks for its window: not after every tool, as that is the same.
pub fn wanted(input: &Value) -> bool {
    matches!(
        input["hook_event_name"].as_str(),
        Some("SessionStart" | "UserPromptSubmit" | "PreToolUse" | "PermissionRequest")
    )
}

#[derive(Clone, Debug)]
pub struct Process {
    pub parent: u32,
    pub name: String,
    /// When it started, in Unix seconds.
    pub started: u64,
}

/// The processes that called `id`, the nearest first, up to what only started them.
pub fn callers(id: u32, look: impl Fn(u32) -> Option<Process>) -> Vec<u32> {
    let mut callers = Vec::new();
    let mut child = look(id);
    while let Some(of) = child.take().filter(|_| callers.len() < MAX_CALLERS) {
        // Windows keeps the number of a parent that ended, which a later program may have now.
        let parent = look(of.parent).filter(|p| {
            of.parent != 0
                && of.parent != id
                && !callers.contains(&of.parent)
                && p.started <= of.started
                && !STARTERS.iter().any(|s| p.name.eq_ignore_ascii_case(s))
        });
        if parent.is_some() {
            callers.push(of.parent);
        }
        child = parent;
    }
    callers
}

/// Which of one program's windows, given with their titles, shows the project at `cwd`: its only
/// one, or the only one that names the project's or its repository's folder.
pub fn pick<T: Copy>(windows: &[(T, String)], cwd: &str) -> Option<T> {
    if let [(window, _)] = windows {
        return Some(*window);
    }
    let top = cards::top(Path::new(cwd)).and_then(Path::to_str);
    let names: Vec<String> = [Some(cwd), top]
        .into_iter()
        .flatten()
        .map(|path| sessions::project(path).to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    let mut found = windows.iter().filter(|(_, title)| {
        // "main.rs - nyx - Visual Studio Code", "nyx [WSL: Ubuntu]", "nyx – main.rs".
        title
            .to_lowercase()
            .replace(['–', '—'], "-")
            .split(" - ")
            .any(|part| {
                names.iter().any(|name| {
                    let rest = part.trim().strip_prefix(name.as_str());
                    rest.is_some_and(|r| r.is_empty() || r.starts_with(" [") || r.starts_with(" ("))
                })
            })
    });
    match (found.next(), found.next()) {
        (Some((window, _)), None) => Some(*window),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(all: &[(u32, u32, &str, u64)]) -> impl Fn(u32) -> Option<Process> {
        let all: Vec<_> = all
            .iter()
            .map(|&(id, parent, name, started)| {
                let name = name.to_owned();
                (
                    id,
                    Process {
                        parent,
                        name,
                        started,
                    },
                )
            })
            .collect();
        move |id| all.iter().find(|p| p.0 == id).map(|p| p.1.clone())
    }

    #[test]
    fn the_callers_end_at_what_only_started_them() {
        let look = tree(&[
            (9, 8, "nyx.exe", 90),
            (8, 7, "claude.exe", 80),
            (7, 6, "pwsh.exe", 70),
            (6, 5, "WindowsTerminal.exe", 60),
            (5, 4, "Explorer.EXE", 10),
            (4, 0, "userinit.exe", 5),
        ]);
        assert_eq!(callers(9, look), [8, 7, 6]);
        // A terminal Nyx opened is no part of Nyx.
        let look = tree(&[
            (9, 8, "nyx.exe", 90),
            (8, 1, "cmd.exe", 80),
            (1, 0, "nyx.exe", 1),
        ]);
        assert_eq!(callers(9, look), [8]);
    }

    #[test]
    fn a_parent_that_ended_is_not_taken_for_a_later_program() {
        let look = tree(&[
            (9, 8, "nyx.exe", 90),
            (8, 7, "cmd.exe", 80),
            (7, 6, "game.exe", 85),
        ]);
        assert_eq!(callers(9, look), [8]);
        let ring = tree(&[(9, 8, "a", 1), (8, 9, "b", 1)]);
        assert_eq!(callers(9, ring), [8]);
        assert!(callers(9, |_| None).is_empty());
    }

    #[test]
    fn several_windows_are_told_apart_by_the_project_or_not_at_all() {
        let titles = |all: &[&str]| -> Vec<(usize, String)> {
            all.iter().map(|t| (*t).to_owned()).enumerate().collect()
        };
        let nyx = r"C:\Projects\nyx";
        assert_eq!(pick(&titles(&["anything"]), nyx), Some(0), "its only one");
        let code = titles(&[
            "main.rs - nyxfall - Visual Studio Code",
            "● a - b.rs - Nyx (Workspace) - Visual Studio Code",
        ]);
        assert_eq!(pick(&code, nyx), Some(1));
        let twice = titles(&["a.rs - nyx - Cursor", "b.rs - nyx [WSL: Ubuntu] - Cursor"]);
        assert_eq!(pick(&twice, nyx), None, "either could be it");
        assert_eq!(pick(&titles(&["a", "b"]), nyx), None);
        assert_eq!(pick(&titles(&[" - ", "b"]), ""), None);
        assert_eq!(pick(&titles(&[]), nyx), None);
    }

    #[test]
    fn a_place_goes_through_a_hooks_input_and_odd_ones_are_none() {
        let place = Place {
            window: 0x1_2345,
            process: 42,
        };
        assert_eq!(Place::of(&json!({KEY: place.json()})), Some(place));
        for odd in [
            json!({}),
            json!({KEY: 3}),
            json!({KEY: {"window": 0, "process": 1}}),
            json!({KEY: {"window": 5, "process": -1}}),
        ] {
            assert_eq!(Place::of(&odd), None, "{odd}");
        }
    }
}
