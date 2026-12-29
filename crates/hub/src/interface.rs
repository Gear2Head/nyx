//! The language of what the windows show. The texts in the `.slint` files are Turkish; their other
//! languages lie in `translations` and are part of the program.

use i_slint_core::SlintContext;

/// The texts as they are written in the `.slint` files.
pub const TURKISH: &str = "";
pub const ENGLISH: &str = "en";

/// Shows every window in `language`, the open ones too. Needs the platform, not a window: Slint
/// would else pick the language of Windows for the first one.
pub fn show_language(language: &str) {
    let Some(slint) = SlintContext::current() else {
        return;
    };
    // The order the build bundles them in: the source, then the folders of `translations` by name.
    // With "." for decimals in each, as the shapes drawn from numbers need it.
    slint.set_bundled_languages([TURKISH, ENGLISH].map(|name| (name.into(), '.')));
    // Fails only for a language that is not in the list.
    let _ = slint.select_bundled_translation(language);
}
