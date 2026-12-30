//! The shortcuts the user may choose, kept in `hub.json`: the one held to talk and the keys held to
//! dictate. One that Windows, typing or another shortcut of Nyx uses is refused with a reason; one
//! that another program holds is refused by Windows as it is registered.

use std::cell::Cell;
use std::path::Path;

use nyx_voice::{Chord, Hotkey};

use crate::{island, settings::HubPrefs, voice};

/// Nyx's other shortcuts, which stay as they are.
const OURS: [&str; 5] = [
    crate::bar::HOTKEY,
    crate::ring::HOTKEY,
    nyx_clip::HISTORY_HOTKEY,
    nyx_clip::OCR_HOTKEY,
    "Win+Alt+I",
];
/// The main keys Windows 11 and its game bar and Copilot use with Win and one more key; the digits,
/// which open the programs of the taskbar, are left out.
const WITH_CTRL: &str = "CDFMNOQSTV";
const WITH_SHIFT: &str = "CMNRSTV";
const WITH_ALT: &str = "BDGHKMRTW";

const WINDOWS: &str = "Bu kısayolu Windows kullanıyor; başka bir tane seç.";
const TYPES: &str =
    "Bu tuşlar yazı yazarken gerekir. Win+Alt, Ctrl+Shift ya da bir F tuşu ile dene.";
const MINE: &str = "Bu kısayol Nyx'te başka bir iş yapıyor.";
const DICTATES: &str = "Bu kısayol dikte tuşlarıyla başlıyor; başka bir tane seç.";

thread_local! {
    static TALK: Cell<Option<Hotkey>> = const { Cell::new(None) };
    static DICTATE: Cell<Chord> = const { Cell::new(Chord::CtrlWin) };
}

/// Takes the shortcuts kept at `prefs`; one that no longer passes is the usual one.
pub fn start(prefs: &Path) {
    let prefs = HubPrefs::load(prefs);
    let chord = Chord::ALL
        .into_iter()
        .find(|chord| chord.to_string() == prefs.dictation_key)
        .unwrap_or_default();
    let talk = prefs.talk_key.parse().ok();
    TALK.set(talk.filter(|&key| refused(key, chord).is_none()));
    DICTATE.set(chord);
    nyx_voice::hold_with(chord);
}

pub fn talk() -> Hotkey {
    TALK.get().unwrap_or_default()
}

pub fn dictate() -> Chord {
    DICTATE.get()
}

/// Has `text`, such as "Win+Alt+J", held to talk from now on; an empty one is the usual again.
pub fn set_talk(text: &str) -> Result<(), String> {
    let key: Hotkey = if text.trim().is_empty() {
        Hotkey::default()
    } else {
        let sentence = |why: String| {
            let why = why.trim();
            let first = why.chars().next().map(|c| c.to_uppercase().to_string());
            let rest = why.chars().skip(1).collect::<String>();
            format!("{}{rest}. Örnek: Win+Alt+J", first.unwrap_or_default())
        };
        text.parse()
            .map_err(|e: nyx_voice::HotkeyError| sentence(e.to_string()))?
    };
    if let Some(why) = refused(key, dictate()) {
        return Err(why.into());
    }
    voice::use_hotkey(key)?;
    let old = TALK.replace(Some(key));
    keep(|prefs| prefs.talk_key = key.to_string()).inspect_err(|_| {
        TALK.set(old);
        let _ = voice::use_hotkey(talk());
    })
}

/// Has the chord at `index` in [`Chord::ALL`] held to dictate from now on.
pub fn set_dictate(index: i32) -> Result<(), String> {
    let chord = usize::try_from(index)
        .ok()
        .and_then(|i| Chord::ALL.get(i).copied())
        .unwrap_or_default();
    if refused(talk(), chord) == Some(DICTATES) {
        return Err(format!(
            "Konuşma kısayolu ({}) bu tuşlarla başlıyor.",
            talk()
        ));
    }
    keep(|prefs| prefs.dictation_key = chord.to_string())?;
    DICTATE.set(chord);
    nyx_voice::hold_with(chord);
    Ok(())
}

fn keep(change: impl FnOnce(&mut HubPrefs)) -> Result<(), String> {
    island::write(change).map_err(|e| format!("Kısayol kaydedilemedi: {e}"))
}

/// Why `key` cannot be the one held to talk while `chord` is held to dictate.
fn refused(key: Hotkey, chord: Chord) -> Option<&'static str> {
    let (ctrl, shift, alt, win) = key.held();
    let name = key.main();
    let function = name.len() > 1 && name.starts_with('F');
    let one = |keys: &str| name.len() == 1 && keys.contains(&name);
    let digit = one("0123456789");
    let (needs_ctrl, needs_shift) = chord.keys();
    if OURS
        .iter()
        .any(|ours| ours.parse::<Hotkey>().is_ok_and(|ours| ours == key))
    {
        Some(MINE)
    } else if win && !alt && (ctrl || !needs_ctrl) && (shift || !needs_shift) {
        Some(DICTATES)
    } else if win {
        let used = match (ctrl, shift, alt) {
            (false, false, false) => true,
            (true, false, false) => digit || one(WITH_CTRL) || name == "F4",
            (false, true, false) => digit || one(WITH_SHIFT),
            (false, false, true) => digit || one(WITH_ALT),
            // Win+Ctrl+Alt+Shift opens Office.
            (true, true, true) => true,
            _ => false,
        };
        used.then_some(WINDOWS)
    } else if name == "F4" && (alt || ctrl) || name == "F10" && shift || name == "Boşluk" && alt {
        Some(WINDOWS)
    } else if function {
        None
    } else {
        // Ctrl+Alt is AltGr, and one of them alone is in every program's menus.
        (!(ctrl || alt) || !shift).then_some(TYPES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn why(key: &str) -> Option<&'static str> {
        refused(key.parse().expect(key), Chord::CtrlWin)
    }

    #[test]
    fn what_windows_typing_or_nyx_uses_is_refused() {
        for key in [
            "Win+L",
            "Win+F5",
            "Win+Shift+S",
            "Win+Shift+3",
            "Win+Alt+R",
            "Win+Alt+K",
            "Alt+F4",
            "Alt+Space",
            "Shift+F10",
            "Ctrl+Alt+Shift+Win+W",
        ] {
            assert!([Some(WINDOWS), Some(DICTATES)].contains(&why(key)), "{key}");
        }
        for key in ["Ctrl+C", "Alt+F", "Shift+A", "Ctrl+Alt+Q", "Ctrl+Space"] {
            assert_eq!(why(key), Some(TYPES), "{key}");
        }
        for key in OURS {
            assert_eq!(why(key), Some(MINE), "{key}");
        }
        for key in ["Win+Alt+N", "Win+Alt+J", "Ctrl+Shift+K", "F13", "Ctrl+F9"] {
            assert_eq!(why(key), None, "{key}");
        }
    }

    #[test]
    fn one_that_begins_with_the_keys_of_dictation_is_refused() {
        let key: Hotkey = "Win+Shift+K".parse().unwrap();
        assert_eq!(refused(key, Chord::CtrlWin), None);
        assert_eq!(refused(key, Chord::ShiftWin), Some(DICTATES));
        assert_eq!(why("Ctrl+Win+K"), Some(DICTATES));
    }

    #[test]
    fn a_choice_is_kept_and_a_broken_one_is_the_usual() {
        let dir = std::env::temp_dir().join(format!("nyx-keys-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hub.json");
        island::keep_in(Some(file.clone()));
        set_talk("win + alt + j").unwrap();
        set_dictate(1).unwrap();
        assert!(set_talk("Win+L").is_err() && set_talk("K").is_err());
        assert!(set_talk("Win+Shift+K").is_err());
        start(&file);
        assert_eq!(talk().to_string(), "Win+Alt+J");
        assert_eq!(dictate(), Chord::ShiftWin);
        std::fs::write(&file, r#"{"talk_key":"Win+L","dictation_key":"Esc"}"#).unwrap();
        start(&file);
        assert_eq!((talk(), dictate()), (Hotkey::default(), Chord::CtrlWin));
        island::keep_in(None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
