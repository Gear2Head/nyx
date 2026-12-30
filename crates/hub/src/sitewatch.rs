//! Tells when one of the user's own sites no longer answers, and when it does again. Off until
//! asked for; then each of them is opened about every five minutes, as a browser would, and only
//! while the warnings are on and outside the quiet hours. Nothing but the request is sent.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use slint::{Timer, TimerMode};

use crate::{island, island::clock, system, timer, voice, watch};

/// How often the timer looks.
const EVERY: Duration = Duration::from_secs(60);
/// How often the sites are opened.
const ASK_EVERY: Duration = Duration::from_secs(5 * 60);
/// A site is down after so many failures in a row; one alone may be a hiccup.
const FAILURES: u32 = 2;
/// The most sites that are looked at.
const MOST: usize = 16;

/// Whether sites may be opened now, for the thread that goes through them.
static MAY: AtomicBool = AtomicBool::new(false);

/// What is known of one site.
#[derive(Clone, Debug, Default, PartialEq)]
struct Site {
    failed: u32,
    /// Since when it does not answer.
    since: Option<Instant>,
    /// When it answered again after that.
    back: Option<Instant>,
    /// The user was told it is down.
    told: bool,
}

#[derive(Default)]
struct State {
    on: bool,
    asked: Option<Instant>,
    /// An answer is on its way.
    asking: bool,
    sites: BTreeMap<String, Site>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static TICK: Timer = Timer::default();
}

pub fn start(on: bool) {
    MAY.store(false, Ordering::Release);
    STATE.with_borrow_mut(|s| {
        *s = State {
            on,
            // One on its way is not asked for twice.
            asking: s.asking,
            ..State::default()
        };
    });
    if on {
        TICK.with(|t| t.start(TimerMode::Repeated, EVERY, tick));
    } else {
        TICK.with(Timer::stop);
    }
}

pub fn stop() {
    MAY.store(false, Ordering::Release);
    TICK.with(Timer::stop);
}

pub fn on() -> bool {
    STATE.with_borrow(|s| s.on)
}

pub fn switch(on: bool) -> Result<(), String> {
    island::write(|prefs| prefs.watch_sites = on)
        .map_err(|e| format!("Site nöbeti ayarı kaydedilemedi ({e})."))?;
    start(on);
    Ok(())
}

fn tick() {
    let alerts = watch::alerts();
    let may = alerts.on && !alerts.hushed(clock::now().hour);
    MAY.store(may, Ordering::Release);
    if !may {
        // What was not told by now may be over by the time it can be.
        STATE.with_borrow_mut(|s| {
            s.sites.retain(|_, site| site.told);
            unwatched(&mut s.sites);
        });
        return;
    }
    tell();
    // Without an internet connection every site would look down.
    if system::online() == Some(false) {
        STATE.with_borrow_mut(|s| unwatched(&mut s.sites));
        return;
    }
    let due = STATE.with_borrow_mut(|s| {
        let due = !s.asking && s.asked.is_none_or(|at| at.elapsed() >= ASK_EVERY);
        if due {
            s.asked = Some(Instant::now());
            s.asking = true;
        }
        due
    });
    if !due {
        return;
    }
    let sites: Vec<(String, String)> = voice::sites()
        .into_iter()
        .filter(|(_, link)| nyx_http::allowed(link))
        .take(MOST)
        .collect();
    let asks = std::thread::Builder::new()
        .name("nyx-sitewatch".into())
        .spawn(move || {
            let answers: Vec<(String, bool)> = sites
                .into_iter()
                .take_while(|_| MAY.load(Ordering::Acquire))
                .map(|(name, link)| (name, answers(nyx_http::get(&link, BODY))))
                .collect();
            // Lost while they were asked, the connection is what failed.
            let sure = MAY.load(Ordering::Acquire) && system::online() != Some(false);
            let _ = slint::invoke_from_event_loop(move || {
                STATE.with_borrow_mut(|s| {
                    s.asking = false;
                    if s.on && sure {
                        took(&mut s.sites, answers, Instant::now());
                    }
                });
            });
        });
    if asks.is_err() {
        STATE.with_borrow_mut(|s| s.asking = false);
    }
}

/// The most of a page that is read; that it comes is all that matters.
const BODY: usize = 64 * 1024;

/// Whether a site stands: it said anything but that it is broken.
fn answers(answer: Result<nyx_http::Response, String>) -> bool {
    match answer {
        Ok(answer) => answer.status < 500,
        Err(why) => why == nyx_http::TOO_BIG,
    }
}

/// Nobody looks for a while, so it will not be known when a site that is down came back.
fn unwatched(sites: &mut BTreeMap<String, Site>) {
    for site in sites.values_mut().filter(|site| site.back.is_none()) {
        site.since = None;
    }
}

/// Counts one round of `answers`; a site that is no longer in it is forgotten.
fn took(sites: &mut BTreeMap<String, Site>, answers: Vec<(String, bool)>, now: Instant) {
    let mut old = std::mem::take(sites);
    for (name, stands) in answers {
        let mut site = old.remove(&name).unwrap_or_default();
        if stands {
            site.failed = 0;
            if site.told {
                site.back.get_or_insert(now);
            } else {
                site.since = None;
            }
        } else {
            site.failed = site.failed.saturating_add(1);
            if !site.told {
                site.since.get_or_insert(now);
            }
            site.back = None;
        }
        sites.insert(name, site);
    }
}

/// One change that is not told yet, as a line; it counts as told.
fn owed(sites: &mut BTreeMap<String, Site>) -> Option<String> {
    sites.iter_mut().find_map(|(name, site)| {
        if site.failed >= FAILURES && !site.told {
            site.told = true;
            return Some(format!("«{name}» sitesi açılmıyor."));
        }
        if site.failed == 0 && site.told {
            site.told = false;
            let (Some(back), Some(since)) = (site.back.take(), site.since.take()) else {
                return Some(format!("«{name}» yeniden açılıyor."));
            };
            let away = back.saturating_duration_since(since);
            let minutes = Duration::from_secs(away.as_secs().div_ceil(60).max(1) * 60);
            return Some(format!(
                "«{name}» yeniden açılıyor; {} açılmadı.",
                timer::spoken(minutes)
            ));
        }
        None
    })
}

/// Writes one owed line on the island once nothing else is there.
fn tell() {
    let free = island::enabled()
        && system::locked() != Some(true)
        && !voice::occupied()
        && !voice::game_playing()
        && !island::covered_now();
    if free && let Some(line) = STATE.with_borrow_mut(|s| owed(&mut s.sites)) {
        watch::show_silently(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(sites: &mut BTreeMap<String, Site>, stands: bool, now: Instant) -> Option<String> {
        took(sites, vec![("blog".into(), stands)], now);
        owed(sites)
    }

    #[test]
    fn a_site_is_told_down_after_two_failures_and_up_once() {
        let (mut sites, now) = (BTreeMap::new(), Instant::now());
        let later = |minutes: u64| now + Duration::from_secs(minutes * 60);
        assert_eq!(round(&mut sites, true, now), None);
        assert_eq!(round(&mut sites, false, later(5)), None);
        assert_eq!(round(&mut sites, true, later(10)), None, "a hiccup");
        assert_eq!(round(&mut sites, false, later(15)), None);
        let down = round(&mut sites, false, later(20)).unwrap();
        assert_eq!(down, "«blog» sitesi açılmıyor.");
        assert_eq!(round(&mut sites, false, later(25)), None, "told once");
        took(&mut sites, vec![("blog".into(), true)], later(30));
        // Told much later, as after a game, it still counts to when it came back.
        let up = round(&mut sites, true, later(300)).unwrap();
        assert_eq!(up, "«blog» yeniden açılıyor; 15 dakika açılmadı.");
        assert_eq!(round(&mut sites, true, later(35)), None);
        for minutes in [40, 45] {
            took(&mut sites, vec![("blog".into(), false)], later(minutes));
        }
        assert!(owed(&mut sites).is_some());
        unwatched(&mut sites);
        assert_eq!(round(&mut sites, false, later(600)), None);
        let up = round(&mut sites, true, later(605)).unwrap();
        assert_eq!(up, "«blog» yeniden açılıyor.", "nobody looked in between");
        took(&mut sites, Vec::new(), now);
        assert!(sites.is_empty(), "a removed one is forgotten");
    }

    #[test]
    fn a_page_that_is_missing_or_long_still_stands() {
        let of = |status| {
            Ok(nyx_http::Response {
                status,
                retry_after: None,
                body: Vec::new(),
            })
        };
        for status in [200, 301, 403, 404] {
            assert!(answers(of(status)), "{status}");
        }
        assert!(answers(Err(nyx_http::TOO_BIG.into())));
        assert!(!answers(of(502)) && !answers(Err("yanıt çok uzun sürdü".into())));
    }
}
