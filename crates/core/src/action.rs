use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    color::{Rgb, kelvin_to_rgb, rgb},
    protocol::{HardwareEffect, effect_by_id},
};

pub const MAX_ACTIONS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GradientStyle {
    Loop,
    Breathe,
    Candle,
    Fire,
    Ocean,
    Storm,
    Zen,
    Rainbow,
    Pulse,
    Strobe,
    Aurora,
    Plasma,
    Twinkle,
}

/// The only command vocabulary for the UI, scenes and schedules.
///
/// Deserialising validates. Values built in code are checked with [`LightAction::validate`],
/// which the engine calls before applying anything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    remote = "Self"
)]
pub enum LightAction {
    Power {
        on: bool,
    },
    Color {
        color: Rgb,
    },
    White {
        kelvin: u16,
    },
    Brightness {
        percent: u8,
    },
    Effect {
        #[serde(serialize_with = "write_effect", deserialize_with = "read_effect")]
        effect: &'static HardwareEffect,
        speed: u8,
    },
    /// Multi-colour animation streamed from this app, for palettes the firmware cannot play.
    Gradient {
        colors: Vec<Rgb>,
        period_seconds: u16,
        style: GradientStyle,
    },
    /// Slow ramp to a colour and brightness, for sunrise-style routines.
    Fade {
        color: Rgb,
        brightness: u8,
        seconds: u16,
    },
}

fn write_effect<S: Serializer>(e: &&'static HardwareEffect, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(e.id)
}

fn read_effect<'de, D: Deserializer<'de>>(d: D) -> Result<&'static HardwareEffect, D::Error> {
    let id = String::deserialize(d)?;
    effect_by_id(&id).ok_or_else(|| de::Error::custom("unsupported effect"))
}

// `remote = "Self"` turns the derives into inherent functions so validation can wrap them.
impl Serialize for LightAction {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, s)
    }
}

impl<'de> Deserialize<'de> for LightAction {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let action = Self::deserialize(d)?;
        action.validate().map_err(de::Error::custom)?;
        Ok(action)
    }
}

impl LightAction {
    pub fn validate(&self) -> Result<(), &'static str> {
        let (ok, message) = match self {
            Self::Power { .. } | Self::Color { .. } => return Ok(()),
            Self::White { kelvin } => (
                (1800..=6500).contains(kelvin),
                "kelvin must be between 1800 and 6500",
            ),
            Self::Brightness { percent } => (*percent <= 100, "percent must be between 0 and 100"),
            Self::Effect { speed, .. } => (*speed <= 100, "speed must be between 0 and 100"),
            Self::Gradient {
                colors,
                period_seconds,
                ..
            } => (
                (1..=8).contains(&colors.len()) && (1..=600).contains(period_seconds),
                "a gradient needs 1 to 8 colours and a period of 1 to 600 seconds",
            ),
            Self::Fade {
                brightness,
                seconds,
                ..
            } => (
                *brightness <= 100 && (1..=7200).contains(seconds),
                "a fade needs brightness 0 to 100 and 1 to 7200 seconds",
            ),
        };
        if ok { Ok(()) } else { Err(message) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub id: String,
    pub name: String,
    pub actions: Vec<LightAction>,
}

impl Scene {
    pub fn validate(&self) -> Result<(), &'static str> {
        check_labels(&self.id, &self.name)?;
        check_actions(&self.actions)
    }

    /// Colours that represent the scene in a picker.
    pub fn palette(&self) -> Vec<Rgb> {
        let mut out = Vec::new();
        for action in &self.actions {
            match action {
                LightAction::Color { color } | LightAction::Fade { color, .. } => out.push(*color),
                LightAction::White { kelvin } => out.push(kelvin_to_rgb(*kelvin)),
                LightAction::Gradient { colors, .. } => out.extend(colors),
                LightAction::Effect { effect, .. } => out.push(effect_swatch(effect)),
                LightAction::Power { .. } | LightAction::Brightness { .. } => {}
            }
        }
        out
    }
}

pub(crate) fn check_labels(id: &str, name: &str) -> Result<(), &'static str> {
    if id.is_empty() || id.len() > 128 {
        return Err("id must be 1 to 128 bytes");
    }
    if name.trim().is_empty() || name.len() > 256 {
        return Err("name must be 1 to 256 bytes");
    }
    Ok(())
}

pub(crate) fn check_actions(actions: &[LightAction]) -> Result<(), &'static str> {
    if !(1..=MAX_ACTIONS).contains(&actions.len()) {
        return Err("1 to 32 actions are required");
    }
    actions.iter().try_for_each(LightAction::validate)
}

/// Representative colour of a firmware effect.
pub fn effect_swatch(effect: &HardwareEffect) -> Rgb {
    [
        ("red", rgb(255, 40, 40)),
        ("green", rgb(40, 220, 90)),
        ("blue", rgb(50, 110, 255)),
        ("cyan", rgb(40, 220, 230)),
        ("yellow", rgb(250, 210, 40)),
        ("purple", rgb(170, 60, 240)),
        ("white", rgb(240, 240, 240)),
    ]
    .into_iter()
    .find(|(key, _)| effect.id.contains(key))
    .map_or(rgb(190, 120, 255), |(_, color)| color)
}

/// Scenes a new installation starts with, in the stored JSON shape.
pub(crate) const PRESET_SCENES: &str = r##"[
{"id":"preset_relax","name":"Rahatla","actions":[
 {"type":"gradient","colors":["#FF9D5C","#C96A3D"],"periodSeconds":40,"style":"breathe"},
 {"type":"brightness","percent":35}]},
{"id":"preset_focus","name":"Odak","actions":[
 {"type":"color","color":"#DDEBFF"},
 {"type":"brightness","percent":90}]},
{"id":"preset_film","name":"Film gecesi","actions":[
 {"type":"gradient","colors":["#1A1033","#2A1A55"],"periodSeconds":60,"style":"loop"},
 {"type":"brightness","percent":15}]},
{"id":"preset_party","name":"Parti","actions":[
 {"type":"gradient","colors":["#FF0080","#FFD500","#00E1FF","#7CFF00"],"periodSeconds":5,"style":"loop"},
 {"type":"brightness","percent":100}]},
{"id":"preset_sunset","name":"Gün batımı","actions":[
 {"type":"gradient","colors":["#FF5E3A","#FF9A3D","#D6336C"],"periodSeconds":45,"style":"loop"},
 {"type":"brightness","percent":60}]},
{"id":"preset_ocean","name":"Okyanus","actions":[
 {"type":"gradient","colors":["#043C7A","#0A84C6","#16D2C8"],"periodSeconds":30,"style":"loop"},
 {"type":"brightness","percent":55}]},
{"id":"preset_aurora","name":"Kuzey ışıkları","actions":[
 {"type":"gradient","colors":["#0FD99A","#1B7BFF","#9B3DFF"],"periodSeconds":35,"style":"loop"},
 {"type":"brightness","percent":55}]},
{"id":"preset_cyberpunk","name":"Cyberpunk","actions":[
 {"type":"gradient","colors":["#FF0A78","#6A00FF","#00E5FF"],"periodSeconds":14,"style":"loop"},
 {"type":"brightness","percent":80}]}
]"##;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, from_str, from_value, json, to_value};

    #[test]
    fn valid_actions_round_trip_in_the_old_shape() {
        for j in [
            json!({"type": "power", "on": true}),
            json!({"type": "color", "color": "#010203"}),
            json!({"type": "white", "kelvin": 2700}),
            json!({"type": "brightness", "percent": 55}),
            json!({"type": "effect", "effect": "jump_7", "speed": 40}),
            json!({"type": "gradient", "colors": ["#010101", "#020202"], "periodSeconds": 20,
                   "style": "breathe"}),
            json!({"type": "fade", "color": "#050505", "brightness": 60, "seconds": 120}),
        ] {
            let action: LightAction = from_value(j.clone()).unwrap();
            assert_eq!(to_value(&action).unwrap(), j);
        }
    }

    #[test]
    fn invalid_actions_are_rejected() {
        let gradient = |colors: &[&str], period: u32, style: &str| json!({"type": "gradient", "colors": colors, "periodSeconds": period, "style": style});
        for bad in [
            json!("power"),
            json!({"type": "gatt", "hex": "7E"}),
            json!({"type": "raw", "bytes": [126, 0, 239]}),
            json!({"type": "power"}),
            json!({"type": "power", "on": "yes"}),
            json!({"type": "color", "color": "red"}),
            json!({"type": "brightness", "percent": 101}),
            json!({"type": "brightness", "percent": -1}),
            json!({"type": "brightness", "percent": 3.5}),
            json!({"type": "white", "kelvin": 100}),
            json!({"type": "effect", "effect": "rainbow_chase", "speed": 10}),
            json!({"type": "effect", "effect": "jump_3", "speed": 500}),
            gradient(&[], 5, "loop"),
            gradient(&["#000000"; 9], 5, "loop"),
            gradient(&["#000000"], 0, "loop"),
            gradient(&["#000000"], 5, "x"),
            json!({"type": "fade", "color": "#000000", "brightness": 1, "seconds": 0}),
            Value::Null,
        ] {
            assert!(from_value::<LightAction>(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn presets_are_valid_and_have_a_palette() {
        let scenes: Vec<Scene> = from_str(PRESET_SCENES).unwrap();
        assert_eq!(scenes.len(), 8);
        for scene in scenes {
            scene.validate().unwrap();
            assert!(!scene.palette().is_empty());
        }
    }
}
