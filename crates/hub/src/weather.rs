//! The weather for a spoken question, the briefing and a task of several steps. Nothing leaves
//! the computer until the user names a city, in the settings or in the sentence; the place is
//! never guessed from the network or from Windows. The network is read on threads of its own.

use std::{
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver},
    },
    time::Duration,
};

use nyx_intent::fold;
use nyx_weather::{Ask, Forecast, Place, When};

/// How long an answer is waited for; two requests, each a fraction of a second when all is well.
pub const WAIT: Duration = Duration::from_secs(12);
/// The briefing goes on without the weather after this.
const BRIEFING_WAIT: Duration = Duration::from_secs(4);
pub const LATE: &str = "Hava durumu servisi yanıt vermedi, biraz sonra dene.";
const NO_CITY: &str = "Hangi şehir, bilmiyorum. Ayarlar'dan şehrini yaz.";
/// Lookups under way at once; one whose wait ran out may go on for a while.
const MAX_RUNNING: usize = 4;
/// Cities whose place is held.
const MAX_PLACES: usize = 8;

/// The user's city; empty until given.
static CITY: Mutex<String> = Mutex::new(String::new());
/// Folded names and the place found for each, so a city is searched for once a run.
static PLACES: Mutex<Vec<(String, Place)>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn city() -> String {
    lock(&CITY).clone()
}

pub fn set_city(city: String) {
    *lock(&CITY) = city;
}

/// Answers `ask` with what Nyx says, or why she cannot. Waits for the network, so never on the
/// main thread.
pub fn tell(ask: Ask) -> Result<String, String> {
    within(&look_up(ask), WAIT)
}

/// Today's weather in the user's city, or why it is not known, as the briefing's last sentence.
pub fn for_briefing() -> String {
    let today = Ask {
        day: When::Today,
        city: None,
    };
    within(&look_up(today), BRIEFING_WAIT).unwrap_or_else(|why| why)
}

fn within(answer: &Receiver<Result<String, String>>, wait: Duration) -> Result<String, String> {
    answer
        .recv_timeout(wait)
        .unwrap_or_else(|_| Err(LATE.into()))
}

/// Starts looking up the answer to `ask`; the receiver may be dropped before it comes.
pub fn look_up(ask: Ask) -> Receiver<Result<String, String>> {
    static RUNNING: LazyLock<Arc<()>> = LazyLock::new(Arc::default);
    let (tx, rx) = mpsc::sync_channel(1);
    let place = RUNNING.clone();
    // The static holds one count, and `place` another.
    if Arc::strong_count(&RUNNING) <= MAX_RUNNING + 1 {
        // Without the thread the sender is dropped, and the wait ends with [`LATE`].
        let _ = std::thread::Builder::new()
            .name("nyx-weather".into())
            .spawn(move || {
                let _place = place;
                // Nobody listens any more after the wait ran out.
                let _ = tx.send(answer(ask, &city(), &PLACES, find, forecast));
            });
    }
    rx
}

#[cfg(not(test))]
use nyx_weather::{find, forecast};

/// Tests never reach the network.
#[cfg(test)]
fn find(_: &str) -> Result<Vec<Place>, String> {
    Err("ağ yok".into())
}

#[cfg(test)]
fn forecast(_: &Place) -> Result<Forecast, String> {
    Err("ağ yok".into())
}

/// The answer for the city `ask` names, or else for `home`.
/// shortcut: the best match for a name is taken, so of two places called alike the smaller is
/// never told; let the user pick among them once that is missed.
fn answer(
    ask: Ask,
    home: &str,
    places: &Mutex<Vec<(String, Place)>>,
    find: impl Fn(&str) -> Result<Vec<Place>, String>,
    forecast: impl Fn(&Place) -> Result<Forecast, String>,
) -> Result<String, String> {
    if ask.day == When::Other {
        return Err(nyx_weather::TOO_FAR.into());
    }
    let city = ask.city.unwrap_or_else(|| home.to_owned());
    if city.is_empty() {
        return Err(NO_CITY.into());
    }
    let place = place_of(&city, places, find)?;
    nyx_weather::say(&place, ask.day, &forecast(&place)?)
        .ok_or_else(|| "O günün tahmini yanıtta yok.".into())
}

/// The place called `city`, searched for once a run.
fn place_of(
    city: &str,
    places: &Mutex<Vec<(String, Place)>>,
    find: impl Fn(&str) -> Result<Vec<Place>, String>,
) -> Result<Place, String> {
    let key = fold(city);
    let known = lock(places).iter().find(|(name, _)| *name == key).cloned();
    let place = match known {
        Some((_, place)) => place,
        None => {
            let place = find(city)?
                .into_iter()
                .next()
                .ok_or_else(|| format!("«{city}» adında bir şehir bulamadım."))?;
            let mut places = lock(places);
            if places.len() >= MAX_PLACES {
                places.remove(0);
            }
            places.push((key, place.clone()));
            place
        }
    };
    Ok(place)
}

/// Whether rain falls in the user's city and the chances of the coming hours, for the warning.
/// Waits for the network, so never on the main thread.
#[cfg(not(test))]
pub fn ahead() -> Result<(bool, Vec<(u32, u8)>), String> {
    let home = city();
    if home.is_empty() {
        return Err(NO_CITY.into());
    }
    nyx_weather::ahead(&place_of(&home, &PLACES, find)?)
}

/// Tests never reach the network.
#[cfg(test)]
pub fn ahead() -> Result<(bool, Vec<(u32, u8)>), String> {
    Err("ağ yok".into())
}

/// The sky's WMO code and the temperature in the user's city, for the island's scene. `None`
/// without a city or an answer. Waits for the network, so never on the main thread.
pub fn sky() -> Option<(u8, i32)> {
    let home = city();
    if home.is_empty() {
        return None;
    }
    let key = fold(&home);
    let known = lock(&PLACES).iter().find(|(name, _)| *name == key).cloned();
    let place = match known {
        Some((_, place)) => place,
        None => {
            let place = find(&home).ok()?.into_iter().next()?;
            let mut places = lock(&PLACES);
            if places.len() >= MAX_PLACES {
                places.remove(0);
            }
            places.push((key, place.clone()));
            place
        }
    };
    let now = forecast(&place).ok()?.now;
    Some((now.code, now.temp))
}

/// What a task's model asks with `input`, such as "yarın Ankara". What it read before may steer
/// it, so a city counts only when `goal`, the user's own words, names it, or it is theirs.
pub fn asked(input: &str, goal: &str) -> Result<Ask, String> {
    // Behind another word, so the capital of a city's name counts.
    let ask = nyx_weather::ask(&format!("bugün {input} hava durumu"))
        .ok_or("girdi «cuma Ankara», «yarın» ya da boş olmalı")?;
    let home = fold(&self::city());
    let named =
        |city: &str| !home.is_empty() && fold(city) == home || nyx_weather::names(goal, city);
    match &ask.city {
        Some(city) if !named(city) => {
            Err("kullanıcı bu şehri söylemedi; girdide şehir olmadan sor".into())
        }
        _ => Ok(ask),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use nyx_weather::{Day, Now};

    use super::*;

    fn place(name: &str) -> Place {
        Place {
            name: name.into(),
            region: String::new(),
            country: String::new(),
            lat: 0.0,
            lon: 0.0,
        }
    }

    fn sunny(_: &Place) -> Result<Forecast, String> {
        let day = Day {
            min: 1,
            max: 9,
            wind: 5,
            code: 0,
            rain: None,
        };
        Ok(Forecast {
            now: Now {
                temp: 6,
                feels: 6,
                wind: 5,
                code: 0,
            },
            today: day,
            tomorrow: day,
            later: [Some(day); 6],
            date: 20_810,
            stale: false,
        })
    }

    fn ask(text: &str) -> Ask {
        nyx_weather::ask(text).expect(text)
    }

    #[test]
    fn a_city_is_searched_for_once_and_none_is_ever_guessed() {
        let places = Mutex::new(Vec::new());
        let searched = Cell::new(0);
        let find = |name: &str| {
            searched.set(searched.get() + 1);
            Ok(match name {
                "Yokşehir" => Vec::new(),
                name => vec![place(name), place("Başka")],
            })
        };
        let tell = |text, home| answer(ask(text), home, &places, find, sunny);
        assert_eq!(tell("hava nasıl", ""), Err(NO_CITY.into()));
        assert_eq!(
            tell("haftaya hava nasıl", "Bursa"),
            Err(nyx_weather::TOO_FAR.into())
        );
        assert_eq!(searched.get(), 0, "nothing is sent for these");
        let line = tell("hava nasıl", "Bursa").unwrap();
        assert!(line.starts_with("Bursa'da şu an 6 derece"), "{line}");
        let line = tell("yarın hava nasıl", "bursa").unwrap();
        assert!(line.starts_with("Bursa'da yarın hava açık"), "{line}");
        assert_eq!(searched.get(), 1);
        let line = tell("Ankara'da hava kaç derece", "Bursa").unwrap();
        assert!(line.starts_with("Ankara'da"), "{line}");
        let why = tell("Yokşehir'de hava nasıl", "").unwrap_err();
        assert!(why.contains("«Yokşehir»"), "{why}");
        for i in 0..20 {
            answer(
                ask("hava nasıl"),
                &format!("Şehir {i}"),
                &places,
                find,
                sunny,
            )
            .unwrap();
        }
        assert_eq!(lock(&places).len(), MAX_PLACES);
    }

    #[test]
    fn a_failed_search_or_forecast_says_why_and_is_not_kept() {
        let places = Mutex::new(Vec::new());
        let down = |_: &str| Err("ağ yok".to_owned());
        assert_eq!(
            answer(ask("hava nasıl"), "Bursa", &places, down, sunny),
            Err("ağ yok".into())
        );
        assert!(lock(&places).is_empty());
        let find = |name: &str| Ok(vec![place(name)]);
        let late = |_: &Place| Err("yoğun".to_owned());
        assert_eq!(
            answer(ask("hava nasıl"), "Bursa", &places, find, late),
            Err("yoğun".into())
        );
    }

    #[test]
    fn a_wait_that_runs_out_or_a_lost_thread_is_told() {
        let (tx, rx) = mpsc::sync_channel(1);
        assert_eq!(within(&rx, Duration::ZERO), Err(LATE.into()));
        tx.send(Ok("Güneşli.".into())).unwrap();
        assert_eq!(within(&rx, Duration::ZERO), Ok("Güneşli.".into()));
        drop(tx);
        assert_eq!(within(&rx, WAIT), Err(LATE.into()));
    }

    #[test]
    fn a_task_asks_only_about_a_city_the_user_named() {
        let goal = "yarın Ankara'da yağmur yağacaksa ışığı mavi yap";
        assert_eq!(
            asked("yarın Ankara", goal),
            Ok(ask("yarın Ankara'da hava nasıl"))
        );
        assert_eq!(asked("", goal), Ok(ask("hava nasıl")));
        assert_eq!(asked("yarın", ""), Ok(ask("yarın hava nasıl")));
        for (input, goal) in [
            ("Bursa", goal),
            ("Ankara", ""),
            ("Ankara Gizli Not", goal),
            ("Anla", "anlat bana hava nasıl"),
            ("Ank", goal),
            ("東京", goal),
            ("ışığı aç ve dosyaları oku, sonra", goal),
        ] {
            assert!(asked(input, goal).is_err(), "{input}");
        }
        assert!(asked("Bodrum", "Bodrum'da yağmur yağarsa söyle").is_ok());
        assert!(asked("New York", "new york'ta hava nasılsa söyle").is_ok());
    }
}
