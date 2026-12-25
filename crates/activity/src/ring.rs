//! What the hotkey's action wheel offers. In a game it holds only what works without leaving
//! the game; on the desktop it also holds what opens a window or reads the screen.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    PlayPause,
    Next,
    Previous,
    VolumeUp,
    VolumeDown,
    GameLight,
    MusicLight,
    LightOff,
    CommandBar,
    FindText,
    ReadQr,
}

/// The wheel's slots, clockwise from the top.
pub fn ring(game: bool) -> [Slot; 8] {
    use Slot::*;
    if game {
        [
            PlayPause, Next, VolumeUp, GameLight, LightOff, MusicLight, VolumeDown, Previous,
        ]
    } else {
        [
            PlayPause, Next, VolumeUp, FindText, CommandBar, ReadQr, VolumeDown, Previous,
        ]
    }
}

pub fn label(slot: Slot) -> &'static str {
    match slot {
        Slot::PlayPause => "Oynat / Durdur",
        Slot::Next => "Sonraki",
        Slot::Previous => "Önceki",
        Slot::VolumeUp => "Ses +",
        Slot::VolumeDown => "Ses −",
        Slot::GameLight => "Oyun ışığı",
        Slot::MusicLight => "Müzik ışığı",
        Slot::LightOff => "Işık modları kapalı",
        Slot::CommandBar => "Nyx'e yaz",
        Slot::FindText => "Yazı bul",
        Slot::ReadQr => "QR oku",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_has_no_slot_twice_and_a_game_keeps_its_screen() {
        for game in [true, false] {
            let slots = ring(game);
            for (i, slot) in slots.iter().enumerate() {
                assert!(!slots[i + 1..].contains(slot), "{slot:?}");
            }
        }
        for slot in [Slot::CommandBar, Slot::FindText, Slot::ReadQr] {
            assert!(!ring(true).contains(&slot));
        }
    }
}
