//! `nyxfall.exe --select [--owner PID]`: tells Nyx what text is selected in the window in front. One
//! JSON line comes on stdin and one goes back on stdout.
//!
//! ```text
//! in:  {"window":1234,"pid":42}
//! out: {"text":"Merhaba","copy":false,"why":null}   {"text":null,"copy":true,"why":null}
//! ```
//!
//! UI Automation is asked first, which changes nothing. Where it tells no selection, `copy` says
//! that Nyx may press Ctrl+C there: never in a console or terminal, where that ends what runs, in a
//! password field or in a full-screen game. The text itself is never logged.

use std::io::{BufRead, Read, Write};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use crate::guard::{self, Uia, Win};
use crate::token;

/// The longest line read from Nyx.
const MAX_LINE: u64 = 4 << 10;
/// The most characters told: one more than Nyx uses, so she knows of the rest.
const MAX_TEXT: i32 = 8001;

const FAILED: &str = "Seçili metne bakamadım.";
const CHANGED: &str = "Öndeki pencere değişti, yeniden dene.";
const LOCKED: &str = "Kilit ya da izin ekranı açıkken seçileni alamam.";
const AS_ADMIN: &str = "Yönetici olarak çalışan bir programdan seçileni alamam.";
const PASSWORD: &str = "Burası parola alanı olabilir, oradan bir şey almam.";
const NOT_HERE: &str = "Bu pencereden seçileni alamıyorum.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct In {
    window: isize,
    pid: u32,
}

#[derive(Debug, Default, Serialize, PartialEq)]
struct Out {
    text: Option<String>,
    /// Nothing was told, and Ctrl+C does no harm there.
    copy: bool,
    why: Option<&'static str>,
}

pub fn serve(owner: Option<u32>) -> bool {
    let out = run(owner).unwrap_or_else(|why| Out {
        why: Some(why),
        ..Out::default()
    });
    serde_json::to_string(&out).is_ok_and(|line| {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{line}")
            .and_then(|()| stdout.flush())
            .is_ok()
    })
}

fn run(owner: Option<u32>) -> Result<Out, &'static str> {
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .take(MAX_LINE)
        .read_line(&mut line)
        .map_err(|_| FAILED)?;
    let input: In = serde_json::from_str(&line).map_err(|_| FAILED)?;
    // SAFETY: COM for UI Automation on this thread, for the life of the process.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|_| FAILED)?;
    let window = guard::live(HWND(input.window as *mut _), input.pid).ok_or(CHANGED)?;
    look(&Screen {
        uia: Uia::new().map_err(|_| FAILED)?,
        window,
        owner,
    })
}

/// The window in front; tests have their own.
trait Place {
    /// Whether it is still in front and may be looked at.
    fn open(&self) -> Result<(), &'static str>;
    /// Also when that cannot be told.
    fn password(&self) -> bool;
    fn selected(&self) -> Option<String>;
    /// A console, a terminal inside another program, or what may be either.
    fn terminal(&self) -> bool;
    fn full_screen(&self) -> bool;
}

fn look(place: &impl Place) -> Result<Out, &'static str> {
    place.open()?;
    if place.password() {
        return Err(PASSWORD);
    }
    if let Some(text) = place.selected() {
        return Ok(Out {
            text: Some(text),
            ..Out::default()
        });
    }
    if place.terminal() || place.full_screen() {
        return Err(NOT_HERE);
    }
    // The questions above take a moment, in which the focus may have moved.
    place.open()?;
    if place.password() {
        return Err(PASSWORD);
    }
    Ok(Out {
        copy: true,
        ..Out::default()
    })
}

struct Screen {
    uia: Uia,
    window: Win,
    owner: Option<u32>,
}

impl Place for Screen {
    fn open(&self) -> Result<(), &'static str> {
        if !guard::input_desktop_is_default() {
            return Err(LOCKED);
        }
        if guard::foreground_root() != Some(self.window) {
            return Err(CHANGED);
        }
        // Windows drops keys for a program with more rights. One that may not be read has them.
        let own = token::own().map_err(|_| AS_ADMIN)?.integrity;
        let theirs = token::of(self.window.pid())
            .map_err(|_| AS_ADMIN)?
            .integrity;
        if theirs > own {
            return Err(AS_ADMIN);
        }
        Ok(())
    }

    fn password(&self) -> bool {
        self.uia.no_password_focused().is_err()
    }

    fn selected(&self) -> Option<String> {
        self.uia.selected(&self.uia.focus(), MAX_TEXT)
    }

    fn terminal(&self) -> bool {
        let focus = self.uia.focus();
        guard::allowed(self.window, self.owner).is_err()
            || self.uia.in_terminal(&focus).unwrap_or(true)
            || guard::hides_terminal(self.window, &self.uia, &focus)
    }

    fn full_screen(&self) -> bool {
        lantern_game::foreground::current().is_none_or(|w| w.covers_monitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        closed: Option<&'static str>,
        password: bool,
        selected: Option<&'static str>,
        terminal: bool,
        full_screen: bool,
    }

    impl Place for Fake {
        fn open(&self) -> Result<(), &'static str> {
            self.closed.map_or(Ok(()), Err)
        }
        fn password(&self) -> bool {
            self.password
        }
        fn selected(&self) -> Option<String> {
            assert!(!self.password, "a password is never read");
            self.selected.map(str::to_owned)
        }
        fn terminal(&self) -> bool {
            self.terminal
        }
        fn full_screen(&self) -> bool {
            self.full_screen
        }
    }

    #[test]
    fn a_selection_that_is_told_needs_no_copy() {
        let told = |place: &Fake| {
            let out = look(place).unwrap();
            assert!(!out.copy && out.why.is_none());
            out.text
        };
        let selected = Some("seçili");
        for place in [
            Fake {
                selected,
                ..Fake::default()
            },
            // Asking changes nothing, so it is fine in a terminal and over the whole screen.
            Fake {
                selected,
                terminal: true,
                full_screen: true,
                ..Fake::default()
            },
        ] {
            assert_eq!(told(&place).as_deref(), selected);
        }
    }

    #[test]
    fn ctrl_c_is_allowed_only_where_it_does_no_harm() {
        let copy = Out {
            copy: true,
            ..Out::default()
        };
        assert_eq!(look(&Fake::default()), Ok(copy));
        let terminal = Fake {
            terminal: true,
            ..Fake::default()
        };
        assert_eq!(look(&terminal), Err(NOT_HERE));
        let game = Fake {
            full_screen: true,
            ..Fake::default()
        };
        assert_eq!(look(&game), Err(NOT_HERE));
        let password = Fake {
            password: true,
            selected: Some("gizli"),
            ..Fake::default()
        };
        assert_eq!(look(&password), Err(PASSWORD));
        let gone = Fake {
            closed: Some(CHANGED),
            selected: Some("x"),
            ..Fake::default()
        };
        assert_eq!(look(&gone), Err(CHANGED));
    }
}
