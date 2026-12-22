//! Reads the fixed parts of the Valorant HUD and turns them into events.
//!
//! Every place and colour was measured on 1920x1080 frames. A further check is one more place, one
//! pure function for its crop and one line in [`Hud::tick`].

use std::time::{Duration, Instant};

use crate::GameEvent;
use crate::games::valorant_hud;
use crate::ocr::Digits;
use crate::valorant::{Score, ScoreTracker};
use crate::vision::{self, Image, Region};

const FEED_EVERY: Duration = Duration::from_millis(500);
const FAST: Duration = Duration::from_millis(300);
const SLOW: Duration = Duration::from_secs(1);
const SCORE_MAX: f32 = 99.0;

/// The scores and the banner below them, taken together because every read waits for the GPU.
const TOP: [f32; 4] = [-260.0, 33.0, 520.0, 255.0];
/// Own team, then the enemy. Measured with one digit on both sides.
/// shortcut: assumes that two digits are centred like one, check with a picture of round ten on.
const SCORES: [[f32; 4]; 2] = [[-159.0, 33.0, 44.0, 34.0], [115.0, 33.0, 44.0, 34.0]];
/// Inside of the charge bar of the ultimate.
const ULTIMATE: [f32; 4] = [145.0, 1041.0, 49.0, 9.0];
const FEED: [f32; 4] = [330.0, 85.0, 610.0, 290.0];
/// Column through the combat report, right of the longest name.
const REPORT: [f32; 4] = [880.0, 250.0, 40.0, 350.0];
/// The mouse symbol on the card of a watched team mate, which no language changes.
const CARD: [f32; 4] = [-848.0, 850.0, 48.0, 26.0];
const BANNER: [f32; 4] = [-260.0, 128.0, 520.0, 160.0];
/// The giant word after a lost match and the own score left of it: first over the game, then in
/// the menu. Of the word only the part that no agent covers.
const RESULTS: [[[f32; 4]; 2]; 2] = [
    [[-267.0, 475.0, 532.0, 40.0], [-400.0, 465.0, 120.0, 58.0]],
    [[-602.0, 152.0, 1140.0, 48.0], [-860.0, 150.0, 400.0, 82.0]],
];
/// The overlay, the menu and whatever follows belong to one match.
const NEXT_MATCH_AFTER: Duration = Duration::from_secs(60);
/// A health that stays away longer belongs to a menu or another match. The signs of a death come
/// within a few seconds.
const AWAY_AFTER: Duration = Duration::from_secs(10);
/// A kill traded with the own death still shows up this long after the health is gone.
const TRADED_WITHIN: Duration = Duration::from_secs(1);
/// The banner and the score tell the same round.
const ONE_ROUND: Duration = Duration::from_secs(20);

const CHARGED: [u8; 3] = [95, 238, 184];
const RED: [u8; 3] = [255, 70, 85];
const RESULT_TEAL: [u8; 3] = [34, 255, 197];
/// In the kill feed: frame around the own portrait, own team and enemies.
const OWN: [u8; 3] = [231, 236, 119];
const ALLY: [u8; 3] = [106, 195, 167];
const ENEMY: [u8; 3] = [240, 92, 86];

/// What the HUD needs from the capture and the recogniser.
pub(crate) trait Eyes {
    fn crop(&mut self, region: Region, max_side: u32) -> Option<Image>;
    fn number(&mut self, digits: &Digits, max: f32) -> Option<u32>;
    fn text(&mut self, img: &Image) -> Option<String>;
}

/// Cuts a place out of the picture of a larger one.
fn part(picture: &Image, [left, upper, width, height]: [f32; 4], place: [f32; 4]) -> Image {
    let [x, y, w, h] = place;
    picture.crop(Region {
        x: (x - left) / width,
        y: (y - upper) / height,
        w: w / width,
        h: h / height,
    })
}

fn near(p: [u8; 3], c: [u8; 3], tolerance: u8) -> bool {
    (0..3).all(|i| p[i].abs_diff(c[i]) <= tolerance)
}

/// Share of a picture that has a colour.
fn share(img: &Image, color: [u8; 3], tolerance: u8) -> f32 {
    let hits = img.pixels().filter(|&p| near(p, color, tolerance)).count();
    hits as f32 / (img.width * img.height).max(1) as f32
}

/// Whether the ultimate can be used. `None` unless the bar is full or evenly pale.
fn is_charged(bar: &Image) -> Option<bool> {
    if share(bar, CHARGED, 16) > 0.95 {
        return Some(true);
    }
    let middle = bar.pixel(bar.width / 2, bar.height / 2);
    let spread = middle.iter().max()? - middle.iter().min()?;
    (spread < 50 && share(bar, middle, 28) > 0.95).then_some(false)
}

/// Rows of the kill feed in which the player killed an enemy: the own frame, then the own team
/// colour, then the enemy colour.
fn own_kills(feed: &Image) -> usize {
    let scale = feed.width as f32 / FEED[2];
    let wanted = [(OWN, 6.0), (ALLY, 8.0), (ENEMY, 8.0)];
    let is_own = |y: u32| {
        let (mut stage, mut run) = (0, 0);
        for x in 0..feed.width {
            let (color, length) = wanted[stage];
            run = if near(feed.pixel(x, y), color, 24) {
                run + 1
            } else {
                0
            };
            if run as f32 >= length * scale {
                (stage, run) = (stage + 1, 0);
                if stage == wanted.len() {
                    return true;
                }
            }
        }
        false
    };
    // A row shows this at its upper and lower frame line, and the next row begins 39 below.
    let (mut rows, mut first) = (0, None);
    for y in (0..feed.height).filter(|&y| is_own(y)) {
        if first.is_none_or(|f| (y - f) as f32 >= 36.0 * scale) {
            (rows, first) = (rows + 1, Some(y));
        }
    }
    rows
}

/// Whether the combat report names a killer: its red strip crosses the whole column.
fn names_killer(column: &Image) -> bool {
    let (mut run, mut strips) = (0u32, Vec::new());
    for y in 0..column.height {
        let red = (0..column.width)
            .filter(|&x| near(column.pixel(x, y), RED, 14))
            .count();
        if red as f32 >= 0.95 * column.width as f32 {
            run += 1;
        } else if run > 0 {
            strips.push(std::mem::take(&mut run));
        }
    }
    let scale = column.height as f32 / REPORT[3];
    matches!(strips[..], [strip] if (16.0..=32.0).contains(&(strip as f32 / scale)))
}

/// Whether the mouse symbol is there: its left button lit, its body white. The button lets the
/// scene shine through, so only its hue counts, and that the scene beside it has another one.
fn is_watching_card(card: &Image) -> bool {
    let at = |x, y, w, h| part(card, CARD, [CARD[0] + x, CARD[1] + y, w, h]);
    let lit = |img: &Image| {
        let is_lit = |[r, g, b]: [u8; 3]| {
            g >= 170 && g >= b && g.saturating_sub(r) >= 35 && b.saturating_sub(r) >= 25
        };
        let hits = img.pixels().filter(|&p| is_lit(p)).count();
        hits as f32 / (img.width * img.height).max(1) as f32
    };
    share(&at(26.0, 18.0, 6.0, 3.0), [255; 3], 24) > 0.9
        && lit(&at(24.0, 4.0, 3.0, 9.0)) > 0.8
        && lit(&at(16.0, 3.0, 5.0, 19.0)) < 0.2
}

/// Whether a banner with its two thin light lines hangs below the timer.
fn has_banner(img: &Image) -> bool {
    let scale = img.height as f32 / BANNER[3];
    let at = |v: f32| (v * scale).round() as u32;
    let gap = at(3.0).max(2);
    let (left, right) = (img.width * 3 / 10, img.width * 7 / 10);
    let level = |x: u32, y: u32| img.pixel(x, y).into_iter().min().unwrap_or(0);
    let is_line = |y: u32| {
        let stands_out = |x: &u32| {
            let around = level(*x, y - gap).max(level(*x, y + gap));
            level(*x, y) > around.saturating_add(12)
        };
        let hits = (left..right).filter(stands_out).count();
        hits as f32 > 0.8 * (right - left) as f32
    };
    let any = |from: f32, to: f32| {
        (at(from).max(gap)..at(to).min(img.height.saturating_sub(gap))).any(is_line)
    };
    img.width > 0 && any(4.0, 11.0) && any(146.0, 156.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Banner {
    Buying,
    Won,
    Lost,
}

/// The words depend on the language of the game, Turkish or English. Any other is left to the
/// score. `tint` is the mean colour of the banner, which must not contradict them.
fn banner_of(text: &str, [red, green, _]: [f32; 3]) -> Option<Banner> {
    let text = vision::fold(text);
    let any = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let word = |wanted: &str| text.split_whitespace().any(|w| w == wanted);
    if any(&["satin alma", "buy phase"]) {
        Some(Banner::Buying)
    } else if (any(&["kazandiniz"]) || word("won")) && green > red {
        Some(Banner::Won)
    } else if (any(&["kaybettiniz"]) || word("lost")) && red > green + 25.0 {
        Some(Banner::Lost)
    } else {
        None
    }
}

fn mean(img: &Image) -> [f32; 3] {
    let count = (img.width * img.height).max(1) as f32;
    img.pixels().fold([0.0; 3], |sum, p| {
        std::array::from_fn(|i| sum[i] + f32::from(p[i]) / count)
    })
}

fn is_defeat(word: &Image, own_score: &Image) -> bool {
    // The loading screen is all red, and no other picture has the own score next to the word.
    (0.4..0.93).contains(&share(word, RED, 14)) && share(own_score, RESULT_TEAL, 24) > 0.02
}

/// A yes or no that counts once it was seen twice.
#[derive(Debug, Default)]
struct Steady {
    stable: Option<bool>,
    last: Option<bool>,
}

impl Steady {
    /// Tells the new state when a known one changed.
    fn feed(&mut self, seen: Option<bool>) -> Option<bool> {
        let repeated = seen.is_some() && self.last == seen;
        self.last = seen;
        if !repeated || self.stable == seen {
            return None;
        }
        self.stable.replace(seen?).and(seen)
    }
}

pub(crate) struct Hud {
    size: (i32, i32),
    slow_at: Option<Instant>,
    feed_at: Option<Instant>,
    /// Own and enemy digits as last recognised.
    digits: [Option<(Digits, Option<u32>)>; 2],
    score: ScoreTracker,
    /// When the last round was told.
    round_at: Option<Instant>,
    /// A match was seen that has not ended yet, and when the last one was lost.
    in_match: bool,
    lost_at: Option<Instant>,
    ultimate: Steady,
    /// Own rows in the feed, and how many reads in a row had fewer.
    kills: Option<usize>,
    fewer: u32,
    /// The player has had health since the last death, and is not watching somebody else.
    alive: bool,
    /// When the own health was last on the screen.
    health_at: Option<Instant>,
    /// Reads in a row with the card of a team mate, with the killer named, and with neither.
    card: u32,
    report: u32,
    clear: u32,
    watching: bool,
    banner: Steady,
    /// Attempts left to read the banner.
    attempts: u32,
    buying: bool,
}

impl Hud {
    pub(crate) fn new(size: (i32, i32)) -> Self {
        Self {
            size,
            slow_at: None,
            feed_at: None,
            digits: [None, None],
            score: ScoreTracker::default(),
            round_at: None,
            in_match: false,
            lost_at: None,
            ultimate: Steady::default(),
            kills: None,
            fewer: 0,
            alive: false,
            health_at: None,
            card: 0,
            report: 0,
            clear: 0,
            watching: false,
            banner: Steady::default(),
            attempts: 0,
            buying: false,
        }
    }

    pub(crate) fn size(&self) -> (i32, i32) {
        self.size
    }

    /// Whether the HUD belongs to a watched team mate. To be asked before each read of the health.
    pub(crate) fn is_watching(&self) -> bool {
        self.watching
    }

    /// Looks for the signs of watching. `health` tells whether a number was there last time.
    /// Gives the own death, which is known from the card, or from the report of a killer together
    /// with the missing health.
    pub(crate) fn watch(&mut self, eyes: &mut dyn Eyes, health: bool) -> Option<GameEvent> {
        let count = |seen: bool, before: u32| if seen { before + 1 } else { 0 };
        let card = self.look(eyes, CARD).is_some_and(|c| is_watching_card(&c));
        let report = self.look(eyes, REPORT).is_some_and(|c| names_killer(&c));
        self.card = count(card, self.card);
        self.report = count(report, self.report);
        self.clear = count(!card && !report, self.clear);
        let died = self.alive && (self.card >= 2 || self.report >= 2 && !health);
        if died {
            self.alive = false;
        }
        // One sight of the card is enough to distrust the number, but not to leave again.
        self.watching =
            card || !self.alive && report || self.watching && !self.alive && self.clear < 4;
        died.then_some(GameEvent::Death)
    }

    /// `health` is the own number on the screen right now and `stable` the confirmed one.
    pub(crate) fn tick(
        &mut self,
        eyes: &mut dyn Eyes,
        health: Option<f32>,
        stable: Option<f32>,
        now: Instant,
    ) -> Vec<GameEvent> {
        let mut events = Vec::new();
        let due = |at: &mut Option<Instant>, every| {
            let due = at.is_none_or(|t| now >= t);
            if due {
                *at = Some(now + every);
            }
            due
        };
        let unseen_for = |at: Option<Instant>| at.map(|t| now.duration_since(t));
        if stable.is_some_and(|points| points <= 0.0)
            || unseen_for(self.health_at).is_some_and(|t| t > AWAY_AFTER)
        {
            self.alive = false;
            (self.ultimate, self.kills) = (Steady::default(), None);
        }
        let living =
            health.is_some() && stable.is_some_and(|points| points > 0.0) && !self.watching;
        if living {
            (self.alive, self.health_at) = (true, Some(now));
        }
        let traded = unseen_for(self.health_at).is_some_and(|t| t <= TRADED_WITHIN);
        if !self.alive {
            (self.ultimate, self.kills) = (Steady::default(), None);
        } else if (living || traded && !self.watching)
            && due(&mut self.feed_at, FEED_EVERY)
            && let Some(feed) = self.look(eyes, FEED)
            && self.count_kills(own_kills(&feed))
        {
            events.push(GameEvent::Kill);
        }
        if due(&mut self.slow_at, SLOW) {
            // Without the own health the bar is only scenery.
            if living {
                let charged = self.look(eyes, ULTIMATE).and_then(|bar| is_charged(&bar));
                if self.ultimate.feed(charged) == Some(true) {
                    events.push(GameEvent::UltimateReady);
                }
            }
            if let Some(top) = self.look(eyes, TOP) {
                let score = self.read_score(&top, eyes);
                self.in_match |=
                    score.is_some() && self.lost_at.is_none_or(|t| now - t > NEXT_MATCH_AFTER);
                let round = self.score.feed(score, now);
                events.extend(round.and_then(|r| self.tell_round(r, now)));
                events.extend(self.watch_banner(&part(&top, TOP, BANNER), eyes, now));
            }
            if self.in_match && health.is_none() && self.sees_defeat(eyes) {
                (self.in_match, self.lost_at) = (false, Some(now));
                events.push(GameEvent::MatchLost);
            }
            // While buying, so that the fight is lit as soon as it begins.
            if self.score.is_waiting() || self.buying {
                self.slow_at = Some(now + FAST);
            }
        }
        events
    }

    fn look(&self, eyes: &mut dyn Eyes, place: [f32; 4]) -> Option<Image> {
        eyes.crop(valorant_hud(self.size.0, self.size.1, place)?, 1024)
    }

    /// The banner and the score both tell a round, whichever comes first.
    fn tell_round(&mut self, event: GameEvent, now: Instant) -> Option<GameEvent> {
        if self.round_at.is_some_and(|t| now - t < ONE_ROUND) {
            return None;
        }
        self.round_at = Some(now);
        Some(event)
    }

    /// Ends what would otherwise last, when nobody looks any more.
    pub(crate) fn stop(&mut self) -> Option<GameEvent> {
        std::mem::take(&mut self.buying).then_some(GameEvent::BuyPhase(false))
    }

    /// Whether a row was added. Rows leave one after another, and one may be hidden for a moment.
    fn count_kills(&mut self, rows: usize) -> bool {
        let known = *self.kills.get_or_insert(rows);
        if rows < known {
            self.fewer += 1;
            if self.fewer >= 2 {
                (self.kills, self.fewer) = (Some(rows), 0);
            }
            return false;
        }
        (self.kills, self.fewer) = (Some(rows), 0);
        rows > known
    }

    /// Both numbers, or nothing. The recogniser is asked only for digits it has not just seen.
    fn read_score(&mut self, top: &Image, eyes: &mut dyn Eyes) -> Option<Score> {
        let mut score = [0; 2];
        for (side, place) in SCORES.into_iter().enumerate() {
            let digits = Digits::find(&part(top, TOP, place))?;
            let known = self.digits[side]
                .as_ref()
                .filter(|(old, _)| old.same_as(&digits))
                .map(|(_, number)| *number);
            let number = known.unwrap_or_else(|| {
                let number = eyes.number(&digits, SCORE_MAX);
                self.digits[side] = Some((digits, number));
                number
            });
            score[side] = number?;
        }
        Some(score.into())
    }

    fn watch_banner(
        &mut self,
        picture: &Image,
        eyes: &mut dyn Eyes,
        now: Instant,
    ) -> Option<GameEvent> {
        let shown = has_banner(picture);
        self.banner.feed(Some(shown));
        if self.banner.stable != Some(true) {
            self.attempts = 4;
            return self.stop();
        }
        if !shown || self.attempts == 0 {
            return None;
        }
        self.attempts -= 1;
        // The words of a round are narrower than the widest banner, and the scene beside them
        // can spoil the reading.
        let margin = if self.attempts.is_multiple_of(2) {
            0.15
        } else {
            0.0
        };
        let words = picture.crop(Region {
            x: margin,
            y: 0.15,
            w: 1.0 - 2.0 * margin,
            h: 0.55,
        });
        // Between the large and the small words.
        let tint = mean(&part(picture, BANNER, [-100.0, 240.0, 200.0, 17.0]));
        let found = banner_of(&eyes.text(&words)?, tint)?;
        self.attempts = 0;
        match found {
            Banner::Buying => {
                self.buying = true;
                Some(GameEvent::BuyPhase(true))
            }
            Banner::Won => self.tell_round(GameEvent::RoundWon, now),
            Banner::Lost => self.tell_round(GameEvent::RoundLost, now),
        }
    }

    fn sees_defeat(&self, eyes: &mut dyn Eyes) -> bool {
        RESULTS.iter().any(|[word, score]| {
            let (word, score) = (self.look(eyes, *word), self.look(eyes, *score));
            word.zip(score)
                .is_some_and(|(word, score)| is_defeat(&word, &score))
        })
    }
}

#[cfg(test)]
mod tests;
