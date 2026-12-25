//! `nyxfall.exe --marks [--owner PID]`: marks on the window in front, for Nyx. Either small numbers on
//! what can be clicked there, one of which is then clicked, or a frame around the one control she was
//! asked about. JSON lines come on stdin and go back on stdout, until the marks are gone.
//!
//! ```text
//! in:  {"cmd":"numbers","window":1234,"pid":42,"avoid":["KeePass.exe"]}
//!      {"cmd":"point","window":1234,"pid":42,"avoid":["KeePass.exe"],"name":"kaydet düğmesi"}
//!      {"cmd":"click","n":4}
//! out: {"event":"shown","count":12,"more":false}
//!      {"event":"pointed","label":"\"Kaydet\" düğmesi","more":false}
//!      {"event":"sure","label":"\"Sil\" düğmesi"}   {"event":"clicked","label":"\"Ara\" kutusu"}
//!      {"event":"end","why":null}
//! ```
//!
//! The marks belong to the window they were drawn for: once it moves, closes or loses the front they
//! go, and every click looks again at all of that and at the control itself. The programs in `avoid`,
//! the password managers Nyx names, are never marked. `more` tells that the window has more than was
//! looked at or numbered. `sure` is told in place of a click that sends, deletes, pays, says yes or
//! the like, or whose control cannot be told; the same number once more clicks it. Esc, time or a
//! closed stdin end the marks as well. Nothing of the screen leaves this process but the label of the
//! one control that was asked for.

use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, MSG, SW_HIDE,
    SW_SHOWNOACTIVATE, SetWindowsHookExW, ShowWindow, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};

use crate::apps::plain;
use crate::guard::{self, Item, Uia, Win};
use crate::overlay::{self, Tag};
use crate::{dictate, token};

/// The longest line read from Nyx.
const MAX_LINE: u64 = 4 << 10;
/// The most controls looked at, and the most of them that get a number.
const MAX_FOUND: usize = 400;
const MAX_NUMBERS: usize = 99;
/// The longest name that is looked for, in characters.
const MAX_WANTED: usize = 80;
/// How often the window is looked at while its marks stand.
const TICK: Duration = Duration::from_millis(100);
const NUMBERS_STAY: Duration = Duration::from_secs(30);
const FRAME_STAYS: Duration = Duration::from_secs(8);
/// The least time left to say a number again that was asked about.
const SURE_STAYS: Duration = Duration::from_secs(15);
/// How long a Chromium program takes to build the list of its page once it was asked for it.
const WAKES: Duration = Duration::from_millis(500);
/// How long the user's hands may still be on the mouse or a modifier key before a click is refused,
/// and how long Esc is waited for so that its repeats do not reach the program.
const HANDS: Duration = Duration::from_secs(1);

const FAILED: &str = "Pencereye bakamadım.";
const CHANGED: &str = "Öndeki pencere değişti, hiçbir şeye tıklamadım.";
const MOVED: &str = "Pencere yerinden oynadı, hiçbir şeye tıklamadım.";
const ELSEWHERE: &str = "O öğe artık orada değil, hiçbir şeye tıklamadım.";
const LOCKED: &str = "Kilit ya da izin ekranı açıkken bunu yapmam.";
const AS_ADMIN: &str = "Yönetici olarak çalışan bir pencerede bunu yapmam.";
const CREDENTIALS: &str = "Parola ya da izin soran bir pencerede bunu yapmam.";
const VAULT: &str = "Parola yöneticisi penceresinde bunu yapmam, parolaların orada.";
const NOT_HERE: &str = "Kendi penceremde ya da bir komut penceresinde bunu yapmam.";
const FULL_SCREEN: &str = "Önde tam ekran bir pencere varken bunu yapmam.";
const PASSWORD: &str = "Orası parola alanı olabilir, tıklamadım.";
const BUSY: &str = "Fare ya da bir tuş basılıydı, tıklamadım.";
const BLOCKED: &str = "Windows tıklamamı engelledi.";
const NO_SUCH: &str = "Bu numara ekranda yok.";
const NOTHING: &str = "Bu pencerede tıklanacak bir öğe göremedim.";
const NOT_FOUND: &str = "Öndeki pencerede bu adda bir öğe göremedim.";
const NOT_SEEN: &str =
    "Pencerede çok fazla öğe var, hepsine bakamadım; baktıklarımın içinde bu adda bir öğe yok.";
const MANY: &str = "Bu ada uyan birden çok öğe var, tam adını söyle.";

#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
enum In {
    Numbers {
        window: isize,
        pid: u32,
        avoid: Vec<String>,
    },
    Point {
        window: isize,
        pid: u32,
        avoid: Vec<String>,
        name: String,
    },
    Click {
        n: usize,
    },
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Out {
    Shown {
        count: usize,
        more: bool,
    },
    Pointed {
        label: String,
        more: bool,
    },
    Sure {
        label: String,
    },
    Clicked {
        label: String,
    },
    /// The marks are gone; `why` unless it was the user, the time or Nyx.
    End {
        why: Option<&'static str>,
    },
}

pub fn serve(owner: Option<u32>) -> bool {
    let last = match run(owner) {
        Ok(out) => out,
        Err(why) => Out::End { why: Some(why) },
    };
    // The program must not get the rest of the Esc that was meant for the marks.
    let start = Instant::now();
    while ESCAPED.load(Ordering::SeqCst) && down(VK_ESCAPE.0) && start.elapsed() < HANDS {
        std::thread::sleep(Duration::from_millis(10));
    }
    tell(&last)
}

fn tell(out: &Out) -> bool {
    serde_json::to_string(out).is_ok_and(|line| {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{line}")
            .and_then(|()| stdout.flush())
            .is_ok()
    })
}

/// Nyx's lines, read on a thread of their own. A line that breaks the rules ends them, as closing
/// stdin does.
fn lines() -> Receiver<In> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        loop {
            let mut line = String::new();
            let read = stdin.by_ref().take(MAX_LINE).read_line(&mut line);
            let Some(order) = read.ok().and_then(|_| serde_json::from_str(&line).ok()) else {
                return;
            };
            if tx.send(order).is_err() {
                return;
            }
        }
    });
    rx
}

fn run(owner: Option<u32>) -> Result<Out, &'static str> {
    let orders = lines();
    let (window, pid, avoid, name) = match orders.recv().map_err(|_| FAILED)? {
        In::Numbers { window, pid, avoid } => (window, pid, avoid, None),
        In::Point {
            window,
            pid,
            avoid,
            name,
        } => (window, pid, avoid, Some(name)),
        In::Click { .. } => return Err(NO_SUCH),
    };
    // SAFETY: COM for UI Automation on this thread, for the life of the process.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|_| FAILED)?;
    let mut screen = Screen {
        uia: Uia::new().map_err(|_| FAILED)?,
        window: guard::live(HWND(window as *mut _), pid).ok_or(CHANGED)?,
        owner,
        avoid,
        area: RECT::default(),
        items: Vec::new(),
    };
    screen.open()?;
    let drawn = screen.place().ok_or(CHANGED)?;
    screen.area = guard::part(drawn, guard::desktop()).ok_or(NOTHING)?;
    let (found, cut) = screen.found()?;
    let scale = |at: (i32, i32)| dpi_at(at) as f32 / 96.0;
    let (shown, stays) = match &name {
        Some(name) => {
            let names: Vec<(&str, &str)> =
                found.iter().map(|i| (i.name.as_str(), i.role)).collect();
            let item = &found[best(name, &names).map_err(|why| seen(why, cut))?];
            let frame = frame(item.rect(), screen.area, scale(item.centre()));
            if screen.uia.unmoved(item, screen.area).is_none() {
                return Err(NOT_FOUND);
            }
            // Finding what to mark takes a moment.
            unchanged(&screen, drawn)?;
            show(frame)?;
            let label = item.label();
            (Out::Pointed { label, more: cut }, FRAME_STAYS)
        }
        None => {
            let rects: Vec<RECT> = found.iter().map(Item::rect).collect();
            let order = numbered(&rects);
            let more = cut || places(&rects) > order.len();
            let mut found: Vec<Option<Item>> = found.into_iter().map(Some).collect();
            screen.items = order.iter().filter_map(|i| found[*i].take()).collect();
            let count = screen.items.len();
            if count == 0 {
                return Err(NOTHING);
            }
            let tags = tags(&screen.items, screen.area, scale);
            // Finding what to mark takes a moment.
            unchanged(&screen, drawn)?;
            show(Picture::clear(screen.area, tags))?;
            (Out::Shown { count, more }, NUMBERS_STAY)
        }
    };
    if !tell(&shown) {
        return Err(FAILED);
    }
    stand(&mut screen, drawn, &orders, stays)
}

/// Keeps the marks until something ends them, and does the clicks asked for meanwhile.
fn stand(
    place: &mut impl Place,
    drawn: RECT,
    orders: &Receiver<In>,
    stays: Duration,
) -> Result<Out, &'static str> {
    let mut until = Instant::now() + stays;
    let mut asked = None;
    loop {
        match orders.recv_timeout(TICK) {
            // Marks that Esc took away are clicked no more.
            Ok(In::Click { .. }) if place.escaped() => return Ok(Out::End { why: None }),
            Ok(In::Click { n }) => match press(place, n, drawn, asked)? {
                Pressed::Clicked(label) => return Ok(Out::Clicked { label }),
                Pressed::Unsure(label) => {
                    asked = Some(n);
                    until = until.max(Instant::now() + SURE_STAYS);
                    if !tell(&Out::Sure { label }) {
                        return Err(FAILED);
                    }
                }
                Pressed::Escaped => return Ok(Out::End { why: None }),
            },
            // One window for each run.
            Ok(_) => return Err(FAILED),
            Err(RecvTimeoutError::Disconnected) => return Ok(Out::End { why: None }),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if place.escaped() || Instant::now() >= until {
            return Ok(Out::End { why: None });
        }
        if !place.stays() {
            return Err(CHANGED);
        }
        if place.place() != Some(drawn) {
            return Err(MOVED);
        }
    }
}

/// The marked window and its controls; tests have their own.
trait Place {
    /// Whether the window is in front and one that may be marked and clicked in.
    fn open(&self) -> Result<(), &'static str>;
    /// Where the window is.
    fn place(&self) -> Option<RECT>;
    /// Whether it is still there with nothing but Nyx before it.
    fn stays(&self) -> bool;
    fn escaped(&self) -> bool;
    /// Whether a mouse button or a modifier key is still held after a moment, which would make a
    /// click another one.
    fn hands(&self) -> bool;
    fn count(&self) -> usize;
    /// The middle of control `n`, counted from 0, when it is still what and where it was.
    fn aim(&self, n: usize) -> Option<(i32, i32)>;
    /// What to ask about before a click there.
    fn risk(&self, n: usize, at: (i32, i32)) -> Option<String>;
    /// Also when that cannot be told.
    fn password(&self, at: (i32, i32)) -> bool;
    /// Whether the window itself is what is seen there.
    fn bare(&self, at: (i32, i32)) -> bool;
    fn label(&self, n: usize) -> String;
    fn click(&mut self, at: (i32, i32)) -> bool;
}

#[derive(Debug, PartialEq)]
enum Pressed {
    Clicked(String),
    Unsure(String),
    /// Esc came first.
    Escaped,
}

/// Clicks number `n` of the window that was at `drawn` when the numbers went up, unless anything has
/// changed since. `asked` is the number whose click was asked about last.
fn press(
    place: &mut impl Place,
    n: usize,
    drawn: RECT,
    asked: Option<usize>,
) -> Result<Pressed, &'static str> {
    let i = n
        .checked_sub(1)
        .filter(|i| *i < place.count())
        .ok_or(NO_SUCH)?;
    if place.hands() {
        return Err(BUSY);
    }
    unchanged(place, drawn)?;
    let at = place.aim(i).ok_or(ELSEWHERE)?;
    if place.password(at) {
        return Err(PASSWORD);
    }
    if asked != Some(n)
        && let Some(label) = place.risk(i, at)
    {
        return Ok(Pressed::Unsure(label));
    }
    let label = place.label(i);
    // The questions above take a moment, in which all of it may have changed.
    if place.hands() {
        return Err(BUSY);
    }
    if place.aim(i) != Some(at) {
        return Err(ELSEWHERE);
    }
    if place.password(at) {
        return Err(PASSWORD);
    }
    unchanged(place, drawn)?;
    if !place.bare(at) {
        return Err(ELSEWHERE);
    }
    if place.escaped() {
        return Ok(Pressed::Escaped);
    }
    if !place.click(at) {
        return Err(BLOCKED);
    }
    Ok(Pressed::Clicked(label))
}

/// Whether the window is still one to mark and click in, and still at `drawn`.
fn unchanged(place: &impl Place, drawn: RECT) -> Result<(), &'static str> {
    place.open()?;
    (place.place() == Some(drawn)).then_some(()).ok_or(MOVED)
}

struct Screen {
    uia: Uia,
    window: Win,
    owner: Option<u32>,
    /// The programs of the user's passwords, by file name.
    avoid: Vec<String>,
    /// The part of the window that is on a monitor.
    area: RECT,
    /// By their numbers.
    items: Vec<Item>,
}

impl Screen {
    /// What can be clicked in the window and is not behind another one, and whether there is more
    /// than was looked at.
    fn found(&self) -> Result<(Vec<Item>, bool), &'static str> {
        let all = || self.uia.all(self.window, self.area, MAX_FOUND);
        let mut found = all();
        if guard::wakes_late(self.window) {
            std::thread::sleep(WAKES);
            found = all().or(found);
        }
        let (mut found, more) = found.ok_or(FAILED)?;
        found.retain(|item| self.bare(item.centre()));
        Ok((found, more))
    }
}

impl Place for Screen {
    fn open(&self) -> Result<(), &'static str> {
        if !guard::input_desktop_is_default() {
            return Err(LOCKED);
        }
        if guard::foreground_root() != Some(self.window) {
            return Err(CHANGED);
        }
        // Windows drops input for a program with more rights. One that may not be read has them.
        let own = token::own().map_err(|_| AS_ADMIN)?.integrity;
        let theirs = token::of(self.window.pid())
            .map_err(|_| AS_ADMIN)?
            .integrity;
        if theirs > own || theirs >= dictate::ADMIN {
            return Err(AS_ADMIN);
        }
        guard::allowed(self.window, self.owner).map_err(|_| NOT_HERE)?;
        if guard::asks_credentials(self.window) {
            return Err(CREDENTIALS);
        }
        // Even the names in it are the user's secrets, and a click there may copy or show one.
        if guard::belongs(self.window, &self.avoid) {
            return Err(VAULT);
        }
        if lantern_game::foreground::current().is_some_and(|w| w.covers_monitor) {
            return Err(FULL_SCREEN);
        }
        Ok(())
    }

    fn place(&self) -> Option<RECT> {
        guard::place(self.window)
    }

    fn stays(&self) -> bool {
        // Nyx's own command bar may come before it, and no window at all while the focus moves.
        guard::is_live(self.window)
            && guard::foreground_root().is_none_or(|front| {
                front == self.window || self.owner.is_some_and(|owner| front.pid() == owner)
            })
    }

    fn escaped(&self) -> bool {
        ESCAPED.load(Ordering::SeqCst)
    }

    fn hands(&self) -> bool {
        const KEYS: [u16; 5] = [VK_LWIN.0, VK_RWIN.0, VK_MENU.0, VK_SHIFT.0, VK_CONTROL.0];
        let start = Instant::now();
        while overlay::held() || KEYS.into_iter().any(down) {
            if start.elapsed() >= HANDS {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn count(&self) -> usize {
        self.items.len()
    }

    fn aim(&self, n: usize) -> Option<(i32, i32)> {
        self.uia.unmoved(self.items.get(n)?, self.area)
    }

    fn risk(&self, n: usize, at: (i32, i32)) -> Option<String> {
        let item = self.items.get(n);
        match self.uia.risk(at.0, at.1, item) {
            Some(target) => Some(target.label.unwrap_or_else(|| self.label(n))),
            None => item.filter(|item| item.confirms).map(Item::label),
        }
    }

    fn password(&self, at: (i32, i32)) -> bool {
        self.uia.no_password_at(at.0, at.1).is_err()
    }

    fn bare(&self, at: (i32, i32)) -> bool {
        guard::root_at(at.0, at.1) == Some(self.window)
    }

    fn label(&self, n: usize) -> String {
        self.items.get(n).map(Item::label).unwrap_or_default()
    }

    fn click(&mut self, at: (i32, i32)) -> bool {
        guard::click_anywhere(at.0, at.1).is_ok()
    }
}

fn down(key: u16) -> bool {
    // SAFETY: plain query; the high bit is set while the key is down.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

/// The dots per inch of the monitor at a point, 96 without scaling.
fn dpi_at(at: (i32, i32)) -> u32 {
    let (mut x, mut y) = (96, 96);
    // SAFETY: plain queries into live locals, which stay as they are when it fails.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONEAREST);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
    }
    x.max(1)
}

/// The places in `rects` that get the numbers 1, 2, …: line by line from the top, from left to
/// right. Of two in the same place, as some programs tell one, only the first counts.
fn numbered(rects: &[RECT]) -> Vec<usize> {
    let mut rest: Vec<usize> = (0..rects.len())
        .filter(|i| !rects[..*i].contains(&rects[*i]))
        .collect();
    let middle = |i: usize| i32::midpoint(rects[i].top, rects[i].bottom);
    rest.sort_by_key(|i| (middle(*i), rects[*i].left));
    let mut order: Vec<usize> = Vec::new();
    while let Some(&first) = rest.first() {
        // On one line is whose middle is beside the first one's upper or lower half.
        let reach = (rects[first].bottom - rects[first].top) / 2;
        let end = rest
            .iter()
            .position(|i| middle(*i) > middle(first) + reach)
            .unwrap_or(rest.len());
        let mut line: Vec<usize> = rest.drain(..end).collect();
        line.sort_by_key(|i| rects[*i].left);
        order.extend(line);
    }
    order.truncate(MAX_NUMBERS);
    order
}

/// How many places there are in `rects`, each counted once.
fn places(rects: &[RECT]) -> usize {
    (0..rects.len())
        .filter(|i| !rects[..*i].contains(&rects[*i]))
        .count()
}

/// `why` as it is told when not all of the window was looked at.
fn seen(why: &'static str, cut: bool) -> &'static str {
    if cut && why == NOT_FOUND {
        NOT_SEEN
    } else {
        why
    }
}

/// Role words after a name, folded, and the roles of [`guard`] they may mean; none for any.
const NOUNS: &[(&str, &[&str])] = &[
    ("onay kutu", &["checkbox"]),
    ("kutu", &["field", "checkbox", "combobox"]),
    ("alan", &["field", "combobox"]),
    ("cubu", &["field", "combobox"]),
    ("dugme", &["button"]),
    ("buton", &["button"]),
    ("tus", &["button"]),
    ("sekme", &["tab"]),
    ("baglanti", &["link"]),
    ("link", &["link"]),
    ("menu", &["menuitem", "button"]),
    ("liste", &["combobox", "listitem"]),
    ("secene", &["radio", "checkbox", "menuitem", "listitem"]),
    ("simge", &[]),
    ("ikon", &[]),
    ("oge", &[]),
    ("yer", &[]),
];
/// What such a word may end with.
const NOUN_ENDINGS: &[&str] = &["", "si", "su", "i", "u", "gi", "gu", "k"];
/// The shortest word that another one may begin with to count as the same.
const MIN_STEM: usize = 4;
/// The longest ending of such a word.
const MAX_ENDING: usize = 4;

/// Which of `items`, by name and role, is called `wanted`. The best kind of likeness decides, and
/// one that fits several of them points at none: a wrong frame is worse than no frame.
fn best(wanted: &str, items: &[(&str, &str)]) -> Result<usize, &'static str> {
    if wanted.chars().count() > MAX_WANTED {
        return Err(NOT_FOUND);
    }
    let whole = plain(wanted);
    let (bare, roles) = without_noun(&whole);
    if bare.is_empty() {
        return Err(NOT_FOUND);
    }
    let likes: [&dyn Fn(&str) -> bool; 4] = [
        &|name| plain(name) == whole,
        &|name| plain(name) == bare,
        // "Kaydet (Ctrl+S)", "Kaydet…"
        &|name| {
            let name = plain(name.split(['(', '\t']).next().unwrap_or_default());
            // "Arama kutusu" is asked for more often than any other, and is called "Ara".
            name == bare || bare == "arama" && name == "ara"
        },
        &|name| holds(&plain(name), bare),
    ];
    for like in likes {
        let mut fit: Vec<usize> = (0..items.len()).filter(|i| like(items[*i].0)).collect();
        // The noun only chooses among what the name fits: programs call their controls as they like.
        if fit.iter().any(|i| roles.contains(&items[*i].1)) {
            fit.retain(|i| roles.contains(&items[*i].1));
        }
        match fit[..] {
            [] => {}
            [one] => return Ok(one),
            _ => return Err(MANY),
        }
    }
    Err(NOT_FOUND)
}

/// `wanted` without a word such as "düğmesi" at its end, and the roles that word means. It stays
/// when nothing else was said.
fn without_noun(wanted: &str) -> (&str, &'static [&'static str]) {
    for (noun, roles) in NOUNS {
        let Some(at) = wanted.rfind(noun).filter(|at| *at > 0) else {
            continue;
        };
        let (before, word) = wanted.split_at(at);
        if before.ends_with(' ') && NOUN_ENDINGS.contains(&&word[noun.len()..]) {
            return (before.trim_end(), roles);
        }
    }
    (wanted, &[])
}

/// Whether every word of `wanted` is one of `name`, each another; both folded.
fn holds(name: &str, wanted: &str) -> bool {
    let mut words: Vec<&str> = name.split(' ').collect();
    wanted.split(' ').all(|wanted| {
        let at = words.iter().position(|word| *word == wanted);
        at.or_else(|| words.iter().position(|word| stem(word, wanted)))
            .map(|at| words.swap_remove(at))
            .is_some()
    })
}

/// Whether one of two words is the other with an ending: "ayarlar" and "ayar", but not "kaydetme",
/// which is the opposite of "kaydet".
fn stem(name: &str, wanted: &str) -> bool {
    let longer = |long: &str, short: &str| {
        short.chars().count() >= MIN_STEM
            && long
                .strip_prefix(short)
                .is_some_and(|ending| ending.chars().count() <= MAX_ENDING)
    };
    let negated = |ending: &str| ending.starts_with("me") || ending.starts_with("ma");
    longer(name, wanted) && !negated(&name[wanted.len()..])
        || longer(wanted, name) && !negated(&wanted[name.len()..])
}

/// What is drawn on the overlay, a window of its own over a part of the screen.
struct Picture {
    at: (i32, i32),
    size: (i32, i32),
    /// Premultiplied BGRA.
    pixels: Vec<u8>,
    /// In the picture's own pixels.
    tags: Vec<Tag>,
}

impl Picture {
    /// Nothing but `tags`, which are at their places on the screen, over `area`.
    fn clear(area: RECT, mut tags: Vec<Tag>) -> Self {
        for tag in &mut tags {
            tag.rect = moved(tag.rect, -area.left, -area.top);
        }
        let size = (area.right - area.left, area.bottom - area.top);
        Self {
            at: (area.left, area.top),
            size,
            pixels: vec![0; size.0 as usize * size.1 as usize * 4],
            tags,
        }
    }
}

fn moved(rect: RECT, x: i32, y: i32) -> RECT {
    RECT {
        left: rect.left + x,
        top: rect.top + y,
        right: rect.right + x,
        bottom: rect.bottom + y,
    }
}

/// The numbers of `items`, whose middles are on monitors that enlarge by `scale`.
fn tags(items: &[Item], area: RECT, scale: impl Fn((i32, i32)) -> f32) -> Vec<Tag> {
    let mut places: Vec<RECT> = Vec::new();
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let scale = scale(item.centre());
            let text = (i + 1).to_string();
            let rect = badge(item.rect(), area, text.len() as i32, scale, &places);
            places.push(rect);
            Tag {
                rect,
                text,
                font: (15.0 * scale).round() as i32,
                inset: 0,
                fill: DARK_ACCENT,
            }
        })
        .collect()
}

/// [`overlay::ACCENT`] dark enough for white digits.
const DARK_ACCENT: [u8; 3] = [0x1D, 0x4E, 0xD8];

/// Where the number of `digits` digits of the control at `rect` goes: on the first of its corners
/// that no number in `taken` has, always inside `area`.
fn badge(rect: RECT, area: RECT, digits: i32, scale: f32, taken: &[RECT]) -> RECT {
    let w = ((6 + 9 * digits) as f32 * scale).round() as i32;
    let h = (17.0 * scale).round() as i32;
    // It stands out a little, so that it hides less of a small control.
    let out = h / 3;
    let at = |x: i32, y: i32| {
        let left = x.min(area.right - w).max(area.left);
        let top = y.min(area.bottom - h).max(area.top);
        RECT {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    };
    let (left, right) = (rect.left - out, rect.right - w + out);
    let (top, bottom) = (rect.top - out, rect.bottom - h + out);
    let corners = [
        at(left, top),
        at(right, top),
        at(left, bottom),
        at(right, bottom),
    ];
    let free = |corner: &&RECT| taken.iter().all(|t| guard::part(**corner, *t).is_none());
    *corners.iter().find(free).unwrap_or(&corners[0])
}

/// A frame around `rect`, as far as it fits into `area`.
fn frame(rect: RECT, area: RECT, scale: f32) -> Picture {
    let line = (4.0 * scale).round() as i32;
    let around = RECT {
        left: (rect.left - 2 * line).max(area.left),
        top: (rect.top - 2 * line).max(area.top),
        right: (rect.right + 2 * line).min(area.right),
        bottom: (rect.bottom + 2 * line).min(area.bottom),
    };
    let mut picture = Picture::clear(around, Vec::new());
    let (w, h) = picture.size;
    let pixel = overlay::tint(overlay::ACCENT, 255);
    for (i, px) in picture.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i as i32 % w, i as i32 / w);
        if x.min(y).min(w - 1 - x).min(h - 1 - y) < line {
            px.copy_from_slice(&pixel);
        }
    }
    picture
}

static ESCAPED: AtomicBool = AtomicBool::new(false);
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// Puts `picture` up in a window that clicks go through and no screenshot shows, on a thread that
/// then listens for Esc. Without that listening nothing is shown.
fn show(picture: Picture) -> Result<(), &'static str> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let made = put_up(&picture);
        let up = made.is_ok();
        let _ = tx.send(made);
        if up {
            let mut msg = MSG::default();
            // SAFETY: the standard loop of this thread, which its hook needs.
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
                // SAFETY: a message just received.
                unsafe { DispatchMessageW(&msg) };
            }
        }
    });
    rx.recv().ok().and_then(Result::ok).ok_or(FAILED)
}

fn put_up(picture: &Picture) -> Result<(), String> {
    let (w, h) = picture.size;
    let hwnd = overlay::window(overlay::register()?, w, h)?;
    WINDOW.store(hwnd.0 as isize, Ordering::SeqCst);
    // SAFETY: the hook lives as long as this thread, which pumps its messages.
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), None, 0) }
        .map_err(|e| e.to_string())?;
    overlay::upload(
        hwnd,
        picture.at,
        picture.size,
        &picture.pixels,
        &picture.tags,
        255,
    );
    // SAFETY: this thread's own window.
    let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    Ok(())
}

/// Takes the marks away at once with Esc, which the program in front does not get.
unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        // SAFETY: for WH_KEYBOARD_LL, lparam points to this struct.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        // With Ctrl, Alt or Shift it is a shortcut of Windows.
        let alone = ![VK_CONTROL.0, VK_MENU.0, VK_SHIFT.0].into_iter().any(down);
        if info.vkCode == u32::from(VK_ESCAPE.0) && alone {
            ESCAPED.store(true, Ordering::SeqCst);
            // SAFETY: this thread's own window.
            let _ = unsafe { ShowWindow(HWND(WINDOW.load(Ordering::SeqCst) as _), SW_HIDE) };
            return LRESULT(1);
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    const DRAWN: RECT = rect(100, 100, 900, 700);

    struct Fake {
        /// What each look at the window finds; the last one stays.
        open: Vec<Result<(), &'static str>>,
        looks: std::cell::Cell<usize>,
        place: Option<RECT>,
        stays: bool,
        escaped: bool,
        hands: bool,
        aim: Option<(i32, i32)>,
        risk: bool,
        password: bool,
        bare: bool,
        clicks: Vec<(i32, i32)>,
        /// What goes wrong only after the control was looked at once.
        late: Option<&'static str>,
        aimed: std::cell::Cell<usize>,
    }

    impl Fake {
        fn late(&self, why: &str) -> bool {
            self.aimed.get() > 0 && self.late == Some(why)
        }
    }

    impl Default for Fake {
        fn default() -> Self {
            Self {
                open: vec![Ok(())],
                looks: std::cell::Cell::new(0),
                place: Some(DRAWN),
                stays: true,
                escaped: false,
                hands: false,
                aim: Some((200, 200)),
                risk: false,
                password: false,
                bare: true,
                clicks: Vec::new(),
                late: None,
                aimed: std::cell::Cell::new(0),
            }
        }
    }

    impl Place for Fake {
        fn open(&self) -> Result<(), &'static str> {
            let look = self.looks.replace(self.looks.get() + 1);
            self.open[look.min(self.open.len() - 1)]
        }
        fn place(&self) -> Option<RECT> {
            self.place
        }
        fn stays(&self) -> bool {
            self.stays
        }
        fn escaped(&self) -> bool {
            self.escaped
        }
        fn hands(&self) -> bool {
            self.hands || self.late(BUSY)
        }
        fn count(&self) -> usize {
            5
        }
        fn aim(&self, n: usize) -> Option<(i32, i32)> {
            let drift = i32::from(self.late(ELSEWHERE));
            self.aimed.set(self.aimed.get() + 1);
            self.aim.map(|(x, y)| (x + n as i32, y + drift))
        }
        fn risk(&self, _: usize, _: (i32, i32)) -> Option<String> {
            self.risk.then(|| "\"Sil\" düğmesi".into())
        }
        fn password(&self, _: (i32, i32)) -> bool {
            self.password || self.aimed.get() > 1 && self.late(PASSWORD)
        }
        fn bare(&self, _: (i32, i32)) -> bool {
            self.bare
        }
        fn label(&self, n: usize) -> String {
            format!("öğe {}", n + 1)
        }
        fn click(&mut self, at: (i32, i32)) -> bool {
            self.clicks.push(at);
            true
        }
    }

    #[test]
    fn the_number_said_is_the_one_clicked() {
        let mut place = Fake::default();
        let clicked = press(&mut place, 4, DRAWN, None);
        assert_eq!(clicked, Ok(Pressed::Clicked("öğe 4".into())));
        assert_eq!(place.clicks, [(203, 200)]);
    }

    #[test]
    fn nothing_is_clicked_once_anything_changed() {
        let ok = Fake::default;
        for (why, mut place, n) in [
            (NO_SUCH, ok(), 0),
            (NO_SUCH, ok(), 6),
            (
                CHANGED,
                Fake {
                    open: vec![Err(CHANGED)],
                    ..ok()
                },
                1,
            ),
            // It changed while the control was looked at.
            (
                CHANGED,
                Fake {
                    open: vec![Ok(()), Err(CHANGED)],
                    ..ok()
                },
                1,
            ),
            (
                AS_ADMIN,
                Fake {
                    open: vec![Err(AS_ADMIN)],
                    ..ok()
                },
                1,
            ),
            (
                MOVED,
                Fake {
                    place: Some(rect(101, 100, 901, 700)),
                    ..ok()
                },
                1,
            ),
            (
                MOVED,
                Fake {
                    place: None,
                    ..ok()
                },
                1,
            ),
            (ELSEWHERE, Fake { aim: None, ..ok() }, 1),
            (
                ELSEWHERE,
                Fake {
                    bare: false,
                    ..ok()
                },
                1,
            ),
            (
                PASSWORD,
                Fake {
                    password: true,
                    ..ok()
                },
                1,
            ),
            (
                BUSY,
                Fake {
                    hands: true,
                    ..ok()
                },
                1,
            ),
        ] {
            assert_eq!(press(&mut place, n, DRAWN, None), Err(why));
            assert!(place.clicks.is_empty(), "{why}");
        }
        let mut place = Fake {
            escaped: true,
            ..ok()
        };
        assert_eq!(press(&mut place, 1, DRAWN, None), Ok(Pressed::Escaped));
        assert!(place.clicks.is_empty());
    }

    #[test]
    fn a_control_that_changes_while_it_is_looked_at_is_not_clicked() {
        for why in [BUSY, ELSEWHERE, PASSWORD] {
            let mut place = Fake {
                late: Some(why),
                ..Fake::default()
            };
            assert_eq!(press(&mut place, 1, DRAWN, None), Err(why));
            assert!(place.clicks.is_empty(), "{why}");
        }
    }

    #[test]
    fn a_risky_control_is_clicked_only_when_its_number_is_said_again() {
        let risky = || Fake {
            risk: true,
            ..Fake::default()
        };
        let mut place = risky();
        let unsure = Ok(Pressed::Unsure("\"Sil\" düğmesi".into()));
        assert_eq!(press(&mut place, 2, DRAWN, None), unsure);
        assert_eq!(
            press(&mut place, 2, DRAWN, Some(3)),
            unsure,
            "another was asked"
        );
        assert!(place.clicks.is_empty());
        let clicked = press(&mut place, 2, DRAWN, Some(2));
        assert_eq!(clicked, Ok(Pressed::Clicked("öğe 2".into())));
        // Being sure of the name covers nothing else.
        let mut place = Fake {
            password: true,
            ..risky()
        };
        assert_eq!(press(&mut place, 2, DRAWN, Some(2)), Err(PASSWORD));
        assert!(place.clicks.is_empty());
    }

    #[test]
    fn the_marks_go_with_their_window_time_esc_or_nyx() {
        const LONG: Duration = Duration::from_secs(60);
        let end = |mut place: Fake, stays| {
            let (_nyx, orders) = mpsc::channel();
            stand(&mut place, DRAWN, &orders, stays)
        };
        let ok = Fake::default;
        let quiet = Ok(Out::End { why: None });
        assert_eq!(end(ok(), Duration::ZERO), quiet);
        assert_eq!(
            end(
                Fake {
                    escaped: true,
                    ..ok()
                },
                LONG
            ),
            quiet
        );
        assert_eq!(
            end(
                Fake {
                    stays: false,
                    ..ok()
                },
                LONG
            ),
            Err(CHANGED)
        );
        let gone = Fake {
            place: None,
            ..ok()
        };
        assert_eq!(end(gone, LONG), Err(MOVED));
        let (nyx, orders) = mpsc::channel();
        drop(nyx);
        assert_eq!(stand(&mut ok(), DRAWN, &orders, LONG), quiet);
    }

    #[test]
    fn a_click_ends_the_marks_and_none_comes_after_esc() {
        let run = |place: &mut Fake| {
            let (nyx, orders) = mpsc::channel();
            nyx.send(In::Click { n: 3 }).unwrap();
            stand(place, DRAWN, &orders, Duration::from_secs(60))
        };
        let mut place = Fake::default();
        assert_eq!(
            run(&mut place),
            Ok(Out::Clicked {
                label: "öğe 3".into()
            })
        );
        let mut place = Fake {
            escaped: true,
            ..Fake::default()
        };
        assert_eq!(run(&mut place), Ok(Out::End { why: None }));
        assert!(place.clicks.is_empty());
    }

    #[test]
    fn numbers_go_line_by_line_from_the_left() {
        let rects = [
            rect(300, 102, 380, 130),
            rect(0, 200, 50, 220),
            rect(0, 100, 80, 130),
            // Told twice.
            rect(300, 102, 380, 130),
            rect(100, 97, 180, 127),
            // On the monitor to the left.
            rect(-500, 201, -400, 221),
        ];
        assert_eq!(numbered(&rects), [2, 4, 0, 5, 1]);
        assert!(numbered(&[]).is_empty());
        let many: Vec<RECT> = (0..300).map(|i| rect(0, i * 20, 10, i * 20 + 10)).collect();
        assert_eq!(numbered(&many).len(), MAX_NUMBERS);
        assert_eq!((places(&many), places(&rects)), (300, 5));
    }

    #[test]
    fn a_number_stays_in_its_window_and_off_the_others() {
        let area = rect(-1920, -200, 0, 800);
        // At the very corner of a monitor left of and above the primary one.
        let first = badge(rect(-1920, -200, -1900, -180), area, 1, 1.0, &[]);
        assert_eq!((first.left, first.top), (-1920, -200));
        assert_eq!(
            (first.right - first.left, first.bottom - first.top),
            (15, 17)
        );
        let button = rect(-1000, 0, -900, 40);
        let one = badge(button, area, 1, 1.0, &[]);
        let two = badge(button, area, 2, 1.0, &[one]);
        assert_eq!(guard::part(one, two), None);
        // A monitor at 150 %.
        let large = badge(button, area, 1, 1.5, &[]);
        assert_eq!(
            (large.right - large.left, large.bottom - large.top),
            (23, 26)
        );
        let end = badge(rect(-20, 790, 0, 800), area, 2, 1.0, &[]);
        assert!(end.right <= 0 && end.bottom <= 800);
    }

    #[test]
    fn a_frame_goes_around_and_leaves_the_middle_clear() {
        let picture = frame(rect(-50, 100, 50, 140), rect(-1000, 0, 1000, 700), 1.0);
        assert_eq!((picture.at, picture.size), ((-58, 92), (116, 56)));
        let alpha = |x: i32, y: i32| picture.pixels[((y * 116 + x) * 4 + 3) as usize];
        assert_eq!((alpha(0, 0), alpha(115, 55), alpha(3, 20)), (255, 255, 255));
        assert_eq!((alpha(8, 8), alpha(58, 28)), (0, 0));
        // At the window's edge it is only cut.
        let picture = frame(rect(0, 0, 100, 40), rect(0, 0, 1000, 700), 2.0);
        assert_eq!((picture.at, picture.size), ((0, 0), (116, 56)));
    }

    #[test]
    fn the_asked_name_finds_its_control() {
        let items = [
            ("Kaydet", "button"),
            ("Farklı kaydet", "button"),
            ("Ayarlar", "menuitem"),
            ("Gönder (Ctrl+Enter)", "button"),
            ("Ara", "field"),
            ("Sesli mesaj gönder", "listitem"),
            ("Kaydetme", "button"),
            ("Profil", "link"),
            ("Profil", "tab"),
            ("Yeni sekme", "button"),
        ];
        for (wanted, name) in [
            ("kaydet", 0),
            ("KAYDET düğmesi", 0),
            ("farklı kaydet", 1),
            ("ayar", 2),
            ("ayarlar menüsü", 2),
            ("gönder butonu", 3),
            ("ara", 4),
            ("arama kutusu", 4),
            ("arama çubuğu", 4),
            ("sesli mesaj", 5),
            ("profil sekmesi", 8),
            ("profil bağlantısı", 7),
            // The noun is a part of the name.
            ("yeni sekme", 9),
            // Called a button, it is a menu item; its name is what counts.
            ("ayarlar düğmesi", 2),
        ] {
            assert_eq!(best(wanted, &items), Ok(name), "{wanted}");
        }
    }

    #[test]
    fn without_a_good_match_nothing_is_guessed() {
        let items = [
            ("Kaydetme", "button"),
            ("Profil", "link"),
            ("Profil", "tab"),
            ("Dosya aç", "button"),
            ("Klasör aç", "button"),
            ("Araba", "link"),
        ];
        let long = "a".repeat(MAX_WANTED + 1);
        for wanted in [
            "kaydet",
            "yazdır",
            "ara",
            "aç dosya klasör",
            "",
            "?!",
            "düğmesi",
            &long,
        ] {
            assert_eq!(best(wanted, &items), Err(NOT_FOUND), "{wanted}");
        }
        for wanted in ["profil", "profil düğmesi", "aç"] {
            assert_eq!(best(wanted, &items), Err(MANY), "{wanted}");
        }
        assert_eq!(best("kaydet", &[]), Err(NOT_FOUND));
        assert_eq!(seen(NOT_FOUND, true), NOT_SEEN);
        assert_eq!(
            (seen(NOT_FOUND, false), seen(MANY, true)),
            (NOT_FOUND, MANY)
        );
    }

    #[test]
    fn only_whole_and_known_orders_are_read() {
        let order = |line| serde_json::from_str::<In>(line).ok();
        assert_eq!(order(r#"{"cmd":"click","n":4}"#), Some(In::Click { n: 4 }));
        let numbers = r#"{"cmd":"numbers","window":7,"pid":9,"avoid":["a.exe"]}"#;
        let avoid = vec!["a.exe".to_owned()];
        assert_eq!(
            order(numbers),
            Some(In::Numbers {
                window: 7,
                pid: 9,
                avoid
            })
        );
        for bad in [
            "",
            "{}",
            r#"{"cmd":"type","text":"x"}"#,
            r#"{"cmd":"click","n":-1}"#,
            r#"{"cmd":"click","n":1,"x":2}"#,
            r#"{"cmd":"point","window":7,"pid":9,"avoid":[]}"#,
            // Without the list nothing is marked, rather than everything.
            r#"{"cmd":"numbers","window":7,"pid":9}"#,
        ] {
            assert_eq!(order(bad), None, "{bad}");
        }
        let told = |out: &Out| serde_json::to_string(out).unwrap();
        assert_eq!(
            told(&Out::End { why: None }),
            r#"{"event":"end","why":null}"#
        );
        assert_eq!(
            told(&Out::Shown {
                count: 3,
                more: true
            }),
            r#"{"event":"shown","count":3,"more":true}"#
        );
    }
}
