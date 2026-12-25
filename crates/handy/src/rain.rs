//! When to warn of rain: shortly before it, once for each spell of it.

/// Percent from which rain is expected.
const LIKELY: u8 = 60;
/// How far ahead a warning looks, in minutes.
const SOON: u32 = 60;

/// The coming hours at the user's place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ahead {
    /// It rains or snows already.
    pub falling: bool,
    /// Minutes until an hour starts (0 for the running one) and its chance in percent.
    pub hours: Vec<(u32, u8)>,
}

/// Whether the spell of rain at hand was told already.
#[derive(Debug, Default)]
pub struct Warned(bool);

impl Warned {
    /// The warning owed for `ahead`, if any. It counts as told only once [`Warned::told`] says so,
    /// so one that could not be given is asked for again.
    pub fn owed(&mut self, ahead: &Ahead) -> Option<String> {
        let next = ahead
            .hours
            .iter()
            .find(|(minutes, chance)| *minutes <= SOON && *chance >= LIKELY);
        if ahead.falling {
            // It is there to see.
            self.0 = true;
            return None;
        }
        let Some(&(minutes, chance)) = next else {
            self.0 = false;
            return None;
        };
        (!self.0).then(|| match minutes {
            0 => format!("Bu saat içinde yağış bekleniyor, yüzde {chance}. Şemsiyeni unutma."),
            m => format!("{m} dakika sonra yağış bekleniyor, yüzde {chance}. Şemsiyeni unutma."),
        })
    }

    pub fn told(&mut self) {
        self.0 = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ahead(falling: bool, hours: &[(u32, u8)]) -> Ahead {
        Ahead {
            falling,
            hours: hours.to_vec(),
        }
    }

    #[test]
    fn rain_is_told_once_shortly_before_and_again_only_after_a_dry_spell() {
        let mut warned = Warned::default();
        assert_eq!(
            warned.owed(&ahead(false, &[(0, 10), (90, 95)])),
            None,
            "too far"
        );
        let soon = ahead(false, &[(0, 10), (25, 70)]);
        let line = warned.owed(&soon).unwrap();
        assert!(
            line.starts_with("25 dakika sonra yağış bekleniyor, yüzde 70."),
            "{line}"
        );
        assert!(warned.owed(&soon).is_some(), "not given yet");
        warned.told();
        assert_eq!(warned.owed(&soon), None);
        assert_eq!(warned.owed(&ahead(true, &[(0, 90)])), None);
        assert_eq!(warned.owed(&ahead(false, &[(0, 20)])), None);
        assert!(
            warned
                .owed(&ahead(false, &[(0, 80)]))
                .unwrap()
                .starts_with("Bu saat")
        );
    }

    #[test]
    fn rain_already_falling_is_no_news() {
        let mut warned = Warned::default();
        assert_eq!(warned.owed(&ahead(true, &[(30, 90)])), None);
        assert_eq!(
            warned.owed(&ahead(false, &[(30, 90)])),
            None,
            "the same spell"
        );
    }
}
