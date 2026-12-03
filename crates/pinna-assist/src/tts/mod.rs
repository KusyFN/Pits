//! The text-to-speech slot: one adapter per wire protocol.
//!
//! [`Tts::speak`] resolves once the provider's audio response headers arrive
//! and hands the body back as a byte stream, so the reply player can start
//! before synthesis has finished.

use std::{io, sync::Arc};

use bytes::Bytes;
use futures_core::{future::BoxFuture, stream::BoxStream};
use futures_util::StreamExt;
use pinna_http::reqwest;
use tokio::sync::mpsc;

use crate::{error::ProviderError, http::Endpoint, presets::SpeechProtocol, reply::SpeechAudio};

pub mod elevenlabs;
pub mod openai;

pub use elevenlabs::ElevenLabsTts;
pub use openai::OpenAiTts;

/// The adapter for a protocol: its own model, the owner's voice and, for
/// ElevenLabs, the language.
/// `model` is the slot's own text-to-speech model; `None` is the preset's.
pub fn adapter(
    protocol: SpeechProtocol,
    endpoint: Endpoint,
    voice: String,
    model: Option<String>,
    language: Option<String>,
) -> Arc<dyn Tts> {
    let model = model.unwrap_or_else(|| protocol.tts_model().to_owned());
    match protocol {
        SpeechProtocol::OpenAi => Arc::new(OpenAiTts::new(endpoint, model, voice)),
        SpeechProtocol::ElevenLabs => {
            Arc::new(ElevenLabsTts::new(endpoint, model, voice, language))
        }
    }
}

/// Synthesise one phrase into audio for the voice lane.
pub trait Tts: Send + Sync {
    fn speak<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<SpeechAudio, ProviderError>>;
}

/// The audio body as an `io` stream, which is what the speaker takes.
///
/// A task reads the body as it arrives, whatever the pace of the player. A
/// sentence queued behind others reads only its first audio until its turn
/// comes, and reqwest's read timeout runs on from the last chunk read: a
/// wait longer than the timeout (10 s) failed the sentence's next read with
/// "error decoding response body", although the provider had sent it all.
/// Read here, the timeout counts only the provider's own silences. One
/// sentence's audio is small enough to hold: MP3 at 64 kbit/s.
fn body_stream(response: reqwest::Response) -> BoxStream<'static, io::Result<Bytes>> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut body = response.bytes_stream();
        loop {
            let chunk = tokio::select! {
                chunk = body.next() => chunk,
                // The reply was stopped: close the connection now.
                () = tx.closed() => return,
            };
            let Some(chunk) = chunk else { return };
            let failed = chunk.is_err();
            if tx.send(chunk.map_err(io::Error::other)).is_err() || failed {
                return;
            }
        }
    });
    Box::pin(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}
