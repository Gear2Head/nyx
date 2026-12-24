use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::foreground::{excludes, own_profile};
use crate::vision::Region;
use crate::watcher::GameInfo;

/// Upper bound for `profiles`, so a damaged settings file cannot grow the watcher.
pub const MAX_PROFILES: usize = 256;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameConfig {
    pub enabled: bool,
    /// Screen samples per second, clamped to 5..=20.
    pub capture_hz: u8,
    /// Red screen-edge heuristic for games without telemetry or a calibrated region.
    pub vignette: bool,
    pub achievements: bool,
    /// Rounds, kills and more from the HUD, in games where its places were measured.
    pub hud: bool,
    /// Produce [`crate::GameEvent::Ambient`]; `ReactorConfig::ambient` decides how it is shown.
    pub ambient: bool,
    /// Keep producing it outside games, from the monitor in use.
    pub ambient_always: bool,
    /// Produce it in Valorant even without `ambient`, because the agent light dims with it.
    pub valorant_scene: bool,
    pub cs2: Cs2Config,
    /// Overrides `%APPDATA%\.minecraft\logs\latest.log` for other launchers.
    pub minecraft_log: Option<PathBuf>,
    pub profiles: Vec<Profile>,
    /// Executable names the user marked as not a game. They win over profiles and known games.
    pub excluded: Vec<String>,
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            capture_hz: 10,
            vignette: true,
            achievements: true,
            hud: true,
            ambient: false,
            ambient_always: false,
            valorant_scene: false,
            cs2: Cs2Config::default(),
            minecraft_log: None,
            profiles: Vec::new(),
            excluded: Vec::new(),
        }
    }
}

impl GameConfig {
    /// Whether the user said that `exe` is not a game.
    pub fn excludes(&self, exe: &str) -> bool {
        excludes(&self.excluded, exe)
    }

    /// Whether `game` is one by name and not only because it filled the screen.
    pub fn lists(&self, game: &GameInfo) -> bool {
        game.known || own_profile(&self.profiles, &game.exe).is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cs2Config {
    pub enabled: bool,
    pub port: u16,
    /// Shared secret written to the game's cfg file; create it once with [`crate::cs2::new_token`].
    pub token: String,
}

impl Default for Cs2Config {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 38_730,
            token: String::new(),
        }
    }
}

/// A user's settings for one game, matched by executable file name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub exe: String,
    pub name: String,
    pub health: Option<HealthRegion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HealthRegion {
    pub rect: Region,
    pub kind: RegionKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RegionKind {
    Bar {
        direction: BarDirection,
        /// Fill colours. Calibration returns one; add more for bars that change colour when low.
        colors: Vec<[u8; 3]>,
        /// Measured extent of the full bar inside `rect`.
        full: f32,
        /// Colour of the empty part. When known, any vivid colour counts as fill, for bars
        /// that turn from green to yellow to red. Older settings have none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<[u8; 3]>,
    },
    Number {
        max: f32,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarDirection {
    #[default]
    LeftToRight,
    RightToLeft,
    BottomToTop,
    TopToBottom,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_json_gets_defaults_and_regions_round_trip() {
        let config: GameConfig = serde_json::from_str(r#"{"ambient":true}"#).unwrap();
        assert!(config.ambient && config.enabled && !config.ambient_always);
        assert_eq!(config.capture_hz, 10);
        assert!(config.hud && !config.valorant_scene);

        let profile = Profile {
            exe: "game.exe".into(),
            name: "Game".into(),
            health: Some(HealthRegion {
                rect: Region {
                    x: 0.1,
                    y: 0.9,
                    w: 0.2,
                    h: 0.02,
                },
                kind: RegionKind::Bar {
                    direction: BarDirection::LeftToRight,
                    colors: vec![[200, 20, 20]],
                    full: 0.98,
                    track: Some([40, 40, 40]),
                },
            }),
        };
        let json = serde_json::to_string(&profile).unwrap();
        assert_eq!(serde_json::from_str::<Profile>(&json).unwrap(), profile);
        // Settings saved before the track existed still load.
        let old = r#"{"type":"bar","direction":"left_to_right","colors":[[1,2,3]],"full":1.0}"#;
        assert!(matches!(
            serde_json::from_str::<RegionKind>(old).unwrap(),
            RegionKind::Bar { track: None, .. }
        ));
    }
}
