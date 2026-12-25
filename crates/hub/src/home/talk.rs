//! Sohbet: how things stand, as sentences whose words can be clicked and dragged.

use std::{cell::RefCell, rc::Rc};

use lantern_core::color::Rgb;
use nyx_light::{
    sync,
    ui::{
        AppWindow, Check, Game, Home, Hub, Light, Music, Plan, PlanRow, Say, SceneRow, Shell,
        StripState, Word,
    },
};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{shell, timer};

/// The most sentences that can be pinned.
pub const MAX_PINS: usize = 12;
/// The most of one kind that are listed: scenes, routines, commands that wait.
const MAX_LISTED: usize = 12;
/// How many sentences about the check there is room for.
const MAX_WRONG: usize = 4;

/// The colours a click on the light's colour goes through.
const PAINTS: [&str; 9] = [
    "kırmızı",
    "turuncu",
    "sarı",
    "yeşil",
    "turkuaz",
    "mavi",
    "mor",
    "pembe",
    "beyaz",
];
/// In the order of `Hub.cloud`.
const CLOUDS: [&str; 3] = ["kapalı", "agy", "Claude"];

/// `kind` of a [`Word`].
const PLAIN: i32 = 0;
const DOES: i32 = 1;
const NUMBER: i32 = 2;
const CARE: i32 = 3;
const BROKEN: i32 = 4;
const CHANGES: i32 = 6;

/// A sentence and what it is known by.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub id: String,
    words: Vec<Word>,
}

impl Line {
    fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            words: Vec::new(),
        }
    }

    fn word(mut self, text: impl Into<String>, kind: i32, act: &str) -> Self {
        self.words.push(Word {
            text: text.into().into(),
            tail: "".into(),
            kind,
            act: act.into(),
        });
        self
    }

    /// Plain words; one that begins with punctuation closes the word before it.
    fn say(mut self, text: &str) -> Self {
        for word in text.split_whitespace() {
            let mark = word.starts_with(['.', ',', ':', ';']) && word.len() == 1;
            match self.words.last_mut() {
                Some(last) if mark && last.kind != PLAIN => last.tail = word.into(),
                Some(last) if mark => last.text = format!("{}{word}", last.text).into(),
                _ => self = self.word(word, PLAIN, ""),
            }
        }
        self
    }

    fn does(self, text: impl Into<String>, act: &str) -> Self {
        self.word(text, DOES, act)
    }

    fn number(self, text: impl Into<String>, act: &str) -> Self {
        self.word(text, NUMBER, act)
    }

    fn value(self, text: impl Into<String>, act: &str) -> Self {
        self.word(text, CHANGES, act)
    }

    fn flag(self, on: bool, act: &str) -> Self {
        self.value(if on { "açık" } else { "kapalı" }, act)
    }

    #[cfg(test)]
    fn text(&self) -> String {
        let words = self.words.iter();
        let words = words.map(|word| format!("{}{}", word.text, word.tail));
        words.collect::<Vec<_>>().join(" ")
    }
}

/// Everything the sentences are made of, as the window's pages show it.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// The strip is connected and may be told what to do.
    linked: bool,
    linking: bool,
    /// Lantern holds the light.
    busy: bool,
    power: bool,
    bright: i32,
    /// The colour that stands still, such as "#FF0000".
    solid: Option<String>,
    /// The animation that runs, and seconds a turn of it takes.
    style: Option<String>,
    period: Option<i32>,
    /// The controller's own effect.
    effect: Option<String>,
    hue: i32,
    saturation: i32,
    kelvin: i32,
    scenes: Vec<(String, String, bool)>,
    rhythm: bool,
    media: bool,
    title: String,
    artist: String,
    playing: bool,
    can: (bool, bool, bool, bool),
    elapsed: String,
    total: String,
    volume: i32,
    /// Name, level and whether it is muted.
    apps: Vec<(String, i32, bool)>,
    /// Name, broken instead of only in need of care, the line, the button and the row.
    wrong: Vec<(String, bool, String, String, usize)>,
    verdict: String,
    /// Id, time, days, what it does and whether it is on.
    plans: Vec<(String, String, String, String, bool)>,
    waiting: Vec<(String, String)>,
    voice: bool,
    speak: bool,
    voice_name: Option<String>,
    speed: i32,
    pitch: i32,
    talk: bool,
    song: bool,
    cloud: i32,
    memory: bool,
    log: bool,
    city: String,
    routines: Vec<String>,
    counts: (usize, usize, usize),
    clip: bool,
    clip_paused: bool,
    clip_paste: bool,
    clip_exclude: String,
    autostart: bool,
    island: bool,
    girl: bool,
    alerts: bool,
    per_day: i32,
    quiet: bool,
    quiet_hours: (i32, i32),
    game: bool,
}

impl Facts {
    pub fn read(window: &AppWindow) -> Self {
        let hub = window.global::<Hub>();
        let shell = window.global::<Shell>();
        let light = window.global::<Light>();
        let check = window.global::<Check>();
        let known = |text: slint::SharedString| (!text.is_empty()).then(|| text.to_string());
        let row = |rows: ModelRc<slint::SharedString>, at: i32| {
            usize::try_from(at)
                .ok()
                .and_then(|at| rows.row_data(at))
                .and_then(known)
        };
        let style = light.get_style();
        let strip = shell.get_strip();
        Facts {
            linked: !matches!(strip, StripState::Broken | StripState::Connecting),
            linking: strip == StripState::Connecting,
            busy: hub.get_light_busy(),
            power: strip != StripState::Off,
            bright: shell.get_brightness().round() as i32,
            solid: light.get_has_color().then(|| light.get_hex().to_string()),
            style: light
                .get_style_running()
                .then(|| nyx_light::style_name(style))
                .flatten()
                .map(str::to_owned),
            period: light
                .get_uses_period()
                .then(|| light.get_period().round() as i32),
            effect: row(light.get_effects(), light.get_effect()),
            hue: light.get_hue().round() as i32,
            saturation: (light.get_saturation() * 100.0).round() as i32,
            kelvin: light.get_kelvin().round() as i32,
            scenes: light
                .get_scenes()
                .iter()
                .map(
                    |SceneRow {
                         id, name, active, ..
                     }| (id.into(), name.into(), active),
                )
                .take(MAX_LISTED)
                .collect(),
            rhythm: window.global::<Music>().get_on(),
            media: hub.get_media(),
            title: hub.get_title().into(),
            artist: hub.get_artist().into(),
            playing: hub.get_playing(),
            can: (
                hub.get_can_previous(),
                hub.get_can_toggle(),
                hub.get_can_next(),
                hub.get_can_seek(),
            ),
            elapsed: hub.get_elapsed().into(),
            total: hub.get_total().into(),
            volume: hub.get_volume(),
            apps: hub
                .get_apps()
                .iter()
                .map(|(muted, name, percent)| (name.into(), percent, muted))
                .collect(),
            wrong: {
                let rows: Vec<_> = check.get_rows().iter().collect();
                let of = |state: i32| {
                    rows.iter()
                        .enumerate()
                        .filter(move |(_, r)| r.state == state)
                };
                of(2)
                    .chain(of(1))
                    .map(|(at, row)| {
                        let texts = [&row.name, &row.line, &row.action].map(ToString::to_string);
                        let [name, line, action] = texts;
                        (name, row.state == 2, line, action, at)
                    })
                    .collect()
            },
            verdict: check.get_line().into(),
            plans: window
                .global::<Plan>()
                .get_rows()
                .iter()
                .map(|plan: PlanRow| {
                    let texts = [plan.id, plan.time, plan.days, plan.action];
                    let [id, time, days, action] = texts.map(String::from);
                    (id, time, days, action, plan.on)
                })
                .collect(),
            waiting: waiting(),
            voice: hub.get_voice(),
            speak: hub.get_speak(),
            voice_name: usize::try_from(hub.get_speak_voice())
                .ok()
                .and_then(|at| hub.get_speak_voices().row_data(at))
                .map(|voice| voice.name.into()),
            speed: hub.get_speak_speed().round() as i32,
            pitch: hub.get_speak_pitch().round() as i32,
            talk: hub.get_talk(),
            song: hub.get_song(),
            cloud: hub.get_cloud(),
            memory: hub.get_memory(),
            log: hub.get_command_log(),
            city: hub.get_city().into(),
            routines: hub
                .get_routines()
                .iter()
                .map(|routine| routine.phrase.into())
                .take(MAX_LISTED)
                .collect(),
            counts: (
                hub.get_folders().row_count(),
                hub.get_sites().row_count(),
                hub.get_tools().row_count(),
            ),
            clip: hub.get_clip(),
            clip_paused: hub.get_clip_paused(),
            clip_paste: hub.get_clip_paste(),
            clip_exclude: hub.get_clip_exclude().into(),
            autostart: hub.get_autostart(),
            island: hub.get_island(),
            girl: hub.get_mascot() == 1,
            alerts: hub.get_alerts(),
            per_day: hub.get_alerts_per_day(),
            quiet: hub.get_quiet(),
            quiet_hours: (hub.get_quiet_from(), hub.get_quiet_to()),
            game: window.global::<Game>().get_on(),
        }
    }
}

/// Drops what waits, and says when the record of it stayed, as the spoken command does.
fn cancel_waiting() -> Option<&'static str> {
    let (_, gone) = timer::cancel();
    (!gone).then_some(
        "Zamanlayıcıları iptal ettim ama kaydı silemedim, Nyx yeniden açılınca geri gelebilir.",
    )
}

/// The commands that wait, the soonest first: their time and what was said.
fn waiting() -> Vec<(String, String)> {
    let now = crate::commands_log::now();
    let clock = crate::island::clock::now();
    let minute = u64::from(clock.hour * 60 + clock.minute);
    let mut all = timer::list();
    all.sort();
    all.into_iter()
        .map(|(due, said)| {
            let at = (minute + due.saturating_sub(now / 60 * 60) / 60) % (24 * 60);
            let time = format!("{:02}:{:02}", at / 60, at % 60);
            (time, said.unwrap_or_else(|| "kurduğun komut".into()))
        })
        .collect()
}

// --- The sentences ----------------------------------------------------------------------

fn percent(value: i32) -> String {
    format!("yüzde {value}")
}

/// What a colour is called, if it is one of [`PAINTS`].
fn paint(hex: &str) -> Option<usize> {
    let color = Rgb::parse_hex(hex)?;
    PAINTS
        .iter()
        .position(|name| nyx_intent::color(name).is_some_and(|c| c == <[u8; 3]>::from(color)))
}

fn light(f: &Facts) -> Vec<Line> {
    let line = Line::new("light");
    if f.busy {
        return vec![line.say("Işık şu an Lantern uygulamasında açık.")];
    }
    if f.linking {
        return vec![line.say("Işığa bağlanıyorum.")];
    }
    if !f.linked {
        return vec![
            line.say("Işık bağlı değil,")
                .does("ışığı bağla", "light:connect")
                .say("."),
        ];
    }
    if !f.power {
        return vec![line.say("Işık").value("kapalı", "light:power").say(".")];
    }
    let line = line.say("Işık");
    // What the button offers besides: the other of a single colour and an animation.
    let (line, other) = if let Some(style) = &f.style {
        let line = line.value(style, "light:style").say("ile");
        (line, ("tek renk", "light:hold", "yap."))
    } else if let Some(effect) = &f.effect {
        let line = line.say(effect).say("efektiyle");
        (line, ("tek renk", "light:hold", "yap."))
    } else if let Some(hex) = &f.solid {
        let name = paint(hex).map_or("seçtiğin renkte", |at| PAINTS[at]);
        let line = line.value(name, "light:paint");
        (line, ("animasyon", "light:animate", "başlat."))
    } else {
        (line, ("animasyon", "light:animate", "başlat."))
    };
    let mut line = line
        .value("yanıyor", "light:power")
        .say(", parlaklık")
        .number(percent(f.bright), "light:bright");
    if let Some(period) = f.period.filter(|_| f.style.is_some()) {
        line = line
            .say(", bir tur")
            .number(period.to_string(), "light:period")
            .say("saniye");
    }
    vec![line.say(". İstersen").does(other.0, other.1).say(other.2)]
}

fn tone(f: &Facts) -> Vec<Line> {
    if !f.linked || !f.power || f.busy {
        return Vec::new();
    }
    vec![
        Line::new("tone")
            .say("Renk tonu")
            .number(f.hue.to_string(), "light:hue")
            .say("derece, doygunluk")
            .number(percent(f.saturation), "light:saturation")
            .say(", beyaz tonu")
            .number(format!("{} K", f.kelvin), "light:kelvin")
            .say("."),
    ]
}

/// "a, b, c." of things a click runs.
fn list(mut line: Line, items: &[(String, String)]) -> Line {
    for (at, (text, act)) in items.iter().enumerate() {
        let last = at + 1 == items.len();
        line = line.does(text, act).say(if last { "." } else { "," });
    }
    line
}

fn scenes(f: &Facts) -> Vec<Line> {
    if f.busy {
        return Vec::new();
    }
    let line = Line::new("scenes");
    if f.scenes.is_empty() {
        return vec![
            line.say("Kayıtlı sahne yok,")
                .does("Işık sayfasında", "open:light")
                .say("ekleyebilirsin."),
        ];
    }
    let items: Vec<_> = f
        .scenes
        .iter()
        .map(|(id, name, _)| (name.clone(), format!("scene:{id}")))
        .collect();
    let line = match f.scenes.iter().find(|(_, _, active)| *active) {
        Some((_, name, _)) => line.say(name).say("sahnesi açık. Sahneler:"),
        None => line.say("Sahneler:"),
    };
    vec![list(line, &items)]
}

fn rhythm(f: &Facts) -> Vec<Line> {
    let line = Line::new("rhythm").say("Işığın müzik ritmi");
    vec![line.flag(f.rhythm, "rhythm").say(".")]
}

fn music(f: &Facts) -> Vec<Line> {
    let mut line = Line::new("music");
    let (previous, toggle, next, _) = f.can;
    if f.media {
        let state = if f.playing {
            "çalıyor"
        } else {
            "duraklatıldı"
        };
        line = line.say(&f.title);
        line = if toggle {
            line.value(state, "media:toggle")
        } else {
            line.say(state)
        };
    } else if f.island {
        line = line.say("Çalan bir şey yok");
    } else {
        return vec![
            line.say("Çalan müziği görmem için dinamik ada açık olmalı,")
                .does("adayı aç", "island")
                .say("."),
        ];
    }
    if f.volume >= 0 {
        line = line.say(", ses").number(percent(f.volume), "volume");
    }
    line = line.say(".");
    line = match (previous && f.media, next && f.media) {
        (true, true) => line
            .does("Önceki", "media:previous")
            .say("ya da")
            .does("sonraki", "media:next")
            .say("parçaya geçebilirsin."),
        (true, false) => line
            .does("Önceki", "media:previous")
            .say("parçaya dönebilirsin."),
        (false, true) => line
            .does("Sonraki", "media:next")
            .say("parçaya geçebilirsin."),
        _ => line,
    };
    vec![line]
}

fn place(f: &Facts) -> Vec<Line> {
    if !f.media || seconds(&f.total).is_none() {
        return Vec::new();
    }
    let line = Line::new("place").say("Parçanın");
    let line = if f.can.3 {
        line.number(&f.elapsed, "seek")
    } else {
        line.say(&f.elapsed)
    };
    let line = line.say(&format!("anındasın, tamamı {}.", f.total));
    vec![if f.artist.is_empty() {
        line
    } else {
        line.say(&format!("Söyleyen {}.", f.artist))
    }]
}

/// "03:04" in seconds.
fn seconds(time: &str) -> Option<i32> {
    let (minutes, seconds) = time.split_once(':')?;
    let (minutes, seconds): (i32, i32) = (minutes.parse().ok()?, seconds.parse().ok()?);
    minutes.checked_mul(60)?.checked_add(seconds)
}

fn sounds(f: &Facts) -> Vec<Line> {
    if f.apps.is_empty() {
        return vec![Line::new("sounds").say("Şu an ses çıkaran bir program yok.")];
    }
    f.apps
        .iter()
        .map(|(name, percent_, muted)| {
            let line = Line::new(format!("app:{name}")).say(name);
            let mute = format!("mute:{name}");
            if *muted {
                line.value("sessiz", &mute).say(".")
            } else {
                line.value("açık", &mute)
                    .say(", ses")
                    .number(percent(*percent_), &format!("app:{name}"))
                    .say(".")
            }
        })
        .collect()
}

/// The first letter small, as the rest of a sentence.
fn lower(text: &str) -> String {
    let mut chars = text.chars();
    match (chars.next(), chars.clone().next()) {
        // A name such as "NVIDIA" stays.
        (Some(_), Some(next)) if next.is_uppercase() => text.to_owned(),
        (Some('I'), _) => format!("ı{}", chars.as_str()),
        (Some('İ'), _) => format!("i{}", chars.as_str()),
        (Some(first), _) => first.to_lowercase().chain(chars).collect(),
        (None, _) => String::new(),
    }
}

fn check(f: &Facts, most: usize) -> Vec<Line> {
    if f.wrong.is_empty() {
        let line = Line::new("check").say(&f.verdict);
        return vec![line.does("Yeniden bak", "check:again").say(".")];
    }
    f.wrong
        .iter()
        .take(most)
        .map(|(name, broken, line, action, at)| {
            let (what, kind) = if *broken {
                ("çalışmıyor", BROKEN)
            } else {
                ("dikkat istiyor", CARE)
            };
            let said = Line::new(format!("check:{name}"))
                .say(name)
                .word(what, kind, "")
                .say(":")
                .say(&lower(line));
            if action.is_empty() {
                said
            } else {
                said.does(action, &format!("check:{at}")).say(".")
            }
        })
        .collect()
}

fn plans(f: &Facts) -> Vec<Line> {
    let plans = f.plans.iter().map(|(id, time, days, action, on)| {
        Line::new(format!("plan:{id}"))
            .does(time, &format!("edit:{id}"))
            .say(&format!("{action}, {},", lower(days)))
            .flag(*on, &format!("plan:{id}"))
            .say(".")
    });
    let mut lines: Vec<Line> = plans.collect();
    if !f.busy {
        lines.push(
            Line::new("plan-add")
                .does("Yeni bir zaman", "plan-add")
                .say(if f.plans.is_empty() {
                    "ekleyebilirsin."
                } else {
                    "da ekleyebilirsin."
                }),
        );
    }
    lines
}

fn timers(f: &Facts) -> Vec<Line> {
    let line = Line::new("timers");
    if f.waiting.is_empty() {
        return vec![line.say("Bekleyen komut yok.")];
    }
    let all: Vec<String> = f
        .waiting
        .iter()
        .map(|(time, said)| format!("{time} {said}"))
        .collect();
    let line = line
        .say("Bekleyenler:")
        .say(&format!("{}.", all.join(", ")));
    let text = if all.len() == 1 {
        "İptal et"
    } else {
        "Hepsini iptal et"
    };
    vec![line.does(text, "timers").say(".")]
}

fn today() -> Vec<Line> {
    let line = Line::new("today").does("Bugün ne var", "say:bugün ne var");
    vec![line.say("diye de sorabilirsin.")]
}

fn assistant(f: &Facts) -> Vec<Line> {
    let mut speak = Line::new("speak").say("Sesli yanıt").flag(f.speak, "speak");
    if f.speak {
        if let Some(name) = &f.voice_name {
            speak = speak.say(", ses").value(name, "speak:voice");
        }
        speak = speak
            .say(", hız")
            .number(percent(f.speed), "speak:speed")
            .say(", ton")
            .number(percent(f.pitch), "speak:pitch");
    }
    let cloud = usize::try_from(f.cloud).ok().and_then(|i| CLOUDS.get(i));
    let mut lines = vec![
        Line::new("voice")
            .say("Sesli komut")
            .flag(f.voice, "voice")
            .say("."),
        speak.say("."),
        Line::new("chat")
            .say("Sohbet")
            .flag(f.talk, "chat")
            .say(", şarkı tanıma")
            .flag(f.song, "song")
            .say("."),
        Line::new("cloud")
            .say("Bulut yardımı")
            .value(cloud.copied().unwrap_or(CLOUDS[0]), "cloud")
            .say("."),
        Line::new("memory")
            .say("Bellek")
            .flag(f.memory, "memory")
            .say(", komut kaydı")
            .flag(f.log, "log")
            .say("."),
    ];
    let items: Vec<_> = f
        .routines
        .iter()
        .map(|phrase| (phrase.clone(), format!("say:{phrase}")))
        .collect();
    if !items.is_empty() {
        lines.push(list(Line::new("routines").say("Rutinler:"), &items));
    }
    let city = if f.city.is_empty() {
        "Hava için şehir yazılmadı".to_owned()
    } else {
        format!("Hava için şehir {}", f.city)
    };
    let (folders, sites, tools) = f.counts;
    lines.push(
        Line::new("lists")
            .say(&format!(
                "{city}; {folders} klasör, {sites} site ve {tools} araç var. Bunları"
            ))
            .does("Asistan sayfasında", "open:assistant")
            .say("değiştirebilirsin."),
    );
    lines
}

fn clip(f: &Facts) -> Vec<Line> {
    let line = Line::new("clip").say("Pano geçmişi").flag(f.clip, "clip");
    if !f.clip {
        return vec![line.say(".")];
    }
    let new = if f.clip_paused {
        "eklenmiyor"
    } else {
        "ekleniyor"
    };
    let excluded = if f.clip_exclude.trim().is_empty() {
        "Hariç tutulan program yok,".to_owned()
    } else {
        format!("Hariç programlar: {};", f.clip_exclude.trim())
    };
    vec![
        line.say(", yeni kopyalar")
            .value(new, "clip:pause")
            .say("."),
        Line::new("clip-paste")
            .say("Seçince yapıştır")
            .flag(f.clip_paste, "clip:paste")
            .say("."),
        Line::new("clip-exclude")
            .say(&excluded)
            .does("Pano sayfasında", "open:clip")
            .say("değiştirebilirsin."),
    ]
}

fn settings(f: &Facts) -> Vec<Line> {
    let mascot = if f.girl { "Nyx kız" } else { "Hilal" };
    let mut alerts = Line::new("alerts").say("Uyarılar").flag(f.alerts, "alerts");
    if f.alerts {
        alerts = alerts
            .say(", günde en çok")
            .number(f.per_day.to_string(), "alerts:most");
    }
    let mut quiet = Line::new("quiet")
        .say("Sessiz saatler")
        .flag(f.quiet, "quiet");
    if f.quiet {
        let hour = |hour: i32| format!("{hour:02}:00");
        quiet = quiet
            .say(",")
            .number(hour(f.quiet_hours.0), "quiet:from")
            .say("ile")
            .number(hour(f.quiet_hours.1), "quiet:to")
            .say("arası");
    }
    vec![
        Line::new("boot")
            .say("Windows ile başlat")
            .flag(f.autostart, "boot")
            .say("."),
        Line::new("island")
            .say("Dinamik ada")
            .flag(f.island, "island")
            .say(", maskot")
            .value(mascot, "mascot")
            .say("."),
        alerts.say("."),
        quiet.say("."),
        Line::new("game")
            .say("Oyun tepkileri")
            .flag(f.game, "game")
            .say("."),
    ]
}

/// The sentences about the topic at `topic`, in the order of the row under the field; before
/// anything was said, how things stand.
pub fn about(topic: i32, fresh: bool, f: &Facts) -> Vec<Line> {
    match topic {
        0 => [light(f), tone(f), scenes(f)].concat(),
        1 => [music(f), place(f), rhythm(f)].concat(),
        2 => sounds(f),
        3 => check(f, MAX_WRONG),
        4 => [plans(f), timers(f), today()].concat(),
        5 => assistant(f),
        6 => clip(f),
        7 => settings(f),
        _ if fresh => {
            let music = if f.media { music(f) } else { Vec::new() };
            [light(f), music, check(f, 1)].concat()
        }
        _ => Vec::new(),
    }
}

/// The pinned sentences in the order they were pinned; one whose app or schedule is gone waits.
pub fn pinned(pins: &[String], f: &Facts) -> Vec<Line> {
    if pins.is_empty() {
        return Vec::new();
    }
    let all: Vec<Line> = [
        (0..8).flat_map(|topic| about(topic, false, f)).collect(),
        check(f, usize::MAX),
    ]
    .concat();
    pins.iter()
        .filter_map(|pin| all.iter().find(|line| line.id == *pin).cloned())
        .collect()
}

// --- In the window ----------------------------------------------------------------------

/// A list of sentences in the window. They change word by word, so one that is dragged stays.
pub struct Lines {
    rows: Rc<VecModel<Say>>,
    words: RefCell<Vec<(String, Rc<VecModel<Word>>)>>,
}

impl Lines {
    pub fn new(rows: Rc<VecModel<Say>>) -> Self {
        Self {
            rows,
            words: RefCell::default(),
        }
    }

    pub fn show(&self, lines: Vec<Line>, pins: &[String]) {
        let mut words = self.words.borrow_mut();
        words.truncate(lines.len());
        for (at, line) in lines.iter().enumerate() {
            match words.get_mut(at) {
                Some((id, model)) if *id == line.id => sync(model, line.words.clone()),
                other => {
                    let model = Rc::new(VecModel::from(line.words.clone()));
                    let new = (line.id.clone(), model);
                    match other {
                        Some(other) => *other = new,
                        None => words.push(new),
                    }
                }
            }
        }
        let rows = words.iter().map(|(id, model)| Say {
            id: id.into(),
            words: model.clone().into(),
            pinned: pins.contains(id),
        });
        sync(&self.rows, rows.collect());
    }
}

/// Does what a clicked word says, the same way the pages do it.
pub fn act(window: &AppWindow, act: &str) {
    let hub = window.global::<Hub>();
    let light = window.global::<Light>();
    let shell = window.global::<Shell>();
    let plan = window.global::<Plan>();
    let (what, of) = act.split_once(':').unwrap_or((act, ""));
    let open = |page: i32| {
        hub.set_page(page);
        hub.invoke_page_changed();
    };
    match (what, of) {
        ("light", "connect") => shell.invoke_connect(),
        ("light", "power") => shell.invoke_set_power(!shell.get_power_on()),
        ("light", "style") => {
            let next = nyx_light::next_style(light.get_style());
            light.invoke_set_style(next);
            light.invoke_start_animation();
        }
        ("light", "animate") => light.invoke_start_animation(),
        ("light", "hold") => {
            // The colour of this moment, at its full brightness.
            if let Some(now) = shell.get_trail().row_data(0) {
                let parts = [now.red(), now.green(), now.blue()].map(f32::from);
                let most = parts.into_iter().fold(1.0, f32::max);
                let [r, g, b] = parts.map(|part| (part / most * 255.0).round() as u8);
                light.invoke_set_hex(Rgb { r, g, b }.hex().into());
            }
        }
        ("light", "paint") => {
            let next = paint(&light.get_hex()).map_or(0, |at| (at + 1) % PAINTS.len());
            if let Some([r, g, b]) = nyx_intent::color(PAINTS[next]) {
                light.invoke_set_hex(Rgb { r, g, b }.hex().into());
            }
        }
        ("scene", id) => light.invoke_apply_scene(id.into()),
        ("rhythm", _) => {
            let music = window.global::<Music>();
            music.invoke_set_on(!music.get_on());
        }
        ("media", "toggle") => hub.invoke_media_toggle(),
        ("media", "previous") => hub.invoke_media_previous(),
        ("media", "next") => hub.invoke_media_next(),
        ("mute", name) => {
            if let Some((row, _)) = app(&hub, name) {
                hub.invoke_mute_app(row);
            }
        }
        ("check", "again") => window.global::<Check>().invoke_again(),
        ("check", row) => {
            if let Ok(row) = row.parse() {
                window.global::<Check>().invoke_act(row);
            }
        }
        ("plan", id) => {
            let row = plan.get_rows().iter().find(|row| row.id == id);
            if let Some(row) = row {
                plan.invoke_set_on(id.into(), !row.on);
            }
        }
        ("edit" | "plan-add", id) => {
            window.global::<Shell>().set_page(3);
            open(shell::LIGHT_PAGE);
            if what == "edit" {
                plan.invoke_edit(id.into());
            } else {
                plan.invoke_add();
            }
        }
        ("timers", _) => {
            if let Some(why) = cancel_waiting() {
                window.global::<Home>().set_refused(why.into());
            }
        }
        ("say", text) => {
            super::say(text);
        }
        ("voice", _) => hub.invoke_set_voice(!hub.get_voice()),
        ("speak", "voice") => {
            let count = hub.get_speak_voices().row_count() as i32;
            if count > 0 {
                hub.invoke_set_speak_voice((hub.get_speak_voice() + 1) % count);
            }
        }
        ("speak", _) => hub.invoke_set_speak(!hub.get_speak()),
        ("chat", _) => hub.invoke_set_talk(!hub.get_talk()),
        ("song", _) => hub.invoke_set_song(!hub.get_song()),
        ("cloud", _) => hub.invoke_set_cloud((hub.get_cloud() + 1) % CLOUDS.len() as i32),
        ("memory", _) => hub.invoke_set_memory(!hub.get_memory()),
        ("log", _) => hub.invoke_set_command_log(!hub.get_command_log()),
        ("clip", "pause") => hub.invoke_set_clip_paused(!hub.get_clip_paused()),
        ("clip", "paste") => hub.invoke_set_clip_paste(!hub.get_clip_paste()),
        ("clip", _) => hub.invoke_set_clip(!hub.get_clip()),
        ("boot", _) => hub.invoke_set_autostart(!hub.get_autostart()),
        ("island", _) => hub.invoke_set_island(!hub.get_island()),
        ("mascot", _) => hub.invoke_set_mascot(1 - hub.get_mascot()),
        ("alerts", _) => hub.invoke_set_alerts(!hub.get_alerts()),
        ("quiet", _) => hub.invoke_set_quiet(!hub.get_quiet()),
        ("game", _) => {
            let game = window.global::<Game>();
            game.invoke_set_on(!game.get_on());
        }
        ("open", "light") => {
            window.global::<Shell>().set_page(0);
            open(shell::LIGHT_PAGE);
        }
        ("open", "assistant") => open(shell::ASSISTANT_PAGE),
        ("open", "clip") => open(shell::CLIP_PAGE),
        _ => {}
    }
}

/// Moves a dragged number `by` steps, the same way the pages' sliders do it.
pub fn turn(window: &AppWindow, act: &str, by: i32) {
    let hub = window.global::<Hub>();
    let light = window.global::<Light>();
    let shell = window.global::<Shell>();
    let step = |value: i32, from: i32, to: i32| value.saturating_add(by).clamp(from, to);
    let of = |value: f32| value.round() as i32;
    let limits = |from: i32, to: i32, most: i32| hub.invoke_set_alert_limits(from, to, most);
    let (from, to, most) = (
        hub.get_quiet_from(),
        hub.get_quiet_to(),
        hub.get_alerts_per_day(),
    );
    match act {
        "light:bright" => {
            let bright = step(of(shell.get_brightness()), 1, 100) as f32;
            shell.invoke_set_brightness(bright);
            // The next step of a quick drag starts here, not at what the light last told.
            shell.set_brightness(bright);
        }
        "light:period" => {
            light.invoke_set_period(step(of(light.get_period()), 2, 120) as f32);
            light.invoke_start_animation();
        }
        "light:hue" => {
            let hue = (of(light.get_hue()) + by).rem_euclid(360);
            // Without any saturation no hue shows.
            light.invoke_pick(hue as f32, light.get_saturation().max(0.02));
        }
        "light:saturation" => {
            let saturation = step(of(light.get_saturation() * 100.0), 0, 100);
            light.invoke_pick(light.get_hue(), saturation as f32 / 100.0);
        }
        "light:kelvin" => {
            let hundreds = step(of(light.get_kelvin() / 100.0), 18, 65);
            light.invoke_set_kelvin(hundreds as f32 * 100.0);
        }
        "volume" => hub.invoke_set_volume(step(hub.get_volume(), 0, 100)),
        "seek" => {
            if let Some(total) = seconds(&hub.get_total()).filter(|&total| total > 0) {
                let share = hub.get_progress() + by as f32 * 5.0 / total as f32;
                hub.invoke_seek(share.clamp(0.0, 1.0));
            }
        }
        "speak:speed" => {
            let speed = step(of(hub.get_speak_speed()), 70, 150);
            hub.invoke_set_speak_tune(speed as f32, hub.get_speak_pitch());
        }
        "speak:pitch" => {
            let pitch = step(of(hub.get_speak_pitch()), 80, 125);
            hub.invoke_set_speak_tune(hub.get_speak_speed(), pitch as f32);
        }
        "alerts:most" => limits(
            from,
            to,
            step(most, 1, i32::from(crate::watch::MAX_PER_DAY)),
        ),
        "quiet:from" => limits((from + by).rem_euclid(24), to, most),
        "quiet:to" => limits(from, (to + by).rem_euclid(24), most),
        _ => {
            if let Some((row, percent)) = act.strip_prefix("app:").and_then(|name| app(&hub, name))
            {
                hub.invoke_set_app_volume(row, step(percent, 0, 100));
            }
        }
    }
}

/// The place and the level of the app called `name` in the mixer.
fn app(hub: &Hub, name: &str) -> Option<(i32, i32)> {
    let apps = hub.get_apps();
    let at = apps.iter().position(|(_, app, _)| app == name)?;
    Some((at as i32, apps.row_data(at)?.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit() -> Facts {
        Facts {
            linked: true,
            power: true,
            bright: 72,
            volume: -1,
            island: true,
            verdict: "Her şey çalışıyor.".into(),
            ..Facts::default()
        }
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(Line::text).collect()
    }

    #[test]
    fn a_record_of_the_timers_that_stays_is_told() {
        assert_eq!(cancel_waiting(), None);
        // A folder where the file should be: it can be neither written nor removed.
        timer::keep_at(std::env::temp_dir());
        let why = cancel_waiting().expect("the record stayed");
        assert!(why.contains("geri gelebilir"));
    }

    #[test]
    fn the_light_says_what_it_does() {
        let say = |f: &Facts| texts(&light(f)).concat();
        let mut f = lit();
        f.solid = Some("#0000FF".into());
        assert_eq!(
            say(&f),
            "Işık mavi yanıyor, parlaklık yüzde 72. İstersen animasyon başlat."
        );
        f.solid = Some("#123456".into());
        assert!(say(&f).starts_with("Işık seçtiğin renkte yanıyor,"));
        f.style = Some("Kutup ışığı".into());
        f.period = Some(16);
        assert_eq!(
            say(&f),
            "Işık Kutup ışığı ile yanıyor, parlaklık yüzde 72, bir tur 16 saniye. İstersen tek renk yap."
        );
        f.power = false;
        assert_eq!(say(&f), "Işık kapalı.");
        f.linked = false;
        assert_eq!(say(&f), "Işık bağlı değil, ışığı bağla.");
        f.linking = true;
        assert_eq!(say(&f), "Işığa bağlanıyorum.");
        f.busy = true;
        assert_eq!(say(&f), "Işık şu an Lantern uygulamasında açık.");
        assert!(tone(&f).is_empty() && scenes(&f).is_empty());
    }

    #[test]
    fn every_colour_a_click_goes_through_is_known() {
        for (at, name) in PAINTS.iter().enumerate() {
            let [r, g, b] = nyx_intent::color(name).unwrap();
            assert_eq!(paint(&Rgb { r, g, b }.hex()), Some(at), "{name}");
        }
        assert_eq!(paint("#010203"), None);
        assert_eq!(paint(""), None);
    }

    #[test]
    fn music_offers_only_what_the_player_can() {
        let say = |f: &Facts| texts(&music(f)).concat();
        let mut f = lit();
        assert_eq!(say(&f), "Çalan bir şey yok.");
        f.island = false;
        assert!(say(&f).contains("dinamik ada açık olmalı, adayı aç."));
        f.media = true;
        f.title = "Birinci örnek".into();
        f.volume = 42;
        assert_eq!(say(&f), "Birinci örnek duraklatıldı, ses yüzde 42.");
        f.playing = true;
        f.can = (true, true, true, true);
        assert_eq!(
            say(&f),
            "Birinci örnek çalıyor, ses yüzde 42. Önceki ya da sonraki parçaya geçebilirsin."
        );
        assert!(place(&f).is_empty(), "a stream has no length");
        f.elapsed = "01:05".into();
        f.total = "03:10".into();
        let said = &place(&f)[0];
        assert_eq!(said.text(), "Parçanın 01:05 anındasın, tamamı 03:10.");
        assert_eq!(said.words[1].kind, NUMBER);
    }

    #[test]
    fn what_is_wrong_comes_with_its_button() {
        let mut f = lit();
        assert_eq!(texts(&check(&f, 4)), ["Her şey çalışıyor. Yeniden bak."]);
        let wrong = |name: &str, broken, line: &str, action: &str, at| {
            (
                name.to_owned(),
                broken,
                line.to_owned(),
                action.to_owned(),
                at,
            )
        };
        f.wrong = vec![
            wrong(
                "Dinleme",
                true,
                "Ses modeli yok, Nyx seni duyamaz.",
                "Modelleri indir",
                1,
            ),
            wrong("Mikrofon", false, "Henüz ses gelmedi.", "", 0),
        ];
        assert_eq!(
            texts(&check(&f, 4)),
            [
                "Dinleme çalışmıyor: ses modeli yok, Nyx seni duyamaz. Modelleri indir.",
                "Mikrofon dikkat istiyor: henüz ses gelmedi.",
            ]
        );
        assert_eq!(check(&f, 1).len(), 1);
        assert_eq!(
            check(&f, 1)[0]
                .words
                .iter()
                .filter(|w| w.act == "check:1")
                .count(),
            1
        );
        assert_eq!(lower("Işık"), "ışık");
        assert_eq!(lower("İnternet"), "internet");
        assert_eq!(lower("NVIDIA yok"), "NVIDIA yok");
        assert_eq!(lower(""), "");
    }

    #[test]
    fn each_topic_has_sentences_of_its_own_names() {
        let mut f = lit();
        f.clip = true;
        f.speak = true;
        f.quiet = true;
        f.alerts = true;
        f.apps = vec![("Tarayıcı".into(), 40, false), ("Oyun".into(), 10, true)];
        f.scenes = vec![("a".into(), "Gece".into(), true)];
        f.plans = vec![(
            "p1".into(),
            "22:30".into(),
            "Her gün".into(),
            "Işığı kapat".into(),
            true,
        )];
        f.waiting = vec![("18:20".into(), "müziği durdur".into())];
        f.routines = vec!["film modu".into()];
        let all: Vec<Line> = (0..8).flat_map(|topic| about(topic, false, &f)).collect();
        let mut ids: Vec<&str> = all.iter().map(|line| line.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        for topic in 0..8 {
            assert!(!about(topic, false, &f).is_empty(), "{topic}");
        }
        for line in &all {
            let text = line.text();
            assert!(text.ends_with('.'), "{text}");
            assert!(!text.contains(" .") && !text.contains(" ,"), "{text}");
            for word in &line.words {
                let live = matches!(word.kind, DOES | NUMBER | CHANGES);
                assert_eq!(live, !word.act.is_empty(), "{text}: {word:?}");
            }
        }
        let said = texts(&about(4, false, &f));
        assert_eq!(said[0], "22:30 Işığı kapat, her gün, açık.");
        assert_eq!(said[2], "Bekleyenler: 18:20 müziği durdur. İptal et.");
        // Nothing chosen: how things stand, and only until something is said.
        assert!(about(-1, true, &f).len() >= 2);
        assert!(about(-1, false, &f).is_empty());
    }

    #[test]
    fn pins_keep_their_order_and_wait_for_what_is_gone() {
        let mut f = lit();
        f.apps = vec![("Tarayıcı".into(), 40, false)];
        let pins = ["game", "app:Tarayıcı", "light"].map(String::from);
        let ids = |f: &Facts| -> Vec<String> {
            pinned(&pins, f).into_iter().map(|line| line.id).collect()
        };
        assert_eq!(ids(&f), pins);
        f.apps.clear();
        assert_eq!(ids(&f), ["game", "light"]);
    }

    #[test]
    fn a_sentence_that_changes_keeps_its_place_in_the_window() {
        let rows = Rc::new(VecModel::default());
        let lines = Lines::new(rows.clone());
        let mut f = lit();
        f.solid = Some("#0000FF".into());
        lines.show(light(&f), &[]);
        let before = rows.row_data(0).unwrap();
        f.bright = 73;
        lines.show(light(&f), &["light".into()]);
        let after = rows.row_data(0).unwrap();
        assert!(before.words == after.words, "the same list of words");
        assert!(after.words.iter().any(|word| word.text == "yüzde 73"));
        assert!(after.pinned && !before.pinned);
        lines.show(Vec::new(), &[]);
        assert_eq!(rows.row_count(), 0);
    }
}
