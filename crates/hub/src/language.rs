//! The language Nyx is spoken to in and answers in: read once at the start, changed in Ayarlar.

use std::{
    path::Path,
    sync::atomic::{AtomicU8, Ordering},
};

use nyx_lang::Language;

use crate::{interface, island, settings::HubPrefs};

/// Its place in [`Language::ALL`]; the threads that read and speak ask for it too.
static CURRENT: AtomicU8 = AtomicU8::new(0);

// Each test has its own, as they run side by side.
#[cfg(test)]
thread_local! {
    static OF_TEST: std::cell::Cell<Language> = const { std::cell::Cell::new(Language::Turkish) };
}

/// Reads the choice kept at `prefs`.
pub fn start(prefs: &Path) {
    apply(HubPrefs::load(prefs).language);
}

pub fn current() -> Language {
    #[cfg(test)]
    return OF_TEST.get();
    #[cfg(not(test))]
    Language::ALL
        .get(usize::from(CURRENT.load(Ordering::Relaxed)))
        .copied()
        .unwrap_or_default()
}

/// Changes to `language` at once and keeps the choice.
pub fn set(language: Language) -> Result<(), String> {
    apply(language);
    crate::voice::look_for_files();
    island::save(|prefs| prefs.language = language)
}

/// Uses `language` from now on, without keeping it; the windows show it too. Only on the UI thread.
pub fn apply(language: Language) {
    CURRENT.store(language.index() as u8, Ordering::Relaxed);
    nyx_voice::speak(language);
    #[cfg(test)]
    OF_TEST.set(language);
    interface::show_language(language);
}

/// Uses `language` in the test that runs.
#[cfg(test)]
pub fn test(language: Language) {
    OF_TEST.set(language);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_holds_at_once_and_after_a_restart() {
        let dir = std::env::temp_dir().join(format!("nyx-language-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hub.json");
        island::keep_in(Some(path.clone()));
        assert_eq!(current(), Language::Turkish);
        for language in [Language::English, Language::Turkish, Language::English] {
            set(language).unwrap();
            assert_eq!(current(), language);
            apply(Language::Turkish);
            start(&path);
            assert_eq!(current(), language);
        }
        island::keep_in(None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
