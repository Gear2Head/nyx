//! `nyxfall.exe --dictate [--owner PID]`: writes one dictated text where the cursor is, for Nyx.
//! One JSON line comes on stdin and one goes back on stdout; Nyx closes stdin to stop it.
//!
//! ```text
//! in:  {"window":1234,"pid":42,"text":"Merhaba, yarın geliyorum."}
//! out: {"written":25,"why":null}   {"written":16,"why":"İmleç başka bir yere geçti."}
//! ```
//!
//! The text goes out as Unicode key input, so the clipboard is never touched. Everything is checked
//! again before each few characters, and the text itself is never printed or logged.
//!
//! With `"paste":true` it goes out at once by Ctrl+V, after the same checks: on the clipboard marked
//! as nothing to keep, which then gets back what it held. A clipboard that could not be put back is not
//! touched, nor is what someone copies in between; the text is typed then.

use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN,
    VK_SHIFT,
};

use crate::guard::{self, Target, Uia, Win};
use crate::token;

/// The longest line read from Nyx, and the longest text in it, in characters.
const MAX_LINE: u64 = 16 << 10;
const MAX_TEXT: usize = 1000;
/// How many characters go out between two checks.
const CHUNK: usize = 16;
/// A moment for the program to take them, and between two looks at the held keys.
const PAUSE: Duration = Duration::from_millis(5);
/// How many looks a held modifier key is waited for: about two seconds.
const HELD_LOOKS: u32 = 400;
/// For the news of the clipboard to go round before the program is asked to read it.
const NEWS: Duration = Duration::from_millis(40);
/// How long a program gets to read it after Ctrl+V.
const TAKEN: Duration = Duration::from_millis(700);
/// `SECURITY_MANDATORY_HIGH_RID`: a program run as administrator.
pub const ADMIN: u32 = 0x3000;

const STOPPED: &str = "Yazma durduruldu.";
const HELD: &str = "Enter, Ctrl, Alt, Shift ya da Windows tuşu basılı kaldı; bırakıp yeniden dene.";
const CHANGED: &str = "Öndeki pencere değişti.";
const MOVED: &str = "İmleç başka bir yere geçti.";
const AS_ADMIN: &str = "Yönetici olarak çalışan bir programa yazamam.";
const CUT_OFF: &str = "Windows yazmayı kesti, bir kısmı yazılmış olabilir.";
const NOT_BACK: &str = "Yazdım ama panoda önceden duranı geri koyamadım.";
const LOCKED: &str = "Kilit ya da izin ekranı açıkken yazamam.";
const PASSWORD: &str = "Burası parola alanı olabilir, oraya yazmam.";
const TERMINAL: &str = "Komut satırına yazmam.";
const NO_FIELD: &str = "İmleç bir yazı alanında değil; önce yazacağın yere tıkla.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct In {
    window: isize,
    pid: u32,
    text: String,
    #[serde(default)]
    paste: bool,
}

/// How many characters were written, and why not all of them.
#[derive(Debug, Default, Serialize, PartialEq)]
struct Out {
    written: usize,
    why: Option<String>,
}

/// Nyx closed the pipe.
static STOP: AtomicBool = AtomicBool::new(false);

pub fn serve(owner: Option<u32>) -> bool {
    let out = run(owner).unwrap_or_else(|why| Out {
        why: Some(why),
        ..Out::default()
    });
    let told = serde_json::to_string(&out).is_ok_and(|line| {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{line}")
            .and_then(|()| stdout.flush())
            .is_ok()
    });
    told && out.why.is_none()
}

fn run(owner: Option<u32>) -> Result<Out, String> {
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .take(MAX_LINE)
        .read_line(&mut line)
        .map_err(|_| "Yazılacak metin okunamadı.")?;
    let input = parse(&line)?;
    std::thread::spawn(|| {
        // Nothing more is sent; the read ends when Nyx closes the pipe or is gone.
        let _ = std::io::stdin().lock().read(&mut [0]);
        STOP.store(true, Ordering::SeqCst);
    });
    // SAFETY: COM for UI Automation on this thread, for the life of the process.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|_| "Yazı alanı denetlenemedi.")?;
    let window = guard::live(HWND(input.window as *mut _), input.pid).ok_or(CHANGED)?;
    let mut place = Screen {
        uia: if input.paste {
            Uia::impatient()
        } else {
            Uia::new()
        }
        .map_err(|_| "Yazı alanı denetlenemedi.")?,
        window,
        owner,
        field: None,
        lent: None,
    };
    Ok(if input.paste {
        paste(&input.text, &mut place)
    } else {
        write(&input.text, &mut place)
    })
}

/// Nyx's line, checked. A control character could send or run what is written.
fn parse(line: &str) -> Result<In, String> {
    let input: In = serde_json::from_str(line).map_err(|_| "Yazılacak metin okunamadı.")?;
    if input.text.is_empty()
        || input.text.chars().count() > MAX_TEXT
        || input.text.chars().any(breaks)
    {
        return Err("Bu metin yazılamaz.".into());
    }
    Ok(input)
}

/// Whether `c` may do more than put a character there: break the line, or turn the text around it.
fn breaks(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Where the text goes; tests have their own.
trait Place {
    /// Whether the text may go there right now.
    fn check(&mut self) -> Result<(), String>;
    /// A modifier key is down, which would turn letters into shortcuts, or Enter, whose repeats
    /// would send what is written.
    fn held(&self) -> bool;
    fn stopped(&self) -> bool;
    fn send(&mut self, text: &str) -> Result<(), String>;
    fn pause(&mut self);
    /// Puts the text on the clipboard; `false` when that would lose what the user has there. Fails
    /// when it is lost.
    fn lend(&mut self, text: &str) -> Result<bool, nyx_clip::Lost>;
    /// Presses Ctrl+V and leaves the program time to take the text.
    fn press(&mut self) -> Result<(), String>;
    /// The lent text still is what Ctrl+V would paste.
    fn stands(&self) -> bool;
    /// Puts back what the user had, unless they copied since; `false` when that failed.
    fn give_back(&mut self) -> bool;
}

fn write(text: &str, place: &mut impl Place) -> Out {
    let chars: Vec<char> = text.chars().collect();
    let mut written = 0;
    for chunk in chars.chunks(CHUNK) {
        if let Err(why) = put(&chunk.iter().collect::<String>(), place) {
            return Out {
                written,
                why: Some(why),
            };
        }
        written += chunk.len();
        place.pause();
    }
    Out {
        written,
        ..Out::default()
    }
}

/// Pastes `text` whole, or types it when the clipboard cannot be borrowed.
fn paste(text: &str, place: &mut impl Place) -> Out {
    // First, so that a text that goes nowhere is never on the clipboard.
    if let Err(why) = ready(place) {
        return Out {
            why: Some(why),
            ..Out::default()
        };
    }
    match place.lend(text) {
        Ok(true) => {}
        Ok(false) => return write(text, place),
        Err(nyx_clip::Lost) => {
            let out = write(text, place);
            return Out {
                why: out.why.or_else(|| Some(NOT_BACK.into())),
                ..out
            };
        }
    }
    // Lending took a moment, in which the user may have gone elsewhere or copied something.
    let pressed = match ready(place) {
        Ok(()) if !place.stands() => {
            place.give_back();
            return write(text, place);
        }
        Ok(()) => place.press(),
        Err(why) => Err(why),
    };
    let back = place.give_back();
    match pressed {
        Ok(()) => Out {
            written: text.chars().count(),
            why: (!back).then(|| NOT_BACK.into()),
        },
        Err(why) => Out {
            written: 0,
            why: Some(why),
        },
    }
}

/// Sends a few characters once no key is held that would change them and everything still is as it must be.
fn put(chunk: &str, place: &mut impl Place) -> Result<(), String> {
    ready(place)?;
    place.send(chunk)
}

/// Waits until no such key is held, and checks that everything still is as it must be.
fn ready(place: &mut impl Place) -> Result<(), String> {
    for _ in 0..HELD_LOOKS {
        if place.stopped() {
            return Err(STOPPED.into());
        }
        if !place.held() {
            place.check()?;
            // The check takes a moment, in which a key may have gone down.
            if !place.held() {
                return Ok(());
            }
        }
        place.pause();
    }
    Err(HELD.into())
}

/// The window Nyx was opened over.
struct Screen {
    uia: Uia,
    window: Win,
    owner: Option<u32>,
    /// The control the first characters went to.
    field: Option<Target>,
    /// The user's clipboard while the text is on it.
    lent: Option<nyx_clip::Lent>,
}

impl Place for Screen {
    fn check(&mut self) -> Result<(), String> {
        if !guard::input_desktop_is_default() {
            return Err(LOCKED.into());
        }
        // Another tab of the same window counts as the same place.
        if guard::foreground_root() != Some(self.window) {
            return Err(CHANGED.into());
        }
        let own = token::own().map_err(|_| AS_ADMIN)?.integrity;
        // One that may not be read has more rights than this process.
        let theirs = token::of(self.window.pid())
            .map_err(|_| AS_ADMIN)?
            .integrity;
        if theirs > own || theirs >= ADMIN {
            return Err(AS_ADMIN.into());
        }
        guard::allowed(self.window, self.owner).map_err(sentence)?;
        self.uia.no_password_focused().map_err(|_| PASSWORD)?;
        let now = self.uia.focus();
        match &self.field {
            Some(field) if self.uia.stays(field, &now) => {}
            Some(_) => return Err(MOVED.into()),
            None => {
                if self.uia.in_terminal(&now).ok_or(NO_FIELD)? {
                    return Err(TERMINAL.into());
                }
                // Outside a field a letter may be a shortcut of the program or the page.
                if !now.editable {
                    return Err(NO_FIELD.into());
                }
                self.field = Some(now);
            }
        }
        // The questions above take a moment.
        if guard::foreground_root() != Some(self.window) {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    fn held(&self) -> bool {
        [VK_LWIN, VK_RWIN, VK_MENU, VK_SHIFT, VK_CONTROL, VK_RETURN]
            .into_iter()
            .any(down)
    }

    fn stopped(&self) -> bool {
        STOP.load(Ordering::SeqCst) || down(VK_ESCAPE)
    }

    fn send(&mut self, text: &str) -> Result<(), String> {
        guard::type_text(text).map_err(|_| CUT_OFF.into())
    }

    fn pause(&mut self) {
        std::thread::sleep(PAUSE);
    }

    fn lend(&mut self, text: &str) -> Result<bool, nyx_clip::Lost> {
        self.lent = nyx_clip::lend(text)?;
        if self.lent.is_some() {
            std::thread::sleep(NEWS);
        }
        Ok(self.lent.is_some())
    }

    fn press(&mut self) -> Result<(), String> {
        let pressed = guard::press_paste().map_err(|_| CUT_OFF.into());
        // Even cut off, it may have been taken for a paste.
        std::thread::sleep(TAKEN);
        pressed
    }

    fn stands(&self) -> bool {
        self.lent.as_ref().is_some_and(nyx_clip::Lent::stands)
    }

    fn give_back(&mut self) -> bool {
        self.lent.take().is_none_or(nyx_clip::Lent::give_back)
    }
}

fn down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: plain query; the high bit is set while the key is down.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// A reason of the guard, written to go on after a colon, as a sentence of its own.
fn sentence(why: String) -> String {
    let mut chars = why.chars();
    let first = chars.next().map(|c| match c {
        'i' => 'İ'.to_string(),
        c => c.to_uppercase().collect(),
    });
    format!("{}{}.", first.unwrap_or_default(), chars.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field that takes text; what goes wrong is told by the number of the look at it.
    #[derive(Default)]
    struct Fake {
        got: String,
        checks: usize,
        /// The check that fails, counted from 1, and why.
        fails: Option<(usize, &'static str)>,
        /// How many looks the modifier stays down.
        held: std::cell::Cell<u32>,
        stop_after: Option<usize>,
        /// The clipboard holds something that could not be put back.
        private: bool,
        lent: Option<String>,
        /// How often the clipboard was borrowed and given back.
        lends: (usize, usize),
        /// It cannot be given back.
        stuck: bool,
        /// It took neither the text nor what was there before.
        lost: bool,
        /// Another program copies right after the text was lent.
        copied: bool,
        pastes: usize,
    }

    impl Place for Fake {
        fn check(&mut self) -> Result<(), String> {
            self.checks += 1;
            match self.fails {
                Some((at, why)) if at == self.checks => Err(why.into()),
                _ => Ok(()),
            }
        }
        fn held(&self) -> bool {
            let left = self.held.get();
            self.held.set(left.saturating_sub(1));
            left > 0
        }
        fn stopped(&self) -> bool {
            self.stop_after
                .is_some_and(|n| self.got.chars().count() >= n)
        }
        fn send(&mut self, text: &str) -> Result<(), String> {
            self.got.push_str(text);
            Ok(())
        }
        fn pause(&mut self) {}
        fn lend(&mut self, text: &str) -> Result<bool, nyx_clip::Lost> {
            if self.lost {
                return Err(nyx_clip::Lost);
            }
            if !self.private {
                self.lent = Some(text.into());
                self.lends.0 += 1;
            }
            Ok(!self.private)
        }
        fn press(&mut self) -> Result<(), String> {
            self.pastes += 1;
            self.got.push_str(self.lent.as_deref().expect("lent"));
            Ok(())
        }
        fn stands(&self) -> bool {
            !self.copied
        }
        fn give_back(&mut self) -> bool {
            self.lent.take().expect("lent");
            self.lends.1 += 1;
            !self.stuck
        }
    }

    const TEXT: &str = "Yarın öğleden sonra İzmir'e gidiyorum, şemsiyeyi unutma 🙂.";

    fn failed(written: usize, why: &str) -> Out {
        Out {
            written,
            why: Some(why.into()),
        }
    }

    #[test]
    fn a_text_arrives_whole_and_is_checked_before_every_part() {
        let mut place = Fake::default();
        let all = TEXT.chars().count();
        assert_eq!(
            write(TEXT, &mut place),
            Out {
                written: all,
                ..Out::default()
            }
        );
        assert_eq!(place.got, TEXT);
        assert_eq!(place.checks, all.div_ceil(CHUNK));
    }

    #[test]
    fn it_stops_where_a_check_fails_and_tells_how_far_it_came() {
        for (at, written) in [(1, 0), (3, 2 * CHUNK)] {
            let mut place = Fake {
                fails: Some((at, MOVED)),
                ..Fake::default()
            };
            assert_eq!(write(TEXT, &mut place), failed(written, MOVED));
            assert_eq!(place.got.chars().count(), written);
        }
        let mut place = Fake {
            stop_after: Some(CHUNK),
            ..Fake::default()
        };
        assert_eq!(write(TEXT, &mut place), failed(CHUNK, STOPPED));
    }

    #[test]
    fn nothing_goes_out_while_a_modifier_is_held() {
        let mut place = Fake::default();
        place.held.set(20);
        assert_eq!(write("abc", &mut place).why, None);
        assert_eq!(place.got, "abc", "once it was let go");
        let mut place = Fake::default();
        place.held.set(u32::MAX);
        assert_eq!(write("abc", &mut place), failed(0, HELD));
        assert_eq!(place.got, "");
    }

    #[test]
    fn a_paste_goes_out_whole_and_gives_the_clipboard_back() {
        let mut place = Fake::default();
        let out = paste(TEXT, &mut place);
        assert_eq!((out.written, out.why), (TEXT.chars().count(), None));
        assert_eq!((place.got.as_str(), place.pastes), (TEXT, 1));
        assert_eq!((place.checks, place.lends), (2, (1, 1)));
    }

    #[test]
    fn a_refused_paste_never_touches_the_clipboard() {
        // A password field, a terminal or another window: the first check tells.
        for why in [PASSWORD, TERMINAL, CHANGED] {
            let mut place = Fake {
                fails: Some((1, why)),
                ..Fake::default()
            };
            assert_eq!(paste(TEXT, &mut place), failed(0, why));
            assert_eq!((place.lends, place.pastes), ((0, 0), 0));
        }
        let mut place = Fake::default();
        place.held.set(u32::MAX);
        assert_eq!(paste(TEXT, &mut place), failed(0, HELD));
        assert_eq!(place.lends, (0, 0));
    }

    #[test]
    fn a_paste_refused_at_the_last_moment_still_gives_the_clipboard_back() {
        let mut place = Fake {
            fails: Some((2, MOVED)),
            ..Fake::default()
        };
        let out = paste(TEXT, &mut place);
        assert_eq!((out.written, out.why.as_deref()), (0, Some(MOVED)));
        assert_eq!((place.lends, place.pastes), ((1, 1), 0));
        assert_eq!(place.got, "");
    }

    #[test]
    fn a_clipboard_that_cannot_be_put_back_has_the_text_typed() {
        let mut place = Fake {
            private: true,
            ..Fake::default()
        };
        assert_eq!(paste(TEXT, &mut place).why, None);
        assert_eq!((place.got.as_str(), place.pastes), (TEXT, 0));
        let mut place = Fake {
            stuck: true,
            ..Fake::default()
        };
        let all = TEXT.chars().count();
        assert_eq!(paste(TEXT, &mut place), failed(all, NOT_BACK));
        let mut place = Fake {
            lost: true,
            ..Fake::default()
        };
        assert_eq!(paste(TEXT, &mut place), failed(all, NOT_BACK), "typed");
        assert_eq!((place.got.as_str(), place.pastes), (TEXT, 0));
    }

    #[test]
    fn what_someone_else_copied_meanwhile_is_not_pasted() {
        let mut place = Fake {
            copied: true,
            ..Fake::default()
        };
        let out = paste(TEXT, &mut place);
        assert_eq!((out.written, out.why), (TEXT.chars().count(), None));
        assert_eq!((place.got.as_str(), place.pastes), (TEXT, 0), "typed");
        assert_eq!(place.lends, (1, 1));
    }

    #[test]
    fn only_a_plain_short_text_is_taken() {
        let line =
            |text: &str| serde_json::json!({"window": 5, "pid": 7, "text": text}).to_string();
        assert_eq!(parse(&line(TEXT)).unwrap().text, TEXT);
        assert!(!parse(&line(TEXT)).unwrap().paste, "typed unless asked");
        let pasted = r#"{"window":5,"pid":7,"text":"a","paste":true}"#;
        assert!(parse(pasted).unwrap().paste);
        assert!(parse(&line(&"ş".repeat(MAX_TEXT))).is_ok());
        for bad in [
            "",
            "a\nb",
            "a\rb",
            "a\tb",
            "a\u{1b}b",
            "a\u{2028}b",
            "a\u{202e}b",
            "a\u{2066}b",
        ] {
            assert!(parse(&line(bad)).is_err(), "{bad:?}");
        }
        assert!(parse(&line(&"a".repeat(MAX_TEXT + 1))).is_err());
        assert!(parse(r#"{"window":5,"pid":7,"text":"a","run":"calc"}"#).is_err());
        assert!(parse("").is_err());
        // The longest text fits in the line whatever it is made of.
        assert!((line(&"🙂".repeat(MAX_TEXT)).len() as u64) < MAX_LINE);
    }

    #[test]
    fn a_reason_of_the_guard_becomes_a_sentence() {
        assert_eq!(sentence("komut".into()), "Komut.");
        assert_eq!(sentence("imleç".into()), "İmleç.");
        assert_eq!(sentence(String::new()), ".");
    }
}
