//! Tone and chime generator for UI sounds, rendered as 48 kHz stereo.

use crate::decode::{OUT_RATE, Pcm};
use std::f32::consts::TAU;

/// One note: frequency in Hz (0 = silence) for a number of milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Note {
    pub hz: f32,
    pub ms: u32,
}

const FADE_MS: u32 = 8;

/// Render notes back to back; each gets a short fade in/out to avoid clicks.
/// `amplitude` is 0..=1 of full scale.
pub fn render(notes: &[Note], amplitude: f32) -> Pcm {
    let amp = amplitude.clamp(0.0, 1.0) * f32::from(i16::MAX);
    let mut samples = Vec::new();
    for n in notes {
        let frames = (u64::from(OUT_RATE) * u64::from(n.ms) / 1000) as usize;
        let fade = ((u64::from(OUT_RATE) * u64::from(FADE_MS) / 1000) as usize)
            .min(frames / 2)
            .max(1);
        for i in 0..frames {
            let env = if i < fade {
                i as f32 / fade as f32
            } else if i >= frames - fade {
                (frames - 1 - i) as f32 / fade as f32
            } else {
                1.0
            };
            let s = if n.hz > 0.0 {
                (TAU * n.hz * i as f32 / OUT_RATE as f32).sin() * amp * env
            } else {
                0.0
            };
            let s = s.round() as i16;
            samples.push(s);
            samples.push(s);
        }
    }
    Pcm {
        rate: OUT_RATE,
        channels: 2,
        samples,
    }
}

/// A single sine beep.
pub fn beep(hz: f32, ms: u32, amplitude: f32) -> Pcm {
    render(&[Note { hz, ms }], amplitude)
}

/// One struck note of [`ring`]: its frequency in Hz, and when it starts,
/// in milliseconds from the start of the sound.
#[derive(Clone, Copy, Debug)]
pub struct Strike {
    pub hz: f32,
    pub at_ms: u32,
}

const ATTACK_MS: u32 = 6;
/// The end of each note's ring fades out over this long, so no note stops
/// with a click.
const RELEASE_MS: u32 = 30;

/// Render struck notes that ring, decay and overlap: a soft bell rather
/// than a beep. Each note rings for `ring_ms`, falling with time constant
/// `decay_ms`, with a little second harmonic that fades twice as fast. The
/// sound is `len_ms` long, silence after the notes included, and its peak
/// is `amplitude` of full scale.
pub fn ring(strikes: &[Strike], decay_ms: f32, ring_ms: u32, len_ms: u32, amplitude: f32) -> Pcm {
    let frames_of = |ms: u32| (u64::from(OUT_RATE) * u64::from(ms) / 1000) as usize;
    let mut buf = vec![0f32; frames_of(len_ms)];
    let (attack, release, ring) = (
        frames_of(ATTACK_MS),
        frames_of(RELEASE_MS),
        frames_of(ring_ms),
    );
    let tau = decay_ms * OUT_RATE as f32 / 1000.0;
    for strike in strikes {
        let start = frames_of(strike.at_ms);
        for i in 0..ring.min(buf.len().saturating_sub(start)) {
            let mut env = (-(i as f32) / tau).exp();
            if i < attack {
                env *= i as f32 / attack as f32;
            }
            if i + release > ring {
                env *= (ring - i) as f32 / release as f32;
            }
            let t = TAU * strike.hz * i as f32 / OUT_RATE as f32;
            let overtone = 0.15 * (2.0 * t).sin() * (-2.0 * i as f32 / tau).exp();
            buf[start + i] += (t.sin() + overtone) * env;
        }
    }
    let peak = buf.iter().fold(0f32, |m, v| m.max(v.abs()));
    let gain = if peak > 0.0 {
        amplitude.clamp(0.0, 1.0) * f32::from(i16::MAX) / peak
    } else {
        0.0
    };
    let mut samples = Vec::with_capacity(buf.len() * 2);
    for v in buf {
        let s = (v * gain).round() as i16;
        samples.push(s);
        samples.push(s);
    }
    Pcm {
        rate: OUT_RATE,
        channels: 2,
        samples,
    }
}

/// The wake sound's tones (ADR 0007). It plays while the microphone already
/// streams, so each is short.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WakeTone {
    /// Two soft struck notes, a fourth apart.
    #[default]
    Soft,
    /// Two soft struck notes, a fifth apart and lower.
    Low,
    /// The bright two-note beep of the earlier releases.
    Classic,
}

impl WakeTone {
    pub const ALL: [WakeTone; 3] = [Self::Soft, Self::Low, Self::Classic];
}

/// The timer alarm's sounds (ADR 0007). Each is one round, which plays
/// again and again while the alarm rings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlarmSound {
    /// Three short beeps and a pause.
    #[default]
    Beeps,
    /// Three rising struck notes and a pause.
    Chimes,
    /// Two slow bell strokes, falling, and a pause.
    Bell,
}

impl AlarmSound {
    pub const ALL: [AlarmSound; 3] = [Self::Beeps, Self::Chimes, Self::Bell];
}

/// The wake sound: listening starts.
pub fn wake_chime(tone: WakeTone) -> Pcm {
    match tone {
        WakeTone::Soft => ring(
            &[
                Strike {
                    hz: 659.25,
                    at_ms: 0,
                },
                Strike {
                    hz: 880.0,
                    at_ms: 100,
                },
            ],
            130.0,
            400,
            500,
            0.3,
        ),
        WakeTone::Low => ring(
            &[
                Strike {
                    hz: 587.33,
                    at_ms: 0,
                },
                Strike {
                    hz: 880.0,
                    at_ms: 90,
                },
            ],
            120.0,
            400,
            490,
            0.3,
        ),
        WakeTone::Classic => render(
            &[
                Note { hz: 880.0, ms: 70 },
                Note {
                    hz: 1318.5,
                    ms: 110,
                },
            ],
            0.5,
        ),
    }
}

/// Two rising notes: the baby monitor turned on (ADR 0046). Higher and
/// shorter than the error tone, so the two can't be confused.
pub fn baby_monitor_on() -> Pcm {
    render(
        &[Note { hz: 523.0, ms: 120 }, Note { hz: 784.0, ms: 160 }],
        0.4,
    )
}

/// Two falling notes: the baby monitor turned off (ADR 0046).
pub fn baby_monitor_off() -> Pcm {
    render(
        &[Note { hz: 784.0, ms: 120 }, Note { hz: 523.0, ms: 160 }],
        0.4,
    )
}

/// The baby monitor's alarm: four pulses of one high tone, then a pause. One
/// round, which the listener plays again every two minutes while the link to
/// the room is lost (ADR 0046). The timer's alarms loop; this one doesn't.
pub fn baby_monitor_alarm() -> Pcm {
    let mut notes = Vec::new();
    for pulse in 0..4 {
        if pulse > 0 {
            notes.push(Note { hz: 0.0, ms: 120 });
        }
        notes.push(Note { hz: 740.0, ms: 180 });
    }
    notes.push(Note { hz: 0.0, ms: 1000 });
    render(&notes, 0.7)
}

/// Low falling two-note tone: something went wrong.
pub fn error_tone() -> Pcm {
    render(
        &[Note { hz: 330.0, ms: 140 }, Note { hz: 220.0, ms: 220 }],
        0.5,
    )
}

/// One round of the timer alarm (loop it while it rings).
pub fn timer_alarm(sound: AlarmSound) -> Pcm {
    match sound {
        AlarmSound::Beeps => {
            let mut notes = Vec::new();
            for _ in 0..3 {
                notes.push(Note {
                    hz: 1000.0,
                    ms: 120,
                });
                notes.push(Note { hz: 0.0, ms: 100 });
            }
            notes.push(Note { hz: 0.0, ms: 600 });
            render(&notes, 0.6)
        }
        AlarmSound::Chimes => ring(
            &[
                Strike {
                    hz: 659.25,
                    at_ms: 0,
                },
                Strike {
                    hz: 830.61,
                    at_ms: 180,
                },
                Strike {
                    hz: 987.77,
                    at_ms: 360,
                },
            ],
            220.0,
            700,
            1600,
            0.6,
        ),
        AlarmSound::Bell => ring(
            &[
                Strike {
                    hz: 880.0,
                    at_ms: 0,
                },
                Strike {
                    hz: 659.25,
                    at_ms: 300,
                },
            ],
            350.0,
            1200,
            2400,
            0.6,
        ),
    }
}

/// One ring of an incoming call (ADR 0037): two short bursts, as a phone
/// rings. The caller plays it again after a pause, so it stays soft.
pub fn call_ring() -> Pcm {
    render(
        &[
            Note { hz: 480.0, ms: 400 },
            Note { hz: 0.0, ms: 200 },
            Note { hz: 480.0, ms: 400 },
            Note { hz: 0.0, ms: 400 },
        ],
        0.3,
    )
}

/// What the caller hears while the other side rings (ADR 0037): one soft
/// tone and a pause. It plays again and again, and is quieter than
/// [`call_ring`], so the two sides don't sound alike.
pub fn call_ringback() -> Pcm {
    render(
        &[Note { hz: 425.0, ms: 800 }, Note { hz: 0.0, ms: 200 }],
        0.12,
    )
}

/// The call connects (ADR 0037): one bright struck note, on both sides. Not
/// the two rising notes of [`baby_monitor_on`].
pub fn call_connected() -> Pcm {
    ring(
        &[Strike {
            hz: 987.77,
            at_ms: 0,
        }],
        60.0,
        250,
        300,
        0.35,
    )
}

/// The call ends (ADR 0037): three falling notes, on both sides. Not the two
/// falling notes of [`baby_monitor_off`].
pub fn call_ended() -> Pcm {
    render(
        &[
            Note {
                hz: 698.46,
                ms: 100,
            },
            Note {
                hz: 523.25,
                ms: 100,
            },
            Note { hz: 392.0, ms: 180 },
        ],
        0.4,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_and_format() {
        let p = beep(440.0, 100, 0.5);
        assert_eq!((p.rate, p.channels), (48000, 2));
        assert_eq!(p.frames(), 4800);
        assert_eq!(p.samples.len(), 9600);
    }

    #[test]
    fn faded_edges_and_amplitude_cap() {
        let p = beep(440.0, 100, 0.5);
        assert_eq!(p.samples[0], 0);
        assert!(p.samples[p.samples.len() - 2].abs() < 200);
        let peak = p.samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak <= 16384 && peak > 15000, "peak {peak}");
    }

    #[test]
    fn stereo_channels_match_and_silence_is_silent() {
        let p = render(&[Note { hz: 0.0, ms: 10 }], 1.0);
        assert!(p.samples.iter().all(|&s| s == 0));
        let t = beep(1000.0, 20, 1.0);
        assert!(t.samples.chunks(2).all(|c| c[0] == c[1]));
    }

    #[test]
    fn presets_have_expected_durations() {
        assert_eq!(wake_chime(WakeTone::Classic).duration().as_millis(), 180);
        assert_eq!(error_tone().duration().as_millis(), 360);
        assert_eq!(
            timer_alarm(AlarmSound::Beeps).duration().as_millis(),
            3 * 220 + 600
        );
        assert_eq!(timer_alarm(AlarmSound::Chimes).duration().as_millis(), 1600);
        assert_eq!(
            baby_monitor_alarm().duration().as_millis(),
            4 * 180 + 3 * 120 + 1000
        );
        assert_eq!(timer_alarm(AlarmSound::Bell).duration().as_millis(), 2400);
    }

    /// The microphone already streams while the wake sound plays.
    #[test]
    fn every_wake_tone_is_short() {
        for tone in WakeTone::ALL {
            let ms = wake_chime(tone).duration().as_millis();
            assert!(ms <= 500, "{tone:?} is {ms} ms");
        }
    }

    #[test]
    fn a_ring_peaks_at_its_amplitude_and_starts_and_ends_quietly() {
        for p in [
            wake_chime(WakeTone::Soft),
            wake_chime(WakeTone::Low),
            timer_alarm(AlarmSound::Chimes),
            timer_alarm(AlarmSound::Bell),
        ] {
            let peak = p.samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
            assert!(peak > 9000, "peak {peak}");
            assert_eq!(p.samples[0], 0);
            assert!(p.samples[p.samples.len() - 2].abs() < 50);
        }
        let soft = wake_chime(WakeTone::Soft);
        let peak = soft.samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((9500..=9900).contains(&peak), "peak {peak}");
    }

    #[test]
    fn call_sounds_have_their_lengths() {
        let ms = |p: Pcm| p.duration().as_millis();
        assert!((1000..=1500).contains(&ms(call_ring())), "ring");
        assert_eq!(ms(call_ringback()), 1000, "ringback is one cycle");
        assert!(ms(call_connected()) <= 400, "connected");
        assert!(ms(call_ended()) <= 500, "ended");
    }

    #[test]
    fn call_sounds_are_audible_and_below_full_scale() {
        let peak = |p: &Pcm| p.samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        for p in [call_ring(), call_ringback(), call_connected(), call_ended()] {
            assert!(peak(&p) > 1000, "peak {}", peak(&p));
            assert!(peak(&p) <= 16384, "peak {}", peak(&p));
        }
        assert!(peak(&call_ringback()) < peak(&call_ring()));
    }

    #[test]
    fn call_sounds_differ_from_each_other_and_from_the_baby_monitor() {
        let sounds = [
            call_ring(),
            call_ringback(),
            call_connected(),
            call_ended(),
            baby_monitor_on(),
            baby_monitor_off(),
            baby_monitor_alarm(),
            error_tone(),
        ];
        for (i, a) in sounds.iter().enumerate() {
            for b in &sounds[i + 1..] {
                assert_ne!(a.samples, b.samples);
            }
        }
    }

    #[test]
    fn frequency_is_right() {
        // Count zero crossings of a 1 kHz tone over 100 ms: ~200.
        let p = beep(1000.0, 100, 0.8);
        let mono: Vec<i16> = p.samples.iter().step_by(2).copied().collect();
        let crossings = mono.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
        assert!((195..=205).contains(&crossings), "{crossings}");
    }
}
