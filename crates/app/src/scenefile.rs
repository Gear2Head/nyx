//! Scene files: all saved scenes as one JSON document, and the careful way back in.

use lantern_core::{
    action::{GradientStyle, LightAction, Scene},
    protocol::EffectFamily,
    store::MAX_SCENES,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::new_id;

pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const MAX_FILE_SCENES: usize = 200;
const VERSION: u64 = 1;

pub fn export(scenes: &[Scene]) -> String {
    json!({ "version": VERSION, "scenes": scenes }).to_string()
}

#[derive(Deserialize)]
struct File {
    version: u64,
    scenes: Vec<Value>,
}

/// The valid scenes of a file and how many entries were not.
pub fn parse(bytes: &[u8]) -> Result<(Vec<Scene>, usize), &'static str> {
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("Dosya 1 MB'tan büyük. Yalnızca Lantern'in dışa aktardığı bir dosya seç.");
    }
    let file: File = serde_json::from_slice(bytes)
        .map_err(|_| "Dosya okunamadı. Lantern'in dışa aktardığı bir dosya seç.")?;
    if file.version != VERSION {
        return Err("Dosya sürümü desteklenmiyor. Lantern'in güncel sürümüyle yeniden dışa aktar.");
    }
    if file.scenes.len() > MAX_FILE_SCENES {
        return Err("Dosyada 200'den fazla sahne var. Daha küçük bir dosya seç.");
    }
    let total = file.scenes.len();
    let valid: Vec<Scene> = file
        .scenes
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Scene>(v).ok())
        .filter(|s| s.validate().is_ok())
        .collect();
    let skipped = total - valid.len();
    Ok((valid, skipped))
}

/// True when any action flashes quickly.
pub fn flashes(actions: &[LightAction]) -> bool {
    actions.iter().any(|a| match a {
        LightAction::Effect { effect, .. } => effect.family == EffectFamily::Strobe,
        LightAction::Gradient { style, .. } => *style == GradientStyle::Strobe,
        _ => false,
    })
}

/// Drops control characters and text-direction overrides that could disguise a name.
fn clean(name: &str) -> String {
    let spoof =
        |c: char| c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    name.chars()
        .filter(|c| !spoof(*c))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `name` plus `suffix`, with the name cut at a character boundary to stay within 256 bytes.
fn with_suffix(name: &str, suffix: &str) -> String {
    let mut end = name.len().min(256 - suffix.len());
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", &name[..end])
}

/// What `merge` did.
#[derive(Debug, Default, PartialEq)]
pub struct Merged {
    pub added: usize,
    /// Added scenes that flash.
    pub flashing: usize,
    /// The scene limit stopped the import.
    pub full: bool,
}

/// Adds `incoming` after `existing` with fresh ids and unused names. Existing scenes are
/// never touched.
pub fn merge(existing: &mut Vec<Scene>, incoming: Vec<Scene>) -> Merged {
    let base = new_id();
    let mut out = Merged::default();
    for (i, mut scene) in incoming.into_iter().enumerate() {
        if existing.len() >= MAX_SCENES {
            out.full = true;
            break;
        }
        let name = clean(&scene.name);
        let taken = |n: &str| existing.iter().any(|s| s.name == n);
        let mut unique = with_suffix(&name, "");
        let mut n = 2;
        while taken(&unique) {
            unique = with_suffix(&name, &format!(" ({n})"));
            n += 1;
        }
        scene.name = unique;
        scene.id = format!("{base}_{i}");
        if scene.validate().is_ok() {
            out.flashing += usize::from(flashes(&scene.actions));
            existing.push(scene);
            out.added += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lantern_core::{action::LightAction, color::rgb};

    fn scene(id: &str, name: &str) -> Scene {
        Scene {
            id: id.into(),
            name: name.into(),
            actions: vec![LightAction::Color {
                color: rgb(255, 0, 0),
            }],
        }
    }

    #[test]
    fn round_trip() {
        let scenes = vec![scene("a", "Bir"), scene("b", "İki")];
        let (back, skipped) = parse(export(&scenes).as_bytes()).unwrap();
        assert_eq!((back, skipped), (scenes, 0));
    }

    #[test]
    fn oversized_or_broken_file_is_rejected() {
        let big = vec![b' '; MAX_FILE_BYTES as usize + 1];
        assert!(parse(&big).is_err());
        assert!(parse(b"not json").is_err());
        assert!(parse(br#"{"version":2,"scenes":[]}"#).is_err());
        let many = vec![scene("a", "x"); MAX_FILE_SCENES + 1];
        assert!(parse(export(&many).as_bytes()).is_err());
    }

    #[test]
    fn invalid_scenes_are_skipped() {
        let file = r##"{"version":1,"scenes":[
            {"id":"a","name":"Iyi","actions":[{"type":"color","color":"#FF0000"}]},
            {"id":"b","name":"","actions":[{"type":"color","color":"#FF0000"}]},
            {"id":"c","name":"Bos","actions":[]},
            {"nonsense":true}]}"##;
        let (valid, skipped) = parse(file.as_bytes()).unwrap();
        assert_eq!((valid.len(), skipped), (1, 3));
    }

    #[test]
    fn merge_renames_and_gives_unique_ids() {
        let mut have = vec![scene("keep", "Odak")];
        let merged = merge(
            &mut have,
            vec![scene("keep", "Odak"), scene("keep", "Odak")],
        );
        assert_eq!(merged.added, 2);
        let names: Vec<_> = have.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Odak", "Odak (2)", "Odak (3)"]);
        let mut ids: Vec<_> = have.iter().map(|s| s.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 3);
        assert_eq!(have[0].id, "keep");
    }

    #[test]
    fn merge_stops_at_the_store_limit() {
        let mut have: Vec<Scene> = (0..MAX_SCENES - 1)
            .map(|i| scene(&format!("{i}"), &format!("s{i}")))
            .collect();
        let merged = merge(&mut have, vec![scene("x", "a"), scene("y", "b")]);
        assert_eq!((merged.added, merged.full), (1, true));
        assert_eq!(have.len(), MAX_SCENES);
    }

    #[test]
    fn long_colliding_name_is_shortened_not_dropped() {
        let long = "ş".repeat(128);
        let mut have = vec![scene("keep", &long)];
        assert_eq!(merge(&mut have, vec![scene("x", &long)]).added, 1);
        assert!(have[1].name.len() <= 256 && have[1].name.ends_with(" (2)"));
    }

    #[test]
    fn spoofing_characters_are_stripped() {
        let mut have = Vec::new();
        merge(&mut have, vec![scene("x", "Sakin\u{202e}\u{7}")]);
        assert_eq!(have[0].name, "Sakin");
    }

    #[test]
    fn strobes_are_counted() {
        use lantern_core::protocol::HARDWARE_EFFECTS;
        let strobe = HARDWARE_EFFECTS
            .iter()
            .find(|e| e.family == EffectFamily::Strobe)
            .unwrap();
        let mut flashing = scene("x", "Cakar");
        flashing.actions = vec![LightAction::Effect {
            effect: strobe,
            speed: 50,
        }];
        assert!(flashes(&flashing.actions));
        assert!(!flashes(&scene("y", "Sakin").actions));
        let mut have = Vec::new();
        let merged = merge(&mut have, vec![flashing, scene("y", "Sakin")]);
        assert_eq!((merged.added, merged.flashing), (2, 1));
    }
}
