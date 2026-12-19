//! What a spoken command does. The recognised text is untrusted: an app is only ever one of the
//! intent table's allowlist, mapped here to a fixed target, and search words reach the browser or
//! Spotify only percent-encoded and cut short.

use lantern_core::{
    action::{GradientStyle, LightAction},
    protocol::EffectFamily,
};
use nyx_intent::{Match, Slot};
use nyx_light::app::{self, App};

use crate::island::{self, Button};

/// The longest search handed on, in characters.
const MAX_QUERY: usize = 200;
/// One volume step, in percent.
const VOLUME_STEP: i32 = 10;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Power(bool),
    Color([u8; 3]),
    Brightness(u8),
    /// A scene by its id.
    Scene(String),
    Mode(Mode),
    Media(Media),
    /// Percent up or down.
    Volume(i32),
    Open(Target),
    Search(Site, String),
    Time,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Game,
    Music,
    Screen,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Play,
    Pause,
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    YouTube,
    Spotify,
}

/// An app of the intent table's `app.open` allowlist and what Windows opens for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub name: &'static str,
    pub open: &'static str,
}

/// Every canonical name of `app.open` in `phrases.tr.json`; nothing else can be opened.
const APPS: &[Target] = &[
    app("chrome", "chrome.exe"),
    app("vscode", "vscode:"),
    app("spotify", "spotify:"),
    app("discord", "discord:"),
    app("steam", "steam://open/main"),
    app("youtube", "https://www.youtube.com/"),
    app("edge", "microsoft-edge:"),
    app("firefox", "firefox.exe"),
    app("terminal", "wt.exe"),
    app("notepad", "notepad.exe"),
    app("calc", "calc.exe"),
    app("explorer", "explorer.exe"),
    app("whatsapp", "whatsapp:"),
    app("telegram", "tg:"),
    app("obs", "obs64.exe"),
    app("settings", "ms-settings:"),
];

const fn app(name: &'static str, open: &'static str) -> Target {
    Target { name, open }
}

/// What a match asks for, or the short reason it cannot be done.
pub fn action(m: &Match) -> Result<Action, &'static str> {
    const UNCLEAR: &str = "Bunu anlayamadım.";
    let text = || match m.slots.get("query") {
        Some(Slot::Text(text)) => Some(text.as_str()),
        _ => None,
    };
    let search = |site| {
        query(text().ok_or(UNCLEAR)?)
            .map(|q| Action::Search(site, q))
            .ok_or("Ne arayayım?")
    };
    Ok(match m.intent.as_str() {
        "light.on" => Action::Power(true),
        "light.off" => Action::Power(false),
        "light.color" => match m.slots.get("color") {
            Some(Slot::Color(rgb)) => Action::Color(*rgb),
            _ => return Err(UNCLEAR),
        },
        "light.brightness" => match m.slots.get("level") {
            Some(Slot::Level(level)) => Action::Brightness((*level).min(100)),
            _ => return Err(UNCLEAR),
        },
        "scene.apply" => Action::Scene(text().ok_or(UNCLEAR)?.to_owned()),
        "mode.game" => Action::Mode(Mode::Game),
        "mode.music" => Action::Mode(Mode::Music),
        "mode.screen" => Action::Mode(Mode::Screen),
        "mode.off" => Action::Mode(Mode::Off),
        "media.play" => Action::Media(Media::Play),
        "media.pause" => Action::Media(Media::Pause),
        "media.next" => Action::Media(Media::Next),
        "media.prev" => Action::Media(Media::Previous),
        "volume.up" => Action::Volume(VOLUME_STEP),
        "volume.down" => Action::Volume(-VOLUME_STEP),
        "app.open" => {
            let name = text().ok_or(UNCLEAR)?;
            let target = APPS.iter().find(|app| app.name == name);
            Action::Open(*target.ok_or("Bu uygulamayı tanımıyorum.")?)
        }
        "youtube.search" => search(Site::YouTube)?,
        "spotify.play" => search(Site::Spotify)?,
        "assistant.time" => Action::Time,
        "assistant.stop" => Action::Stop,
        _ => return Err(UNCLEAR),
    })
}

/// The search words without control characters, at most [`MAX_QUERY`] characters; `None` when
/// nothing is left.
fn query(text: &str) -> Option<String> {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let cut: String = clean.chars().take(MAX_QUERY).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// RFC 3986 percent-encoding of UTF-8: only unreserved characters stay as they are.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// What Windows opens for a search.
pub fn search_target(site: Site, query: &str) -> String {
    match site {
        Site::YouTube => format!(
            "https://www.youtube.com/results?search_query={}",
            encode(query)
        ),
        Site::Spotify => format!("spotify:search:{}", encode(query)),
    }
}

/// The intent's own reply as a sentence: its first letter capitalised the Turkish way.
pub fn sentence(reply: &str) -> String {
    let mut chars = reply.trim().chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let upper = match first {
        'i' => "İ".to_owned(),
        'ı' => "I".to_owned(),
        c => c.to_uppercase().collect(),
    };
    format!("{upper}{}.", chars.as_str().trim_end_matches('.'))
}

/// How an action ended: done with a reply, failed with a reason, or still running on a thread
/// that reports back through [`crate::voice::finish`].
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done(String),
    Failed(String),
    Running,
}

/// Does `action` on the main thread, or starts it on a thread when Windows may block.
pub fn run(action: Action, reply: String, ticket: u64) -> Outcome {
    let done = |result: Result<(), String>| match result {
        Ok(()) => Outcome::Done(reply.clone()),
        Err(why) => Outcome::Failed(why),
    };
    match action {
        Action::Power(on) => done(light(|app| {
            app.apply(vec![LightAction::Power { on }]);
            Ok(())
        })),
        Action::Color(rgb) => done(light(|app| {
            app.set_color(rgb.into());
            Ok(())
        })),
        Action::Brightness(percent) => match light(|app| {
            app.apply(vec![LightAction::Brightness { percent }]);
            Ok(())
        }) {
            Ok(()) => {
                island::brightness(percent);
                Outcome::Done(format!("Parlaklık %{percent}."))
            }
            Err(why) => Outcome::Failed(why),
        },
        Action::Scene(id) => done(light(|app| {
            let scene = app.light.settings().scenes.into_iter().find(|s| s.id == id);
            let scene = scene.ok_or("Bu sahneyi bulamadım.")?;
            // Flashing light waits for the confirmation on the light page.
            if flashes(&scene.actions) {
                return Err("Bu sahne yanıp sönüyor; Işık sayfasından onayla.".into());
            }
            app.apply(scene.actions);
            Ok(())
        })),
        Action::Mode(mode) => done(light(|app| {
            match mode {
                Mode::Game => app.change_game(|p| p.watch.enabled = true),
                Mode::Music => app.change_audio(|p| p.on = true),
                Mode::Screen => app.change_game(|p| {
                    p.watch.enabled = true;
                    p.watch.ambient_always = true;
                    p.react.ambient.enabled = true;
                }),
                Mode::Off => {
                    app.change_audio(|p| p.on = false);
                    failed(app)?;
                    app.change_game(|p| p.watch.enabled = false);
                }
            }
            Ok(())
        })),
        Action::Media(media) => done(match media {
            Media::Play => island::media(Button::Toggle, Some(true)),
            Media::Pause => island::media(Button::Toggle, Some(false)),
            Media::Next => island::media(Button::Next, None),
            Media::Previous => island::media(Button::Previous, None),
        }),
        Action::Volume(delta) => later(ticket, move || {
            island::volume::step(delta)
                .map(|percent| format!("Ses %{percent}."))
                .map_err(|why| format!("Ses değiştirilemedi: {why}"))
        }),
        Action::Open(target) => later(ticket, move || {
            shell_open(target.open)
                .map(|()| reply)
                .map_err(|why| format!("Açılamadı: {why}"))
        }),
        Action::Search(site, query) => {
            let target = search_target(site, &query);
            later(ticket, move || {
                shell_open(&target)
                    .map(|()| reply)
                    .map_err(|why| format!("Açılamadı: {why}"))
            })
        }
        Action::Time => {
            let now = island::clock::now();
            Outcome::Done(format!("Saat {}.", island::clock::hhmm(now)))
        }
        Action::Stop => Outcome::Done(reply),
    }
}

/// Runs `f` with the light and reads what the light said: its notice is empty after a success,
/// and says why otherwise, such as no light being connected.
fn light(f: impl FnOnce(&App) -> Result<(), String>) -> Result<(), String> {
    app::with(|app| {
        f(app)?;
        failed(app)
    })
    .unwrap_or_else(|| Err("Işık şu an Lantern'de.".into()))
}

fn failed(app: &App) -> Result<(), String> {
    let notice = app.draft.borrow().notice.clone();
    if notice.is_empty() {
        Ok(())
    } else {
        Err(notice)
    }
}

/// The same rule the light page uses before it asks for a confirmation.
fn flashes(actions: &[LightAction]) -> bool {
    actions.iter().any(|a| match a {
        LightAction::Effect { effect, .. } => effect.family == EffectFamily::Strobe,
        LightAction::Gradient { style, .. } => *style == GradientStyle::Strobe,
        _ => false,
    })
}

/// Runs `job` on its own thread, which hands the result to the main thread.
fn later(ticket: u64, job: impl FnOnce() -> Result<String, String> + Send + 'static) -> Outcome {
    let spawned = std::thread::Builder::new()
        .name("nyx-command".into())
        .spawn(move || {
            let result = job();
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || crate::voice::finish(ticket, result));
        });
    match spawned {
        Ok(_) => Outcome::Running,
        Err(e) => Outcome::Failed(format!("Başlatılamadı: {e}")),
    }
}

/// Opens a fixed program, URI or URL the way Explorer would; nothing reaches a command line.
fn shell_open(target: &str) -> Result<(), String> {
    use windows::{
        Win32::{
            System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx},
            UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        },
        core::{HSTRING, PCWSTR, w},
    };
    // SAFETY: the shell wants COM on this short-lived thread; it ends with the thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let file = HSTRING::from(target);
    // SAFETY: both strings live through the call.
    let code = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &file,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    if code.0 as usize > 32 {
        Ok(())
    } else {
        Err(windows::core::Error::from_thread().message())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use nyx_intent::Intents;

    use super::*;

    fn heard(text: &str) -> Result<Action, &'static str> {
        let intents = Intents::builtin();
        action(&intents.match_text(text).unwrap_or_else(|| panic!("{text}")))
    }

    fn matched(intent: &str, slots: &[(&str, Slot)]) -> Match {
        Match {
            intent: intent.into(),
            slots: slots
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect::<BTreeMap<_, _>>(),
            score: 1.0,
            reply: None,
        }
    }

    #[test]
    fn every_intent_of_the_table_maps_to_an_action() {
        assert_eq!(heard("ışıkları aç"), Ok(Action::Power(true)));
        assert_eq!(heard("ışıkları kapat"), Ok(Action::Power(false)));
        assert_eq!(heard("ışığı mavi yap"), Ok(Action::Color([0, 0, 255])));
        assert_eq!(heard("müziği durdur"), Ok(Action::Media(Media::Pause)));
        assert_eq!(heard("sesi aç"), Ok(Action::Volume(10)));
        assert_eq!(heard("saat kaç"), Ok(Action::Time));
        assert_eq!(
            heard("spotify aç"),
            Ok(Action::Open(Target {
                name: "spotify",
                open: "spotify:"
            }))
        );
        for (intent, want) in [
            ("mode.game", Action::Mode(Mode::Game)),
            ("mode.music", Action::Mode(Mode::Music)),
            ("mode.screen", Action::Mode(Mode::Screen)),
            ("mode.off", Action::Mode(Mode::Off)),
            ("media.play", Action::Media(Media::Play)),
            ("media.next", Action::Media(Media::Next)),
            ("media.prev", Action::Media(Media::Previous)),
            ("volume.down", Action::Volume(-10)),
            ("assistant.stop", Action::Stop),
        ] {
            assert_eq!(action(&matched(intent, &[])), Ok(want), "{intent}");
        }
        assert_eq!(
            action(&matched("light.brightness", &[("level", Slot::Level(40))])),
            Ok(Action::Brightness(40))
        );
        assert_eq!(
            action(&matched(
                "scene.apply",
                &[("query", Slot::Text("s1".into()))]
            )),
            Ok(Action::Scene("s1".into()))
        );
    }

    #[test]
    fn every_app_of_the_allowlist_has_a_target_and_nothing_else_opens() {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../intent/data/phrases.tr.json")).unwrap();
        let names: Vec<&str> = table
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["intent"] == "app.open")
            .unwrap()["slots"]["query"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .map(|v| v.split_once(':').map_or(v, |(_, canon)| canon))
            .collect();
        for name in &names {
            let m = matched("app.open", &[("query", Slot::Text((*name).into()))]);
            assert!(
                matches!(action(&m), Ok(Action::Open(t)) if t.name == *name),
                "{name}"
            );
        }
        assert_eq!(APPS.len(), {
            let mut unique = names.clone();
            unique.sort_unstable();
            unique.dedup();
            unique.len()
        });
        for name in [
            "cmd.exe /c del",
            "powershell",
            "",
            "C:\\Windows\\System32\\cmd.exe",
        ] {
            let m = matched("app.open", &[("query", Slot::Text(name.into()))]);
            assert_eq!(action(&m), Err("Bu uygulamayı tanımıyorum."), "{name}");
        }
        assert_eq!(action(&matched("app.open", &[])), Err("Bunu anlayamadım."));
        assert_eq!(action(&matched("nope", &[])), Err("Bunu anlayamadım."));
    }

    #[test]
    fn searches_are_cleaned_cut_and_encoded() {
        let search = |site, text: &str| {
            action(&matched(
                if site == Site::YouTube {
                    "youtube.search"
                } else {
                    "spotify.play"
                },
                &[("query", Slot::Text(text.into()))],
            ))
        };
        assert_eq!(
            search(Site::YouTube, "  lo-fi\u{7}  müzik "),
            Ok(Action::Search(Site::YouTube, "lo-fi müzik".into()))
        );
        assert_eq!(search(Site::Spotify, " \t "), Err("Ne arayayım?"));
        let long = "a".repeat(500);
        assert!(
            matches!(search(Site::Spotify, &long), Ok(Action::Search(_, q)) if q.chars().count() == MAX_QUERY)
        );
        assert_eq!(
            search_target(Site::YouTube, "ışık & \"ses\"/?#"),
            "https://www.youtube.com/results?search_query=%C4%B1%C5%9F%C4%B1k%20%26%20%22ses%22%2F%3F%23"
        );
        assert_eq!(
            search_target(Site::Spotify, "Sezen Aksu"),
            "spotify:search:Sezen%20Aksu"
        );
        assert_eq!(encode("aZ09-._~"), "aZ09-._~");
    }

    #[test]
    fn run_answers_honestly_without_the_light_or_the_island() {
        assert!(
            matches!(run(Action::Time, String::new(), 0), Outcome::Done(t) if t.starts_with("Saat ") && t.ends_with('.') && t.chars().count() == 11)
        );
        assert_eq!(
            run(Action::Stop, "Tamam durdum.".into(), 0),
            Outcome::Done("Tamam durdum.".into())
        );
        let away = Outcome::Failed("Işık şu an Lantern'de.".into());
        assert_eq!(run(Action::Power(true), "x".into(), 0), away);
        assert_eq!(run(Action::Mode(Mode::Off), "x".into(), 0), away);
        assert_eq!(run(Action::Scene("s1".into()), "x".into(), 0), away);
        assert_eq!(
            run(Action::Media(Media::Play), "x".into(), 0),
            Outcome::Failed("Medya için dinamik adayı aç.".into())
        );
    }

    #[test]
    fn flashing_scenes_are_told_apart() {
        let strobe = LightAction::Gradient {
            colors: Vec::new(),
            period_seconds: 1,
            style: GradientStyle::Strobe,
        };
        assert!(flashes(&[LightAction::Power { on: true }, strobe]));
        assert!(!flashes(&[LightAction::Brightness { percent: 40 }]));
    }

    #[test]
    fn replies_read_as_sentences() {
        assert_eq!(sentence("ışıklar açıldı"), "Işıklar açıldı.");
        assert_eq!(sentence("ileri sarıldı."), "İleri sarıldı.");
        assert_eq!(sentence("  "), "");
    }
}
