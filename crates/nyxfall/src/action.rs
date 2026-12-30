//! The one action the model may answer with, checked before anything touches the screen, and the
//! step and time limits of a run. Pure logic, so every rule is tested without a screen.

use std::time::Duration;

use serde::Deserialize;

/// The longest text the model may type in one step.
pub const MAX_TEXT: usize = 200;
/// The longest text beside a point shown to the user.
pub const MAX_LABEL: usize = 60;
/// The longest answer to a question about the screen.
pub const MAX_ANSWER: usize = 300;
/// At most this many wheel notches per scroll.
pub const MAX_SCROLL: i32 = 10;
/// The longest reason a `fail` answer keeps.
const MAX_REASON: usize = 200;
/// Screenshots shrink to about this many pixels, a multiple of the vision patch on each side.
const MAX_PIXELS: u32 = 1288 * 728;
const PATCH: u32 = 28;

/// What the model answered, as it wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Action {
    Click {
        x: i64,
        y: i64,
    },
    /// Control `n` of the list the model was given, counted from 1.
    Pick {
        n: i64,
    },
    Type {
        text: String,
    },
    Key {
        combo: String,
    },
    Scroll {
        x: i64,
        y: i64,
        dy: i64,
    },
    Open {
        app: String,
    },
    Point {
        x: i64,
        y: i64,
        text: Option<String>,
    },
    Done {
        answer: Option<String>,
    },
    Fail {
        reason: String,
    },
}

/// How a model writes a point: pixels of the image it saw, or thousandths of its sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coords {
    Pixels,
    Thousandths,
}

/// The image the model saw and the screen it shows.
#[derive(Debug, Clone, Copy)]
pub struct Frame {
    pub image: (u32, u32),
    pub screen: (u32, u32),
    pub coords: Coords,
}

/// A key and the modifiers held while it is pressed, as virtual-key codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    /// As checked: lower case, without spaces.
    pub name: String,
    pub modifiers: Vec<u16>,
    pub key: u16,
}

impl Combo {
    /// Whether it only moves the focus, the caret or the view: Tab, the arrows, Home, End and the
    /// page keys, with nothing held.
    pub fn moves(&self) -> bool {
        self.modifiers.is_empty() && matches!(self.key, 0x09 | 0x21..=0x28)
    }
}

/// A checked action, in screen pixels of the primary monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Click {
        x: i32,
        y: i32,
    },
    Type(String),
    Key(Combo),
    Scroll {
        x: i32,
        y: i32,
        notches: i32,
    },
    /// An app by name, resolved by [`crate::apps`] before anything starts.
    Open(String),
    /// Shows the user a place, with a few words, and ends the run; touches nothing.
    Point {
        x: i32,
        y: i32,
        text: Option<String>,
    },
    /// The goal is reached, with the answer when it was a question.
    Done(Option<String>),
    Fail(String),
}

/// A checked answer to a request that listed controls.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Step(Step),
    /// The index of a listed control; the run makes a click of it.
    Pick(usize),
}

fn read(reply: &str) -> Result<Action, String> {
    serde_json::from_str(reply.trim()).map_err(|error| format!("modelin yanıtı geçersiz: {error}"))
}

/// Parses and checks the model's answer; anything off is an error and nothing runs.
pub fn parse(reply: &str, frame: &Frame) -> Result<Step, String> {
    check(read(reply)?, frame)
}

/// The same for a request with `listed` controls, one of which the answer may pick.
pub fn parse_listed(reply: &str, frame: &Frame, listed: usize) -> Result<Answer, String> {
    match read(reply)? {
        Action::Pick { n } => usize::try_from(n)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|i| *i < listed)
            .map(Answer::Pick)
            .ok_or_else(|| format!("listede {n} numaralı denetim yok")),
        action => check(action, frame).map(Answer::Step),
    }
}

pub fn check(action: Action, frame: &Frame) -> Result<Step, String> {
    Ok(match action {
        Action::Click { x, y } => {
            let (x, y) = to_screen(x, y, frame).ok_or("tıklama noktası ekranın dışında")?;
            Step::Click { x, y }
        }
        Action::Pick { .. } => return Err("seçilecek bir denetim listesi yok".into()),
        Action::Type { text } => {
            if text.is_empty() || text.chars().count() > MAX_TEXT {
                return Err(format!("yazı boş ya da {MAX_TEXT} karakterden uzun"));
            }
            if text.chars().any(char::is_control) {
                return Err("yazıda denetim karakteri var".into());
            }
            Step::Type(text)
        }
        Action::Key { combo } => Step::Key(combo_of(&combo)?),
        Action::Scroll { x, y, dy } => {
            let (x, y) = to_screen(x, y, frame).ok_or("kaydırma noktası ekranın dışında")?;
            let notches = i32::try_from(dy)
                .ok()
                .filter(|dy| *dy != 0 && dy.abs() <= MAX_SCROLL)
                .ok_or(format!("kaydırma 1 ile {MAX_SCROLL} çentik arası olmalı"))?;
            Step::Scroll { x, y, notches }
        }
        Action::Open { app } => Step::Open(crate::apps::check(&app)?),
        Action::Point { x, y, text } => {
            let (x, y) = to_screen(x, y, frame).ok_or("gösterilen nokta ekranın dışında")?;
            let text = optional(text, MAX_LABEL)?;
            Step::Point { x, y, text }
        }
        Action::Done { answer } => Step::Done(optional(answer, MAX_ANSWER)?),
        // Cleaned, not refused: a run that failed ends either way.
        Action::Fail { reason } => Step::Fail(
            reason
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(MAX_REASON)
                .collect(),
        ),
    })
}

/// Text the model may leave out: trimmed, `None` when empty; too long or with control characters
/// it is refused.
fn optional(text: Option<String>, max: usize) -> Result<Option<String>, String> {
    let text = text.as_deref().unwrap_or_default().trim();
    if text.chars().count() > max {
        return Err(format!("metin {max} karakterden uzun"));
    }
    if text.chars().any(char::is_control) {
        return Err("metinde denetim karakteri var".into());
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// A point of the model's image on the screen, or `None` outside it.
pub fn to_screen(x: i64, y: i64, frame: &Frame) -> Option<(i32, i32)> {
    let (sw, sh) = (i64::from(frame.screen.0), i64::from(frame.screen.1));
    let (w, h) = match frame.coords {
        Coords::Pixels => (i64::from(frame.image.0), i64::from(frame.image.1)),
        Coords::Thousandths => (1000, 1000),
    };
    if sw == 0 || sh == 0 || w == 0 || h == 0 || !(0..w).contains(&x) || !(0..h).contains(&y) {
        return None;
    }
    // The middle of the screen pixels that image pixel covers.
    let map = |v: i64, from: i64, to: i64| ((2 * v + 1) * to / (2 * from)).min(to - 1);
    Some((map(x, w, sw) as i32, map(y, h, sh) as i32))
}

/// A point of the screen in the model's own coordinates, the way back of [`to_screen`].
pub fn to_model(x: i32, y: i32, frame: &Frame) -> (i64, i64) {
    let (w, h) = match frame.coords {
        Coords::Pixels => (frame.image.0, frame.image.1),
        Coords::Thousandths => (1000, 1000),
    };
    (
        i64::from(x) * i64::from(w) / i64::from(frame.screen.0.max(1)),
        i64::from(y) * i64::from(h) / i64::from(frame.screen.1.max(1)),
    )
}

/// The size a screen of `w` x `h` shrinks to for the model: at most `MAX_PIXELS`, never larger
/// than the screen, each side a multiple of the vision patch.
pub fn image_size(w: u32, h: u32) -> (u32, u32) {
    let pixels = f64::from(w) * f64::from(h);
    let scale = (f64::from(MAX_PIXELS) / pixels.max(1.0)).sqrt().min(1.0);
    let side = |v: u32| ((f64::from(v) * scale / f64::from(PATCH)).round() as u32).max(1) * PATCH;
    (side(w), side(h))
}

/// `x` of a screen `w` pixels wide as `SendInput`'s 0..65535 absolute coordinate, which Windows
/// maps back by truncating `n * w / 65536`.
pub fn absolute(x: i32, w: u32) -> i32 {
    let (x, w) = (i64::from(x.max(0)), i64::from(w.max(1)));
    ((x * 65536 + w - 1) / w).min(65535) as i32
}

/// Ctrl, Shift and Alt; the Windows key is left out, since its shortcuts reach the whole system.
const MODIFIERS: [(&str, u16); 4] = [
    ("ctrl", 0x11),
    ("control", 0x11),
    ("shift", 0x10),
    ("alt", 0x12),
];

/// "ctrl+s" style combos: at most two modifiers and one allowed key.
pub fn combo_of(combo: &str) -> Result<Combo, String> {
    let bad = || format!("izin verilmeyen tuş: {combo}");
    let name: String = combo
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let parts: Vec<&str> = name.split('+').collect();
    let (key, modifiers) = parts.split_last().ok_or_else(bad)?;
    if modifiers.len() > 2 {
        return Err(bad());
    }
    let mut held = Vec::new();
    for name in modifiers {
        let vk = MODIFIERS
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, vk)| *vk)
            .ok_or_else(bad)?;
        if held.contains(&vk) {
            return Err(bad());
        }
        held.push(vk);
    }
    let key = key_code(key).ok_or_else(bad)?;
    if system_shortcut(&held, key) {
        return Err(bad());
    }
    Ok(Combo {
        name: name.clone(),
        modifiers: held,
        key,
    })
}

/// Shortcuts that close or switch windows or reach the system: Alt+F4, Alt+Tab, Alt+Space (the
/// window's system menu), Ctrl+Alt+Delete. Ctrl+Shift+Esc cannot be built, since Escape is not an allowed key.
fn system_shortcut(modifiers: &[u16], key: u16) -> bool {
    let (ctrl, alt) = (modifiers.contains(&0x11), modifiers.contains(&0x12));
    (alt && matches!(key, 0x73 | 0x09 | 0x20)) || (ctrl && alt && key == 0x2E)
}

/// Allowed keys. Escape is left out: it is the user's stop key.
fn key_code(name: &str) -> Option<u16> {
    let named = [
        ("enter", 0x0D),
        ("return", 0x0D),
        ("tab", 0x09),
        ("backspace", 0x08),
        ("delete", 0x2E),
        ("space", 0x20),
        ("up", 0x26),
        ("down", 0x28),
        ("left", 0x25),
        ("right", 0x27),
        ("home", 0x24),
        ("end", 0x23),
        ("pageup", 0x21),
        ("pagedown", 0x22),
    ];
    if let Some((_, vk)) = named.iter().find(|(n, _)| *n == name) {
        return Some(*vk);
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c @ ('a'..='z' | '0'..='9')), None) => Some(c.to_ascii_uppercase() as u16),
        (Some('f'), Some(_)) => name[1..]
            .parse::<u16>()
            .ok()
            .filter(|n| (1..=12).contains(n))
            .map(|n| 0x6F + n),
        _ => None,
    }
}

/// The step and time limits of one run. Time spent waiting for the user's approval is not
/// counted.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub steps: u32,
    pub time: Duration,
}

pub const LIMITS: Limits = Limits {
    steps: 15,
    time: Duration::from_secs(120),
};

impl Limits {
    /// Why the run must stop before step `done + 1`, if it must.
    pub fn exceeded(&self, done: u32, active: Duration) -> Option<String> {
        if done >= self.steps {
            Some(format!("{} adım sınırına ulaşıldı", self.steps))
        } else if active >= self.time {
            Some(format!("{} sn süre sınırına ulaşıldı", self.time.as_secs()))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Frame = Frame {
        image: (1288, 728),
        screen: (1920, 1080),
        coords: Coords::Pixels,
    };

    #[test]
    fn strict_json_is_required() {
        for bad in [
            "",
            "click 3 4",
            r#"{"action":"click","x":3}"#,
            r#"{"action":"click","x":3.5,"y":4}"#,
            r#"{"action":"click","x":3,"y":4,"extra":1}"#,
            r#"{"action":"run","cmd":"calc"}"#,
            r#"{"action":"type","text":""}"#,
            r#"{"action":"type","text":"a\nb"}"#,
            r#"{"action":"key","combo":"win+r"}"#,
            r#"{"action":"key","combo":"escape"}"#,
            r#"{"action":"key","combo":"ctrl+alt+shift+x"}"#,
            r#"{"action":"key","combo":"ctrl+ctrl+x"}"#,
            r#"{"action":"key","combo":"f13"}"#,
            r#"{"action":"key","combo":"alt+f4"}"#,
            r#"{"action":"key","combo":"shift+alt+f4"}"#,
            r#"{"action":"key","combo":"alt+tab"}"#,
            r#"{"action":"key","combo":"alt+space"}"#,
            r#"{"action":"key","combo":"ctrl+alt+delete"}"#,
            r#"{"action":"key","combo":"ctrl+shift+escape"}"#,
            r#"{"action":"scroll","x":1,"y":1,"dy":0}"#,
            r#"{"action":"scroll","x":1,"y":1,"dy":11}"#,
            r#"[{"action":"done"}]"#,
            r#"{"action":"open","app":""}"#,
            r#"{"action":"open","app":"C:\\Windows\\System32\\cmd.exe"}"#,
            r#"{"action":"open","app":"notepad","args":"x"}"#,
            r#"{"action":"point","x":1}"#,
            r#"{"action":"point","x":1288,"y":1}"#,
            r#"{"action":"point","x":1,"y":1,"text":"a\tb"}"#,
            r#"{"action":"done","answer":"iki\nsatır"}"#,
            r#"{"action":"done","answer":3}"#,
            r#"{"action":"done","reason":"x"}"#,
            r#"{"action":"pick","n":1}"#,
        ] {
            assert!(parse(bad, &FRAME).is_err(), "{bad}");
        }
        let long = format!(
            r#"{{"action":"type","text":"{}"}}"#,
            "ş".repeat(MAX_TEXT + 1)
        );
        assert!(parse(&long, &FRAME).is_err());
        let fits = format!(r#"{{"action":"type","text":"{}"}}"#, "ş".repeat(MAX_TEXT));
        assert!(parse(&fits, &FRAME).is_ok());
        let answer = |n| format!(r#"{{"action":"done","answer":"{}"}}"#, "ş".repeat(n));
        assert!(parse(&answer(MAX_ANSWER), &FRAME).is_ok());
        assert!(parse(&answer(MAX_ANSWER + 1), &FRAME).is_err());
        let point = |n| {
            let text = "ş".repeat(n);
            format!(r#"{{"action":"point","x":1,"y":1,"text":"{text}"}}"#)
        };
        assert!(parse(&point(MAX_LABEL), &FRAME).is_ok());
        assert!(parse(&point(MAX_LABEL + 1), &FRAME).is_err());
    }

    #[test]
    fn only_a_listed_control_is_picked() {
        let pick = |n: &str, listed| {
            parse_listed(&format!(r#"{{"action":"pick","n":{n}}}"#), &FRAME, listed)
        };
        assert_eq!(pick("1", 3), Ok(Answer::Pick(0)));
        assert_eq!(pick("3", 3), Ok(Answer::Pick(2)));
        for (n, listed) in [
            ("0", 3),
            ("4", 3),
            ("-1", 3),
            ("1", 0),
            ("1.5", 3),
            ("9223372036854775807", 3),
            ("null", 3),
        ] {
            assert!(pick(n, listed).is_err(), "{n} of {listed}");
        }
        assert_eq!(
            parse_listed(r#"{"action":"done"}"#, &FRAME, 3),
            Ok(Answer::Step(Step::Done(None)))
        );
        assert!(parse_listed(r#"{"action":"click","x":-1,"y":0}"#, &FRAME, 3).is_err());
    }

    #[test]
    fn good_answers_become_steps() {
        for none in [
            r#" {"action":"done"} "#,
            r#"{"action":"done","answer":" "}"#,
            r#"{"action":"done","answer":null}"#,
        ] {
            assert_eq!(parse(none, &FRAME), Ok(Step::Done(None)), "{none}");
        }
        assert_eq!(
            parse(
                r#"{"action":"done","answer":" Disk dolu yazıyor. "}"#,
                &FRAME
            ),
            Ok(Step::Done(Some("Disk dolu yazıyor.".into())))
        );
        assert_eq!(
            parse(r#"{"action":"open","app":" Not Defteri "}"#, &FRAME),
            Ok(Step::Open("Not Defteri".into()))
        );
        assert_eq!(
            parse(r#"{"action":"key","combo":"Ctrl + S"}"#, &FRAME),
            Ok(Step::Key(Combo {
                name: "ctrl+s".into(),
                modifiers: vec![0x11],
                key: u16::from(b'S')
            }))
        );
        assert_eq!(
            parse(r#"{"action":"key","combo":"f5"}"#, &FRAME).unwrap(),
            Step::Key(Combo {
                name: "f5".into(),
                modifiers: vec![],
                key: 0x74
            })
        );
        assert_eq!(
            parse(r#"{"action":"scroll","x":0,"y":0,"dy":-3}"#, &FRAME),
            Ok(Step::Scroll {
                x: 0,
                y: 0,
                notches: -3
            })
        );
        for (json, text) in [
            (r#"{"action":"point","x":0,"y":0}"#, None),
            (r#"{"action":"point","x":0,"y":0,"text":""}"#, None),
            (
                r#"{"action":"point","x":0,"y":0,"text":"Kaydet burada"}"#,
                Some("Kaydet burada".to_owned()),
            ),
        ] {
            assert_eq!(parse(json, &FRAME), Ok(Step::Point { x: 0, y: 0, text }));
        }
        let Ok(Step::Fail(reason)) = check(
            Action::Fail {
                reason: "x".repeat(500),
            },
            &FRAME,
        ) else {
            panic!()
        };
        assert_eq!(reason.len(), MAX_REASON);
        assert_eq!(
            parse(
                r#"{"action":"fail","reason":"düğme\nyok\u001b[31m"}"#,
                &FRAME
            ),
            Ok(Step::Fail("düğme yok [31m".into()))
        );
    }

    #[test]
    fn only_plain_navigation_keys_move() {
        let moves = |name: &str| combo_of(name).unwrap().moves();
        for key in [
            "tab", "up", "down", "left", "right", "home", "end", "pageup", "pagedown",
        ] {
            assert!(moves(key), "{key}");
            assert!(!moves(&format!("shift+{key}")), "shift+{key}");
        }
        for key in ["enter", "space", "delete", "backspace", "f5", "a", "1"] {
            assert!(!moves(key), "{key}");
        }
    }

    #[test]
    fn points_scale_to_the_screen_and_stay_on_it() {
        assert_eq!(to_screen(0, 0, &FRAME), Some((0, 0)));
        assert_eq!(to_screen(644, 364, &FRAME), Some((960, 540)));
        assert_eq!(to_screen(1287, 727, &FRAME), Some((1919, 1079)));
        for (x, y) in [(-1, 0), (0, -1), (1288, 0), (0, 728), (i64::MAX, 0)] {
            assert_eq!(to_screen(x, y, &FRAME), None, "{x},{y}");
        }
        let thousandths = Frame {
            coords: Coords::Thousandths,
            ..FRAME
        };
        assert_eq!(to_screen(500, 500, &thousandths), Some((960, 540)));
        assert_eq!(to_screen(999, 999, &thousandths), Some((1919, 1079)));
        assert_eq!(to_screen(1000, 0, &thousandths), None);
        let empty = Frame {
            screen: (0, 0),
            ..FRAME
        };
        assert_eq!(to_screen(1, 1, &empty), None);
    }

    #[test]
    fn images_shrink_to_whole_patches() {
        assert_eq!(image_size(1920, 1080), (1288, 728));
        let (w, h) = image_size(2560, 1600);
        assert!(w % PATCH == 0 && h % PATCH == 0 && w * h <= MAX_PIXELS * 11 / 10);
        assert_eq!(
            image_size(800, 600),
            (812, 588),
            "never much larger than the screen"
        );
        assert_eq!(image_size(0, 0), (28, 28));
    }

    #[test]
    fn absolute_coordinates_map_back_to_the_same_pixel() {
        for w in [1280u32, 1920, 2560, 3840] {
            for x in [0, 1, w as i32 / 2, w as i32 - 1] {
                let n = absolute(x, w);
                assert!((0..=65535).contains(&n));
                assert_eq!((i64::from(n) * i64::from(w) / 65536) as i32, x, "{w} {x}");
            }
        }
    }

    #[test]
    fn limits_stop_at_steps_or_time() {
        let at = Duration::from_secs;
        assert_eq!(LIMITS.exceeded(0, at(0)), None);
        assert_eq!(LIMITS.exceeded(14, at(119)), None);
        assert!(LIMITS.exceeded(15, at(0)).is_some());
        assert!(LIMITS.exceeded(0, at(120)).is_some());
    }
}
