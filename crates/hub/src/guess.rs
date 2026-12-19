//! Sentences the command rules miss go to a small local language model, which maps them to one
//! allowed command or to "none". A JSON schema holds its answer to the allowed shapes, and the
//! answer is still checked here and built through [`command::action`] like a rule match, so raw
//! model text never runs. The model loads on the first such sentence, on its own thread, and is
//! unloaded after [`IDLE`] without one, so idle Nyx does not hold it.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

use nyx_intent::{Match, Slot};
use nyx_voice::llm::{Llm, Paths};
use serde::Deserialize;
use serde_json::json;

use crate::{
    command::{self, Action},
    site,
};

/// The model is unloaded after this long without a sentence.
const IDLE: Duration = Duration::from_secs(120);
/// How long a sentence waits for the model to load, and again for its answer (twice on the CPU).
const TIMEOUT: Duration = Duration::from_secs(4);
/// The most of a sentence the model sees, in characters.
const MAX_TEXT: usize = 200;
/// The longest answer read, in bytes; a real one is under 100.
const MAX_ANSWER: usize = 512;
const MAX_SLOT: usize = 80;
/// The most user site names the model is told about.
const MAX_ALIASES: usize = 16;

/// Every command the model may answer, and "none". `scene.apply` is left out: scene names change
/// at runtime and the rules already match them.
pub const INTENTS: &[&str] = &[
    "light.on",
    "light.off",
    "light.color",
    "light.brightness",
    "mode.game",
    "mode.music",
    "mode.screen",
    "mode.off",
    "media.play",
    "media.pause",
    "media.next",
    "media.prev",
    "volume.up",
    "volume.down",
    "app.open",
    "site.open",
    "youtube.search",
    "spotify.play",
    "assistant.time",
    "assistant.stop",
    "none",
];

const PROMPT: &str =
    "Sen Nyx adlı masaüstü asistanının komut çözücüsüsün. Konuşma tanıma hatalı olabilir; \
kullanıcının ne istediğini düşün ve aşağıdaki eylemlerden tam birini seç. Hiçbiri uymuyorsa ya da \
emin değilsen intent \"none\" olsun. Yalnızca JSON yaz.
Eylemler:
- light.on / light.off: ışıkları aç / kapat
- light.color: slot renk adı (kırmızı, mavi, mor...)
- light.brightness: slot 0-100 arası sayı
- mode.game, mode.music, mode.screen, mode.off: ışığın oyun, müzik, ekran modu ya da modu kapat
- media.play, media.pause, media.next, media.prev: müziği çal, durdur, sonraki, önceki
- volume.up, volume.down: sesi aç, kıs
- app.open: slot şunlardan biri: {apps}
- site.open: slot alan adı (lutheus.fun gibi) ya da site adı (youtube, google, github{aliases})
- youtube.search: slot YouTube'da aranacak sözcükler
- spotify.play: slot Spotify'da çalınacak şarkı ya da sanatçı
- assistant.time: saat kaç
- assistant.stop: dur, vazgeç, sus
Kurallar: slot için kullanıcının söylediği adı eksiksiz yaz. mode.* yalnızca ışık modları içindir; \
ekranı kilitlemek, kapatmak gibi bilgisayar işleri none.";

/// Sentences and their answers, sent as earlier turns of the chat; a small model copies the form
/// of turns better than a list.
const EXAMPLES: &[(&str, &str)] = &[
    ("youtubea geç", r#"{"intent":"site.open","slot":"youtube"}"#),
    (
        "lutheus nokta fun adresini aç",
        r#"{"intent":"site.open","slot":"lutheus.fun"}"#,
    ),
    (
        "sitemi açar mısın",
        r#"{"intent":"site.open","slot":"sitem"}"#,
    ),
    ("github'a gir", r#"{"intent":"site.open","slot":"github"}"#),
    (
        "bana biraz tarkan çal",
        r#"{"intent":"spotify.play","slot":"tarkan"}"#,
    ),
    (
        "spotifydan duman çalsana",
        r#"{"intent":"spotify.play","slot":"duman"}"#,
    ),
    (
        "kedi videoları izlemek istiyorum",
        r#"{"intent":"youtube.search","slot":"kedi videoları"}"#,
    ),
    (
        "odayı biraz karart",
        r#"{"intent":"light.brightness","slot":"30"}"#,
    ),
    (
        "hesap makinesini getir",
        r#"{"intent":"app.open","slot":"calc"}"#,
    ),
    ("bu şarkıyı geç", r#"{"intent":"media.next","slot":""}"#),
    ("ekranı kilitle", r#"{"intent":"none","slot":""}"#),
    ("bilgisayarı kapat", r#"{"intent":"none","slot":""}"#),
    ("bugün hava nasıl", r#"{"intent":"none","slot":""}"#),
    (
        "bana biraz müslüm gürses çal",
        r#"{"intent":"spotify.play","slot":"müslüm gürses"}"#,
    ),
    (
        "youtube'dan cem karaca aç",
        r#"{"intent":"youtube.search","slot":"cem karaca"}"#,
    ),
    (
        "ışığı yüzde yetmişe çek",
        r#"{"intent":"light.brightness","slot":"70"}"#,
    ),
    ("ekranı kapat", r#"{"intent":"none","slot":""}"#),
    (
        "telegramı başlat",
        r#"{"intent":"app.open","slot":"telegram"}"#,
    ),
];

/// What the model must answer.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Answer {
    intent: String,
    #[serde(default)]
    slot: String,
}

struct Job {
    text: String,
    aliases: BTreeMap<String, String>,
    gpu: bool,
    ticket: u64,
}

thread_local! {
    static WORKER: RefCell<Option<Sender<Job>>> = const { RefCell::new(None) };
}

/// Hands `text` to the model's thread; its answer comes back through
/// [`crate::voice::guessed`] with `ticket`. `false` when the model is not downloaded or no thread
/// can start, and nothing comes back.
pub fn ask(text: &str, aliases: BTreeMap<String, String>, gpu: bool, ticket: u64) -> bool {
    let Ok(paths) = Paths::new() else {
        return false;
    };
    if !paths.present() {
        return false;
    }
    let mut job = Job {
        text: text.chars().take(MAX_TEXT).collect(),
        aliases,
        gpu,
        ticket,
    };
    WORKER.with_borrow_mut(|worker| {
        // A thread that ended (it never does on its own) is started again once.
        for _ in 0..2 {
            let sender = match worker {
                Some(sender) => sender,
                None => match start(paths.clone()) {
                    Some(sender) => worker.insert(sender),
                    None => return false,
                },
            };
            match sender.send(job) {
                Ok(()) => return true,
                Err(mpsc::SendError(back)) => {
                    job = back;
                    *worker = None;
                }
            }
        }
        false
    })
}

fn start(paths: Paths) -> Option<Sender<Job>> {
    let (sender, jobs) = mpsc::channel::<Job>();
    thread::Builder::new()
        .name("nyx-llm".into())
        .spawn(move || {
            let mut llm = Llm::new(paths);
            loop {
                let job = match idle_wait(llm.loaded(), llm.idle()) {
                    None => jobs.recv().ok(),
                    Some(wait) => match jobs.recv_timeout(wait) {
                        Ok(job) => Some(job),
                        Err(RecvTimeoutError::Timeout) => {
                            llm.stop();
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => None,
                    },
                };
                let Some(job) = job else { break };
                let result = llm
                    .chat(&request(&job.text, &job.aliases), job.gpu, TIMEOUT)
                    .map(|answer| answer.and_then(|a| action(&a, &job.aliases)))
                    .map_err(|e| e.to_string());
                let ticket = job.ticket;
                // Fails only while the app quits.
                let _ = slint::invoke_from_event_loop(move || {
                    crate::voice::guessed(ticket, result);
                });
            }
        })
        .ok()?;
    Some(sender)
}

/// How long the model's thread waits for a sentence: for ever while nothing is loaded, else
/// until the model has been idle for [`IDLE`]; zero means unload now.
fn idle_wait(loaded: bool, idle_for: Duration) -> Option<Duration> {
    loaded.then(|| IDLE.saturating_sub(idle_for))
}

/// The chat request for `text`, the user's site names listed for the model.
fn request(text: &str, aliases: &BTreeMap<String, String>) -> String {
    let apps: Vec<&str> = command::app_names().collect();
    let names: String = aliases
        .keys()
        .filter(|name| name.chars().count() <= 32 && !name.chars().any(char::is_control))
        .take(MAX_ALIASES)
        .map(|name| format!(", {name}"))
        .collect();
    let system = PROMPT
        .replace("{apps}", &apps.join(", "))
        .replace("{aliases}", &names);
    let mut messages = vec![json!({"role": "system", "content": system})];
    for (said, answer) in EXAMPLES {
        messages.push(json!({"role": "user", "content": said}));
        messages.push(json!({"role": "assistant", "content": answer}));
    }
    messages.push(json!({"role": "user", "content": text}));
    json!({
        "messages": messages,
        "temperature": 0,
        "max_tokens": 48,
        "json_schema": schema(),
    })
    .to_string()
}

/// The only answers the model can give: one of [`INTENTS`] and a short slot.
fn schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "intent": {"type": "string", "enum": INTENTS},
            "slot": {"type": "string", "maxLength": MAX_SLOT},
        },
        "required": ["intent", "slot"],
        "additionalProperties": false,
    })
}

/// The command a model's answer stands for, checked like a rule match; `None` for "none" and
/// for anything malformed, unknown or not allowed.
fn action(answer: &str, aliases: &BTreeMap<String, String>) -> Option<Action> {
    if answer.len() > MAX_ANSWER {
        return None;
    }
    let Answer { intent, slot } = serde_json::from_str(answer.trim()).ok()?;
    let slot = slot.trim();
    if !INTENTS.contains(&intent.as_str())
        || slot.chars().count() > MAX_SLOT
        || slot.chars().any(char::is_control)
    {
        return None;
    }
    let text = || HashMap::from([("query", Slot::Text(slot.to_owned()))]);
    let slots = match intent.as_str() {
        "none" => return None,
        "site.open" => return site::url(slot, aliases).map(Action::Site),
        "app.open" => {
            let name = slot.to_lowercase();
            if !command::app_names().any(|app| app == name) {
                // "github" asked as an app is still the site.
                return site::url(slot, aliases).map(Action::Site);
            }
            HashMap::from([("query", Slot::Text(name))])
        }
        "light.color" => HashMap::from([("color", Slot::Color(nyx_intent::color(slot)?))]),
        "light.brightness" => {
            let level = slot
                .parse::<u8>()
                .ok()
                .or_else(|| nyx_intent::level(slot))
                .filter(|level| *level <= 100)?;
            HashMap::from([("level", Slot::Level(level))])
        }
        "youtube.search" | "spotify.play" => text(),
        _ => HashMap::new(),
    };
    command::action(&Match {
        intent,
        slots: slots.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        score: 0.0,
        reply: None,
    })
    .ok()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::command::{Media, Site};

    fn mine() -> BTreeMap<String, String> {
        site::default_aliases()
    }

    #[test]
    fn the_schema_lists_every_table_intent_and_each_builds_an_action() {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../../intent/data/phrases.tr.json")).unwrap();
        let mut table: HashSet<&str> = table
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["intent"].as_str().unwrap())
            .collect();
        table.remove("scene.apply");
        let schema = schema();
        let offered: HashSet<&str> = schema["properties"]["intent"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let extra: HashSet<&str> = ["site.open", "none"].into();
        assert_eq!(offered, &table | &extra);
        for intent in INTENTS {
            let slot = match *intent {
                "light.color" => "mavi",
                "light.brightness" => "40",
                "app.open" => "notepad",
                "site.open" => "sitem",
                "youtube.search" | "spotify.play" => "lofi",
                _ => "",
            };
            let answer = json!({"intent": intent, "slot": slot}).to_string();
            assert_eq!(
                action(&answer, &mine()).is_some(),
                *intent != "none",
                "{intent}"
            );
        }
    }

    #[test]
    fn answers_become_checked_actions() {
        let act = |a: &str| action(a, &mine());
        assert_eq!(
            act(r#"{"intent":"site.open","slot":"youtube"}"#),
            Some(Action::Site("https://www.youtube.com/".into()))
        );
        assert_eq!(
            act(r#"{"intent":"site.open","slot":"sitem"}"#),
            Some(Action::Site("https://lutheus.fun".into()))
        );
        assert_eq!(
            act(r#" {"intent":"app.open","slot":"github"} "#),
            Some(Action::Site("https://github.com/".into()))
        );
        assert_eq!(
            act(r#"{"intent":"spotify.play","slot":"tarkan"}"#),
            Some(Action::Search(Site::Spotify, "tarkan".into()))
        );
        assert_eq!(
            act(r#"{"intent":"light.brightness","slot":"250"}"#),
            None,
            "not a percent"
        );
        assert_eq!(
            act(r#"{"intent":"light.brightness","slot":"30"}"#),
            Some(Action::Brightness(30))
        );
        assert_eq!(
            act(r#"{"intent":"media.next"}"#),
            Some(Action::Media(Media::Next))
        );
    }

    #[test]
    fn odd_or_hostile_answers_are_refused() {
        for answer in [
            "",
            "evet",
            "null",
            "[]",
            r#"{"intent":"none","slot":""}"#,
            r#"{"intent":"shell.run","slot":"cmd /c del"}"#,
            r#"{"intent":"app.open","slot":"C:\\Windows\\System32\\cmd.exe"}"#,
            r#"{"intent":"app.open","slot":"powershell"}"#,
            r#"{"intent":"site.open","slot":"javascript:alert(1)"}"#,
            r#"{"intent":"site.open","slot":"file:///C:/Windows"}"#,
            r#"{"intent":"site.open","slot":"127.0.0.1"}"#,
            r#"{"intent":"site.open","slot":"lutheus.fun","run":"x"}"#,
            r#"{"intent":"site.open","slot":"a.com\u0007"}"#,
            r#"{"intent":"light.color","slot":"plaid"}"#,
            r#"{"intent":"youtube.search","slot":"   "}"#,
            r#"{"intent":"site.open","slot":"lutheus.fun"}{"intent":"none"}"#,
            r#"{"intent":["site.open"],"slot":"x.com"}"#,
        ] {
            assert_eq!(action(answer, &mine()), None, "{answer}");
        }
        let long = json!({"intent": "youtube.search", "slot": "a".repeat(MAX_SLOT + 1)});
        assert_eq!(action(&long.to_string(), &mine()), None);
        let huge = format!(
            r#"{{"intent":"none","slot":"","pad":"{}"}}"#,
            "a".repeat(600)
        );
        assert_eq!(action(&huge, &mine()), None);
    }

    #[test]
    fn requests_carry_the_sentence_the_apps_and_the_user_names() {
        let mut aliases = mine();
        aliases.insert("bad\u{7}name".into(), "https://a.com".into());
        let body: serde_json::Value =
            serde_json::from_str(&request(&"ç".repeat(10), &aliases)).unwrap();
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("notepad, calc") && system.contains("github, sitem)"));
        assert!(!system.contains("bad"));
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2 + 2 * EXAMPLES.len());
        assert_eq!(messages.last().unwrap()["content"], "ç".repeat(10));
        for (_, answer) in EXAMPLES {
            assert!(
                action(answer, &mine()).is_some() || answer.contains("none"),
                "{answer}"
            );
        }
        assert_eq!(body["json_schema"], schema());
    }

    #[test]
    fn the_model_unloads_after_two_idle_minutes() {
        assert_eq!(idle_wait(false, Duration::ZERO), None);
        assert_eq!(idle_wait(false, IDLE * 2), None);
        assert_eq!(idle_wait(true, Duration::ZERO), Some(IDLE));
        assert_eq!(
            idle_wait(true, Duration::from_secs(30)),
            Some(Duration::from_secs(90))
        );
        assert_eq!(idle_wait(true, IDLE), Some(Duration::ZERO));
        assert_eq!(idle_wait(true, IDLE * 3), Some(Duration::ZERO));
    }

    #[test]
    #[ignore = "needs llama-server and the Qwen model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn the_model_maps_hard_sentences() {
        let mut llm = Llm::new(Paths::new().unwrap());
        let mut wrong = Vec::new();
        for (said, want) in [
            (
                "youtube'a geç",
                Some(Action::Site("https://www.youtube.com/".into())),
            ),
            (
                "lutheus fun sitesini aç",
                Some(Action::Site("https://lutheus.fun/".into())),
            ),
            (
                "benim sitemi açsana",
                Some(Action::Site("https://lutheus.fun".into())),
            ),
            (
                "github'a gir",
                Some(Action::Site("https://github.com/".into())),
            ),
            (
                "bana biraz sezen aksu çal",
                Some(Action::Search(Site::Spotify, "sezen aksu".into())),
            ),
            (
                "not defterini getir",
                command::action(&Match {
                    intent: "app.open".into(),
                    slots: [("query".to_owned(), Slot::Text("notepad".into()))].into(),
                    score: 0.0,
                    reply: None,
                })
                .ok(),
            ),
            (
                "youtube'dan barış manço aç",
                Some(Action::Search(Site::YouTube, "barış manço".into())),
            ),
            (
                "instagramı aç",
                Some(Action::Site("https://www.instagram.com/".into())),
            ),
            ("parlaklığı yarıya indir", Some(Action::Brightness(50))),
            ("bana bir fıkra anlat", None),
            ("bilgisayarı kapat", None),
        ] {
            let started = std::time::Instant::now();
            let answer = llm
                .chat(&request(said, &mine()), true, Duration::from_secs(90))
                .expect("chat")
                .expect("answer");
            let got = action(&answer, &mine());
            println!("{said:>28} -> {answer} in {:?}", started.elapsed());
            if got != want {
                wrong.push(said);
            }
        }
        assert!(wrong.len() <= 1, "wrong: {wrong:?}");
        llm.stop();
        let mut cpu = Llm::new(Paths::new().unwrap());
        let started = std::time::Instant::now();
        let answer = cpu
            .chat(&request("youtube'a geç", &mine()), false, TIMEOUT)
            .expect("chat");
        println!("cold on the CPU: {answer:?} in {:?}", started.elapsed());
        assert!(
            answer.is_some(),
            "a cold CPU start answers within the budget"
        );
    }
}
