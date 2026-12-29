//! Adds Nyx's hooks to Claude Code's settings, or takes them out, only when the user clicks.
//! The file is copied aside first, and whatever is not Nyx's stays as it was.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Map, Value, json};

pub const HOOK_ARG: &str = "--agent-hook";
pub const STATUS_ARG: &str = "--agent-statusline";
/// Seconds the agent waits for a hook that asks the user.
const ASK_TIMEOUT: u64 = 130;
const TELL_TIMEOUT: u64 = 5;
const BAD: &str = "Claude Code ayar dosyası okunamadı; dokunmadım.";

/// `~/.claude/settings.json`, or under `CLAUDE_CONFIG_DIR`.
pub fn settings_path() -> Option<PathBuf> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
            Some(PathBuf::from(home).join(".claude"))
        })?;
    Some(dir.join("settings.json"))
}

fn ours(hook: &Value) -> bool {
    hook["args"] == json!([HOOK_ARG])
        && hook["command"]
            .as_str()
            .is_some_and(|c| c.to_ascii_lowercase().ends_with("nyx.exe"))
}

fn our_status(status: &Value) -> bool {
    status["command"]
        .as_str()
        .is_some_and(|c| c.ends_with(STATUS_ARG))
}

/// Takes Nyx's entries out of `settings`, leaving the user's own.
fn remove(settings: &mut Map<String, Value>) {
    if settings.get("statusLine").is_some_and(our_status) {
        settings.remove("statusLine");
    }
    let Some(events) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return;
    };
    let mut emptied = Vec::new();
    for (event, groups) in events.iter_mut() {
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        let had = groups.len();
        groups.retain_mut(|group| {
            let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let had = hooks.len();
            hooks.retain(|h| !ours(h));
            had == hooks.len() || !hooks.is_empty()
        });
        if had != groups.len() && groups.is_empty() {
            emptied.push(event.clone());
        }
    }
    for event in emptied {
        events.remove(&event);
    }
    if events.is_empty() {
        settings.remove("hooks");
    }
}

/// Puts Nyx's entries for `exe` into `settings`. Says whether the status line, which carries
/// the quota, is Nyx's: the user's own is never replaced.
fn add(settings: &mut Map<String, Value>, exe: &str) -> Result<bool, &'static str> {
    remove(settings);
    let events = settings
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(BAD)?;
    for (event, matcher, timeout) in [
        ("PermissionRequest", Some("*"), ASK_TIMEOUT),
        ("PreToolUse", Some("AskUserQuestion"), ASK_TIMEOUT),
        ("PostToolUse", Some("*"), TELL_TIMEOUT),
        ("SessionStart", None, TELL_TIMEOUT),
        ("UserPromptSubmit", None, TELL_TIMEOUT),
        ("Stop", None, TELL_TIMEOUT),
        ("SessionEnd", None, TELL_TIMEOUT),
    ] {
        let hook =
            json!({"type": "command", "command": exe, "args": [HOOK_ARG], "timeout": timeout});
        let mut group = json!({"hooks": [hook]});
        if let Some(matcher) = matcher {
            group["matcher"] = json!(matcher);
        }
        events
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or(BAD)?
            .push(group);
    }
    if settings.contains_key("statusLine") {
        return Ok(false);
    }
    // Quoted only when it must be: PowerShell, used without Git Bash, runs no quoted path.
    let program = if exe.contains(' ') {
        format!("\"{exe}\"")
    } else {
        exe.to_owned()
    };
    let command = format!("{program} {STATUS_ARG}");
    settings.insert(
        "statusLine".into(),
        json!({"type": "command", "command": command}),
    );
    Ok(true)
}

fn read(path: &Path) -> Result<(Option<String>, Map<String, Value>), String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((None, Map::new())),
        Err(_) => return Err(BAD.into()),
    };
    let settings = serde_json::from_str(&text).map_err(|_| BAD)?;
    Ok((Some(text), settings))
}

/// Writes `settings` over `path`, after the text it held is copied next to it.
fn save(path: &Path, old: Option<&str>, settings: Map<String, Value>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    if let Some(old) = old {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        fs::write(path.with_extension(format!("json.nyx-yedek-{now}")), old)?;
    }
    // A linked settings file is written where it points, and stays a link.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let new = path.with_extension("json.nyx-yeni");
    let text = serde_json::to_string_pretty(&Value::Object(settings))?;
    fs::write(&new, text + "\n")?;
    fs::rename(new, path)
}

/// Whether the settings at `path` hold Nyx's hooks.
pub fn connected(path: &Path) -> bool {
    read(path).is_ok_and(|(_, settings)| {
        let mut without = settings.clone();
        remove(&mut without);
        without != settings
    })
}

/// Connects `exe`, the full path of `nyx.exe`; says what was done.
pub fn connect(path: &Path, exe: &str) -> Result<String, String> {
    let (old, mut settings) = read(path)?;
    let exe = exe.replace('\\', "/");
    let quota = add(&mut settings, &exe)?;
    save(path, old.as_deref(), settings).map_err(|e| format!("Ayar yazılamadı: {e}"))?;
    Ok(if quota {
        "Bağlandı. Açık oturumları yeniden başlat.".into()
    } else {
        "Bağlandı. Kendi durum satırın olduğu için kota gösterilemiyor.".into()
    })
}

pub fn disconnect(path: &Path) -> Result<String, String> {
    let (old, mut settings) = read(path)?;
    remove(&mut settings);
    save(path, old.as_deref(), settings).map_err(|e| format!("Ayar yazılamadı: {e}"))?;
    Ok("Bağlantı kaldırıldı.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, text: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-setup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        if let Some(text) = text {
            fs::write(&path, text).unwrap();
        }
        path
    }

    fn json_of(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn connecting_keeps_the_users_own_and_backs_up_first() {
        let own =
            r#"{"model":"x","hooks":{"Stop":[{"hooks":[{"type":"command","command":"a"}]}]}}"#;
        let path = file("keep", Some(own));
        assert!(!connected(&path));
        connect(&path, r"C:\n y x\nyx.exe").unwrap();
        connect(&path, r"C:\n y x\nyx.exe").unwrap();
        let now = json_of(&path);
        assert!(connected(&path));
        assert_eq!(now["hooks"]["PostToolUse"][0]["matcher"], "*");
        assert_eq!(
            now["hooks"]["Stop"].as_array().unwrap().len(),
            2,
            "no doubles"
        );
        assert_eq!(
            now["statusLine"]["command"],
            "\"C:/n y x/nyx.exe\" --agent-statusline"
        );
        let backups = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|f| fs::read_to_string(f.path()).is_ok_and(|t| t == own))
            .count();
        assert_eq!(backups, 1);
        disconnect(&path).unwrap();
        assert_eq!(json_of(&path), serde_json::from_str::<Value>(own).unwrap());
    }

    #[test]
    fn entries_nyx_does_not_understand_are_kept_as_they_were() {
        let odd = r#"{"hooks":{"Stop":["text",{"matcher":"x"}],"Other":5}}"#;
        let path = file("odd", Some(odd));
        connect(&path, "nyx.exe").unwrap();
        disconnect(&path).unwrap();
        assert_eq!(json_of(&path), serde_json::from_str::<Value>(odd).unwrap());
    }

    #[test]
    fn the_users_status_line_stays() {
        let path = file("status", Some(r#"{"statusLine":{"command":"mine"}}"#));
        assert!(connect(&path, "nyx.exe").unwrap().contains("kota"));
        assert_eq!(json_of(&path)["statusLine"]["command"], "mine");
    }

    #[test]
    fn a_broken_file_is_not_touched_and_a_missing_one_is_made() {
        let path = file("broken", Some("{nope"));
        assert!(connect(&path, "nyx.exe").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{nope");
        let path = file("missing", None);
        connect(&path, "nyx.exe").unwrap();
        assert!(connected(&path));
    }
}
