//! Calculations said to Nyx: worked out by `nyx-calc`, with the exchange rates of the Central Bank
//! when money is asked about. The rates are one fixed page for everyone, so neither an amount nor
//! a sentence leaves the computer.

use std::{
    sync::{
        Mutex, PoisonError,
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

use nyx_calc::{Ask, Date, Exchange, Rates};

use crate::{
    command::{self, Outcome},
    island::clock,
};

/// How long the rates are waited for.
const WAIT: Duration = Duration::from_secs(12);
const LATE: &str = "Merkez Bankası yanıt vermedi, güncel kuru bilmiyorum. Biraz sonra dene.";
const UNREADABLE: &str = "Merkez Bankası'nın kur listesini okuyamadım, güncel kuru bilmiyorum.";
/// Rates of another day are looked up again after this: the day's come out in the afternoon, and
/// none on a holiday.
const AGAIN: Duration = Duration::from_secs(60 * 60);

type Held = Mutex<Option<(Instant, Rates)>>;
static RATES: Held = Mutex::new(None);

/// What `text` asks to work out today; `None` when it is no calculation.
pub fn ask(text: &str) -> Option<Ask> {
    nyx_calc::ask(text, today())
}

fn today() -> Date {
    let now = clock::now();
    Date {
        year: now.year,
        month: now.month,
        day: now.day,
    }
}

pub fn run(ask: Ask, ticket: u64) -> Outcome {
    match ask {
        Ask::Answer(line) => Outcome::Done(line),
        Ask::Money(asked) => command::later(ticket, move || tell(&asked)),
    }
}

/// Waits for the network, so never on the main thread.
/// shortcut: a request whose wait ran out goes on for up to a minute; [`command::later`] runs few
/// at once, so only some twenty can pile up.
fn tell(asked: &Exchange) -> Result<String, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    // Without the thread the sender is dropped, and the wait ends with [`LATE`].
    let _ = std::thread::Builder::new()
        .name("nyx-rates".into())
        .spawn(move || {
            // Nobody listens any more after the wait ran out.
            let _ = tx.send(rates(&RATES, Instant::now(), today(), fetch));
        });
    waited(&rx, &RATES, WAIT)?.answer(asked, today())
}

/// What comes through `rx` in time, or else the older rates that are held.
fn waited(
    rx: &Receiver<Result<Rates, String>>,
    held: &Held,
    wait: Duration,
) -> Result<Rates, String> {
    rx.recv_timeout(wait).unwrap_or_else(|_| {
        let held = held.lock().unwrap_or_else(PoisonError::into_inner);
        let old = held.as_ref().map(|(_, rates)| rates.clone());
        old.ok_or_else(|| LATE.into())
    })
}

/// The rates held when they are today's or were just looked up, else new ones. When those do not
/// come the older ones do: their day is always said.
fn rates(
    held: &Held,
    now: Instant,
    today: Date,
    fetch: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<Rates, String> {
    let lock = || held.lock().unwrap_or_else(PoisonError::into_inner);
    let old = lock().clone();
    if let Some((at, rates)) = &old
        && (rates.date == today || now.saturating_duration_since(*at) < AGAIN)
    {
        return Ok(rates.clone());
    }
    match fetch().and_then(|xml| Rates::read(&xml).ok_or_else(|| UNREADABLE.into())) {
        Ok(rates) => {
            *lock() = Some((now, rates.clone()));
            Ok(rates)
        }
        Err(why) => old.map(|(_, rates)| rates).ok_or(why),
    }
}

#[cfg(not(test))]
fn fetch() -> Result<Vec<u8>, String> {
    /// A real list is nine kilobytes.
    const MAX_BODY: usize = 64 << 10;
    // Spoken, so without Windows' own text, which is empty for most network errors.
    let answer = nyx_http::get("https://www.tcmb.gov.tr/kurlar/today.xml", MAX_BODY)
        .map_err(|_| "Güncel kura ulaşamadım, internet bağlantını kontrol et.")?;
    match answer.status {
        200 => Ok(answer.body),
        status => Err(format!(
            "Merkez Bankası hata verdi ({status}), güncel kuru bilmiyorum."
        )),
    }
}

/// Tests never reach the network.
#[cfg(test)]
fn fetch() -> Result<Vec<u8>, String> {
    Err("ağ yok".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &[u8] = include_bytes!("../../calc/testdata/tcmb_today.xml");

    #[test]
    fn the_rates_are_held_for_the_day_and_never_guessed() {
        let held = Mutex::new(None);
        let start = Instant::now();
        let day = |day| Date {
            year: 2026,
            month: 12,
            day,
        };
        let ask = |minutes: u64, today: Date, answer: Result<&[u8], &str>| {
            let mut asked = false;
            let now = start + Duration::from_secs(minutes * 60);
            let result = rates(&held, now, today, || {
                asked = true;
                answer.map(<[u8]>::to_vec).map_err(str::to_owned)
            });
            (asked, result.map(|rates| rates.date))
        };
        let down = Err("ağ yok");
        assert_eq!(ask(0, day(22), down), (true, Err("ağ yok".into())));
        assert_eq!(
            ask(0, day(22), Ok(b"<html>")),
            (true, Err(UNREADABLE.into()))
        );
        assert_eq!(ask(0, day(22), Ok(LIST)), (true, Ok(day(22))));
        assert_eq!(ask(600, day(22), down), (false, Ok(day(22))));
        // The next morning the list is still yesterday's.
        assert_eq!(ask(1000, day(23), Ok(LIST)), (true, Ok(day(22))));
        assert_eq!(ask(1059, day(23), down), (false, Ok(day(22))));
        assert_eq!(ask(1060, day(23), down), (true, Ok(day(22))));
        assert_eq!(ask(1061, day(23), Ok(b"junk")), (true, Ok(day(22))));
    }

    #[test]
    fn a_wait_that_runs_out_falls_back_to_the_rates_held() {
        let (_tx, rx) = mpsc::sync_channel(1);
        let held = Mutex::new(None);
        assert_eq!(waited(&rx, &held, Duration::ZERO), Err(LATE.into()));
        let old = Rates::read(LIST).unwrap();
        *held.lock().unwrap() = Some((Instant::now(), old.clone()));
        assert_eq!(waited(&rx, &held, Duration::ZERO), Ok(old));
    }

    #[test]
    fn without_a_rate_she_says_so() {
        let Some(Ask::Money(asked)) = ask("100 dolar kaç lira") else {
            panic!("no currency question");
        };
        assert_eq!(tell(&asked), Err("ağ yok".into()));
        assert_eq!(
            run(ask("5 bölü 0").unwrap(), 1),
            Outcome::Done("Sıfıra bölünmez.".into())
        );
    }
}
