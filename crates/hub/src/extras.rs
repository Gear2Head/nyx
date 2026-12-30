//! The spoken commands of [`nyx_handy`]: what they ask is done here. Only a whole sentence is
//! taken, never a model's guess, and nothing of it is logged or remembered. A routine or a
//! sentence without the wake word starts none of them.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use nyx_handy::{Command, parse};

use crate::{
    bar, batteries, bluetooth,
    command::{self, Outcome},
    desktop, eject, journal, pin, rain, screenshot, screentime, wifi,
};

/// How long a deletion waits to be said again.
const CONFIRM_WAIT: Duration = Duration::from_secs(30);
const DELETE_WARNING: &str =
    "Bütün ekran süresi kayıtları silinecek. Silmek için yarım dakika içinde yeniden söyle.";

/// When a deletion was last warned about.
static DELETE_ASKED: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether `text` is one of these commands.
pub fn taken(text: &str) -> bool {
    parse(text).is_some()
}

/// Whether `text` holds a network's password, which goes on to no model.
pub fn password(text: &str) -> bool {
    parse(text) == Some(Command::WifiPassword)
}

/// Does what `text` asks, or starts it on a thread when Windows may block; `None` when it is none
/// of these.
pub fn heard(text: &str, ticket: u64) -> Option<Outcome> {
    let command = parse(text)?;
    let changes = matches!(
        command,
        Command::WifiConnect(_)
            | Command::BluetoothConnect { .. }
            | Command::ScreenTimeSwitch(_)
            | Command::ScreenTimeDelete
            | Command::RainSwitch(_)
            | Command::Screenshot
            | Command::KeepOnTop(_)
            | Command::Eject(_)
            | Command::DesktopIcons(_)
    );
    let outcome = run(command, ticket);
    // Else "geri al" would take back an older command for it. A deletion only warned of did nothing.
    if changes && outcome != Outcome::Done(DELETE_WARNING.into()) {
        journal::other_by(&outcome, ticket);
    }
    Some(outcome)
}

fn run(command: Command, ticket: u64) -> Outcome {
    match command {
        Command::WifiList => command::later(ticket, wifi::list),
        Command::WifiConnect(name) => command::later(ticket, move || wifi::connect(&name)),
        Command::WifiPassword => Outcome::Failed(
            "Şifreyle bağlanmıyorum. Ağa bir kez Windows'tan bağlan, sonra adını söyle.".into(),
        ),
        Command::BluetoothConnect { name, kind } => {
            command::later(ticket, move || bluetooth::connect(&name, kind))
        }
        Command::ScreenTime { period, app } => done(screentime::report(period, app.as_deref())),
        Command::ScreenTimeSwitch(on) => done(screentime::switch(on)),
        Command::ScreenTimeDelete => {
            let mut asked = DELETE_ASKED.lock().unwrap_or_else(|e| e.into_inner());
            if confirmed(&mut asked, Instant::now()) {
                done(screentime::delete())
            } else {
                Outcome::Done(DELETE_WARNING.into())
            }
        }
        Command::RainSwitch(on) => done(rain::switch(on)),
        Command::Screenshot => command::later(ticket, screenshot::take),
        Command::KeepOnTop(true) => {
            // Asked now: once the command bar is gone, another window may be in front.
            let window = bar::target();
            command::later(ticket, move || pin::hold(window))
        }
        Command::KeepOnTop(false) => command::later(ticket, pin::let_go),
        Command::Eject(letter) => command::later(ticket, move || eject::eject(letter)),
        Command::DesktopIcons(show) => command::later(ticket, move || desktop::icons(show)),
        Command::Batteries => command::later(ticket, batteries::report),
    }
}

fn done(result: Result<String, String>) -> Outcome {
    match result {
        Ok(line) => Outcome::Done(line),
        Err(why) => Outcome::Failed(why),
    }
}

/// Whether the command was said again in time; else it is noted as warned at `now`.
fn confirmed(asked: &mut Option<Instant>, now: Instant) -> bool {
    if asked
        .take()
        .is_some_and(|at| now.saturating_duration_since(at) <= CONFIRM_WAIT)
    {
        return true;
    }
    *asked = Some(now);
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate;

    #[test]
    fn a_deletion_is_said_twice() {
        let now = Instant::now();
        let mut asked = None;
        assert!(!confirmed(&mut asked, now));
        assert!(confirmed(&mut asked, now + CONFIRM_WAIT));
        assert!(!confirmed(&mut asked, now));
        assert!(!confirmed(
            &mut asked,
            now + CONFIRM_WAIT + Duration::from_secs(1)
        ));
    }

    #[test]
    fn what_touches_the_computer_stops_at_the_gate() {
        gate::held();
        for text in [
            "wifi ağlarını listele",
            "ev ağına bağlan",
            "kulaklığıma bağlan",
            "ekran görüntüsü al",
            "pencereyi üstte tut",
            "üstte tutmayı bırak",
            "usb'yi çıkar",
            "masaüstü simgelerini gizle",
            "cihazların pili",
        ] {
            assert_eq!(heard(text, 1), Some(Outcome::Running), "{text}");
            assert_eq!(gate::held(), ["command"], "{text}");
        }
        assert!(matches!(
            heard("ev ağına şifre 1234 ile bağlan", 1),
            Some(Outcome::Failed(why)) if !why.contains("1234")
        ));
        assert_eq!(heard("ışıkları aç", 1), None);
    }

    /// What `voice` asks before these commands must leave their sentences alone.
    #[test]
    fn no_earlier_reader_of_a_sentence_takes_one_of_these() {
        for text in [
            "ekran görüntüsü al",
            "ekranın resmini çek",
            "ekran sürem ne kadar",
            "ekran süresi kayıtlarını sil",
            "wifi ağlarını listele",
            "ofis ağına bağlan",
            "kulaklığıma bağlan",
            "yağmur uyarısını aç",
            "pencereyi üstte tut",
            "üstte tutmayı bırak",
            "usb'yi çıkar",
            "masaüstü simgelerini gizle",
            "kulaklığımın pili ne kadar",
        ] {
            assert!(taken(text), "{text}");
            assert_eq!(crate::screen::goal(text), None, "{text}");
            assert!(!crate::screen::question(text), "{text}");
            assert!(crate::memory::parse(text).is_none(), "{text}");
            assert!(
                crate::document::ask(text, nyx_voice::Trigger::Wake).is_none(),
                "{text}"
            );
            assert!(!crate::dictation::wanted(text), "{text}");
        }
    }
}
