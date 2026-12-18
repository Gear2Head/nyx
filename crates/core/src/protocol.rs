//! 9-byte `7E .. EF` protocol of the Lotus Lantern controller family.
//! Evidence and confidence for every frame are recorded in docs/BLE_PROTOCOL.md.

use crate::{color::Rgb, schedule::LocalTime};

pub const SERVICE_UUID: u128 = 0x0000fff0_0000_1000_8000_00805f9b34fb;
pub const WRITE_UUID: u128 = 0x0000fff3_0000_1000_8000_00805f9b34fb;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectFamily {
    Static,
    Jump,
    CrossFade,
    Breathe,
    Strobe,
}

/// One firmware animation. `code` is `0x80` plus the picker index.
#[derive(Debug, PartialEq, Eq)]
pub struct HardwareEffect {
    pub code: u8,
    pub id: &'static str,
    pub name: &'static str,
    pub family: EffectFamily,
}

impl HardwareEffect {
    /// Strobes need a photosensitivity confirmation in the UI.
    pub fn flashes(&self) -> bool {
        self.family == EffectFamily::Strobe
    }
}

use EffectFamily::{Breathe, CrossFade, Jump, Static, Strobe};

const fn fx(
    code: u8,
    id: &'static str,
    name: &'static str,
    family: EffectFamily,
) -> HardwareEffect {
    HardwareEffect {
        code,
        id,
        name,
        family,
    }
}

pub static HARDWARE_EFFECTS: [HardwareEffect; 29] = [
    fx(0x80, "static_red", "Sabit kırmızı", Static),
    fx(0x81, "static_blue", "Sabit mavi", Static),
    fx(0x82, "static_green", "Sabit yeşil", Static),
    fx(0x83, "static_cyan", "Sabit camgöbeği", Static),
    fx(0x84, "static_yellow", "Sabit sarı", Static),
    fx(0x85, "static_purple", "Sabit mor", Static),
    fx(0x86, "static_white", "Sabit beyaz", Static),
    fx(0x87, "jump_3", "Üç renk atlama", Jump),
    fx(0x88, "jump_7", "Yedi renk atlama", Jump),
    fx(0x89, "crossfade_3", "Üç renk geçiş", CrossFade),
    fx(0x8A, "crossfade_7", "Yedi renk geçiş", CrossFade),
    fx(0x8B, "breathe_red", "Kırmızı nefes", Breathe),
    fx(0x8C, "breathe_green", "Yeşil nefes", Breathe),
    fx(0x8D, "breathe_blue", "Mavi nefes", Breathe),
    fx(0x8E, "breathe_yellow", "Sarı nefes", Breathe),
    fx(0x8F, "breathe_cyan", "Camgöbeği nefes", Breathe),
    fx(0x90, "breathe_purple", "Mor nefes", Breathe),
    fx(0x91, "breathe_white", "Beyaz nefes", Breathe),
    fx(0x92, "cross_red_green", "Kırmızı–yeşil geçiş", CrossFade),
    fx(0x93, "cross_red_blue", "Kırmızı–mavi geçiş", CrossFade),
    fx(0x94, "cross_green_blue", "Yeşil–mavi geçiş", CrossFade),
    fx(0x95, "strobe_7", "Yedi renk çakar", Strobe),
    fx(0x96, "strobe_red", "Kırmızı çakar", Strobe),
    fx(0x97, "strobe_green", "Yeşil çakar", Strobe),
    fx(0x98, "strobe_blue", "Mavi çakar", Strobe),
    fx(0x99, "strobe_yellow", "Sarı çakar", Strobe),
    fx(0x9A, "strobe_cyan", "Camgöbeği çakar", Strobe),
    fx(0x9B, "strobe_purple", "Mor çakar", Strobe),
    fx(0x9C, "strobe_white", "Beyaz çakar", Strobe),
];

pub fn effect_by_id(id: &str) -> Option<&'static HardwareEffect> {
    HARDWARE_EFFECTS.iter().find(|e| e.id == id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameMatch {
    Supported,
    /// `ELK-*` devices use a cipher and are shown as unsupported.
    Encrypted,
    Unknown,
}

pub fn match_name(name: &str) -> NameMatch {
    if name.contains("ELK-*") {
        return NameMatch::Encrypted;
    }
    let known = ["ELK-", "ELK~", "LED LIGHT STRIP", "XSL-"];
    if known.iter().any(|p| name.starts_with(p)) {
        NameMatch::Supported
    } else {
        NameMatch::Unknown
    }
}

/// Whether an unrecognised name is still worth listing in scan results.
pub fn looks_like_light(name: &str) -> bool {
    let name = name.to_uppercase();
    ["LED", "LIGHT", "BLEDO", "MELK"]
        .iter()
        .any(|p| name.contains(p))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicEq {
    Classic,
    Soft,
    Dynamic,
    Disco,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameKind {
    Power,
    Color,
    ColorStream,
    Brightness,
    Speed,
    Effect,
    MicPower,
    MicSensitivity,
    MicEq,
    PinOrder,
    Clock,
    Timer,
}

/// An encoded command. Only the constructors below can build one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub(crate) kind: FrameKind,
    bytes: [u8; 9],
}

impl Frame {
    fn new(kind: FrameKind, b: [u8; 7]) -> Self {
        let bytes = [0x7E, b[0], b[1], b[2], b[3], b[4], b[5], b[6], 0xEF];
        Frame { kind, bytes }
    }

    fn level(kind: FrameKind, command: u8, value: u8) -> Self {
        Self::new(kind, [0x04, command, value, 0xFF, 0xFF, 0xFF, 0x00])
    }

    pub fn bytes(&self) -> &[u8; 9] {
        &self.bytes
    }

    /// The channels of a colour frame.
    pub(crate) fn rgb(&self) -> [u8; 3] {
        [self.bytes[4], self.bytes[5], self.bytes[6]]
    }

    pub(crate) fn with_rgb(mut self, color: [u8; 3]) -> Self {
        self.bytes[4..7].copy_from_slice(&color);
        self
    }

    /// The level of a brightness or speed frame.
    pub(crate) fn value(&self) -> u8 {
        self.bytes[3]
    }

    pub fn power(on: bool) -> Self {
        let v = on.into();
        Self::new(FrameKind::Power, [0x04, 0x04, v, 0x00, v, 0xFF, 0x00])
    }

    pub fn color(c: Rgb) -> Self {
        Self::new(FrameKind::Color, [0x07, 0x05, 0x03, c.r, c.g, c.b, 0x10])
    }

    pub fn color_stream(c: Rgb) -> Self {
        let b = [0x07, 0x05, 0x03, c.r, c.g, c.b, 0x20];
        Self::new(FrameKind::ColorStream, b)
    }

    pub fn brightness(percent: u8) -> Self {
        Self::level(FrameKind::Brightness, 0x01, percent.min(100))
    }

    pub fn speed(percent: u8) -> Self {
        Self::level(FrameKind::Speed, 0x02, percent.min(100))
    }

    pub fn effect(effect: &HardwareEffect) -> Self {
        let b = [0x05, 0x03, effect.code, 0x03, 0xFF, 0xFF, 0x00];
        Self::new(FrameKind::Effect, b)
    }

    pub fn mic_enabled(on: bool) -> Self {
        Self::level(FrameKind::MicPower, 0x07, on.into())
    }

    pub fn mic_sensitivity(percent: u8) -> Self {
        Self::level(FrameKind::MicSensitivity, 0x06, percent.min(100))
    }

    pub fn mic_eq(eq: MicEq) -> Self {
        let b = [0x05, 0x03, 0x80 + eq as u8, 0x04, 0xFF, 0xFF, 0x00];
        Self::new(FrameKind::MicEq, b)
    }

    /// Stored on the controller across power loss. `None` unless `pins` permutes 1, 2, 3.
    pub fn pin_order(pins: [u8; 3]) -> Option<Self> {
        let mut sorted = pins;
        sorted.sort_unstable();
        let b = [0x06, 0x81, pins[0], pins[1], pins[2], 0xFF, 0x00];
        (sorted == [1, 2, 3]).then(|| Self::new(FrameKind::PinOrder, b))
    }

    pub fn clock(now: LocalTime) -> Self {
        let (h, m, s) = now.hms();
        let b = [0x07, 0x83, h, m, s, 1 << now.weekday(), 0xFF];
        Self::new(FrameKind::Clock, b)
    }

    /// Controller-side timer. Mask bit 0 is Monday. `None` when a value is out of range.
    pub fn timer(hour: u8, minute: u8, turn_on: bool, weekday_mask: u8) -> Option<Self> {
        let b = [0x08, 0x82, hour, minute, 0, turn_on.into(), weekday_mask];
        let valid = hour < 24 && minute < 60 && (1..=0x7F).contains(&weekday_mask);
        valid.then(|| Self::new(FrameKind::Timer, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb;

    fn hex(f: Frame) -> String {
        f.bytes.map(|b| format!("{b:02X}")).join(" ")
    }

    #[test]
    fn frames_match_the_documented_bytes() {
        let fade = effect_by_id("crossfade_7").unwrap();
        let now = LocalTime::new(2026, 10, 30, 14, 5, 9);
        let pins = Frame::pin_order([2, 1, 3]).unwrap();
        let timer = Frame::timer(22, 30, false, 0x7F).unwrap();
        for (frame, expected) in [
            (Frame::power(true), "7E 04 04 01 00 01 FF 00 EF"),
            (Frame::power(false), "7E 04 04 00 00 00 FF 00 EF"),
            (
                Frame::color(rgb(255, 160, 70)),
                "7E 07 05 03 FF A0 46 10 EF",
            ),
            (
                Frame::color_stream(rgb(1, 2, 3)),
                "7E 07 05 03 01 02 03 20 EF",
            ),
            (Frame::brightness(30), "7E 04 01 1E FF FF FF 00 EF"),
            (Frame::brightness(250), "7E 04 01 64 FF FF FF 00 EF"),
            (Frame::speed(50), "7E 04 02 32 FF FF FF 00 EF"),
            (Frame::effect(fade), "7E 05 03 8A 03 FF FF 00 EF"),
            (Frame::mic_enabled(true), "7E 04 07 01 FF FF FF 00 EF"),
            (Frame::mic_sensitivity(80), "7E 04 06 50 FF FF FF 00 EF"),
            (Frame::mic_eq(MicEq::Disco), "7E 05 03 83 04 FF FF 00 EF"),
            (pins, "7E 06 81 02 01 03 FF 00 EF"),
            (Frame::clock(now), "7E 07 83 0E 05 09 10 FF EF"),
            (timer, "7E 08 82 16 1E 00 00 7F EF"),
        ] {
            assert_eq!(hex(frame), expected);
        }
    }

    #[test]
    fn invalid_pins_and_timers_are_rejected() {
        assert!(Frame::pin_order([1, 1, 3]).is_none());
        assert!(Frame::pin_order([0, 2, 3]).is_none());
        assert!(Frame::timer(24, 0, true, 1).is_none());
        assert!(Frame::timer(1, 60, true, 1).is_none());
        assert!(Frame::timer(1, 0, true, 0).is_none());
        assert!(Frame::timer(1, 0, true, 0x80).is_none());
    }

    #[test]
    fn effect_table_is_contiguous_with_unique_ids() {
        for (i, e) in HARDWARE_EFFECTS.iter().enumerate() {
            assert_eq!(usize::from(e.code), 0x80 + i);
            assert_eq!(effect_by_id(e.id), Some(e));
        }
    }

    #[test]
    fn names_are_classified() {
        for name in ["ELK-BLEDOM", "LED LIGHT STRIP 2", "XSL-12"] {
            assert_eq!(match_name(name), NameMatch::Supported);
        }
        assert_eq!(match_name("ELK-*ABC"), NameMatch::Encrypted);
        assert_eq!(match_name("LEDBLE-1"), NameMatch::Unknown);
        assert!(looks_like_light("LEDBLE-1"));
        assert!(!looks_like_light("Galaxy Buds"));
    }
}
