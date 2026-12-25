//! The coming hours of a place, for a warning shortly before rain. Asks Open-Meteo for nothing but
//! the forecast [`crate::forecast`] asks for.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::{CACHE, HOUR, Place, QUARTER, Sample, forecast, hundredths};

/// How many hours are looked at.
const HOURS: i64 = 3;
/// The first WMO code of falling water: drizzle, rain, snow and storms follow it.
const FALLING: u8 = 51;

/// Whether rain or snow falls at `place` now, and for each of the coming hours the minutes until
/// it starts (0 for the running one) and its chance. An answer kept past its time is refused:
/// old weather warns of nothing.
pub fn ahead(place: &Place) -> Result<(bool, Vec<(u32, u8)>), String> {
    if forecast(place)?.stale {
        return Err("Tahmin eski.".into());
    }
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let key = (hundredths(place.lat), hundredths(place.lon));
    let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let held = cache.iter().find(|c| c.key == key);
    let held = held.ok_or("Tahmin yok.")?;
    Ok(coming(&held.sample, unix, held.at.elapsed()))
}

fn coming(sample: &Sample, unix: i64, age: Duration) -> (bool, Vec<(u32, u8)>) {
    // The computer's clock is believed as far as in `Sample::view`.
    let latest = sample.time + QUARTER + age.as_secs() as i64;
    let now = unix
        .saturating_add(sample.offset)
        .clamp(sample.time, latest);
    let hours = (sample.hours.iter())
        .filter(|(start, _)| start + HOUR > now && start - now <= HOURS * HOUR)
        .map(|(start, chance)| (((start - now).max(0) / 60) as u32, *chance))
        .collect();
    (sample.now.code >= FALLING, hours)
}
