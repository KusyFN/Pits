//! Microphone input and the WAV container used by speech-to-text.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;

/// A run's microphone route. Preroll frames are first in `frames`.
pub struct MicInput {
    /// Signed 16-bit little-endian PCM, 16 kHz, mono.
    pub frames: mpsc::Receiver<Bytes>,
    pub noise_seed: Option<u64>,
    pub follow_up: bool,
    /// The silence that ends the utterance: the owner's setting.
    pub end_of_speech_pause: std::time::Duration,
    /// The level of the wake word that started the request, before the
    /// capture gain, in dBFS; a follow-up keeps its request's. Only measured
    /// against (ADR 0017), never acted on.
    pub talker_dbfs: Option<f32>,
    /// The capture gain the frames arrive with.
    pub gain: MicGain,
}

/// The capture gain in dB that the capture loop applies to the frames it
/// routes now. Shared, because the frames don't carry it; a frame waiting in
/// the queue was made at about the gain read when it is taken out, since the
/// gain moves at most 30 dB a second.
#[derive(Clone, Debug, Default)]
pub struct MicGain(Arc<AtomicU32>);

impl MicGain {
    pub fn set_db(&self, gain_db: f32) {
        self.0.store(gain_db.to_bits(), Ordering::Relaxed);
    }

    /// 0 dB until set.
    pub fn db(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

/// Wrap PCM frames in a canonical 16-bit mono WAV container.
pub fn wav(frames: &[Bytes]) -> Bytes {
    let data_len = frames.iter().map(Bytes::len).sum::<usize>();
    let data_len = u32::try_from(data_len).expect("WAV audio is at most 4 GiB");
    let mut out = BytesMut::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&16_000_u32.to_le_bytes());
    out.extend_from_slice(&32_000_u32.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for frame in frames {
        out.extend_from_slice(frame);
    }
    out.freeze()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn wav_is_readable_pcm_with_all_frames() {
        let pcm = wav(&[
            Bytes::from_static(&[1, 0, 255, 255]),
            Bytes::from_static(&[2, 0]),
        ]);
        let mut reader = hound::WavReader::new(Cursor::new(pcm.clone())).unwrap();
        assert_eq!(reader.spec().channels, 1);
        assert_eq!(reader.spec().sample_rate, 16_000);
        assert_eq!(reader.spec().bits_per_sample, 16);
        assert_eq!(
            reader
                .samples::<i16>()
                .collect::<Result<Vec<_>, _>>()
                .unwrap(),
            [1, -1, 2]
        );
        assert_eq!(reader.duration(), 3);
        assert_eq!(pcm.len(), 44 + 6);
    }
}
