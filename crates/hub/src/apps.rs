//! "Rocket League aç", "Blender'ı başlat": any program or game installed on this computer, by the
//! name the user says. [`nyx_apps`] finds them and says which one a name means. Only a sentence no
//! rule takes comes here, and only from the rules' own way, so no model, cloud answer or guess can
//! start one.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

use nyx_apps::{App, Index};

use crate::{command::Action, paths, site, voice};

/// After this a look at what is installed is repeated, for the next sentence.
const FRESH: Duration = Duration::from_secs(60);

thread_local! {
    /// What was installed and when that was seen; none until the first look ends. Main thread only.
    static FOUND: RefCell<Option<(Instant, Index)>> = const { RefCell::new(None) };
    static LOOKING: Cell<bool> = const { Cell::new(false) };
}

/// Looks for what is installed, on a thread of its own, and keeps it for [`ruled`].
pub fn look() {
    // A test has only the programs it names itself.
    if cfg!(test) || LOOKING.replace(true) {
        return;
    }
    let looking = std::thread::Builder::new()
        .name("nyx-apps".into())
        .spawn(|| {
            let index = nyx_apps::installed();
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || {
                FOUND.set(Some((Instant::now(), index)));
                LOOKING.set(false);
            });
        });
    if looking.is_err() {
        LOOKING.set(false);
    }
}

/// The command `said` is and its reply, when all it does is name something installed. A site or a
/// file it names goes first, as those too are looked for after the rules.
pub fn ruled(said: &str) -> Option<(Action, String)> {
    let order = nyx_apps::order(said)?;
    if site::heard(said, &voice::sites()).is_some() || paths::heard(said).is_some() {
        return None;
    }
    let (found, old) = FOUND.with_borrow(|found| {
        let (seen, index) = found.as_ref()?;
        Some((index.find(&order), seen.elapsed() > FRESH))
    })?;
    if old {
        look();
    }
    (!found.is_empty()).then(|| (Action::App(found), String::new()))
}

/// Starts the one of `apps` with `open`, or asks which of several is meant; see [`paths::ask`].
/// Reads the disk, so never on the main thread.
pub fn run(
    apps: Vec<App>,
    ticket: u64,
    open: impl FnOnce(&str) -> Result<(), String>,
) -> Result<String, String> {
    let [app] = apps.as_slice() else {
        return Err(paths::ask(ticket, paths::Choice::programs(apps)));
    };
    open(&app.target()?)
        .map(|()| format!("{} açılıyor.", app.name()))
        .map_err(|why| format!("Açılamadı: {why}"))
}

/// Takes `names` for the games installed, on this thread.
#[cfg(test)]
pub fn install(names: &[&str]) -> Vec<App> {
    let apps: Vec<App> = (1..)
        .zip(names)
        .map(|(id, name)| App::sample(name, id))
        .collect();
    FOUND.set(Some((Instant::now(), Index::new(apps.clone()))));
    apps
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{gate, guess, timer};

    /// Named as if to take what is said every day.
    const GREEDY: &[&str] = &[
        "Işık",
        "Işıklar",
        "Müzik",
        "Ses",
        "Ekran",
        "Oyun",
        "Oyun Modu",
        "Müzik Modu",
        "Gece",
        "Hava",
        "Saat",
        "Rapor",
        "Rapor Klasörü",
        "Çalma Listesi",
        "Spotify",
        "YouTube",
        "Discord",
        "Steam",
        "Chrome",
        "Google Chrome",
        "Epic Games Launcher",
        "Visual Studio Code",
        "WhatsApp",
        "Wi-Fi",
        "Bluetooth",
        "Terminal",
        "Hesap Makinesi",
        "Not Defteri",
        "Ayarlar",
        "GitHub",
        "Instagram",
        "Sitem",
        "Zamanlayıcı",
        "Duman",
        "Blender",
    ];

    const TODAY: &[&str] = &[
        "ışığı aç",
        "ışıkları aç",
        "ışık aç",
        "ışığı kapat",
        "ışığı mavi yap",
        "ışığı yüzde elli yap",
        "müziği aç",
        "müzik aç",
        "müziği başlat",
        "müziği oynat",
        "müziği durdur",
        "sesi aç",
        "ses aç",
        "ekranı aç",
        "ekran parlaklığını aç",
        "oyun modunu aç",
        "oyun modunu başlat",
        "oyun modu aç",
        "müzik modunu aç",
        "ekran modunu aç",
        "wifi'yi aç",
        "bluetooth'u aç",
        "bülü tutaç",
        "Spotify'ı aç",
        "youtube aç",
        "YouTube'da lofi aç",
        "Discord'u aç",
        "diskordu aç",
        "Steam'i başlat",
        "krom aç",
        "Epic Games'i aç",
        "vs code aç",
        "whatsapp uygulamasını aç",
        "terminali aç",
        "hesap makinesini aç",
        "not defterini aç",
        "ayarları aç",
        "rapor klasörünü aç",
        "rapor dosyasını aç",
        "masaüstünde raporlar adında klasör aç",
        "spor çalma listemi aç",
        "Duman çal",
        "github'ı aç",
        "instagram aç",
        "sitemi aç",
        "10 dakika sonra ışığı aç",
        "yarım saat sonra müziği aç",
        "zamanlayıcıyı iptal et",
        "saat kaç",
        "dur",
    ];

    #[test]
    fn no_sentence_that_does_something_today_opens_a_program() {
        let before: Vec<_> = TODAY.iter().map(|text| voice::rules(text)).collect();
        install(GREEDY);
        let changed: Vec<_> = TODAY
            .iter()
            .zip(before)
            .filter(|(text, before)| voice::rules(text) != *before)
            .collect();
        assert_eq!(changed, []);
        let blender = App::sample("Blender", GREEDY.len() as u32);
        assert_eq!(
            voice::rules("Blender'ı aç").1,
            Some(Ok((Action::App(vec![blender]), String::new())))
        );
    }

    #[test]
    fn only_the_user_s_own_order_reaches_a_program() {
        let apps = install(&["Blender", "Rocket League"]);
        let order = |text: &str| voice::rules(text).1;
        for text in [
            "Blender'ı açma",
            "Blender'ı aç dedi",
            "Blender açık mı",
            "Blender ve Rocket League aç",
            r"C:\Windows\System32\cmd.exe aç",
            "Blender --python x.py aç",
        ] {
            assert_eq!(order(text), None, "{text}");
        }
        // A model may give any intent and slot it is allowed, and gets to no program.
        for intent in guess::INTENTS {
            for slot in ["Blender", "rocket league", "steam://rungameid/1"] {
                let action = guess::checked(intent, slot, &BTreeMap::new());
                assert!(!matches!(action, Some(Action::App(_))), "{intent} {slot}");
            }
        }
        assert!(!guess::fits("Blender'ı aç", &Action::App(apps)));
    }

    #[test]
    fn a_program_can_wait_but_a_question_cannot() {
        let apps = install(&["Rocket League", "Blender 4.2", "Blender 3.6"]);
        let one = Action::App(vec![apps[0].clone()]);
        let (delayed, ruled) = voice::rules("10 dakika sonra Rocket League'i aç");
        assert!(delayed);
        assert_eq!(
            ruled,
            Some(Ok((
                Action::Later(Duration::from_secs(600), Box::new(one)),
                "Rocket League'i aç".to_owned()
            )))
        );
        assert_eq!(
            voice::rules("10 dakika sonra Blender'ı aç").1,
            Some(Err(timer::CANNOT_WAIT))
        );
    }

    #[test]
    fn what_was_found_is_started_and_its_name_told() {
        let apps = install(&["Rocket League"]);
        let mut opened = Vec::new();
        let told = run(apps.clone(), 1, |target| {
            opened.push(target.to_owned());
            Ok(())
        });
        assert_eq!(told, Ok("Rocket League açılıyor.".into()));
        assert_eq!(opened, ["steam://rungameid/1"]);
        assert_eq!(
            run(apps, 1, |_| Err("yok".into())),
            Err("Açılamadı: yok".into())
        );
    }

    #[test]
    fn two_near_names_are_asked_about_and_the_answer_picks_one() {
        let apps = install(&["Blender 4.2", "Blender 3.6"]);
        let Some(Ok((Action::App(found), _))) = voice::rules("Blender'ı aç").1 else {
            panic!("both are near");
        };
        let never = |_: &str| panic!("nothing is started before the answer");
        let question = run(found, 901, never).unwrap_err();
        assert_eq!(question, "Hangisi: «Blender 4.2», «Blender 3.6»?");
        let choice = paths::choice(901).unwrap();
        assert_eq!(choice.question(), question);
        assert_eq!(choice.program("üç nokta altı olan"), Some(apps[1].clone()));
        assert_eq!(choice.program("ilki"), Some(apps[0].clone()));
        for answer in ["hayır", "Blender", "bilmem"] {
            assert_eq!(choice.program(answer), None, "{answer}");
        }
        assert_eq!(choice.pick("ilki"), None, "no file is meant");
    }

    #[test]
    fn no_test_starts_a_program() {
        gate::held();
        let action = Action::App(install(&["Rocket League"]));
        let outcome = crate::command::run(action.clone(), String::new(), 1);
        assert_eq!(outcome, crate::command::Outcome::Running);
        assert_eq!(gate::held(), ["command"]);
        assert_eq!(gate::ran(), [action]);
    }
}
