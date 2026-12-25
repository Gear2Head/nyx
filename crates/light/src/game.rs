//! Connects the game watcher, the reactor and the light. The reactor runs on its own thread that
//! sleeps until an event, a change of the base colour or the next animation step.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use lantern_core::{
    action::{LightAction, effect_swatch},
    engine::{Handle, OverlaySource},
    recv_until,
};
use lantern_game::{
    Cs2Config, GameConfig, GameEvent, GameInfo, GameStatus, GameWatcher, GrabError, Image,
    Reaction, ReactionConfig, Reactor, ReactorConfig, cs2, valorant::Look,
};
use serde::{Deserialize, Serialize};

const STEP: Duration = Duration::from_millis(50);
/// What the watcher reads from a known HUD besides health.
const HUD_REACTIONS: [Reaction; 5] = [
    Reaction::Ultimate,
    Reaction::RoundWin,
    Reaction::RoundLoss,
    Reaction::Kill,
    Reaction::Death,
];
const UNKNOWN_BASE: [u8; 3] = [255, 180, 90];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GamePrefs {
    pub watch: GameConfig,
    pub react: ReactorConfig,
}

impl GamePrefs {
    /// What the watcher gets: nothing is captured for reactions that are off, and nothing at all
    /// while no light could show them. Outside games, music the user switched on wins over the
    /// screen colour.
    fn watcher_config(&self, usable: bool, music: bool) -> GameConfig {
        GameConfig {
            enabled: self.watch.enabled && usable,
            achievements: self.react.achievement.enabled,
            hud: HUD_REACTIONS.iter().any(|r| self.react.get(*r).enabled),
            valorant_scene: self.react.valorant.look == Look::Agent,
            ambient: self.react.ambient.enabled,
            ambient_always: self.watch.ambient_always && !music,
            vignette: self.react.low_health.enabled,
            ..self.watch.clone()
        }
    }

    pub fn reaction_mut(&mut self, reaction: Reaction) -> &mut ReactionConfig {
        let r = &mut self.react;
        match reaction {
            Reaction::Ambient => &mut r.ambient,
            Reaction::LowHealth => &mut r.low_health,
            Reaction::Heartbeat => &mut r.heartbeat,
            Reaction::Ultimate => &mut r.ultimate,
            Reaction::RoundWin => &mut r.round_win,
            Reaction::RoundLoss => &mut r.round_loss,
            Reaction::Bomb => &mut r.bomb,
            Reaction::Heal => &mut r.heal,
            Reaction::Kill => &mut r.kill,
            Reaction::Damage => &mut r.damage,
            Reaction::Achievement => &mut r.achievement,
            Reaction::Death => &mut r.death,
            Reaction::Flash => &mut r.flash,
        }
    }
}

enum Message {
    /// What happened at one moment.
    Events(Vec<GameEvent>),
    Config(Box<ReactorConfig>),
    /// The base look changed.
    Base,
    /// A fixed colour instead of the reactions, for the wire order test.
    Hold(Option<[u8; 3]>),
    Stop,
}

/// What the interface shows about games.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    /// The game in front, or the last one that was.
    pub game: Option<GameInfo>,
    pub playing: bool,
    pub health: Option<f32>,
    pub reaction: Option<Reaction>,
}

pub struct Game {
    watcher: Option<Arc<GameWatcher>>,
    watcher_config: GameConfig,
    reactor_config: ReactorConfig,
    queue: Sender<Message>,
    thread: Option<JoinHandle<()>>,
    live: Arc<Mutex<Live>>,
}

fn lock(live: &Mutex<Live>) -> MutexGuard<'_, Live> {
    live.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Game {
    /// `notify` runs on a background thread after [`Game::live`] changed.
    pub fn start(
        prefs: &GamePrefs,
        light: Handle,
        notify: impl Fn() + Send + 'static,
    ) -> std::io::Result<Self> {
        let (queue, inbox) = channel();
        let live = Arc::new(Mutex::new(Live::default()));
        let (shared, config) = (live.clone(), prefs.react.clone());
        let thread = std::thread::Builder::new()
            .name("lantern-react".into())
            .spawn(move || react(config, &light, &inbox, &shared, &notify))?;
        let events = queue.clone();
        let watcher_config = prefs.watcher_config(false, false);
        let watcher = GameWatcher::spawn(watcher_config.clone(), move |batch| {
            let _ = events.send(Message::Events(batch));
        })?;
        Ok(Self {
            watcher: Some(Arc::new(watcher)),
            watcher_config,
            reactor_config: prefs.react.clone(),
            queue,
            thread: Some(thread),
            live,
        })
    }

    fn post(&self, message: Message) {
        // Fails only after the thread ended, which happens only on drop.
        let _ = self.queue.send(message);
    }

    /// Brings the watcher and the reactor in line with the settings and with whether a light
    /// can react at all.
    pub fn sync(&mut self, prefs: &GamePrefs, usable: bool, music: bool) {
        if prefs.react != self.reactor_config {
            self.reactor_config = prefs.react.clone();
            self.post(Message::Config(Box::new(prefs.react.clone())));
        }
        let config = prefs.watcher_config(usable, music);
        if config != self.watcher_config {
            if let Some(watcher) = &self.watcher {
                watcher.update(config.clone());
            }
            self.watcher_config = config;
        }
    }

    pub fn base_changed(&self) {
        self.post(Message::Base);
    }

    pub fn hold(&self, color: Option<[u8; 3]>) {
        self.post(Message::Hold(color));
    }

    pub fn test(&self, reaction: Reaction) {
        self.post(Message::Events(vec![GameEvent::Test(reaction)]));
    }

    pub fn live(&self) -> Live {
        lock(&self.live).clone()
    }

    /// Drops the last game, after the user said it is not one.
    pub fn forget_game(&self) {
        *lock(&self.live) = Live::default();
    }

    pub fn status(&self) -> GameStatus {
        self.watcher
            .as_ref()
            .map(|w| w.status())
            .unwrap_or_default()
    }

    /// The returned function blocks while it takes a picture, so run it on another thread.
    pub fn grabber(&self) -> impl FnOnce() -> Result<Image, GrabError> + Send + use<> {
        let watcher = self.watcher.clone();
        move || match watcher {
            Some(watcher) => watcher.grab_frame(),
            None => Err(GrabError::Stopped),
        }
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        self.watcher = None;
        self.post(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The colour a reaction starts from, and whether it changes by itself.
fn base(light: &Handle) -> ([u8; 3], bool) {
    if let Some(color) = light.overlay_color(OverlaySource::Audio) {
        return (color, true);
    }
    let look = &light.snapshot().light.look;
    let moving = matches!(
        look,
        Some(LightAction::Gradient { .. } | LightAction::Fade { .. })
    );
    let color = light.base_color().unwrap_or(match look {
        Some(LightAction::Effect { effect, .. }) => effect_swatch(effect).into(),
        _ => UNKNOWN_BASE,
    });
    (color, moving)
}

fn react(
    config: ReactorConfig,
    light: &Handle,
    inbox: &Receiver<Message>,
    live: &Mutex<Live>,
    notify: &dyn Fn(),
) {
    let mut reactor = Reactor::new(config);
    let mut held = None;
    let mut shown = None;
    let mut follow = false;
    'run: loop {
        let wake = reactor
            .next_wake()
            .or_else(|| follow.then(|| Instant::now() + STEP));
        let message = recv_until(inbox, wake);
        let now = Instant::now();
        let before = lock(live).clone();
        // Everything waiting counts as one moment: a game that starts or ends is followed by the
        // screen colour to keep, and a step between the two would show the base look.
        let mut next = Some(message);
        while let Some(message) = next {
            match message {
                Ok(Message::Events(events)) => {
                    let mut live = lock(live);
                    for event in events {
                        reactor.event(&event, now);
                        match event {
                            GameEvent::GameStarted(info) => {
                                live.game = Some(info);
                                live.playing = true;
                                live.health = None;
                            }
                            GameEvent::GameStopped => {
                                live.playing = false;
                                live.health = None;
                            }
                            GameEvent::Health(health) => live.health = health,
                            _ => {}
                        }
                    }
                }
                Ok(Message::Config(config)) => reactor.set_config(*config, now),
                Ok(Message::Hold(color)) => held = color,
                Ok(Message::Base) | Err(RecvTimeoutError::Timeout) => {}
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break 'run,
            }
            next = inbox.try_recv().ok().map(Ok);
        }
        let (base, moving) = base(light);
        let color = reactor.tick(base, now);
        follow = moving && color.is_some();
        lock(live).reaction = reactor.leading().filter(|_| color.is_some());
        let color = held.or(color);
        if color != shown {
            shown = color;
            // Fails only once the engine has stopped, and then there is no light to set.
            let _ = light.set_overlay(OverlaySource::Game, color);
        }
        if *lock(live) != before {
            notify();
        }
    }
    let _ = light.set_overlay(OverlaySource::Game, None);
}

/// Writes the CS2 file after the user asked for it.
pub fn install_cs2(dir: Option<PathBuf>, config: &Cs2Config) -> Result<PathBuf, String> {
    let dir = dir.ok_or("CS2 bulunamadı. Oyunu Steam ile yükle, bir kez aç ve yeniden dene.")?;
    cs2::install_cfg(&dir, config).map_err(|e| {
        let path = dir.join(cs2::CFG_FILE_NAME);
        let path = path.display();
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            format!(
                "{path} dosyasını bu uygulama yazmamış, dokunulmadı. Gerekmiyorsa sil ve yeniden dene."
            )
        } else {
            format!("{path} yazılamadı ({e}). Klasörün yazma iznini kontrol et.")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeLight, TempDir};

    fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(60);
        while !ready() {
            assert!(Instant::now() < until, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn nothing_is_captured_without_a_light_or_for_reactions_that_are_off() {
        let mut prefs = GamePrefs::default();
        assert!(!prefs.watcher_config(false, false).enabled);
        let config = prefs.watcher_config(true, false);
        assert!(config.enabled && config.achievements && config.vignette && !config.ambient);
        prefs.reaction_mut(Reaction::Ambient).enabled = true;
        prefs.reaction_mut(Reaction::LowHealth).enabled = false;
        let config = prefs.watcher_config(true, false);
        assert!(config.ambient && !config.vignette);
        assert!(config.hud && !config.valorant_scene);
        for reaction in HUD_REACTIONS {
            prefs.reaction_mut(reaction).enabled = false;
        }
        prefs.react.valorant.look = Look::Agent;
        let config = prefs.watcher_config(true, false);
        assert!(!config.hud && config.valorant_scene);
        prefs.watch.ambient_always = true;
        assert!(prefs.watcher_config(true, false).ambient_always);
        let config = prefs.watcher_config(true, true);
        assert!(
            config.ambient && !config.ambient_always,
            "music wins outside games"
        );
        prefs.watch.enabled = false;
        assert!(!prefs.watcher_config(true, false).enabled);
    }

    #[test]
    fn a_test_reaction_colours_the_light_and_gives_it_back() {
        let dir = TempDir::new("react");
        let light = FakeLight::start(&dir.0);
        light
            .apply(LightAction::Color {
                color: [0, 0, 255].into(),
            })
            .unwrap();
        let game = Game::start(&GamePrefs::default(), (*light).clone(), || {}).unwrap();
        let overlay = || light.overlay_color(OverlaySource::Game);
        game.test(Reaction::Kill);
        wait_for("the pulse", || {
            overlay().is_some() && game.live().reaction == Some(Reaction::Kill)
        });
        wait_for("the end of the pulse", || overlay().is_none());
        assert_eq!(game.live().reaction, None);
        game.hold(Some([255, 0, 0]));
        wait_for("the held colour", || overlay() == Some([255, 0, 0]));
        drop(game);
        assert_eq!(overlay(), None);
    }

    #[test]
    fn settings_without_softness_load_and_a_chosen_one_is_kept() {
        let mut old = serde_json::to_value(GamePrefs::default()).unwrap();
        old["react"]["low_health_below"] = 0.2.into();
        old["react"].as_object_mut().unwrap().remove("softness");
        let mut prefs: GamePrefs = serde_json::from_value(old).unwrap();
        assert_eq!(prefs.react.softness, 0.5);
        prefs.react.softness = 0.8;
        let saved = serde_json::to_value(&prefs).unwrap();
        assert_eq!(serde_json::from_value::<GamePrefs>(saved).unwrap(), prefs);
    }

    #[test]
    fn the_cs2_file_is_written_and_foreign_files_are_kept() {
        let dir = TempDir::new("cs2");
        let config = Cs2Config {
            enabled: true,
            token: cs2::new_token().unwrap(),
            ..Cs2Config::default()
        };
        assert!(install_cs2(None, &config).unwrap_err().contains("CS2"));
        let path = install_cs2(Some(dir.0.clone()), &config).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&config.token));
        std::fs::write(&path, "mine").unwrap();
        let error = install_cs2(Some(dir.0.clone()), &config).unwrap_err();
        assert!(error.contains("dokunulmadı"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");
    }
}
