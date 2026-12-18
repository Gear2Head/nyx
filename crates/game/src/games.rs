use crate::config::{HealthRegion, RegionKind};
use crate::valorant;
use crate::vision::Region;

/// Which calibration to offer first for a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestedRegion {
    Bar,
    Number,
}

#[derive(Debug)]
pub struct KnownGame {
    /// Lower-case executable file names.
    pub exes: &'static [&'static str],
    /// Set when the executable is shared with other programs.
    pub title_prefix: Option<&'static str>,
    pub name: &'static str,
    /// `None` when the game has telemetry or no readable bar or number.
    pub suggested: Option<SuggestedRegion>,
    /// Calibration hint shown to the user.
    pub hint: &'static str,
    /// The health bar changes colour with health, so its empty track is learned as well.
    pub changing_bar: bool,
}

const fn game(
    exes: &'static [&'static str],
    name: &'static str,
    suggested: Option<SuggestedRegion>,
    hint: &'static str,
) -> KnownGame {
    KnownGame {
        exes,
        title_prefix: None,
        name,
        suggested,
        hint,
        changing_bar: false,
    }
}

use SuggestedRegion::{Bar, Number};

pub static KNOWN_GAMES: &[KnownGame] = &[
    game(
        &["cs2.exe"],
        "Counter-Strike 2",
        None,
        "Kalibrasyon gerekmez. CS2 bağlantısını kurup oyunu yeniden başlat.",
    ),
    game(
        &[valorant::EXE],
        "Valorant",
        Some(Number),
        "İşaretlemen gerekmez, can hazır konumdan okunur. Okunmazsa yalnızca can sayısını seç, kalkanı dışarıda bırak.",
    ),
    KnownGame {
        exes: &["javaw.exe", "java.exe"],
        title_prefix: Some("Minecraft"),
        name: "Minecraft: Java Edition",
        suggested: Some(Bar),
        hint: "Canın tamken yalnızca kalp sırasını seç.",
        changing_bar: false,
    },
    game(
        &["minecraft.windows.exe"],
        "Minecraft: Bedrock",
        Some(Bar),
        "Canın tamken yalnızca kalp sırasını seç.",
    ),
    KnownGame {
        changing_bar: true,
        ..game(
            &["robloxplayerbeta.exe"],
            "Roblox",
            Some(Bar),
            "Can barı rengi değişir ve tam canda gizlenebilir. Biraz hasar al, barın tamamını boş kısmıyla seç.",
        )
    },
    game(
        &["cyberpunk2077.exe"],
        "Cyberpunk 2077",
        Some(Bar),
        "Canın tamken can barının dolu kısmını seç.",
    ),
    game(
        &["gta5.exe", "gta5_enhanced.exe"],
        "Grand Theft Auto V",
        Some(Bar),
        "Canın tamken haritanın altındaki yeşil barı seç.",
    ),
    game(
        &["eldenring.exe"],
        "Elden Ring",
        Some(Bar),
        "Canın tamken kırmızı barı seç. Azami can artınca yeniden seç.",
    ),
    game(
        &["fortniteclient-win64-shipping.exe"],
        "Fortnite",
        Some(Number),
        "Canın 100 iken can sayısını seç, kalkanı dışarıda bırak.",
    ),
    game(
        &["r5apex.exe", "r5apex_dx12.exe"],
        "Apex Legends",
        Some(Bar),
        "Canın tamken kalkanın altındaki beyaz barı seç.",
    ),
    game(
        &["league of legends.exe"],
        "League of Legends",
        Some(Bar),
        "Canın tamken alt paneldeki yeşil barı seç.",
    ),
    game(
        &["overwatch.exe"],
        "Overwatch 2",
        Some(Number),
        "Can sayısını seç ve kahramanının azami canını gir.",
    ),
    game(
        &["tslgame.exe"],
        "PUBG: Battlegrounds",
        Some(Bar),
        "Canın tamken alttaki beyaz barı seç.",
    ),
    game(
        &["witcher3.exe"],
        "The Witcher 3",
        Some(Bar),
        "Canın tamken kırmızı barı seç.",
    ),
    game(
        &["rdr2.exe"],
        "Red Dead Redemption 2",
        None,
        "Can göstergesi yuvarlaktır. Kırmızı ekran kenarı algılaması kullanılır.",
    ),
    game(
        &["hogwartslegacy.exe"],
        "Hogwarts Legacy",
        Some(Bar),
        "Canın tamken yeşil can barını seç.",
    ),
    game(
        &["helldivers2.exe"],
        "Helldivers 2",
        Some(Bar),
        "Canın tamken can barını seç.",
    ),
];

/// Looks a game up by executable name and, for shared executables, window title.
pub fn find(exe: &str, title: &str) -> Option<&'static KnownGame> {
    let exe = exe.to_lowercase();
    KNOWN_GAMES.iter().find(|g| {
        g.exes.contains(&exe.as_str()) && g.title_prefix.is_none_or(|t| title.starts_with(t))
    })
}

/// Place of a fixed part of the Valorant HUD, given in pixels of a 1920x1080 frame: `x` from the
/// centre, the rest as usual.
///
/// The HUD keeps its distance to the centre in units of the window height, so other 16:9 sizes
/// follow. 16:10, 4:3 and ultrawide are derived the same way and have not been checked against a
/// picture.
pub(crate) fn valorant_hud(width: i32, height: i32, [x, y, w, h]: [f32; 4]) -> Option<Region> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let ratio = height as f32 / width as f32;
    let rect = Region {
        x: 0.5 + x / 1080.0 * ratio,
        y: y / 1080.0,
        w: w / 1080.0 * ratio,
        h: h / 1080.0,
    };
    rect.is_valid().then_some(rect)
}

/// Built-in place of the health number, for a game whose layout was measured. In Valorant it was
/// measured with 20 and 100 health and is centred between the shield and the frame line.
pub(crate) fn preset(exe: &str, width: i32, height: i32) -> Option<HealthRegion> {
    if exe != valorant::EXE {
        return None;
    }
    let rect = valorant_hud(width, height, [-382.0, 1002.0, 74.0, 46.0])?;
    Some(HealthRegion {
        rect,
        kind: RegionKind::Number { max: 100.0 },
    })
}

/// Whether other programs run under the same executable name, given in lower case.
pub(crate) fn is_shared(exe: &str) -> bool {
    KNOWN_GAMES
        .iter()
        .any(|g| g.title_prefix.is_some() && g.exes.contains(&exe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_exe_needs_the_game_title() {
        assert!(find("javaw.exe", "Minecraft 1.21.8 - Tek Oyuncu").is_some());
        assert!(find("javaw.exe", "NetBeans").is_none());
        assert_eq!(find("CS2.exe", "").unwrap().name, "Counter-Strike 2");
    }

    #[test]
    fn the_valorant_number_is_found_from_the_centre_and_the_height() {
        let at = |w: u32, h: u32| {
            let region = preset(valorant::EXE, w as i32, h as i32).unwrap();
            assert!(region.rect.fits_number());
            region.rect.pixels(w, h)
        };
        assert_eq!(at(1920, 1080), (578, 1002, 652, 1048));
        assert_eq!(at(3840, 2160), (1156, 2004, 1304, 2096));
        // 320 pixels wider on both sides.
        assert_eq!(at(2560, 1080), (898, 1002, 972, 1048));
        assert!(preset(valorant::EXE, 400, 1080).is_none());
        assert!(preset(valorant::EXE, 0, 0).is_none());
        assert!(preset("cs2.exe", 1920, 1080).is_none());
    }

    #[test]
    fn executables_are_lower_case_and_unique() {
        let mut exes: Vec<_> = KNOWN_GAMES.iter().flat_map(|g| g.exes).collect();
        assert!(exes.iter().all(|e| **e == e.to_lowercase()));
        let total = exes.len();
        exes.sort();
        exes.dedup();
        assert_eq!(exes.len(), total);
    }
}
