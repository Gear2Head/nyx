//! The games Epic's launcher has installed, from the manifest it keeps of each. Only the names the
//! launcher itself knows a game by are used to start one, and only when they are plain.

use std::path::Path;

use serde_json::Value;

use crate::{App, Start, files, read};

const MAX_ENTRIES: usize = 2000;
const MAX_FILE: u64 = 1 << 20;
/// The longest part of a launcher's name for a game.
const MAX_ID: usize = 64;

/// The installed games whose manifests lie in `dir`.
pub(crate) fn games(dir: &Path) -> Vec<App> {
    files(dir, ".item", MAX_ENTRIES)
        .iter()
        .filter_map(|item| game(&read(item, MAX_FILE)?))
        .collect()
}

/// The game of a manifest, if it is one and wholly installed: an add-on names its game as another.
fn game(item: &str) -> Option<App> {
    let item: Value = serde_json::from_str(item).ok()?;
    let text = |key: &str| item[key].as_str().unwrap_or_default();
    let is = |key: &str, unless: bool| item[key].as_bool().unwrap_or(unless);
    let (app, main) = (text("AppName"), text("MainGameAppName"));
    if is("bIsIncompleteInstall", false)
        || !is("bIsApplication", true)
        || !(main.is_empty() || main == app)
    {
        return None;
    }
    let name = text("DisplayName").trim();
    let id = id(text("CatalogNamespace"), text("CatalogItemId"), app)?;
    (!name.is_empty()).then(|| App::new(name, Start::Epic(id)))
}

/// How the launcher's address names a game: the namespace, the item and the app, or the app alone
/// where an older manifest lacks the others. `None` unless each is letters, digits, "-" and "_".
fn id(namespace: &str, item: &str, app: &str) -> Option<String> {
    let safe = |part: &str| {
        (1..=MAX_ID).contains(&part.len())
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    if namespace.is_empty() && item.is_empty() {
        return safe(app).then(|| app.to_owned());
    }
    [namespace, item, app]
        .into_iter()
        .all(safe)
        .then(|| format!("{namespace}%3A{item}%3A{app}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn item() -> Value {
        json!({
            "FormatVersion": 0,
            "bIsIncompleteInstall": false,
            "bIsApplication": true,
            "DisplayName": "Rocket League®",
            "LaunchExecutable": "Binaries/Win64/RocketLeague.exe",
            "LaunchCommand": " -EpicPortal",
            "CatalogNamespace": "9773aa1aa54f4f7b80e44bef04986cea",
            "CatalogItemId": "530145df28a24424923f5828cc9031a1",
            "AppName": "Sugar",
            "MainGameAppName": "Sugar",
        })
    }

    #[test]
    fn a_manifest_gives_the_game_s_name_and_the_launcher_s_address() {
        let game = game(&item().to_string()).unwrap();
        assert_eq!(game.name, "Rocket League");
        assert_eq!(
            game.target().unwrap(),
            "com.epicgames.launcher://apps/9773aa1aa54f4f7b80e44bef04986cea%3A\
             530145df28a24424923f5828cc9031a1%3ASugar?action=launch&silent=true"
        );
    }

    #[test]
    fn an_add_on_a_half_download_and_an_unsafe_name_are_left_out() {
        for (key, value) in [
            ("bIsIncompleteInstall", json!(true)),
            ("bIsApplication", json!(false)),
            ("MainGameAppName", json!("Another")),
            ("DisplayName", json!(" ")),
            ("AppName", json!("Sugar?action=x")),
            ("CatalogItemId", json!("..")),
            ("CatalogItemId", json!("")),
            ("CatalogNamespace", json!("a b")),
            ("CatalogNamespace", json!("a".repeat(MAX_ID + 1))),
            ("AppName", json!(7)),
        ] {
            let mut item = item();
            item[key] = value.clone();
            assert_eq!(game(&item.to_string()), None, "{key} {value}");
        }
        for broken in ["", "[]", "{", "null", "{}"] {
            assert_eq!(game(broken), None, "{broken}");
        }
    }

    #[test]
    fn an_older_manifest_has_the_app_alone() {
        let old = json!({"DisplayName": "Fortnite", "AppName": "Fortnite"});
        assert_eq!(
            game(&old.to_string()).unwrap().target().unwrap(),
            "com.epicgames.launcher://apps/Fortnite?action=launch&silent=true"
        );
    }

    #[test]
    fn manifests_are_read_from_their_folder() {
        let dir = std::env::temp_dir().join(format!("nyx-epic-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Pending")).unwrap();
        std::fs::write(dir.join("A.item"), item().to_string()).unwrap();
        std::fs::write(dir.join("B.item"), "{").unwrap();
        std::fs::write(dir.join("C.json"), item().to_string()).unwrap();
        let found = games(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(games(&dir), [], "no launcher");
    }
}
