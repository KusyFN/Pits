//! Energy VAD, a port of LibreEcho's `le_voice_vad_process` (voice_dsp.c)
//! with its default 16 RMS floor. Runs on 160-sample (10 ms) frames: a frame is
//! speech above 6x the tracked noise energy; two consecutive speech frames
//! activate it, 20 non-speech frames of hangover deactivate it, and the noise
//! estimate only adapts (slowly) while inactive. [`Vad::classify`], the
//! end-of-speech detector's view (ADR 0017), also lets the estimate rise
//! while frames count as speech.

const FLOOR_RMS: u64 = 16;
const MIN_ENERGY: u64 = FLOOR_RMS * FLOOR_RMS;
/// A frame is speech above this many times the noise energy.
const SPEECH_RATIO: u64 = 6;
/// The noise estimate moves 1/32 of the way to each quiet frame.
const NOISE_SMOOTHING: u64 = 32;
/// In [`Vad::classify`], the noise estimate grows by 1/144 of itself on each
/// speech frame: 0.03 dB per 10 ms frame, 3 dB a second, the rise of the AGC's
/// and the beamformer's noise floors. Noise that grows more than 6x louder at
/// once is then absorbed instead of counting as speech for good.
const NOISE_RISE: u64 = 144;
/// In [`Vad::classify`], the noise estimate moves 1/8 of the way down to each
/// quieter frame, four times as fast as up, so the pauses between words undo
/// what the rise added during them. In a one-off simulation of syllables over
/// steady noise (not kept), with 1/32 down fluent speech 15 dB over the noise
/// raised the estimate 16 dB and ended after 4.6 s; with 1/8 it rose no more
/// than without the rise, and none of 1,000 utterances 12 to 30 dB over the
/// noise ended sooner than without it. The endpointer's tests keep the two
/// cases: noise that steps up, and syllables over steady noise.
const NOISE_FALL: u64 = 8;
const ONSET_FRAMES: u32 = 2;
const HANGOVER_FRAMES: u32 = 20;

pub struct Vad {
    noise_energy: u64,
    initialized: bool,
    speech_run: u32,
    hangover: u32,
    active: bool,
}

impl Vad {
    pub fn new() -> Self {
        Self {
            noise_energy: 0,
            initialized: false,
            speech_run: 0,
            hangover: 0,
            active: false,
        }
    }

    /// Start with a known ambient noise energy, for example the wake word's
    /// noise floor measured before the wake word. A seed below the floor is
    /// clamped to it.
    pub fn with_noise(energy: u64) -> Self {
        Self {
            noise_energy: energy.max(MIN_ENERGY),
            initialized: true,
            speech_run: 0,
            hangover: 0,
            active: false,
        }
    }

    /// Process one frame and return whether the VAD is active afterwards.
    pub fn process(&mut self, samples: &[i16]) -> bool {
        if samples.is_empty() {
            return self.active;
        }
        let energy = self.energy(samples);
        if self.is_speech(energy) {
            self.speech_run = (self.speech_run + 1).min(ONSET_FRAMES);
            if self.speech_run >= ONSET_FRAMES {
                self.active = true;
                self.hangover = HANGOVER_FRAMES;
            }
        } else {
            self.speech_run = 0;
            if self.active {
                if self.hangover > 0 {
                    self.hangover -= 1;
                } else {
                    self.active = false;
                }
            }
            if !self.active {
                self.adapt(energy);
            }
        }
        self.active
    }

    /// The raw per-frame decision: is this frame above the speech threshold?
    /// Unlike [`process`](Self::process) there is no onset or hangover, the
    /// noise estimate adapts on every non-speech frame, falling faster than it
    /// rises, and it rises about 3 dB a second on speech frames. The endpointer
    /// counts silence on these decisions, so the hangover can't extend it. The
    /// pauses between words pull the estimate back down, so speech barely
    /// raises it; steady noise has no such pauses.
    pub fn classify(&mut self, frame: &[i16]) -> bool {
        if frame.is_empty() {
            return false;
        }
        self.classify_energy(frame_energy(frame))
    }

    /// [`Self::classify`] for a frame whose energy ([`frame_energy`]) the
    /// caller already has.
    pub(crate) fn classify_energy(&mut self, energy: u64) -> bool {
        self.seed(energy);
        let speech = self.is_speech(energy);
        let noise = self.noise_energy.max(MIN_ENERGY);
        if speech {
            self.noise_energy = noise + noise.div_ceil(NOISE_RISE);
        } else if energy < noise {
            self.noise_energy = (noise - (noise - energy) / NOISE_FALL).max(MIN_ENERGY);
        } else {
            self.adapt(energy);
        }
        speech
    }

    /// A frame's energy; the first frame seeds the noise estimate.
    fn energy(&mut self, frame: &[i16]) -> u64 {
        let energy = frame_energy(frame);
        self.seed(energy);
        energy
    }

    fn seed(&mut self, energy: u64) {
        if !self.initialized {
            self.noise_energy = energy.max(MIN_ENERGY);
            self.initialized = true;
        }
    }

    fn is_speech(&self, energy: u64) -> bool {
        energy > self.noise_energy.max(MIN_ENERGY) * SPEECH_RATIO
    }

    /// Move the noise estimate toward a quiet frame.
    fn adapt(&mut self, energy: u64) {
        self.noise_energy = ((self.noise_energy * (NOISE_SMOOTHING - 1) + energy)
            / NOISE_SMOOTHING)
            .max(MIN_ENERGY);
    }

    /// The tracked noise energy, or `None` before the VAD has seen a frame.
    pub fn noise_energy(&self) -> Option<u64> {
        self.initialized.then_some(self.noise_energy)
    }
}

impl Default for Vad {
    fn default() -> Self {
        Self::new()
    }
}

/// A frame's mean square in sample units (full scale is 32768 squared).
pub(crate) fn frame_energy(samples: &[i16]) -> u64 {
    let sum: u64 = samples
        .iter()
        .map(|&s| (i64::from(s) * i64::from(s)) as u64)
        .sum();
    sum / samples.len() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_stays_inactive_and_loud_speech_activates_with_hangover() {
        let mut vad = Vad::new();
        let quiet = [10i16; 160];
        let loud = [3000i16; 160];
        for _ in 0..10 {
            assert!(!vad.process(&quiet));
        }
        assert!(!vad.process(&loud), "needs two speech frames");
        assert!(vad.process(&loud));
        for _ in 0..HANGOVER_FRAMES {
            assert!(vad.process(&quiet));
        }
        assert!(!vad.process(&quiet));
    }

    #[test]
    fn classify_is_raw_and_adapts_noise_on_non_speech() {
        let mut vad = Vad::with_noise(256);
        let quiet = [10i16; 160];
        let loud = [3000i16; 160];
        assert!(vad.classify(&loud), "one loud frame is speech, no onset");
        assert!(
            !vad.classify(&quiet),
            "one quiet frame is silence, no hangover"
        );
        assert_eq!(vad.noise_energy(), Some(256), "quiet is below the floor");
    }

    #[test]
    fn a_quiet_seed_hears_the_first_speech_frame_but_new_does_not() {
        let loud = [3000i16; 160];

        let mut seeded = Vad::with_noise(256);
        assert!(seeded.classify(&loud));

        // Without a seed the first loud frame becomes the noise estimate, so the
        // frame is never above 6x it.
        let mut fresh = Vad::new();
        assert!(!fresh.classify(&loud));
        assert!(fresh.noise_energy().unwrap() >= frame_energy(&loud));
    }
}
