//! The mascot's care game. Using Nyx earns treats; feeding and playing spend them.

use serde::{Deserialize, Serialize};

/// Points the two needs lose in an hour.
const DECAY_PER_HOUR: u64 = 4;
/// Uses of Nyx that earn one treat.
const USES_PER_TREAT: u64 = 5;
/// Treats given before anything was used.
const WELCOME: u64 = 3;
const HOUR: u64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Care {
    /// Fullness and joy, 0 to 100, as of `seen`.
    pub full: u8,
    pub joy: u8,
    /// Unix seconds the needs were last brought up to date.
    seen: u64,
    spent: u64,
    /// Experience earned by care.
    pub xp: u64,
    petted: u64,
}

impl Default for Care {
    fn default() -> Self {
        Care {
            full: 80,
            joy: 80,
            seen: 0,
            spent: 0,
            xp: 0,
            petted: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deed {
    Feed,
    Play,
    Pet,
}

impl Care {
    /// Lets the hours since the last look pass; a clock that went back changes nothing.
    pub fn pass(&mut self, now: u64) {
        if self.seen == 0 || now < self.seen {
            self.seen = now;
            return;
        }
        let hours = (now - self.seen) / HOUR;
        let lost = (hours * DECAY_PER_HOUR).min(100) as u8;
        self.full = self.full.saturating_sub(lost);
        self.joy = self.joy.saturating_sub(lost);
        self.seen += hours * HOUR;
    }

    pub fn treats(&self, uses: u64) -> u64 {
        (WELCOME + uses / USES_PER_TREAT).saturating_sub(self.spent)
    }

    /// Does `deed`, or says why not.
    pub fn act(&mut self, deed: Deed, uses: u64, now: u64) -> Result<(), &'static str> {
        self.pass(now);
        match deed {
            Deed::Feed | Deed::Play => {
                if self.treats(uses) == 0 {
                    return Err("Ödül kalmadı: Nyx'i kullandıkça yenisi gelir.");
                }
                let need = if deed == Deed::Feed {
                    &mut self.full
                } else {
                    &mut self.joy
                };
                if *need >= 100 {
                    return Err("Şimdilik buna ihtiyacı yok.");
                }
                *need = need.saturating_add(25).min(100);
                self.spent += 1;
                self.xp = self.xp.saturating_add(10);
            }
            Deed::Pet => {
                self.joy = self.joy.saturating_add(5).min(100);
                // Experience once an hour, so clicking again and again earns nothing.
                if self.petted == 0 || now.saturating_sub(self.petted) >= HOUR {
                    self.petted = now;
                    self.xp = self.xp.saturating_add(2);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_fall_by_the_hour_and_keep_the_rest_of_one() {
        let mut care = Care::default();
        care.pass(1000);
        care.pass(1000 + HOUR + 1800);
        assert_eq!((care.full, care.joy), (76, 76));
        care.pass(1000 + 2 * HOUR);
        assert_eq!(care.full, 72);
        care.pass(10);
        assert_eq!(care.full, 72, "a clock set back costs nothing");
        care.pass(10 + 1000 * HOUR);
        assert_eq!(care.full, 0);
    }

    #[test]
    fn feeding_spends_earned_treats() {
        let mut care = Care {
            full: 0,
            ..Care::default()
        };
        for _ in 0..3 {
            care.act(Deed::Feed, 0, 1).unwrap();
        }
        assert!(care.act(Deed::Feed, 4, 1).is_err());
        care.act(Deed::Feed, 5, 1).unwrap();
        assert_eq!((care.full, care.xp), (100, 40));
        assert!(care.act(Deed::Feed, 100, 1).is_err(), "full");
    }

    #[test]
    fn petting_is_free_and_pays_once_an_hour() {
        let mut care = Care::default();
        care.act(Deed::Pet, 0, 5).unwrap();
        care.act(Deed::Pet, 0, 6).unwrap();
        assert_eq!(care.xp, 2);
        care.act(Deed::Pet, 0, 5 + HOUR).unwrap();
        assert_eq!(care.xp, 4);
    }
}
