//! Game awareness for the desktop app: finds the foreground game, reads health and
//! achievements from official telemetry, the game's plain log file or the screen, and
//! turns the resulting events into a light overlay colour.
//!
//! Hard line: no injection, hooks, memory reading, input synthesis or unofficial endpoints.

mod ambient;
pub mod capture;
pub mod config;
pub mod cs2;
mod desktop;
pub mod foreground;
pub mod games;
mod hud;
pub mod minecraft;
mod ocr;
mod process;
pub mod reactor;
pub mod running;
mod screen;
pub mod valorant;
pub mod vision;
mod watcher;

pub use config::{BarDirection, Cs2Config, GameConfig, HealthRegion, Profile, RegionKind};
pub use games::{KNOWN_GAMES, KnownGame};
pub use ocr::read_number;
pub use process::{End, Process};
pub use reactor::{Reaction, ReactionConfig, Reactor, ReactorConfig};
pub use vision::{BarCalibration, BarProblem, Image, NumberReading, Region, calibrate_bar};
pub use watcher::{CaptureState, GameInfo, GameStatus, GameWatcher, GrabError, HealthSource};

/// What the watcher tells its sink and the [`Reactor`] consumes.
#[derive(Debug, Clone, PartialEq)]
pub enum GameEvent {
    GameStarted(GameInfo),
    /// Also sent without a game when the ambient light of the desktop ends.
    GameStopped,
    /// Health fraction `0.0..=1.0`, or `None` when no source can read it right now.
    Health(Option<f32>),
    /// Heuristic low-health cue from the red screen edge, used when no value is readable.
    LowHealthCue(bool),
    /// Flashbang strength `0.0..=1.0`.
    Flashed(f32),
    Kill,
    BombPlanted,
    BombDefused,
    BombExploded,
    RoundWon,
    RoundLost,
    Death,
    Achievement,
    /// The ultimate ability has just been charged.
    UltimateReady,
    /// The time before a round began, or ended.
    BuyPhase(bool),
    /// The whole match is over.
    MatchLost,
    /// Colour that stands for the picture of the game, or of the desktop outside games.
    Ambient([u8; 3]),
    /// Plays one reaction for a few seconds without any game.
    Test(Reaction),
}
