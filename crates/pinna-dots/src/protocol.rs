//! The wire format of the dotdot bridge, protocol version 1 (ADR 0050).
//!
//! Ported from dotdot `src/protocol.rs` (MIT, commit e02bb08, 2026-12-10): one WebSocket
//! carries JSON control messages as text frames and PCM audio as binary frames. A binary
//! frame is a 1-byte kind, a 4-byte big-endian sequence number and raw `pcm_s16le`.
//! The field names, tags and values must stay byte-for-byte what dotdot sends, because the
//! bridge on the server is dotdot itself, unmodified.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The protocol version this satellite speaks. dotdot 0.1.x sends 1.
pub const PROTOCOL_VERSION: u32 = 1;
/// The audio format both ends use: 16 kHz, mono, 20 ms frames of signed 16-bit samples.
pub const SAMPLE_RATE_HZ: u32 = 16_000;
pub const CHANNELS: u16 = 1;
pub const FRAME_MS: u32 = 20;
/// Bytes in one 20 ms frame: 320 samples of 2 bytes.
pub const FRAME_BYTES: usize = 640;
/// Kind byte plus the big-endian sequence number.
pub const AUDIO_HEADER_BYTES: usize = 5;
/// The largest binary frame accepted from the bridge. dotdot sends one 20 ms frame per
/// message; a bridge that batches more than a second at once is not one this code knows.
pub const MAX_AUDIO_PAYLOAD_BYTES: usize = FRAME_BYTES * 50;

const FRAME_TYPE_UPLINK_PCM: u8 = 0x01;
const FRAME_TYPE_DOWNLINK_PCM: u8 = 0x02;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("audio frame too short ({0} bytes; need at least {AUDIO_HEADER_BYTES})")]
    FrameTooShort(usize),
    #[error("audio frame too long ({0} bytes of PCM; at most {MAX_AUDIO_PAYLOAD_BYTES})")]
    FrameTooLong(usize),
    #[error("audio frame has an odd number of PCM bytes ({0}); samples are 2 bytes")]
    OddPcmLength(usize),
    #[error("unknown audio frame type 0x{0:02x}")]
    UnknownFrameType(u8),
    #[error("invalid JSON control message: {0}")]
    InvalidJson(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFrameKind {
    /// Satellite microphone to bridge.
    Uplink,
    /// Bridge (the Dot's voice) to satellite speaker.
    Downlink,
}

impl AudioFrameKind {
    fn as_byte(self) -> u8 {
        match self {
            Self::Uplink => FRAME_TYPE_UPLINK_PCM,
            Self::Downlink => FRAME_TYPE_DOWNLINK_PCM,
        }
    }

    fn from_byte(b: u8) -> Result<Self, ProtocolError> {
        match b {
            FRAME_TYPE_UPLINK_PCM => Ok(Self::Uplink),
            FRAME_TYPE_DOWNLINK_PCM => Ok(Self::Downlink),
            other => Err(ProtocolError::UnknownFrameType(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioFrame {
    pub kind: AudioFrameKind,
    pub seq: u32,
    pub pcm: Vec<u8>,
}

impl AudioFrame {
    pub fn encode(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(AUDIO_HEADER_BYTES + self.pcm.len());
        buf.push(self.kind.as_byte());
        buf.extend_from_slice(&self.seq.to_be_bytes());
        buf.extend_from_slice(&self.pcm);
        buf
    }

    /// Decodes a binary frame. Unlike dotdot, this also refuses an odd or oversized PCM
    /// payload, so that nothing malformed reaches the speaker.
    pub fn decode(data: &[u8]) -> Result<Self, ProtocolError> {
        if data.len() < AUDIO_HEADER_BYTES {
            return Err(ProtocolError::FrameTooShort(data.len()));
        }
        let kind = AudioFrameKind::from_byte(data[0])?;
        let seq = u32::from_be_bytes([data[1], data[2], data[3], data[4]]);
        let pcm = &data[AUDIO_HEADER_BYTES..];
        if pcm.len() > MAX_AUDIO_PAYLOAD_BYTES {
            return Err(ProtocolError::FrameTooLong(pcm.len()));
        }
        if !pcm.len().is_multiple_of(2) {
            return Err(ProtocolError::OddPcmLength(pcm.len()));
        }
        Ok(Self {
            kind,
            seq,
            pcm: pcm.to_vec(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioFormat {
    pub encoding: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub frame_ms: u32,
}

impl Default for AudioFormat {
    fn default() -> Self {
        Self {
            encoding: "pcm_s16le".to_string(),
            sample_rate: SAMPLE_RATE_HZ,
            channels: CHANNELS,
            frame_ms: FRAME_MS,
        }
    }
}

/// The call state the bridge reports. `Error` is shown briefly and then returns to `Idle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    #[default]
    Idle,
    Connecting,
    Listening,
    Speaking,
    Error,
}

impl SessionState {
    /// Whether a call is open on the bridge: these are the states in which the microphone
    /// may stream.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Connecting | Self::Listening | Self::Speaking)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Listening => "listening",
            Self::Speaking => "speaking",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerAction {
    Start,
    Stop,
    Toggle,
}

/// What started or stopped a call. dotdot knows only these two; the dashboard's
/// **Start call** button is reported as `Button`, as the closest one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerSource {
    Button,
    WakeWord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlMessage {
    Hello {
        protocol_version: u32,
        device_id: String,
        muted: bool,
        #[serde(default)]
        audio_format: AudioFormat,
    },
    Welcome {
        protocol_version: u32,
        backend: String,
        session_state: SessionState,
        #[serde(default)]
        audio_format: AudioFormat,
    },
    Trigger {
        action: TriggerAction,
        source: TriggerSource,
    },
    Mute {
        muted: bool,
    },
    State {
        state: SessionState,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Earcon {
        name: String,
    },
    Ping {
        ts: f64,
    },
    Pong {
        ts: f64,
    },
    Error {
        code: String,
        message: String,
    },
}

impl ControlMessage {
    pub fn to_json(&self) -> String {
        // Every variant is plain data with string keys: serializing cannot fail.
        serde_json::to_string(self).expect("control messages serialize")
    }

    pub fn from_json(raw: &str) -> Result<Self, ProtocolError> {
        serde_json::from_str(raw).map_err(|e| ProtocolError::InvalidJson(e.to_string()))
    }
}

/// The root mean square of `pcm_s16le` samples. A trailing odd byte is ignored.
pub fn pcm16_rms(pcm: &[u8]) -> f64 {
    let (samples, _) = pcm.as_chunks::<2>();
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|s| {
            let v = f64::from(i16::from_le_bytes(*s));
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_frame_round_trips_with_dotdot_layout() {
        let frame = AudioFrame {
            kind: AudioFrameKind::Uplink,
            seq: 42,
            pcm: vec![1, 2, 3, 4],
        };
        let encoded = frame.encode();
        assert_eq!(encoded, vec![0x01, 0, 0, 0, 42, 1, 2, 3, 4]);
        assert_eq!(AudioFrame::decode(&encoded).unwrap(), frame);
    }

    #[test]
    fn decode_refuses_short_unknown_odd_and_oversized_frames() {
        assert_eq!(
            AudioFrame::decode(&[0x02, 0, 0]),
            Err(ProtocolError::FrameTooShort(3))
        );
        assert_eq!(
            AudioFrame::decode(&[0x09, 0, 0, 0, 0]),
            Err(ProtocolError::UnknownFrameType(0x09))
        );
        assert_eq!(
            AudioFrame::decode(&[0x02, 0, 0, 0, 0, 7]),
            Err(ProtocolError::OddPcmLength(1))
        );
        let mut big = vec![0x02, 0, 0, 0, 0];
        big.resize(AUDIO_HEADER_BYTES + MAX_AUDIO_PAYLOAD_BYTES + 2, 0);
        assert_eq!(
            AudioFrame::decode(&big),
            Err(ProtocolError::FrameTooLong(MAX_AUDIO_PAYLOAD_BYTES + 2))
        );
    }

    /// These strings are what dotdot 0.1.1 sends and expects; a change here breaks the
    /// unmodified bridge.
    #[test]
    fn control_messages_match_dotdot_json() {
        let trigger = ControlMessage::Trigger {
            action: TriggerAction::Start,
            source: TriggerSource::WakeWord,
        };
        assert_eq!(
            trigger.to_json(),
            r#"{"type":"trigger","action":"start","source":"wake_word"}"#
        );
        let hello = ControlMessage::Hello {
            protocol_version: 1,
            device_id: "pits".into(),
            muted: false,
            audio_format: AudioFormat::default(),
        };
        assert_eq!(
            hello.to_json(),
            r#"{"type":"hello","protocol_version":1,"device_id":"pits","muted":false,"audio_format":{"encoding":"pcm_s16le","sample_rate":16000,"channels":1,"frame_ms":20}}"#
        );
        let welcome = ControlMessage::from_json(
            r#"{"type":"welcome","protocol_version":1,"backend":"chatgpt-dot-call","session_state":"idle"}"#,
        )
        .unwrap();
        assert_eq!(
            welcome,
            ControlMessage::Welcome {
                protocol_version: 1,
                backend: "chatgpt-dot-call".into(),
                session_state: SessionState::Idle,
                audio_format: AudioFormat::default(),
            }
        );
        let state = ControlMessage::from_json(r#"{"type":"state","state":"speaking"}"#).unwrap();
        assert_eq!(
            state,
            ControlMessage::State {
                state: SessionState::Speaking,
                reason: None
            }
        );
    }

    #[test]
    fn rms_of_silence_and_a_constant() {
        assert_eq!(pcm16_rms(&[0u8; FRAME_BYTES]), 0.0);
        assert_eq!(pcm16_rms(&[]), 0.0);
        let loud: Vec<u8> = std::iter::repeat_n(1000i16.to_le_bytes(), 320)
            .flatten()
            .collect();
        assert!((pcm16_rms(&loud) - 1000.0).abs() < 1e-6);
    }
}
