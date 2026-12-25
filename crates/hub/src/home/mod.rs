//! What the hub shows in its other looks: the talk with Nyx, the day, the room and the PC's load.
//! None of it is kept on the disk, and with the classic look nothing here runs.

mod day;
mod talk;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use nyx_light::{
    app,
    house::{self, Wash},
    sync,
    ui::{AppWindow, Home, Hub, NyxState, Shell, Theme, Turn},
};
use slint::{Color, ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};

use crate::{
    commands_log::now,
    dictation,
    island::{
        self, clock,
        system::{self, Sampler},
    },
    screen,
    settings::Look,
    shell, speech, timer, voice, watch,
};

/// The most turns of the talk that stay.
const MAX_TURNS: usize = 30;
/// The longest sentence or answer shown of a turn, in characters.
const MAX_SHOWN: usize = 600;
const HIDDEN: &str = "Şifre içerebileceği için gösterilmiyor.";
const FROM_BAR: &str = "Bunu ekrana bakabilmem için komut çubuğundan yaz.";
const DICTATES_IN_BAR: &str = "Yazdırmak için komut çubuğunu aç.";

/// The clock, the track's time and the sentences about both.
const TICK: Duration = Duration::from_secs(1);
/// The face follows the voice.
const VOICE: Duration = Duration::from_millis(66);
/// The room's light follows the strip.
const WASH: Duration = Duration::from_millis(120);
const LOAD: Duration = Duration::from_secs(2);
/// The window's size has to stand still so long before the room is drawn anew.
const SETTLED: Duration = Duration::from_millis(150);
const MINUTE: Duration = Duration::from_secs(60);

/// A sentence of the user's and what came of it.
#[derive(Clone, Debug, PartialEq)]
struct Told {
    /// In Unix seconds.
    at: u64,
    time: String,
    said: String,
    answer: String,
    state: Outcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Answered,
    Failed,
    Waits,
}

thread_local! {
    static LOOK: Cell<Look> = const { Cell::new(Look::Classic) };
    static PINS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static TOLD: RefCell<Talked> = const { RefCell::new(Talked::new()) };
    static NYX: RefCell<(NyxState, String)> = const { RefCell::new((NyxState::Idle, String::new())) };
    static LIGHT: RefCell<day::Past> = const { RefCell::new(day::Past::new()) };
    /// Notes the light's colour while the day is the look, also with the window closed.
    static NOTES: Timer = Timer::default();
    static SHOWN: RefCell<Option<Rc<Shown>>> = const { RefCell::new(None) };
}

/// The talk since Nyx started.
struct Talked {
    all: Vec<Told>,
    /// The last one may still get another line, until Nyx is idle again.
    open: bool,
}

impl Talked {
    const fn new() -> Self {
        Self {
            all: Vec::new(),
            open: false,
        }
    }

    fn said(&mut self, text: &str, at: u64, time: String) {
        let said = shown(text);
        // One sentence can pass several places on its way.
        if said.is_empty()
            || self.open
                && self
                    .all
                    .last()
                    .is_some_and(|last| last.state == Outcome::Waits && last.said == said)
        {
            return;
        }
        if self.all.len() == MAX_TURNS {
            self.all.remove(0);
        }
        self.all.push(Told {
            at,
            time,
            said,
            answer: String::new(),
            state: Outcome::Waits,
        });
        self.open = true;
    }

    /// What Nyx shows; only what follows a sentence belongs to it.
    fn voice(&mut self, state: NyxState, line: &str) {
        let Some(last) = self.all.last_mut().filter(|_| self.open) else {
            return;
        };
        match state {
            NyxState::Idle => {
                self.open = false;
                if last.state == Outcome::Waits {
                    last.state = Outcome::Answered;
                }
            }
            // Its words are on their way, not an answer.
            NyxState::Listening | NyxState::Thinking => {}
            _ if line.trim().is_empty() => {}
            _ => {
                last.answer = shown(line);
                last.state = if state == NyxState::Error {
                    Outcome::Failed
                } else {
                    Outcome::Answered
                };
            }
        }
    }
}

/// `text` as the talk shows it: cut, and never what may hold a password.
fn shown(text: &str) -> String {
    let text = text.trim();
    if nyx_memory::looks_secret(text) {
        return HIDDEN.to_owned();
    }
    text.chars().take(MAX_SHOWN).collect()
}

/// What lives as long as the window shows one of the other looks.
struct Shown {
    window: slint::Weak<AppWindow>,
    turns: Rc<VecModel<Turn>>,
    says: talk::Lines,
    pinned: talk::Lines,
    marks: Rc<VecModel<nyx_light::ui::Mark>>,
    day: Rc<VecModel<nyx_light::ui::Lit>>,
    tick: Timer,
    voice: Timer,
    settle: Timer,
    paint: Timer,
    load: Timer,
    sampler: RefCell<Option<Sampler>>,
    /// Pixels a unit of the room, as the look asked for, and what was drawn last.
    scale: Cell<f32>,
    drawn: Cell<Option<(f32, bool)>>,
    wash: Wash,
    washed: RefCell<Option<(Vec<Color>, bool)>>,
}

/// Takes the kept choices; main thread, before the window.
pub fn start(look: Look, pins: Vec<String>) {
    PINS.set(pins);
    choose(look);
}

pub fn look() -> Look {
    LOOK.get()
}

fn choose(look: Look) {
    LOOK.set(look);
    if look == Look::Day {
        note_light();
        NOTES.with(|notes| notes.start(TimerMode::Repeated, MINUTE, note_light));
    } else {
        NOTES.with(Timer::stop);
        LIGHT.set(day::Past::new());
    }
}

/// Dresses the hub in `look` at once and keeps the choice.
pub fn set_look(look: Look) -> Result<(), String> {
    choose(look);
    if let Some(window) = shell::window() {
        attach(&window);
    }
    island::save(|prefs| prefs.look = look)
}

/// Fills `window` for the chosen look and keeps it filled until [`detach`].
pub fn attach(window: &AppWindow) {
    detach();
    let look = LOOK.get();
    window.global::<Hub>().set_look(look as i32);
    app::with(|app| app.show_whole(look != Look::Classic));
    if look == Look::Classic {
        return;
    }
    let home = window.global::<Home>();
    fn rows<T: Clone + 'static>(set: impl FnOnce(ModelRc<T>)) -> Rc<VecModel<T>> {
        let model = Rc::new(VecModel::default());
        set(model.clone().into());
        model
    }
    let shown = Rc::new(Shown {
        window: window.as_weak(),
        turns: rows(|m| home.set_turns(m)),
        says: talk::Lines::new(rows(|m| home.set_says(m))),
        pinned: talk::Lines::new(rows(|m| home.set_pinned(m))),
        marks: rows(|m| home.set_marks(m)),
        day: rows(|m| home.set_day(m)),
        tick: Timer::default(),
        voice: Timer::default(),
        settle: Timer::default(),
        paint: Timer::default(),
        load: Timer::default(),
        sampler: RefCell::default(),
        scale: Cell::new(0.0),
        drawn: Cell::new(None),
        wash: Wash::default(),
        washed: RefCell::default(),
    });
    SHOWN.set(Some(shown.clone()));
    home.set_refused("".into());
    home.on_say(|text| say(&text));
    home.on_listen(listen);
    home.on_set_topic(|topic| {
        with_window(|window, _| window.global::<Home>().set_topic(topic));
        changed();
    });
    home.on_act(|act| {
        with_window(|window, _| talk::act(window, &act));
        changed();
    });
    home.on_turn(|act, by| {
        with_window(|window, _| talk::turn(window, &act, by));
        changed();
    });
    home.on_pin(|id| pin(&id));
    home.on_draw_room(ask_room);
    shown.tick.start(TimerMode::Repeated, TICK, tick);
    if look == Look::Desk {
        // Only a processor that is counted from a first look on has a load.
        let sampler = Sampler::new().ok().map(|mut sampler| {
            sampler.begin();
            sampler
        });
        shown.sampler.replace(sampler);
        shown.load.start(TimerMode::Repeated, LOAD, load);
    }
    if look == Look::House {
        shown.paint.start(TimerMode::Repeated, WASH, paint);
    }
    show_nyx();
    tick();
    changed();
}

/// The window closes or changes its look.
pub fn detach() {
    SHOWN.set(None);
}

fn with_window(f: impl FnOnce(&AppWindow, &Shown)) {
    let Some(shown) = SHOWN.with_borrow(Clone::clone) else {
        return;
    };
    if let Some(window) = shown.window.upgrade() {
        f(&window, &shown);
    }
}

/// A minimised window needs no pictures; what moved on is shown once it is back.
fn in_sight(window: &AppWindow) -> bool {
    !window.window().is_minimized()
}

// --- The talk ---------------------------------------------------------------------------

/// What was heard or typed. The welcome has a page of its own, and what is said there is not kept
/// before its card is agreed to.
pub fn said(text: &str) {
    if voice::welcome::active() {
        return;
    }
    TOLD.with_borrow_mut(|told| told.said(text, now(), clock::hhmm(clock::now())));
    with_window(|window, _| window.global::<Home>().set_topic(-1));
    changed();
}

/// What Nyx does and says.
pub fn voice(state: NyxState, line: &str) {
    if !voice::welcome::active() {
        TOLD.with_borrow_mut(|told| told.voice(state, line));
    }
    NYX.set((state, line.to_owned()));
    show_nyx();
    changed();
}

fn show_nyx() {
    with_window(|window, shown| {
        let home = window.global::<Home>();
        let (state, line) = NYX.with_borrow(Clone::clone);
        home.set_nyx(state);
        home.set_line(line.into());
        home.set_mic(0.0);
        if state == NyxState::Idle {
            shown.voice.stop();
        } else {
            shown.voice.start(TimerMode::Repeated, VOICE, || {
                with_window(|window, _| {
                    let home = window.global::<Home>();
                    let level = if home.get_nyx() == NyxState::Listening {
                        nyx_voice::mic_level().powi(2)
                    } else {
                        speech::level()
                    };
                    let before = home.get_mic();
                    home.set_mic(before + (level.clamp(0.0, 1.0) - before) * 0.5);
                });
            });
        }
    });
}

/// Runs a sentence typed in the hub, or shows why not. The hub is in front of whatever it would be
/// about, so what looks at the screen or writes into a program is left to the command bar.
fn say(text: &str) -> bool {
    let refused = match voice::typable(text) {
        Ok(text) if !text.chars().any(char::is_alphanumeric) => return false,
        Ok(_) if voice::approving() => Err("Önce adadaki onayı yanıtla."),
        Ok(text) if !voice::asks() && (screen::question(text) || screen::goal(text).is_some()) => {
            Err(FROM_BAR)
        }
        Ok(text) if dictation::wanted(text) => Err(DICTATES_IN_BAR),
        Ok(text) => voice::typed(text, false),
        Err(why) => Err(why),
    };
    with_window(|window, _| {
        let why = refused.err().unwrap_or_default();
        window.global::<Home>().set_refused(why.into());
    });
    // A pasted key does not stay in sight either.
    refused.is_ok() || refused == Err(voice::TYPED_KEY)
}

fn listen() {
    with_window(|window, _| window.global::<Home>().set_refused("".into()));
    if voice::asks()
        && let Some(why) = voice::deaf()
    {
        // With a question open no microphone would end it.
        return with_window(|window, _| window.global::<Home>().set_refused(why.into()));
    }
    voice::mic_or_answer();
}

fn pin(id: &str) {
    let pins = PINS.with_borrow_mut(|pins| {
        match pins.iter().position(|pin| pin == id) {
            Some(at) => {
                pins.remove(at);
            }
            None if pins.len() < talk::MAX_PINS => pins.push(id.to_owned()),
            None => {}
        }
        pins.clone()
    });
    if let Err(why) = island::save(|prefs| prefs.pins = pins) {
        with_window(|window, _| window.global::<Home>().set_refused(why.into()));
    }
    changed();
}

// --- What changes -----------------------------------------------------------------------

/// Something a look shows changed: the light, what plays, the check, a setting or the talk.
pub fn changed() {
    with_window(|window, shown| {
        let home = window.global::<Home>();
        TOLD.with_borrow(|told| {
            let rows = told.all.iter().map(|one| Turn {
                time: one.time.as_str().into(),
                said: one.said.as_str().into(),
                answer: one.answer.as_str().into(),
                state: match one.state {
                    Outcome::Answered => 0,
                    Outcome::Failed => 1,
                    Outcome::Waits => 2,
                },
            });
            sync(&shown.turns, rows.collect());
        });
        match LOOK.get() {
            Look::Talk => {
                let facts = talk::Facts::read(window);
                let fresh = TOLD.with_borrow(|told| told.all.is_empty());
                let pins = PINS.with_borrow(Clone::clone);
                let said = talk::about(home.get_topic(), fresh, &facts);
                shown.says.show(said, &pins);
                shown.pinned.show(talk::pinned(&pins, &facts), &pins);
            }
            Look::Day => show_day(shown),
            Look::House => home.set_next(day::next().into()),
            _ => {}
        }
    });
}

fn show_day(shown: &Shown) {
    let clock = clock::now();
    let today = day::Today {
        // Whole minutes, so nothing moves in between.
        now: now() / 60 * 60,
        minute: clock.hour * 60 + clock.minute,
        plans: day::plans(),
        waiting: timer::list(),
        quiet: {
            let alerts = watch::alerts();
            (alerts.on && alerts.quiet && alerts.from != alerts.to)
                .then_some((alerts.from, alerts.to))
        },
        said: TOLD.with_borrow(|told| {
            let all = told.all.iter();
            all.map(|one| (one.at, one.time.clone(), one.said.clone()))
                .collect()
        }),
    };
    sync(&shown.marks, today.marks());
    let past = LIGHT.with_borrow(|past| past.shown(today.now));
    let light = day::light_now();
    let ahead = day::ahead(light, &today.plans);
    sync(&shown.day, past.into_iter().chain(ahead).collect());
}

fn note_light() {
    LIGHT.with_borrow_mut(|past| past.note(now(), day::light_now()));
}

fn tick() {
    with_window(|window, shown| {
        let home = window.global::<Home>();
        let clock = clock::now();
        let text = clock::hhmm(clock);
        let minute = home.get_clock() != text.as_str() || home.get_date().is_empty();
        if minute {
            home.set_clock(text.into());
            home.set_hour(clock.hour as f32 + clock.minute as f32 / 60.0);
            let (_, today) = clock::week(clock.year, clock.month, clock.day);
            home.set_date(clock::date(clock.month, clock.day, today).into());
        }
        if !in_sight(window) {
            return;
        }
        shell::show_time(&window.global::<Hub>());
        match LOOK.get() {
            Look::Talk => changed(),
            Look::Day | Look::House if minute => changed(),
            _ => {}
        }
        // The theme can change at any time.
        let wanted = (shown.scale.get(), window.global::<Theme>().get_dark());
        if wanted.0 > 0.0 && shown.drawn.get() != Some(wanted) && !shown.settle.running() {
            draw_room();
        }
    });
}

// --- Konsol -----------------------------------------------------------------------------

fn load() {
    with_window(|window, shown| {
        let mut sampler = shown.sampler.borrow_mut();
        let Some(sampler) = sampler.as_mut().filter(|_| in_sight(window)) else {
            return;
        };
        let sample = sampler.full();
        let whole = |part: Option<f32>| {
            part.filter(|part| part.is_finite())
                .map_or(-1, |part| part.clamp(0.0, 100.0).round() as i32)
        };
        let home = window.global::<Home>();
        home.set_cpu(whole(sample.cpu));
        home.set_gpu(whole(sample.gpu));
        home.set_ram(whole(system::share(sample.ram)));
        home.set_disk(whole(system::share(sample.disk)));
    });
}

// --- Oda --------------------------------------------------------------------------------

/// The room is wanted at `scale` pixels a unit; while the window is dragged larger the old
/// picture is stretched.
fn ask_room(scale: f32) {
    with_window(|_, shown| {
        shown.scale.set(scale);
        let wait = if shown.drawn.get().is_none() {
            Duration::ZERO
        } else {
            SETTLED
        };
        shown.settle.start(TimerMode::SingleShot, wait, draw_room);
    });
}

fn draw_room() {
    with_window(|window, shown| {
        let wanted = (shown.scale.get(), window.global::<Theme>().get_dark());
        if shown.drawn.replace(Some(wanted)) == Some(wanted) {
            return;
        }
        let sharp = wanted.0 * window.window().scale_factor();
        if let Some((wall, things)) = house::draw(sharp, wanted.1) {
            let home = window.global::<Home>();
            home.set_wall(wall);
            home.set_things(things);
        }
        paint();
    });
}

fn paint() {
    with_window(|window, shown| {
        // A page opened over the room hides most of it.
        if !in_sight(window) || window.global::<Hub>().get_page() != 0 {
            return;
        }
        let trail: Vec<Color> = window.global::<Shell>().get_trail().iter().collect();
        let wanted = Some((trail, window.global::<Theme>().get_dark()));
        if *shown.washed.borrow() == wanted {
            return;
        }
        if let Some((trail, dark)) = &wanted {
            let wash = shown.wash.paint(trail, *dark);
            window.global::<Home>().set_wash(wash);
        }
        shown.washed.replace(wanted);
    });
}

/// The sentences the talk holds.
#[cfg(test)]
pub fn told() -> Vec<String> {
    TOLD.with_borrow(|told| told.all.iter().map(|t| t.said.clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(told: &mut Talked, text: &str) {
        told.said(text, 0, "10:00".into());
    }

    #[test]
    fn an_answer_belongs_to_the_sentence_before_it() {
        let mut told = Talked::new();
        // Nobody asked.
        told.voice(NyxState::Happy, "Pil az.");
        assert!(told.all.is_empty());
        say(&mut told, " Işığı mavi yap ");
        say(&mut told, "Işığı mavi yap");
        assert_eq!(told.all.len(), 1);
        told.voice(NyxState::Thinking, "Düşünüyorum…");
        assert_eq!(told.all[0].state, Outcome::Waits);
        told.voice(NyxState::Happy, "Işık mavi.");
        assert_eq!(told.all[0].answer, "Işık mavi.");
        told.voice(NyxState::Error, "Işık bağlı değil.");
        assert_eq!(told.all[0].state, Outcome::Failed);
        told.voice(NyxState::Idle, "");
        told.voice(NyxState::Happy, "Zamanı geldi.");
        assert_eq!(told.all[0].answer, "Işık bağlı değil.");
        // The same again is a new one, and one without an answer is done once Nyx is idle.
        say(&mut told, "Işığı mavi yap");
        told.voice(NyxState::Idle, "");
        assert_eq!(told.all.len(), 2);
        assert_eq!(told.all[1].state, Outcome::Answered);
    }

    #[test]
    fn the_talk_keeps_no_password_and_no_more_than_it_shows() {
        let mut told = Talked::new();
        say(&mut told, "wifi şifrem kedi1234 hatırla");
        told.voice(NyxState::Happy, "Tamam, şifren kedi1234.");
        assert_eq!(told.all[0].said, HIDDEN);
        assert!(!told.all[0].answer.contains("kedi1234"));
        for i in 0..MAX_TURNS + 5 {
            say(&mut told, &format!("komut {i}"));
        }
        assert_eq!(told.all.len(), MAX_TURNS);
        assert_eq!(told.all[0].said, "komut 5");
        say(&mut told, &"a".repeat(MAX_SHOWN * 2));
        assert_eq!(told.all.last().unwrap().said.len(), MAX_SHOWN);
    }
}
