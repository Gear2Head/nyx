use std::time::Instant;

const MAX_TAPS: usize = 6;

#[derive(Default)]
pub struct Taps {
    times: Vec<Instant>,
    bpm: Option<f32>,
}

impl Taps {
    pub fn bpm(&self) -> Option<f32> {
        self.bpm
    }

    pub fn tap(&mut self, now: Instant) -> Option<f32> {
        if self.times.len() == MAX_TAPS {
            self.times.remove(0);
        }
        self.times.push(now);
        if self.times.len() >= 3 {
            let (mut sum, mut count) = (0.0, 0);
            for pair in self.times.windows(2) {
                let gap = pair[1].duration_since(pair[0]).as_secs_f32();
                if (0.25..=2.0).contains(&gap) {
                    sum += gap;
                    count += 1;
                }
            }
            if count > 0 {
                self.bpm = Some((60.0 * count as f32 / sum).clamp(40.0, 220.0));
            }
        }
        self.bpm
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn needs_three_taps_and_ignores_pauses() {
        let start = Instant::now();
        let mut taps = Taps::default();
        let mut tap = |ms| taps.tap(start + Duration::from_millis(ms));
        assert_eq!(tap(0), None);
        assert_eq!(tap(500), None);
        assert!((tap(1000).unwrap() - 120.0).abs() < 0.1);
        assert!((tap(9000).unwrap() - 120.0).abs() < 0.1);
        for i in 1..=6 {
            tap(9000 + i * 600);
        }
        assert!((tap(9000 + 7 * 600).unwrap() - 100.0).abs() < 0.1);
    }
}
