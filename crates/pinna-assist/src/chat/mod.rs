//! Streaming brain protocols and their shared message vocabulary.
//!
//! Each adapter has a pure JSON/SSE codec and a small HTTP shell. Tool-call
//! fragments are assembled here so the tool loop receives complete values.

use std::{collections::VecDeque, pin::Pin, sync::Arc};

use bytes::Bytes;
use futures_core::{
    future::BoxFuture,
    stream::{BoxStream, Stream},
};
use futures_util::{FutureExt as _, StreamExt, stream};
use pinna_http::{SseDecoder, SseEvent, reqwest};
use pinna_mcp::{ToolCall, ToolSpec};
use reqwest::Response;
use serde_json::Value;

use crate::{
    error::{ProviderError, Reason, Slot},
    http::{self, Endpoint},
    presets::{ChatProtocol, PresetId, Reasoning},
};

mod anthropic;
mod gemini;
mod openai;

pub use anthropic::AnthropicChat;
pub use gemini::GeminiChat;
pub use openai::OpenAiChat;

/// The adapter for a protocol, with the model to ask for.
/// `reasoning` reaches only the OpenAI-compatible protocol: Anthropic's and
/// Gemini's thinking controls differ per model (ADR 0017).
pub fn adapter(
    protocol: ChatProtocol,
    endpoint: Endpoint,
    model: String,
    reasoning: Option<Reasoning>,
) -> Arc<dyn Chat> {
    match protocol {
        ChatProtocol::OpenAi => Arc::new(OpenAiChat::new(endpoint, model).reasoning(reasoning)),
        ChatProtocol::Anthropic => Arc::new(AnthropicChat::new(endpoint, model)),
        ChatProtocol::Gemini => Arc::new(GeminiChat::new(endpoint, model)),
    }
}

const SSE_LINE_MAX: usize = 256 * 1024;
/// One streamed reply, whole. The line limit alone doesn't bound an event:
/// `data:` lines without a blank line pile up in the decoder. Reasoning
/// tokens arrive and are dropped, so this leaves plenty of room.
const SSE_BODY_MAX: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum ChatDelta {
    Text(String),
    Call(ToolCall),
    /// An opaque token the provider wants back with the round's calls
    /// (Gemini's `thoughtSignature`).
    Signature(String),
    /// The round's assistant content as the provider sent it, when it holds
    /// blocks that must go back unchanged (Anthropic's web search blocks).
    /// Comes once, before [`ChatDelta::End`].
    Content(Value),
    /// The service paused its own loop (Anthropic's `pause_turn`): the round
    /// goes back unchanged, with nothing after it, to resume.
    Paused,
    Usage {
        input: u64,
        output: u64,
    },
    /// Web searches the service ran for this round.
    Searches(u64),
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    User(String),
    Assistant {
        text: String,
        calls: Vec<ToolCall>,
        /// What [`ChatDelta::Signature`] carried for these calls; sent back
        /// unchanged by the adapter that asked for it.
        signature: Option<String>,
        /// What [`ChatDelta::Content`] carried for this round. The adapter
        /// that sent it sends it back in place of `text` and `calls`; the
        /// others build the turn from those.
        content: Option<Value>,
    },
    ToolResult {
        call_id: String,
        name: String,
        output: pinna_mcp::ToolOutput,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct ChatRequest<'a> {
    pub system: &'a str,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    /// The brain may call `tools` this round. On the last round of a tool
    /// loop the tools are still sent, because the conversation already holds
    /// calls to them, but the provider is told not to call any.
    pub calls_allowed: bool,
    pub max_tokens: u32,
    pub user: Option<&'a str>,
    /// Ask the service to search the web when the model needs it (ADR 0017).
    /// Only an adapter whose service searches reads it.
    pub web_search: bool,
}

pub trait Chat: Send + Sync {
    fn stream<'a>(
        &'a self,
        req: ChatRequest<'a>,
    ) -> BoxFuture<'a, Result<BoxStream<'a, Result<ChatDelta, ProviderError>>, ProviderError>>;
}

type BodyStream = Pin<Box<dyn Stream<Item = Result<Bytes, reqwest::Error>> + Send>>;

struct SseEvents {
    body: BodyStream,
    decoder: SseDecoder,
    pending: VecDeque<SseEvent>,
    eof: bool,
    /// Bytes read from the body so far.
    read: usize,
    preset: PresetId,
    clock_synced: fn() -> bool,
}

impl SseEvents {
    fn new(response: Response, preset: PresetId, clock_synced: fn() -> bool) -> Self {
        Self {
            body: Box::pin(response.bytes_stream()),
            decoder: SseDecoder::new(SSE_LINE_MAX),
            pending: VecDeque::new(),
            eof: false,
            read: 0,
            preset,
            clock_synced,
        }
    }

    async fn next(&mut self) -> Option<Result<SseEvent, ProviderError>> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Some(Ok(event));
            }
            if self.eof {
                return None;
            }
            match self.body.next().await {
                Some(Ok(chunk)) => {
                    self.read = self.read.saturating_add(chunk.len());
                    if self.read > SSE_BODY_MAX {
                        self.eof = true;
                        return Some(Err(provider_error(self.preset, Reason::TooLarge)));
                    }
                    match self.decoder.push(&chunk) {
                        Ok(events) => self.pending.extend(events),
                        Err(_) => {
                            self.eof = true;
                            return Some(Err(provider_error(self.preset, Reason::TooLarge)));
                        }
                    }
                }
                Some(Err(error)) => {
                    self.eof = true;
                    return Some(Err(http::network_error(
                        Slot::Chat,
                        self.preset,
                        &error,
                        self.clock_synced,
                    )));
                }
                None => {
                    self.eof = true;
                    return self.decoder.finish().map(Ok);
                }
            }
        }
    }
}

/// Convert a response into deltas. The parser receives `None` at end of input
/// and decides whether that is a normal end or a cut stream for its protocol.
fn response_stream<F>(
    response: Response,
    preset: PresetId,
    clock_synced: fn() -> bool,
    parser: F,
) -> BoxStream<'static, Result<ChatDelta, ProviderError>>
where
    F: FnMut(Option<SseEvent>) -> Result<Vec<ChatDelta>, ProviderError> + Send + 'static,
{
    let events = SseEvents::new(response, preset, clock_synced);
    let state = (events, parser, VecDeque::new(), false);
    stream::unfold(
        state,
        |(mut events, mut parser, mut pending, mut done)| async move {
            loop {
                if let Some(delta) = pending.pop_front() {
                    return Some((Ok(delta), (events, parser, pending, done)));
                }
                if done {
                    return None;
                }
                let event = match events.next().await {
                    Some(Ok(event)) => Some(event),
                    Some(Err(error)) => {
                        return Some((Err(error), (events, parser, pending, true)));
                    }
                    None => None,
                };
                match parser(event) {
                    Ok(deltas) => {
                        done = deltas.iter().any(|delta| matches!(delta, ChatDelta::End));
                        if done {
                            // The caller stops reading at the end, so the
                            // body's own end isn't read. Take it if it is
                            // already there, so the debugging timeline shows
                            // the request as done, not stopped.
                            let _ = events.next().now_or_never();
                        }
                        pending.extend(deltas);
                    }
                    Err(error) => {
                        return Some((Err(error), (events, parser, pending, true)));
                    }
                }
            }
        },
    )
    .boxed()
}

fn provider_error(preset: PresetId, reason: Reason) -> ProviderError {
    ProviderError::new(Slot::Chat, preset, reason)
}

fn protocol_error(preset: PresetId) -> ProviderError {
    provider_error(preset, Reason::Protocol)
}
