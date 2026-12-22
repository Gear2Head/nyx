//! Slint's winit backend with one exception: the window made while [`island`] runs gets the
//! island's own layered window instead of a winit one.

use std::{cell::RefCell, rc::Rc, time::Duration};

use i_slint_backend_winit::Backend;
use i_slint_core::{InternalToken, SlintContextWeak};
use slint::{
    PlatformError,
    platform::{Clipboard, EventLoopProxy, Platform, WindowAdapter},
};

thread_local! {
    /// Set while the island's window is made.
    static ISLAND: RefCell<Option<Rc<dyn WindowAdapter>>> = const { RefCell::new(None) };
}

/// Makes a window with `make` that gets `adapter` as its window.
pub fn island<T>(adapter: Rc<dyn WindowAdapter>, make: impl FnOnce() -> T) -> T {
    ISLAND.set(Some(adapter));
    let made = make();
    ISLAND.set(None);
    made
}

pub struct NyxPlatform(Backend);

impl NyxPlatform {
    pub fn install() -> Result<(), String> {
        let backend = Backend::builder()
            .with_renderer_name("software")
            .build()
            .map_err(|e| e.to_string())?;
        slint::platform::set_platform(Box::new(Self(backend))).map_err(|e| e.to_string())
    }
}

impl Platform for NyxPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        match ISLAND.take() {
            Some(island) => Ok(island),
            None => self.0.create_window_adapter(),
        }
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        self.0.run_event_loop()
    }

    fn process_events(
        &self,
        timeout: Option<Duration>,
        token: InternalToken,
    ) -> Result<std::ops::ControlFlow<()>, PlatformError> {
        self.0.process_events(timeout, token)
    }

    fn bind_context(&self, context: SlintContextWeak, token: InternalToken) {
        self.0.bind_context(context, token);
    }

    #[expect(
        deprecated,
        reason = "forwarded so the backend keeps its own behaviour"
    )]
    fn set_event_loop_quit_on_last_window_closed(&self, quit: bool) {
        self.0.set_event_loop_quit_on_last_window_closed(quit);
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        self.0.new_event_loop_proxy()
    }

    fn duration_since_start(&self) -> Duration {
        self.0.duration_since_start()
    }

    fn click_interval(&self) -> Duration {
        self.0.click_interval()
    }

    fn cursor_flash_cycle(&self) -> Duration {
        self.0.cursor_flash_cycle()
    }

    fn set_clipboard_text(&self, text: &str, clipboard: Clipboard) {
        self.0.set_clipboard_text(text, clipboard);
    }

    fn clipboard_text(&self, clipboard: Clipboard) -> Option<String> {
        self.0.clipboard_text(clipboard)
    }

    fn debug_log(&self, arguments: std::fmt::Arguments) {
        self.0.debug_log(arguments);
    }

    fn open_url(&self, url: &str) -> Result<(), PlatformError> {
        crate::gate::pass("open")?;
        self.0.open_url(url)
    }
}

#[cfg(test)]
mod tests {
    /// The platform calls the backend's hidden methods, which only hold for one exact version.
    #[test]
    fn slint_internals_match_slint() {
        let lock = include_str!("../../../Cargo.lock");
        let version = |name: &str| {
            let target = format!("name = \"{name}\"");
            let mut lines = lock.lines();
            lines
                .find(|line| line.trim_end() == target)
                .unwrap_or_else(|| panic!("{name} is in Cargo.lock"));
            let line = lines.next().expect("a version line");
            line.trim_end()
                .trim_start_matches("version = ")
                .trim_matches('"')
                .to_owned()
        };
        let slint = version("slint");
        assert_eq!(slint, "1.19.1", "update the pins in crates/hub/Cargo.toml");
        assert_eq!(version("i-slint-core"), slint);
        assert_eq!(version("i-slint-backend-winit"), slint);
    }
}
