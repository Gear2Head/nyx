//! The language of what the windows show. The texts in the `.slint` files are Turkish; their other
//! languages lie in `translations` and are part of the program.

use i_slint_core::SlintContext;
use nyx_lang::Language;

use crate::language;

/// The one of the two that is in the language of the windows, for the few texts that only they and
/// the tray menu show and that are no `.slint` file's.
pub fn pick(turkish: &'static str, english: &'static str) -> &'static str {
    match language::current() {
        Language::Turkish => turkish,
        Language::English => english,
    }
}

/// Its name in the translations: none for the one the `.slint` files are written in.
fn name(language: Language) -> &'static str {
    match language {
        Language::Turkish => "",
        other => other.tag(),
    }
}

/// Shows every window in `language`, the open ones too. Needs the platform, not a window: Slint
/// would else pick the language of Windows for the first one.
pub fn show_language(language: Language) {
    let Some(slint) = SlintContext::current() else {
        return;
    };
    // The order the build bundles them in: the source, then the folders of `translations` by name.
    // With "." for decimals in each, as the shapes drawn from numbers need it.
    slint.set_bundled_languages(Language::ALL.map(|language| (name(language).into(), '.')));
    // Fails only for a language that is not in the list.
    let _ = slint.select_bundled_translation(name(language));
}

#[cfg(test)]
mod tests {
    use std::{path::Path, rc::Rc};

    use nyx_light::ui::{AppWindow, Shell};
    use slint::{
        ComponentHandle, PlatformError,
        platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        },
    };

    use super::*;

    struct Offscreen;

    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }

    #[test]
    fn an_open_window_changes_its_language() {
        slint::platform::set_platform(Box::new(Offscreen)).unwrap();
        language::apply(Language::Turkish);
        let window = AppWindow::new().unwrap();
        let shell = window.global::<Shell>();
        assert_eq!(shell.get_connect_text(), "Işık ara");
        assert_eq!(pick("Çık", "Quit"), "Çık");
        language::apply(Language::English);
        assert_eq!(shell.get_connect_text(), "Find lights");
        assert_eq!(pick("Çık", "Quit"), "Quit");
        language::apply(Language::Turkish);
        assert_eq!(shell.get_connect_text(), "Işık ara");
    }

    /// The list above is what the build put in, or a window would show another language.
    #[test]
    fn the_languages_are_the_folders_of_the_translations() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../translations");
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_dir())
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.push(String::new());
        names.sort();
        assert_eq!(names, Language::ALL.map(name));
        for name in ["bridge", "clip", "light", "update"] {
            let po = format!("../../translations/en/LC_MESSAGES/nyx-{name}.po");
            let po = Path::new(env!("CARGO_MANIFEST_DIR")).join(po);
            assert!(po.exists(), "{}", po.display());
        }
    }
}
