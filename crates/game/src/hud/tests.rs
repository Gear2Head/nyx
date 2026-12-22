use super::*;

const SIZE: (i32, i32) = (1920, 1080);

fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Image {
    let rgba = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let [r, g, b] = pixel(x, y);
            [r, g, b, 255]
        })
        .collect();
    Image {
        width,
        height,
        rgba,
    }
}

fn noise(x: u32, y: u32) -> [u8; 3] {
    [(x * 7 + y * 13) as u8 / 2, (x * 3 + y * 5) as u8 / 2, 90]
}

/// What the player sees, drawn with the measured places and colours at any scale.
struct Scene {
    scale: f32,
    charged: bool,
    /// Rows of the feed: own kill, own death, kill by a team mate.
    feed: Vec<char>,
    killer: bool,
    card: bool,
    banner: Option<&'static str>,
    /// Over the game or in the menu.
    defeat: Option<usize>,
    texts: u32,
}

impl Scene {
    fn new() -> Self {
        Self {
            scale: 1.0,
            charged: false,
            feed: vec![],
            killer: false,
            card: false,
            banner: None,
            defeat: None,
            texts: 0,
        }
    }

    fn pixel(&self, place: [f32; 4], x: u32, y: u32) -> [u8; 3] {
        let (px, py) = (x as f32 / self.scale, y as f32 / self.scale);
        let (shown, below) = (px as u32, py as u32);
        if place == ULTIMATE {
            return if self.charged {
                CHARGED
            } else {
                [222, 209, 199]
            };
        }
        if place == FEED
            && let Some(row) = self.feed.get(below as usize / 39)
        {
            let line = matches!(below % 39, 4..=7 | 34..=36);
            let enemy = if shown > 480 { noise(x, y) } else { ENEMY };
            let colors = match row {
                'k' if line => [OWN, ALLY, enemy],
                'k' => [noise(x, y), ALLY, enemy],
                'd' if line => [ENEMY, ALLY, OWN],
                _ => [ALLY, ALLY, enemy],
            };
            return match shown {
                0..150 => noise(x, y),
                150..220 => colors[0],
                220..380 => colors[1],
                _ => colors[2],
            };
        }
        if place == REPORT && self.killer && (222..246).contains(&below) {
            return RED;
        }
        if place == BANNER && self.banner.is_some() && (60..460).contains(&shown) {
            let line = below == 7 || below == 152;
            return match self.banner {
                _ if line => [230; 3],
                Some("KAZANDINIZ") => [94, 110, 104],
                Some("KAYBETT\u{130}N\u{130}Z") => [160, 98, 91],
                _ => [120, 110, 100],
            };
        }
        if self.defeat.is_some_and(|i| place == RESULTS[i][0]) && shown % 100 < 75 {
            return RED;
        }
        if self.defeat.is_some_and(|i| place == RESULTS[i][1]) && (50..75).contains(&shown) {
            return RESULT_TEAL;
        }
        if place == TOP {
            return match y.checked_sub((95.0 * self.scale) as u32) {
                Some(y) => self.pixel(BANNER, x, y),
                None => noise(x, y),
            };
        }
        noise(x, y)
    }
}

impl Eyes for Scene {
    fn crop(&mut self, region: Region, _: u32) -> Option<Image> {
        let is_here = |p: &[f32; 4]| valorant_hud(SIZE.0, SIZE.1, *p) == Some(region);
        if self.card && is_here(&CARD) {
            return Some(watching_card());
        }
        let place = [ULTIMATE, FEED, REPORT, CARD, TOP]
            .into_iter()
            .chain(RESULTS.into_iter().flatten())
            .find(is_here)?;
        let [_, _, w, h] = place.map(|v| (v * self.scale) as u32);
        Some(image(w, h, |x, y| self.pixel(place, x, y)))
    }

    fn number(&mut self, _: &Digits, _: f32) -> Option<u32> {
        None
    }

    fn text(&mut self, _: &Image) -> Option<String> {
        self.texts += 1;
        self.banner.map(Into::into)
    }
}

/// Cut from a real frame.
fn watching_card() -> Image {
    let rgb = include_bytes!("../../tests/valorant_watching_48x26.rgb");
    image(48, 26, |x, y| {
        let at = (y * 48 + x) as usize * 3;
        [rgb[at], rgb[at + 1], rgb[at + 2]]
    })
}

struct Run {
    hud: Hud,
    seen: bool,
    scene: Scene,
    now: Instant,
}

impl Run {
    fn new() -> Self {
        Self {
            hud: Hud::new(SIZE),
            seen: false,
            scene: Scene::new(),
            now: Instant::now(),
        }
    }

    /// Looks for three seconds with this health on the screen, in the order of the session.
    fn look(&mut self, health: Option<f32>) -> Vec<GameEvent> {
        (0..30)
            .flat_map(|_| {
                self.now += Duration::from_millis(100);
                let died = self.hud.watch(&mut self.scene, self.seen);
                let health = health.filter(|_| !self.hud.is_watching());
                self.seen = health.is_some();
                let events = self.hud.tick(&mut self.scene, health, health, self.now);
                died.into_iter().chain(events)
            })
            .collect()
    }
}

#[test]
fn the_ultimate_glows_once_when_it_becomes_ready() {
    let mut r = Run::new();
    r.scene.charged = true;
    assert_eq!(r.look(Some(100.0)), [], "it was ready before");
    r.scene.charged = false;
    assert_eq!(r.look(Some(100.0)), []);
    r.scene.charged = true;
    assert_eq!(r.look(Some(100.0)), [GameEvent::UltimateReady]);
    // An empty bar where the HUD is gone is only scenery.
    r.scene.charged = false;
    assert_eq!(r.look(None), []);
    r.scene.charged = true;
    assert_eq!(r.look(Some(100.0)), []);

    let half = image(49, 9, |x, _| if x < 25 { CHARGED } else { [222, 209, 199] });
    assert_eq!(is_charged(&half), None);
    assert_eq!(is_charged(&image(49, 9, noise)), None);
}

#[test]
fn only_a_new_own_row_is_a_kill() {
    let mut r = Run::new();
    r.scene.feed = vec!['k'];
    assert_eq!(r.look(Some(80.0)), [], "it was there before");
    r.scene.feed = vec!['k', 'a', 'd'];
    assert_eq!(r.look(Some(80.0)), []);
    r.scene.feed = vec!['k', 'a', 'd', 'k'];
    assert_eq!(r.look(Some(80.0)), [GameEvent::Kill]);
    // Old rows leave, and a row that is hidden for one read is not new afterwards.
    r.scene.feed = vec!['k'];
    assert_eq!(r.look(Some(80.0)), []);
    assert!(!r.hud.count_kills(0) && !r.hud.count_kills(1));
    r.scene.feed = vec!['k', 'k', 'k'];
    assert_eq!(r.look(Some(80.0)), [GameEvent::Kill], "two at once are one");
}

#[test]
fn every_check_works_at_other_resolutions() {
    for scale in [2.0 / 3.0, 1.0, 4.0 / 3.0, 2.0] {
        let mut scene = Scene::new();
        scene.scale = scale;
        scene.feed = vec!['k', 'a', 'k', 'd', 'k'];
        (scene.killer, scene.banner) = (true, Some(""));
        let hud = Hud::new(SIZE);
        let mut look = |place| hud.look(&mut scene, place).unwrap();
        assert_eq!(own_kills(&look(FEED)), 3, "{scale}");
        assert!(names_killer(&look(REPORT)), "{scale}");
        // The thin lines of the banner are drawn one pixel high only from 1080p on.
        assert!(
            has_banner(&part(&look(TOP), TOP, BANNER)) || scale < 1.0,
            "{scale}"
        );
    }
}

#[test]
fn death_needs_the_report_and_the_missing_health() {
    let mut r = Run::new();
    assert_eq!(r.look(Some(40.0)), []);
    assert_eq!(r.look(None), [], "a vanished HUD alone");
    assert_eq!(r.look(Some(40.0)), []);
    r.scene.killer = true;
    assert_eq!(r.look(Some(40.0)), [], "the report alone");
    assert_eq!(r.look(None), [GameEvent::Death]);
    // Watching a team mate and losing the number again is no second death.
    assert_eq!(r.look(Some(100.0)), []);
    assert_eq!(r.look(None), []);
    r.scene.killer = false;
    assert_eq!(r.look(Some(100.0)), []);
    r.scene.killer = true;
    assert_eq!(r.look(None), [GameEvent::Death], "the next life");

    // Started while a team mate is watched.
    let mut r = Run::new();
    r.scene.killer = true;
    assert_eq!(r.look(Some(85.0)), []);
    assert_eq!(r.look(None), []);
}

#[test]
fn a_menu_after_the_match_is_no_hud() {
    let mut r = Run::new();
    assert_eq!(r.look(Some(100.0)), []);
    assert_eq!(r.look(None), []);
    r.scene.charged = true;
    r.scene.feed = vec!['k'];
    let menu: Vec<_> = (0..5).flat_map(|_| r.look(None)).collect();
    assert_eq!(menu, [], "colours like those of the HUD");
    r.scene.killer = true;
    assert_eq!(r.look(None), [], "nobody is alive any more");
    r.scene.killer = false;

    // The next match knows nothing of the last one.
    assert_eq!(r.look(Some(100.0)), []);
    r.scene.charged = false;
    assert_eq!(r.look(Some(100.0)), []);
    r.scene.charged = true;
    r.scene.feed = vec!['k', 'k'];
    let mut events = r.look(Some(100.0));
    events.sort_by_key(|e| *e != GameEvent::Kill);
    assert_eq!(events, [GameEvent::Kill, GameEvent::UltimateReady]);
}

#[test]
fn a_moment_without_health_changes_nothing() {
    let mut r = Run::new();
    assert_eq!(r.look(Some(100.0)), []);
    r.scene.charged = true;
    assert_eq!(r.look(Some(100.0)), [GameEvent::UltimateReady]);
    r.scene.charged = false;
    assert_eq!(r.look(None), []);
    r.scene.charged = true;
    assert_eq!(r.look(Some(100.0)), [], "no second time");

    r.scene.charged = false;
    assert_eq!(r.look(Some(100.0)), []);
    assert_eq!(r.look(None), []);
    r.scene.charged = true;
    assert_eq!(
        r.look(Some(100.0)),
        [GameEvent::UltimateReady],
        "still known"
    );
}

#[test]
fn a_late_sign_of_death_counts_once_and_a_traded_kill_too() {
    let mut r = Run::new();
    assert_eq!(r.look(Some(30.0)), []);
    r.scene.feed = vec!['k'];
    assert_eq!(r.look(None), [GameEvent::Kill], "traded");
    r.scene.feed = vec!['k', 'k'];
    assert_eq!(r.look(None), [], "too late for a trade");
    r.scene.killer = true;
    assert_eq!(r.look(None), [GameEvent::Death]);
    r.scene.card = true;
    assert_eq!(r.look(Some(45.0)), []);
    assert_eq!(r.look(None), []);
}

#[test]
fn nothing_of_a_watched_team_mate_counts() {
    assert!(is_watching_card(&watching_card()));
    assert!(!is_watching_card(&image(48, 26, noise)));
    assert!(!is_watching_card(&image(48, 26, |_, _| [255; 3])));
    assert!(!is_watching_card(&image(48, 26, |_, _| [172, 238, 225])));

    let mut r = Run::new();
    assert_eq!(r.look(Some(100.0)), []);
    r.scene.card = true;
    assert_eq!(r.look(Some(45.0)), [GameEvent::Death]);
    assert!(r.hud.is_watching() && !r.seen);
    r.scene.charged = true;
    r.scene.feed = vec!['k'];
    assert_eq!(r.look(Some(20.0)), []);
    // The next round: the own HUD is back, with the own charge and no news in the feed.
    r.scene.card = false;
    assert_eq!(r.look(Some(100.0)), []);
    assert!(!r.hud.is_watching() && r.seen);
    r.scene.card = true;
    assert_eq!(r.look(Some(45.0)), [GameEvent::Death]);
}

#[test]
fn the_banner_and_the_score_tell_a_round_once() {
    for (words, event) in [
        ("KAZANDINIZ", GameEvent::RoundWon),
        ("KAYBETT\u{130}N\u{130}Z", GameEvent::RoundLost),
    ] {
        let mut r = Run::new();
        r.scene.banner = Some(words);
        assert_eq!(r.look(None), std::slice::from_ref(&event));
        let soon = r.now + Duration::from_secs(5);
        assert_eq!(r.hud.tell_round(event.clone(), soon), None);
        let next = r.now + Duration::from_secs(40);
        assert_eq!(r.hud.tell_round(event.clone(), next), Some(event));
    }
    let (green, red) = ([94.0, 110.0, 104.0], [160.0, 98.0, 91.0]);
    assert_eq!(banner_of("WON", green), Some(Banner::Won));
    assert_eq!(banner_of("LOST", red), Some(Banner::Lost));
    assert_eq!(banner_of("WON", red), None);
    assert_eq!(banner_of("LOST", green), None);
    assert_eq!(banner_of("WONDER", green), None);
}

#[test]
fn the_buy_phase_is_read_once_and_ends_with_its_banner() {
    for words in ["SATIN ALMA EVRES\u{130}", "BUY PHASE"] {
        let mut r = Run::new();
        r.scene.banner = Some(words);
        assert_eq!(r.look(Some(100.0)), [GameEvent::BuyPhase(true)]);
        assert_eq!(r.look(Some(100.0)), []);
        assert_eq!(r.scene.texts, 1);
        r.scene.banner = None;
        assert_eq!(r.look(Some(100.0)), [GameEvent::BuyPhase(false)]);
    }
    let mut r = Run::new();
    r.scene.banner = Some("something else");
    assert!(r.look(Some(100.0)).is_empty() && r.look(Some(100.0)).is_empty());
    assert_eq!(r.scene.texts, 4, "another banner is not read for ever");
}

#[test]
fn the_end_of_the_buy_phase_is_seen_within_a_second() {
    let mut r = Run::new();
    r.scene.banner = Some("BUY PHASE");
    r.look(Some(100.0));
    r.scene.banner = None;
    let ended = (1..=30).find(|_| {
        r.now += Duration::from_millis(100);
        let events = r.hud.tick(&mut r.scene, Some(100.0), Some(100.0), r.now);
        events.contains(&GameEvent::BuyPhase(false))
    });
    assert!(ended.is_some_and(|tenths| tenths <= 9), "{ended:?}");
}

#[test]
fn a_lost_match_counts_once_and_only_after_a_match() {
    let mut r = Run::new();
    r.scene.defeat = Some(0);
    assert_eq!(r.look(None), [], "an old result");
    r.hud.in_match = true;
    assert_eq!(r.look(Some(100.0)), [], "the HUD is still there");
    assert_eq!(r.look(None), [GameEvent::MatchLost]);
    r.scene.defeat = Some(1);
    assert_eq!(r.look(None), [], "the menu shows the same match");
    r.hud.in_match = true;
    assert_eq!(r.look(None), [GameEvent::MatchLost], "the menu alone");
    // The loading screen is red all over.
    let red = image(60, 20, |_, _| RED);
    assert!(!is_defeat(&red, &red));
}
