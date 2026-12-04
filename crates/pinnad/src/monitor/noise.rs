//! Whether the baby's room is noisy (ADR 0046). It is fed one 100 ms block at
//! a time, with the block's mean square energy, and says whether noise is on.
//!
//! A block is loud when it is louder than the floor by the sensitivity's
//! margin. The floor is the quietest block of the last 10 s, not a running
//! average, because minimum statistics separate the two sounds a nursery
//! has: a steady sound, such as a white-noise machine, becomes the floor
//! within 10 s and stops being loud, while a cry is broken by breaths, so
//! between them the floor stays at the room's level however long the cry
//! lasts.

use std::collections::VecDeque;

/// The floor's window: 100 blocks, 10 s.
const FLOOR_BLOCKS: usize = 100;
/// Noise ends this many blocks, 5 s, after its last loud block.
const HOLD_BLOCKS: u32 = 50;
/// Noise starts after this many loud blocks among the last five.
const ONSET_BLOCKS: u32 = 3;
/// Bit mask of the last five blocks.
const ONSET_WINDOW: u8 = 0b1_1111;

/// The quietest the floor may be: RMS 16, -66 dBFS, the same units as
/// `pinna_audio::agc::mean_square`. A placeholder, measured with the gain
/// (ADR 0046).
pub const MIN_FLOOR: f64 = (16.0 / 32768.0) * (16.0 / 32768.0);

/// How much louder than the floor a block must be to count as loud: the
/// baby monitor's *Sensitivity*, as settings.toml stores it. The default is
/// Medium.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sensitivity {
    Low,
    #[default]
    Medium,
    High,
}

impl Sensitivity {
    pub const ALL: [Sensitivity; 3] = [Self::Low, Self::Medium, Self::High];

    /// The name Home Assistant's select shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => pinna_esphome::BABY_MONITOR_LOW,
            Self::Medium => pinna_esphome::BABY_MONITOR_MEDIUM,
            Self::High => pinna_esphome::BABY_MONITOR_HIGH,
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.label() == s)
    }

    /// The margin in dB. Placeholders, measured together with the floor and
    /// the gain (ADR 0046).
    pub fn margin_db(self) -> f64 {
        match self {
            Sensitivity::Low => 15.0,
            Sensitivity::Medium => 10.0,
            Sensitivity::High => 6.0,
        }
    }
}

/// What one block decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Noise is on after this block.
    pub noisy: bool,
    /// Noise started with this block.
    pub started: bool,
}

#[derive(Debug, Default)]
pub struct NoiseDetector {
    sensitivity: Sensitivity,
    /// The energies of the last `FLOOR_BLOCKS` blocks, oldest first.
    window: VecDeque<f64>,
    /// Bit `n` is set when the block `n` blocks ago was loud.
    loud: u8,
    /// Blocks since the last loud one, saturating.
    quiet: u32,
    noisy: bool,
}

impl NoiseDetector {
    /// One 100 ms block, by its mean square energy.
    pub fn push(&mut self, energy: f64) -> Verdict {
        if self.window.len() == FLOOR_BLOCKS {
            self.window.pop_front();
        }
        self.window.push_back(energy);
        let floor = self
            .window
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min)
            .max(MIN_FLOOR);
        let loud = energy > floor * 10f64.powf(self.sensitivity.margin_db() / 10.0);
        self.loud = ((self.loud << 1) | u8::from(loud)) & ONSET_WINDOW;
        self.quiet = if loud {
            0
        } else {
            self.quiet.saturating_add(1)
        };
        let started = !self.noisy && self.loud.count_ones() >= ONSET_BLOCKS;
        if started {
            self.noisy = true;
        } else if self.noisy && self.quiet >= HOLD_BLOCKS {
            self.noisy = false;
        }
        Verdict {
            noisy: self.noisy,
            started,
        }
    }

    pub fn noisy(&self) -> bool {
        self.noisy
    }

    pub fn sensitivity(&self) -> Sensitivity {
        self.sensitivity
    }

    pub fn set_sensitivity(&mut self, sensitivity: Sensitivity) {
        self.sensitivity = sensitivity;
    }

    /// Forget the room: the floor is learned again from the next blocks.
    pub fn reset(&mut self) {
        self.window.clear();
        self.loud = 0;
        self.quiet = 0;
        self.noisy = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quiet room: -60 dBFS mean square.
    const ROOM: f64 = 1e-6;

    /// The mean square of a block at this RMS, in the units of
    /// `pinna_audio::agc::mean_square`.
    fn rms(r: f64) -> f64 {
        (r / 32768.0) * (r / 32768.0)
    }

    fn feed(d: &mut NoiseDetector, energy: f64, blocks: usize) -> Vec<Verdict> {
        (0..blocks).map(|_| d.push(energy)).collect()
    }

    #[test]
    fn steady_noise_stops_being_loud_within_ten_seconds() {
        let mut d = NoiseDetector::default();
        feed(&mut d, ROOM, 20);
        let steady = ROOM * 1000.0;
        let verdicts = feed(&mut d, steady, 400);
        // Onset at the third steady block (index 22 of the whole run).
        assert!(verdicts[2].started);
        // The room's blocks leave the window at block 119, so the last loud
        // block is at 118; noise ends 50 blocks after it.
        assert!(verdicts[167 - 20].noisy);
        assert!(!verdicts[168 - 20].noisy);
        // Steady from then on: never started again.
        assert!(verdicts[168 - 20..].iter().all(|v| !v.noisy && !v.started));
    }

    #[test]
    fn a_cry_is_noise_the_whole_time() {
        let mut d = NoiseDetector::default();
        feed(&mut d, ROOM, 20);
        // Each 1.3 s: 1 s of cry, 30 dB over the room, then 300 ms of breath.
        let verdicts: Vec<Verdict> = (0..1200)
            .map(|block| {
                let energy = if block % 13 < 10 { ROOM * 1000.0 } else { ROOM };
                d.push(energy)
            })
            .collect();
        let onset = verdicts.iter().position(|v| v.started).unwrap();
        assert!(verdicts[onset..].iter().all(|v| v.noisy));
    }

    #[test]
    fn onset_needs_three_loud_blocks_of_five() {
        let mut d = NoiseDetector::default();
        feed(&mut d, ROOM, 100);
        let loud = ROOM * 1000.0;
        assert!(!d.push(loud).noisy);
        assert!(!d.push(loud).noisy);
        assert!(!d.push(ROOM).noisy);
        let v = d.push(loud);
        assert!(v.noisy && v.started);
    }

    #[test]
    fn two_loud_blocks_do_not_start_noise() {
        let mut d = NoiseDetector::default();
        feed(&mut d, ROOM, 100);
        let loud = ROOM * 1000.0;
        feed(&mut d, loud, 2);
        assert!(!feed(&mut d, ROOM, 10).iter().any(|v| v.noisy));
    }

    #[test]
    fn noise_ends_fifty_blocks_after_the_last_loud_block() {
        let mut d = NoiseDetector::default();
        feed(&mut d, ROOM, 100);
        feed(&mut d, ROOM * 1000.0, 3);
        let quiet = feed(&mut d, ROOM, 50);
        assert!(quiet[..49].iter().all(|v| v.noisy));
        assert!(!quiet[49].noisy);
    }

    #[test]
    fn each_sensitivity_has_its_margin() {
        // Whether three blocks at `energy`, over a room, start noise.
        let starts = |s: Sensitivity, energy: f64| {
            let mut d = NoiseDetector::default();
            d.set_sensitivity(s);
            feed(&mut d, ROOM, 100);
            feed(&mut d, energy, 3).last().unwrap().noisy
        };
        for (s, margin) in [
            (Sensitivity::Low, 15.0),
            (Sensitivity::Medium, 10.0),
            (Sensitivity::High, 6.0),
        ] {
            assert_eq!(s.margin_db(), margin);
            assert!(!starts(s, ROOM * 10f64.powf((margin - 0.5) / 10.0)));
            assert!(starts(s, ROOM * 10f64.powf((margin + 0.5) / 10.0)));
        }
        assert_eq!(Sensitivity::default(), Sensitivity::Medium);
    }

    #[test]
    fn the_minimum_floor_holds_in_digital_silence() {
        let mut d = NoiseDetector::default();
        feed(&mut d, 0.0, 100);
        // Under RMS 16 × 10 (Medium), this is not loud.
        assert!(!feed(&mut d, rms(40.0), 3).last().unwrap().noisy);
        d.reset();
        feed(&mut d, 0.0, 100);
        // Over it, three blocks start noise.
        assert!(feed(&mut d, rms(100.0), 3).last().unwrap().noisy);
    }

    #[test]
    fn reset_forgets_the_room() {
        let mut d = NoiseDetector::default();
        feed(&mut d, ROOM, 100);
        feed(&mut d, ROOM * 1000.0, 3);
        assert!(d.noisy());
        d.reset();
        assert!(!d.noisy());
    }
}
