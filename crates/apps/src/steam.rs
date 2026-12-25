//! The games Steam has installed: its library folders and the manifest of each game, both in
//! Valve's text format. Only the number in a manifest is ever used to start one.

use std::path::{Path, PathBuf};

use crate::{App, Start, files, read};

/// Bounds on what is read: libraries, entries of one, and bytes of a file.
const MAX_LIBRARIES: usize = 16;
const MAX_ENTRIES: usize = 3000;
const MAX_FILE: u64 = 1 << 20;
/// The flag of a game that is wholly there, whatever update it may wait for.
const INSTALLED: u32 = 4;
/// What Steam installs beside games.
const TOOLS: &[&str] = &[
    "Steamworks Common",
    "Steam Linux Runtime",
    "Proton ",
    "SteamVR Performance Test",
];

/// The installed games of every library of the Steam in `steam`.
pub(crate) fn games(steam: &Path) -> Vec<App> {
    let list = read(&steam.join(r"steamapps\libraryfolders.vdf"), MAX_FILE).unwrap_or_default();
    let mut libraries = vec![steam.to_owned()];
    for library in self::libraries(&list) {
        if libraries.len() < MAX_LIBRARIES && !libraries.contains(&library) {
            libraries.push(library);
        }
    }
    libraries
        .iter()
        .flat_map(|library| files(&library.join("steamapps"), ".acf", MAX_ENTRIES))
        .filter_map(|manifest| game(&read(&manifest, MAX_FILE)?))
        .collect()
}

/// The library folders in `libraryfolders.vdf`, in its present form and the older one, which had
/// the path beside the number. Only one on a drive of this computer: a network path is not touched.
fn libraries(vdf: &str) -> Vec<PathBuf> {
    pairs(vdf)
        .into_iter()
        .filter(|pair| {
            pair.depth == 2 && pair.key.eq_ignore_ascii_case("path")
                || pair.depth == 1 && pair.key.bytes().all(|b| b.is_ascii_digit())
        })
        .map(|pair| pair.value)
        .filter(|path| {
            matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
        })
        .map(PathBuf::from)
        .collect()
}

/// The game of an `appmanifest_*.acf`, if it is one and wholly installed.
fn game(acf: &str) -> Option<App> {
    let pairs = pairs(acf);
    let value = |key: &str| {
        let pair = pairs
            .iter()
            .find(|pair| pair.depth == 1 && pair.key.eq_ignore_ascii_case(key))?;
        Some(pair.value.as_str())
    };
    // `parse` alone would take "+5".
    let number = |key: &str| {
        let text = value(key).filter(|text| text.bytes().all(|b| b.is_ascii_digit()))?;
        text.parse::<u32>().ok()
    };
    let id = number("appid").filter(|id| *id > 0)?;
    let name = value("name")?.trim();
    if number("StateFlags")? & INSTALLED == 0 || TOOLS.iter().any(|tool| name.starts_with(tool)) {
        return None;
    }
    Some(App::new(name, Start::Steam(id)))
}

/// A key with a text beside it, and in how many blocks it lies.
struct Pair {
    depth: usize,
    key: String,
    value: String,
}

/// Every key of Valve's text format that has a text and no block; what is broken is passed over.
fn pairs(text: &str) -> Vec<Pair> {
    let mut found = Vec::new();
    let mut depth = 0usize;
    let mut key: Option<String> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let word = match c {
            '{' => {
                depth += 1;
                key = None;
                continue;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                key = None;
                continue;
            }
            '/' if chars.peek() == Some(&'/') => {
                chars.by_ref().find(|c| *c == '\n');
                continue;
            }
            c if c.is_whitespace() => continue,
            '"' => {
                let mut word = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        c => word.push(c),
                    }
                }
                word
            }
            first => {
                let mut word = String::from(first);
                while let Some(c) =
                    chars.next_if(|c| !c.is_whitespace() && !matches!(c, '"' | '{' | '}'))
                {
                    word.push(c);
                }
                word
            }
        };
        match key.take() {
            Some(key) => found.push(Pair {
                depth,
                key,
                value: word,
            }),
            None => key = Some(word),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEAGUE: &str = r#""AppState"
{
	"appid"		"252950"
	"universe"		"1"
	"name"		"Rocket League®"
	"StateFlags"		"4"
	"installdir"		"rocketleague"
	"UserConfig"
	{
		"language"		"turkish"
		"name"		"Something else"
	}
}
"#;

    #[test]
    fn a_manifest_gives_the_game_s_name_and_number() {
        let game = game(LEAGUE).unwrap();
        assert_eq!(game.name, "Rocket League");
        assert_eq!(game.target().unwrap(), "steam://rungameid/252950");
    }

    #[test]
    fn only_a_whole_game_with_a_plain_number_counts() {
        let with = |from: &str, to: &str| {
            let text = LEAGUE.replacen(from, to, 1);
            assert_ne!(text, LEAGUE);
            game(&text)
        };
        for id in [
            "",
            "0",
            "-5",
            "+5",
            "252950/../x",
            "25 -applaunch",
            "99999999999",
        ] {
            assert_eq!(with("252950", id), None, "{id}");
        }
        // Still being downloaded, and one that only waits for an update.
        assert_eq!(with(r#""4""#, r#""1026""#), None);
        assert!(with(r#""4""#, r#""6""#).is_some());
        assert_eq!(
            with("Rocket League®", "Steamworks Common Redistributables"),
            None
        );
        assert_eq!(with("Rocket League®", "Proton 9.0"), None);
        for broken in [
            "",
            "\"AppState\"",
            "{{{{",
            "\"appid",
            "}}}\"appid\" \"5\"",
            "\\",
        ] {
            assert_eq!(game(broken), None, "{broken}");
        }
    }

    #[test]
    fn library_folders_are_read_in_both_forms_and_only_from_a_drive() {
        let now = r#""libraryfolders"
{
	// where the games are
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"apps" { "252950" "1" "path" "E:\\no" }
	}
	"1" { "path" "D:\\Oyunlar" }
	"2" { "path" "\\\\server\\share" }
	"3" { "path" "..\\x" }
}"#;
        let paths = |list: &[&str]| list.iter().map(PathBuf::from).collect::<Vec<_>>();
        assert_eq!(
            libraries(now),
            paths(&[r"C:\Program Files (x86)\Steam", r"D:\Oyunlar"])
        );
        let before = r#""LibraryFolders" { "TimeNextStatsReport" "15" "1" "D:\\Oyunlar" }"#;
        assert_eq!(libraries(before), paths(&[r"D:\Oyunlar"]));
    }

    #[test]
    fn games_are_found_in_every_library() {
        let dir = std::env::temp_dir().join(format!("nyx-steam-{}", std::process::id()));
        let (steam, other) = (dir.join("Steam"), dir.join("Other"));
        for library in [&steam, &other] {
            std::fs::create_dir_all(library.join("steamapps")).unwrap();
        }
        let escaped = other.to_string_lossy().replace('\\', "\\\\");
        let list = format!("\"libraryfolders\" {{ \"1\" {{ \"path\" \"{escaped}\" }} }}");
        std::fs::write(steam.join(r"steamapps\libraryfolders.vdf"), list).unwrap();
        std::fs::write(steam.join(r"steamapps\appmanifest_252950.acf"), LEAGUE).unwrap();
        let dota = LEAGUE
            .replace("252950", "570")
            .replace("Rocket League®", "Dota 2");
        std::fs::write(other.join(r"steamapps\appmanifest_570.acf"), dota).unwrap();
        std::fs::write(other.join(r"steamapps\notes.txt"), LEAGUE).unwrap();
        let large = format!("{LEAGUE}{}", " ".repeat(MAX_FILE as usize));
        std::fs::write(other.join(r"steamapps\appmanifest_1.acf"), large).unwrap();
        let mut names: Vec<_> = games(&steam).into_iter().map(|game| game.name).collect();
        names.sort();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, ["Dota 2", "Rocket League"]);
    }
}
