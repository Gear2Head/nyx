//! The gate in front of everything Nyx changes or starts on this computer: every such call asks
//! [`pass`] right before it. It is always open in the app and always shut in a test build, whose
//! commands are only noted, so no test can cut the network, open a program or press a key.

#[cfg(not(test))]
pub(crate) fn pass(_what: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
pub(crate) use shut::*;

#[cfg(test)]
mod shut {
    use std::cell::RefCell;

    use crate::command::Action;

    thread_local! {
        static HELD: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static RAN: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn pass(what: &str) -> Result<(), String> {
        HELD.with_borrow_mut(|held| held.push(what.to_owned()));
        Err("Testler bilgisayara dokunmaz.".into())
    }

    /// What was held back on this thread since the last call.
    pub(crate) fn held() -> Vec<String> {
        HELD.take()
    }

    pub(crate) fn note(action: &Action) {
        RAN.with_borrow_mut(|ran| ran.push(action.clone()));
    }

    /// The commands that would have run on this thread since the last call.
    pub(crate) fn ran() -> Vec<Action> {
        RAN.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{self, Action, Media, Outcome, Site, Wireless};

    #[test]
    fn no_command_of_a_test_reaches_the_computer() {
        held();
        ran();
        for action in [
            Action::Radio(Wireless::Wifi, false),
            Action::Radio(Wireless::Bluetooth, false),
            Action::Screen(-20),
            Action::SetScreen(10),
            Action::Volume(-10),
            Action::SetVolume(0),
            Action::Site("https://example.com/".into()),
            Action::Search(Site::Spotify, "kedi".into()),
            Action::Search(Site::Google, "kedi".into()),
            Action::Playlist("kedi".into()),
        ] {
            let outcome = command::run(action.clone(), "Tamam.".into(), 1);
            assert_eq!(outcome, Outcome::Running, "{action:?}");
            assert_eq!(held().len(), 1, "{action:?}");
            assert_eq!(ran(), [action]);
        }
        // Without the island there is no player to press.
        let media = command::run(Action::Media(Media::Pause), String::new(), 1);
        assert!(matches!(media, Outcome::Failed(_)));
        // What does not go through a command stops as well.
        assert!(command::open_url("https://example.com/").is_err());
        assert!(crate::system::set_radio(Wireless::Wifi, false).is_err());
        assert!(crate::system::screen(|now| now).is_err());
        assert!(crate::island::volume::change(|now| now).is_err());
        assert!(crate::win::set_autostart(false).is_err());
        crate::voice::open_command_log();
        crate::voice::download();
        assert_eq!(held().len(), 7);
    }
}
