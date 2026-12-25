//! The weather from Open-Meteo, which needs no key and no account.
//!
//! Only a typed city name or coordinates rounded to about a kilometre leave the computer. The
//! answers are untrusted: typed parsing, checked ranges, capped strings. [`find`] and
//! [`forecast`] block, so run them off the UI thread; [`ask`] and [`say`] are pure text.
//! Open-Meteo's data is CC BY 4.0: a page that shows it names Open-Meteo.

mod soon;
mod tr;

use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

pub use soon::ahead;
pub use tr::{Ask, TOO_FAR, When, ask, locative, names, say};

const GEOCODING: &str = "https://geocoding-api.open-meteo.com/v1/search";
const FORECAST: &str = "https://api.open-meteo.com/v1/forecast";
/// Today and the seven days after it, and one more for once midnight passes.
const FIELDS: &str = "current=temperature_2m,apparent_temperature,weather_code,wind_speed_10m\
                      &hourly=precipitation_probability\
                      &daily=weather_code,temperature_2m_max,temperature_2m_min,wind_speed_10m_max\
                      &timezone=auto&timeformat=unixtime&forecast_days=9";
/// The largest answer read; a real one is a few kilobytes, a big city's postcodes some more.
const MAX_BODY: usize = 256 << 10;
const CANDIDATES: usize = 5;
/// Longest city name sent or kept, in characters.
const MAX_NAME: usize = 64;
const FRESH: Duration = Duration::from_secs(10 * 60);
const STALE: Duration = Duration::from_secs(3 * 60 * 60);
/// Places held in the cache.
const MAX_CACHED: usize = 8;
/// `current.time` is the start of a quarter of an hour, in seconds.
const QUARTER: i64 = 900;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const UNREADABLE: &str = "Hava durumu yanıtı okunamadı.";

/// A place the user can pick and keep.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    /// The province or state; may be empty.
    pub region: String,
    /// May be empty.
    pub country: String,
    pub lat: f64,
    pub lon: f64,
}

/// Temperatures are whole degrees Celsius, wind is km/h and `code` is the WMO weather code.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Now {
    pub temp: i32,
    pub feels: i32,
    pub wind: i32,
    pub code: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Day {
    pub min: i32,
    pub max: i32,
    pub wind: i32,
    /// The day's worst weather.
    pub code: u8,
    /// The highest chance of rain or snow in the hours still to come, when it is known.
    pub rain: Option<Rain>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rain {
    /// Percent.
    pub chance: u8,
    /// When it is highest: "akşam", "gün boyu".
    pub part: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Forecast {
    pub now: Now,
    pub today: Day,
    pub tomorrow: Day,
    /// The days after tomorrow up to a week ahead; `None` for one the answer lacks.
    pub later: [Option<Day>; tr::MAX_AHEAD - 1],
    /// The place's own today, in days since 1970.
    pub date: i64,
    /// No new answer came; this one is up to three hours old.
    pub stale: bool,
}

/// Places called `name`, best first; empty when there is none.
pub fn find(name: &str) -> Result<Vec<Place>, String> {
    let url = search_url(name).ok_or("Şehir adı geçersiz.")?;
    places(&fetch(&url)?)
}

/// Whether `name` can be a city's: [`find`] sends no other.
pub fn valid(name: &str) -> bool {
    (2..=MAX_NAME).contains(&name.trim().chars().count()) && !name.contains(char::is_control)
}

fn search_url(name: &str) -> Option<String> {
    let name = name.trim();
    valid(name).then(|| {
        format!(
            "{GEOCODING}?name={}&count={CANDIDATES}&language=tr&format=json",
            nyx_http::encode(name)
        )
    })
}

/// The answers held, one for each place.
static CACHE: Mutex<Vec<Cached>> = Mutex::new(Vec::new());

/// The weather at `place`, from the cache when it is younger than ten minutes.
pub fn forecast(place: &Place) -> Result<Forecast, String> {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    // A stored place comes from a file, so it is checked like one from the network.
    if !on_earth(place.lat, place.lon) {
        return Err("Konum geçersiz.".into());
    }
    let key = (hundredths(place.lat), hundredths(place.lon));
    cached(&CACHE, key, Instant::now(), unix, || {
        fetch(&forecast_url(key))
    })
}

fn hundredths(degrees: f64) -> i32 {
    (degrees * 100.0).round() as i32
}

fn forecast_url((lat, lon): (i32, i32)) -> String {
    let degrees = |hundredths: i32| f64::from(hundredths) / 100.0;
    format!(
        "{FORECAST}?latitude={:.2}&longitude={:.2}&{FIELDS}",
        degrees(lat),
        degrees(lon)
    )
}

fn on_earth(lat: f64, lon: f64) -> bool {
    (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    // Spoken, so without Windows' own text, which is empty for most network errors.
    let answer = nyx_http::get(url, MAX_BODY)
        .map_err(|_| "Hava durumuna ulaşamadım, internet bağlantını kontrol et.")?;
    match answer.status {
        200 => Ok(answer.body),
        429 => Err("Hava durumu servisi şu an yoğun; biraz sonra dene.".into()),
        status => Err(format!("Hava durumu servisi hata verdi ({status}).")),
    }
}

struct Cached {
    key: (i32, i32),
    at: Instant,
    sample: Sample,
}

/// `at` and `unix` are now. The lock is not held while `fetch` runs, so two threads may both
/// ask for a place; the later answer stays.
fn cached(
    cache: &Mutex<Vec<Cached>>,
    key: (i32, i32),
    at: Instant,
    unix: i64,
    fetch: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<Forecast, String> {
    let lock = || cache.lock().unwrap_or_else(|e| e.into_inner());
    let held = |limit: Duration| {
        let cache = lock();
        let hit = cache.iter().find(|c| c.key == key)?;
        let age = at.duration_since(hit.at);
        (age < limit).then(|| hit.sample.view(unix, age)).flatten()
    };
    if let Some(forecast) = held(FRESH) {
        return Ok(forecast);
    }
    let fresh = fetch().and_then(|body| {
        let sample = sample(&body).ok_or(UNREADABLE)?;
        let forecast = sample.view(unix, Duration::ZERO).ok_or(UNREADABLE)?;
        Ok((sample, forecast))
    });
    match fresh {
        Ok((sample, forecast)) => {
            let mut cache = lock();
            cache.retain(|c| c.key != key);
            if cache.len() >= MAX_CACHED {
                cache.remove(0);
            }
            cache.push(Cached { key, at, sample });
            Ok(forecast)
        }
        Err(why) => held(STALE)
            .map(|forecast| Forecast {
                stale: true,
                ..forecast
            })
            .ok_or(why),
    }
}

#[derive(Deserialize)]
struct Found {
    /// Left out when nothing is found.
    #[serde(default)]
    results: Vec<FoundPlace>,
}

#[derive(Deserialize)]
struct FoundPlace {
    name: String,
    #[serde(default)]
    admin1: String,
    #[serde(default)]
    country: String,
    latitude: f64,
    longitude: f64,
}

fn places(body: &[u8]) -> Result<Vec<Place>, String> {
    let found: Found = serde_json::from_slice(body).map_err(|_| UNREADABLE)?;
    let mut places: Vec<Place> = Vec::new();
    for f in found.results {
        let place = Place {
            name: clean(&f.name),
            region: clean(&f.admin1),
            country: clean(&f.country),
            lat: f.latitude,
            lon: f.longitude,
        };
        // Two entries that read the same (a city and its airport) are no choice; the first, the
        // better match, stays.
        let same = |p: &Place| {
            (&p.name, &p.region, &p.country) == (&place.name, &place.region, &place.country)
        };
        if places.len() < CANDIDATES
            && !place.name.is_empty()
            && on_earth(place.lat, place.lon)
            && !places.iter().any(same)
        {
            places.push(place);
        }
    }
    Ok(places)
}

/// A name fit to show and speak: one short line.
fn clean(text: &str) -> String {
    text.split(|c: char| c.is_control() || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_NAME)
        .collect()
}

#[derive(Deserialize)]
struct Answer {
    utc_offset_seconds: i64,
    current: Current,
    hourly: Hourly,
    daily: Daily,
}

#[derive(Deserialize)]
struct Current {
    time: i64,
    temperature_2m: f64,
    apparent_temperature: f64,
    weather_code: u8,
    wind_speed_10m: f64,
}

#[derive(Deserialize)]
struct Hourly {
    time: Vec<i64>,
    precipitation_probability: Vec<Option<u8>>,
}

#[derive(Deserialize)]
struct Daily {
    time: Vec<i64>,
    weather_code: Vec<Option<u8>>,
    temperature_2m_max: Vec<Option<f64>>,
    temperature_2m_min: Vec<Option<f64>>,
    wind_speed_10m_max: Vec<Option<f64>>,
}

/// One checked answer. All times are seconds of the place's own clock.
#[derive(Clone)]
struct Sample {
    offset: i64,
    time: i64,
    now: Now,
    /// Days since 1970 and the day, without its rain.
    days: Vec<(i64, Day)>,
    /// The start of an hour and the chance of rain or snow in it.
    hours: Vec<(i64, u8)>,
}

/// `None` when the answer is not one, or a value is outside what weather can be.
fn sample(body: &[u8]) -> Option<Sample> {
    let answer: Answer = serde_json::from_slice(body).ok()?;
    let offset = answer.utc_offset_seconds;
    if !(-DAY..=DAY).contains(&offset) {
        return None;
    }
    let local = |time: i64| (0..1 << 40).contains(&time).then(|| time + offset);
    let c = answer.current;
    let now = Now {
        temp: degrees(c.temperature_2m)?,
        feels: degrees(c.apparent_temperature)?,
        wind: wind(c.wind_speed_10m)?,
        code: code(c.weather_code)?,
    };
    let d = answer.daily;
    let days = (d.time.iter().enumerate())
        .filter_map(|(i, &time)| {
            let day = Day {
                min: degrees((*d.temperature_2m_min.get(i)?)?)?,
                max: degrees((*d.temperature_2m_max.get(i)?)?)?,
                wind: wind((*d.wind_speed_10m_max.get(i)?)?)?,
                code: code((*d.weather_code.get(i)?)?)?,
                rain: None,
            };
            // Local midnight, give or take the hour a clock change moves it.
            Some(((local(time)? + DAY / 2).div_euclid(DAY), day))
        })
        .collect();
    let hours = (answer.hourly.time.iter())
        .zip(answer.hourly.precipitation_probability)
        // The chance stamped 18:00 is that of the hour before it.
        .filter_map(|(&time, chance)| {
            Some((local(time)? - HOUR, chance.filter(|chance| *chance <= 100)?))
        })
        .collect();
    Some(Sample {
        offset,
        time: local(c.time)?,
        now,
        days,
        hours,
    })
}

fn degrees(value: f64) -> Option<i32> {
    (-100.0..=70.0)
        .contains(&value)
        .then(|| value.round() as i32)
}

fn wind(value: f64) -> Option<i32> {
    (0.0..=500.0).contains(&value).then(|| value.round() as i32)
}

fn code(value: u8) -> Option<u8> {
    (value <= 99).then_some(value)
}

impl Sample {
    /// The forecast as of now, `age` after the answer came: after midnight its tomorrow is
    /// today. The computer's clock is believed only as far as the answer's own time and its
    /// age allow. `None` when the day needed is not in the answer.
    fn view(&self, unix: i64, age: Duration) -> Option<Forecast> {
        let latest = self.time + QUARTER + age.as_secs() as i64;
        let now = unix.saturating_add(self.offset).clamp(self.time, latest);
        let date = now.div_euclid(DAY);
        let day = |date: i64| {
            let (_, day) = self.days.iter().find(|(d, _)| *d == date)?;
            let hours: Vec<_> = (self.hours.iter())
                .filter(|(start, _)| start.div_euclid(DAY) == date && start + HOUR > now)
                .map(|(start, chance)| (start.rem_euclid(DAY) / HOUR, *chance))
                .collect();
            Some(Day {
                rain: rain(&hours),
                ..*day
            })
        };
        let mut today = day(date)?;
        // The measured temperature may lie outside the forecast's range.
        today.min = today.min.min(self.now.temp);
        today.max = today.max.max(self.now.temp);
        Some(Forecast {
            now: self.now,
            today,
            tomorrow: day(date + 1)?,
            later: std::array::from_fn(|i| day(date + 2 + i as i64)),
            date,
            stale: false,
        })
    }
}

/// `hours` are hours of the day with their chance, in order.
fn rain(hours: &[(i64, u8)]) -> Option<Rain> {
    let chance = hours.iter().map(|h| h.1).max()?;
    let (hour, _) = hours.iter().find(|h| h.1 == chance)?;
    let steady = hours.len() >= 8 && hours.iter().all(|h| h.1 + 20 >= chance);
    let part = match hour {
        _ if steady => "gün boyu",
        0..6 => "sabaha karşı",
        6..11 => "sabah",
        11..14 => "öğlen",
        14..18 => "öğleden sonra",
        18..22 => "akşam",
        _ => "gece",
    };
    Some(Rain { chance, part })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEARCH: &[u8] = include_bytes!("../testdata/ankara_search.json");
    const NONE: &[u8] = include_bytes!("../testdata/none.json");
    const ANSWER: &[u8] = include_bytes!("../testdata/ankara_forecast.json");
    /// The sample was taken at 13:00 in Ankara.
    const TAKEN: i64 = 1_797_933_600;
    const KEY: (i32, i32) = (3992, 3285);

    /// The sample with one of its texts changed.
    fn changed(from: &str, to: &str) -> Vec<u8> {
        let text = std::str::from_utf8(ANSWER).unwrap();
        assert!(text.contains(from), "{from}");
        text.replacen(from, to, 1).into_bytes()
    }

    #[test]
    fn a_search_gives_each_place_once() {
        let places = places(SEARCH).unwrap();
        let named: Vec<_> = places
            .iter()
            .map(|p| (p.name.as_str(), p.region.as_str(), p.country.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("Ankara", "Ankara", "Türkiye Cumhuriyeti"),
                ("Ankaran", "Ankaran", "Slovenya"),
                ("Ankara", "Androy Region", "Madagaskar"),
            ]
        );
        assert_eq!((places[0].lat, places[0].lon), (39.91987, 32.85427));
    }

    #[test]
    fn a_search_without_a_hit_is_empty_and_a_broken_one_an_error() {
        assert_eq!(places(NONE), Ok(vec![]));
        assert!(places(b"<html>").is_err());
        assert!(places(br#"{"results":[{"name":"X"}]}"#).is_err());
    }

    #[test]
    fn names_from_the_network_are_one_short_line_on_earth() {
        let long = "a".repeat(500);
        let body = format!(
            r#"{{"results":[
                {{"name":"Bir\n\u0007 yer","latitude":1,"longitude":2}},
                {{"name":"{long}","latitude":1,"longitude":2}},
                {{"name":"\n","latitude":1,"longitude":2}},
                {{"name":"Uzak","latitude":91,"longitude":2}}]}}"#
        );
        let places = places(body.as_bytes()).unwrap();
        assert_eq!(places.len(), 2);
        assert_eq!(places[0].name, "Bir yer");
        assert_eq!(places[1].name.len(), MAX_NAME);
    }

    #[test]
    fn only_the_name_or_rounded_coordinates_are_sent() {
        assert_eq!(
            search_url("  Iğdır & x ").unwrap(),
            "https://geocoding-api.open-meteo.com/v1/search?name=I%C4%9Fd%C4%B1r%20%26%20x\
             &count=5&language=tr&format=json"
        );
        for bad in ["", " a ", "a\nb", &"a".repeat(65)] {
            assert_eq!(search_url(bad), None);
        }
        let key = (hundredths(-33.86785), hundredths(151.20732));
        assert!(forecast_url(key).starts_with(
            "https://api.open-meteo.com/v1/forecast?latitude=-33.87&longitude=151.21&current="
        ));
    }

    #[test]
    fn a_stored_place_off_the_earth_is_refused() {
        for (lat, lon) in [(f64::NAN, 0.0), (0.0, 181.0), (f64::INFINITY, 0.0)] {
            let place = Place {
                name: "X".into(),
                region: String::new(),
                country: String::new(),
                lat,
                lon,
            };
            assert_eq!(forecast(&place), Err("Konum geçersiz.".into()));
        }
    }

    #[test]
    fn the_sample_reads_as_now_today_and_tomorrow() {
        let forecast = sample(ANSWER).unwrap().view(TAKEN, Duration::ZERO).unwrap();
        assert_eq!(
            forecast,
            Forecast {
                now: Now {
                    temp: 6,
                    feels: 3,
                    wind: 4,
                    code: 3
                },
                today: Day {
                    min: -1,
                    max: 6,
                    wind: 7,
                    code: 61,
                    // Stamped 15:00, so it falls between 14:00 and 15:00.
                    rain: Some(Rain {
                        chance: 78,
                        part: "öğleden sonra"
                    }),
                },
                tomorrow: Day {
                    min: -1,
                    max: 9,
                    wind: 5,
                    code: 3,
                    rain: Some(Rain {
                        chance: 0,
                        part: "gün boyu"
                    }),
                },
                later: [forecast.later[0], None, None, None, None, None],
                // 22 December 2026.
                date: 20_809,
                stale: false,
            }
        );
        assert_eq!(forecast.later[0].map(|d| d.max), Some(12));
    }

    #[test]
    fn hours_gone_by_are_not_rain_to_come() {
        let sample = sample(ANSWER).unwrap();
        let later = Duration::from_secs(3 * 3600);
        let view = sample.view(TAKEN + 3 * 3600, later).unwrap();
        assert_eq!(view.today.rain.unwrap().chance, 5);
    }

    #[test]
    fn after_midnight_the_sample_s_tomorrow_is_today() {
        let sample = sample(ANSWER).unwrap();
        let age = Duration::from_secs(11 * 3600 + 60);
        let view = sample.view(TAKEN + age.as_secs() as i64, age).unwrap();
        assert_eq!((view.today.max, view.tomorrow.max), (9, 12));
    }

    #[test]
    fn a_wrong_computer_clock_does_not_move_the_day() {
        let sample = sample(ANSWER).unwrap();
        let right = sample.view(TAKEN, Duration::ZERO);
        for unix in [0, i64::MAX, TAKEN - 40 * DAY, TAKEN + 40 * DAY] {
            assert_eq!(sample.view(unix, Duration::ZERO), right, "{unix}");
        }
    }

    #[test]
    fn an_impossible_or_broken_answer_is_refused() {
        let read = |body: &[u8]| sample(body)?.view(TAKEN, Duration::ZERO);
        assert!(read(ANSWER).is_some());
        for body in [
            changed("\"temperature_2m\":5.7", "\"temperature_2m\":999"),
            changed("\"temperature_2m\":5.7", "\"temperature_2m\":null"),
            changed("\"wind_speed_10m\":3.7", "\"wind_speed_10m\":-1"),
            changed("\"weather_code\":3,", "\"weather_code\":300,"),
            changed(":10800", ":9223372036854775807"),
            changed(":10800", ":-9223372036854775808"),
            changed("\"time\":1797933600", "\"time\":9223372036854775807"),
            changed("[6.3,8.6,11.5]", "[]"),
            changed("[6.3,8.6,11.5]", "[6.3,null,11.5]"),
            changed("[-1.4,", "[-400,"),
            ANSWER[..900].to_vec(),
            b"{}".to_vec(),
            Vec::new(),
        ] {
            assert_eq!(read(&body), None);
        }
        // Without chances the rest still stands.
        let dry = read(&changed("0,10,78,50,5,", "null,255,null,null,null,")).unwrap();
        assert_eq!(dry.today.rain.unwrap().chance, 0);
    }

    #[test]
    fn the_cache_answers_for_ten_minutes_then_only_when_the_network_fails() {
        let cache = Mutex::new(Vec::new());
        let start = Instant::now();
        let ask = |minutes: u64, answer: Result<Vec<u8>, String>| {
            let age = Duration::from_secs(minutes * 60);
            let mut asked = false;
            let result = cached(
                &cache,
                KEY,
                start + age,
                TAKEN + age.as_secs() as i64,
                || {
                    asked = true;
                    answer
                },
            );
            (asked, result.map(|f| f.stale))
        };
        let down = || Err("ağ yok".to_string());
        assert_eq!(ask(0, down()), (true, Err("ağ yok".into())));
        assert_eq!(ask(0, Ok(ANSWER.to_vec())), (true, Ok(false)));
        assert_eq!(ask(9, down()), (false, Ok(false)));
        assert_eq!(ask(10, down()), (true, Ok(true)));
        assert_eq!(ask(11, Ok(b"junk".to_vec())), (true, Ok(true)));
        assert_eq!(ask(179, down()), (true, Ok(true)));
        assert_eq!(ask(180, down()), (true, Err("ağ yok".into())));
        assert_eq!(ask(181, Ok(ANSWER.to_vec())), (true, Ok(false)));
        assert_eq!(ask(182, down()), (false, Ok(false)));
    }

    #[test]
    fn the_cache_keeps_a_few_places_and_each_once() {
        let cache = Mutex::new(Vec::new());
        let start = Instant::now();
        for i in 0..20 {
            let at = start + Duration::from_secs(i * 3600);
            cached(&cache, (i as i32 / 2, 0), at, TAKEN, || Ok(ANSWER.to_vec())).unwrap();
        }
        let keys: Vec<_> = cache.lock().unwrap().iter().map(|c| c.key.0).collect();
        assert_eq!(keys, [2, 3, 4, 5, 6, 7, 8, 9]);
    }
}
