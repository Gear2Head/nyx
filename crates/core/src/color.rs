use serde::{Deserialize, Serialize};

/// Serialised as `#RRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

pub const fn rgb(r: u8, g: u8, b: u8) -> Rgb {
    Rgb { r, g, b }
}

impl From<[u8; 3]> for Rgb {
    fn from([r, g, b]: [u8; 3]) -> Self {
        rgb(r, g, b)
    }
}

impl From<Rgb> for [u8; 3] {
    fn from(c: Rgb) -> Self {
        [c.r, c.g, c.b]
    }
}

impl From<Rgb> for String {
    fn from(c: Rgb) -> Self {
        c.hex()
    }
}

impl TryFrom<String> for Rgb {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Rgb::parse_hex(&text).ok_or("invalid colour")
    }
}

impl Rgb {
    /// Accepts `#RRGGBB` and `#RGB`, with or without the hash.
    pub fn parse_hex(text: &str) -> Option<Rgb> {
        let text = text.trim();
        let text = text.strip_prefix('#').unwrap_or(text);
        if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(text, 16).ok()?;
        match text.len() {
            3 => {
                let double = |shift: u32| ((v >> shift) & 0xF) as u8 * 0x11;
                Some(rgb(double(8), double(4), double(0)))
            }
            6 => Some(rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)),
            _ => None,
        }
    }

    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn to_hsv(self) -> Hsv {
        let [r, g, b] = [self.r, self.g, self.b].map(|c| f64::from(c) / 255.0);
        let max = r.max(g).max(b);
        let d = max - r.min(g).min(b);
        let h = if d == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        let s = if max == 0.0 { 0.0 } else { d / max };
        Hsv { h, s, v: max }
    }

    pub fn lerp(self, other: Rgb, t: f64) -> Rgb {
        let k = t.clamp(0.0, 1.0);
        let m = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * k).round() as u8;
        rgb(m(self.r, other.r), m(self.g, other.g), m(self.b, other.b))
    }

    pub fn scaled(self, k: f64) -> Rgb {
        rgb(0, 0, 0).lerp(self, k)
    }
}

/// Hue in degrees, saturation and value in 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsv {
    pub h: f64,
    pub s: f64,
    pub v: f64,
}

impl Hsv {
    pub fn to_rgb(self) -> Rgb {
        let hue = self.h.rem_euclid(360.0);
        let v = self.v.clamp(0.0, 1.0);
        let c = v * self.s.clamp(0.0, 1.0);
        let x = c * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
        let (r, g, b) = match hue {
            h if h < 60.0 => (c, x, 0.0),
            h if h < 120.0 => (x, c, 0.0),
            h if h < 180.0 => (0.0, c, x),
            h if h < 240.0 => (0.0, x, c),
            h if h < 300.0 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let q = |f: f64| ((f + v - c) * 255.0).round() as u8;
        rgb(q(r), q(g), q(b))
    }
}

/// Black-body approximation, valid for roughly 1000 K to 12000 K.
pub fn kelvin_to_rgb(kelvin: u16) -> Rgb {
    let t = f64::from(kelvin.clamp(1000, 12000)) / 100.0;
    let (r, g, b) = if t <= 66.0 {
        let b = if t <= 19.0 {
            0.0
        } else {
            138.5177312231 * (t - 10.0).ln() - 305.0447927307
        };
        (255.0, 99.4708025861 * t.ln() - 161.1195681661, b)
    } else {
        (
            329.698727446 * (t - 60.0).powf(-0.1332047592),
            288.1221695283 * (t - 60.0).powf(-0.0755148492),
            255.0,
        )
    };
    // Float to int casts saturate, which is the clamp needed here.
    rgb(r.round() as u8, g.round() as u8, b.round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing() {
        for text in ["#FF8800", "ff8800", "#f80"] {
            assert_eq!(Rgb::parse_hex(text), Some(rgb(255, 136, 0)));
        }
        for text in ["#GG0000", "12345", "", "+12345", "şşş"] {
            assert_eq!(Rgb::parse_hex(text), None);
        }
        assert_eq!(rgb(255, 136, 0).hex(), "#FF8800");
    }

    #[test]
    fn hsv_round_trips_across_the_cube() {
        for r in (0..=255).step_by(51) {
            for g in (0..=255).step_by(51) {
                for b in (0..=255).step_by(51) {
                    let c = rgb(r, g, b);
                    assert_eq!(c.to_hsv().to_rgb(), c);
                }
            }
        }
        let hsv = |h, s, v| Hsv { h, s, v }.to_rgb();
        assert_eq!(hsv(120.0, 1.0, 1.0), rgb(0, 255, 0));
        assert_eq!(hsv(360.0, 1.0, 1.0), rgb(255, 0, 0));
        assert_eq!(hsv(0.0, 0.0, 0.5), rgb(128, 128, 128));
    }

    #[test]
    fn lerp_and_scale_stay_in_range() {
        let b = rgb(200, 100, 50);
        assert_eq!(rgb(0, 0, 0).lerp(b, 0.5), rgb(100, 50, 25));
        assert_eq!(rgb(0, 0, 0).lerp(b, 2.0), b);
        assert_eq!(b.scaled(-1.0), rgb(0, 0, 0));
    }

    #[test]
    fn temperature_runs_warm_to_cool() {
        let [warm, neutral, cool] = [2000, 6500, 10000].map(kelvin_to_rgb);
        assert!(warm.r == 255 && warm.b < warm.g);
        assert!(neutral.r > 240 && neutral.b > 240);
        assert!(cool.b == 255 && cool.r < 255);
    }
}
