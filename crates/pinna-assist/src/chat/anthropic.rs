//! Anthropic's streaming Messages API.
//!
//! With web search on (ADR 0017), the service searches itself: its
//! `server_tool_use` and `web_search_tool_result` blocks arrive in the stream
//! and go back unchanged in the next round of the same request, as Anthropic
//! requires when the round also called a tool or paused (`pause_turn`).

use std::collections::BTreeMap;

use futures_core::{future::BoxFuture, stream::BoxStream};
use pinna_http::SseEvent;
use pinna_mcp::{ToolCall, ToolOutput};
use serde_json::{Value, json};

use super::{Chat, ChatDelta, ChatRequest, Message, protocol_error, response_stream};
use crate::{
    error::{ProviderError, Slot},
    http::Endpoint,
    presets::{ChatProtocol, PresetId},
};

/// The server tool that searches. The basic version: the later ones filter
/// results by running code at the service, which costs a voice reply time,
/// and aren't eligible for zero data retention by default (ADR 0017).
const WEB_SEARCH_TOOL: &str = "web_search_20250305";
/// Searches the service may run for one request. Anthropic counts them
/// across the rounds of a request, failed ones included.
const SEARCHES_MAX: u32 = 2;

#[derive(Clone)]
pub struct AnthropicChat {
    endpoint: Endpoint,
    model: String,
}

impl AnthropicChat {
    pub fn new(endpoint: Endpoint, model: impl Into<String>) -> Self {
        Self {
            endpoint,
            model: model.into(),
        }
    }

    fn request_json(&self, req: &ChatRequest<'_>) -> Value {
        let mut messages = Vec::new();
        let mut tool_results = Vec::new();
        for message in req.messages {
            match message {
                Message::ToolResult {
                    call_id, output, ..
                } => tool_results.push(tool_result(call_id, output)),
                Message::User(text) => {
                    flush_tool_results(&mut messages, &mut tool_results);
                    messages.push(json!({
                        "role": "user",
                        "content": [{"type": "text", "text": text}],
                    }));
                }
                Message::Assistant {
                    content: Some(content),
                    ..
                } => {
                    flush_tool_results(&mut messages, &mut tool_results);
                    messages.push(json!({"role": "assistant", "content": content}));
                }
                Message::Assistant { text, calls, .. } => {
                    flush_tool_results(&mut messages, &mut tool_results);
                    let mut content = Vec::new();
                    if !text.is_empty() {
                        content.push(json!({"type": "text", "text": text}));
                    }
                    content.extend(calls.iter().map(|call| {
                        json!({
                            "type": "tool_use",
                            "id": call.id,
                            "name": call.name,
                            "input": call.args,
                        })
                    }));
                    messages.push(json!({"role": "assistant", "content": content}));
                }
            }
        }
        flush_tool_results(&mut messages, &mut tool_results);

        let mut body = json!({
            "model": self.model,
            "system": req.system,
            "messages": messages,
            "max_tokens": req.max_tokens,
            "stream": true,
        });
        let mut tools: Vec<Value> = req
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.input_schema,
                })
            })
            .collect();
        if req.web_search {
            tools.push(json!({
                "type": WEB_SEARCH_TOOL,
                "name": "web_search",
                "max_uses": SEARCHES_MAX,
            }));
        }
        if !tools.is_empty() {
            body["tools"] = Value::Array(tools);
            // Also stops the service's own searches.
            if !req.calls_allowed {
                body["tool_choice"] = json!({"type": "none"});
            }
        }
        if let Some(user) = req.user {
            body["metadata"] = json!({"user_id": user});
        }
        body
    }
}

fn tool_result(call_id: &str, output: &ToolOutput) -> Value {
    json!({
        "type": "tool_result",
        "tool_use_id": call_id,
        "content": output.text,
        "is_error": output.is_error,
    })
}

fn flush_tool_results(messages: &mut Vec<Value>, results: &mut Vec<Value>) {
    if !results.is_empty() {
        messages.push(json!({
            "role": "user",
            "content": std::mem::take(results),
        }));
    }
}

impl Chat for AnthropicChat {
    fn stream<'a>(
        &'a self,
        req: ChatRequest<'a>,
    ) -> BoxFuture<'a, Result<BoxStream<'a, Result<ChatDelta, ProviderError>>, ProviderError>> {
        Box::pin(async move {
            let mut request = self.endpoint.http.post(self.endpoint.url("/v1/messages"));
            if let Some((name, value)) = ChatProtocol::Anthropic.version_header() {
                request = request.header(name, value);
            }
            let request = request.json(&self.request_json(&req));
            let response = self.endpoint.send(request, Slot::Chat).await?;
            let mut decoder = Decoder::default();
            Ok(response_stream(
                response,
                self.endpoint.preset,
                self.endpoint.clock_synced,
                move |event| decoder.parse(event),
            ))
        })
    }
}

#[derive(Default)]
struct Decoder {
    tools: BTreeMap<usize, PendingTool>,
    /// The round's blocks by index, to send back when it held a server block.
    blocks: BTreeMap<usize, Block>,
    /// A block came that only the service knows, such as a search.
    server_blocks: bool,
    paused: bool,
    input: u64,
    output: u64,
    usage_seen: bool,
    searches: u64,
}

/// One block of the round as it goes back. Thinking is left out, as it was
/// before web search: the turn is rebuilt without it.
enum Block {
    Text(String),
    Call(ToolCall),
    /// A block only the service reads, kept as it came, with the input that
    /// streamed for it (a search's query).
    Server {
        block: Value,
        input: String,
    },
}

impl Decoder {
    fn parse(&mut self, event: Option<SseEvent>) -> Result<Vec<ChatDelta>, ProviderError> {
        let Some(event) = event else {
            return Err(protocol_error(PresetId::Anthropic));
        };
        let value: Value =
            serde_json::from_str(&event.data).map_err(|_| protocol_error(PresetId::Anthropic))?;
        let kind = event
            .event
            .as_deref()
            .or_else(|| value["type"].as_str())
            .unwrap_or("");
        match kind {
            "message_start" => {
                self.record_usage(&value["message"]["usage"]);
                Ok(Vec::new())
            }
            "content_block_start" => self.start_block(&value),
            "content_block_delta" => self.delta(&value),
            "content_block_stop" => self.stop_block(index(&value)?),
            "message_delta" => {
                self.record_usage(&value["usage"]);
                if value["delta"]["stop_reason"].as_str() == Some("pause_turn") {
                    self.paused = true;
                }
                Ok(Vec::new())
            }
            "message_stop" => {
                let mut deltas = Vec::new();
                for (index, tool) in std::mem::take(&mut self.tools) {
                    let call = finish_tool(tool);
                    self.blocks.insert(index, Block::Call(call.clone()));
                    deltas.push(ChatDelta::Call(call));
                }
                if self.server_blocks || self.paused {
                    deltas.push(ChatDelta::Content(self.content()?));
                }
                if self.paused {
                    deltas.push(ChatDelta::Paused);
                }
                if self.usage_seen {
                    deltas.push(ChatDelta::Usage {
                        input: self.input,
                        output: self.output,
                    });
                }
                if self.searches > 0 {
                    deltas.push(ChatDelta::Searches(self.searches));
                }
                deltas.push(ChatDelta::End);
                Ok(deltas)
            }
            "error" => Err(protocol_error(PresetId::Anthropic)),
            // Pings, signatures and new non-content events carry nothing to say.
            _ => Ok(Vec::new()),
        }
    }

    fn start_block(&mut self, value: &Value) -> Result<Vec<ChatDelta>, ProviderError> {
        let block = &value["content_block"];
        match block["type"].as_str() {
            Some("text") => {
                let text = block["text"].as_str().unwrap_or_default();
                self.blocks
                    .insert(index(value)?, Block::Text(text.to_owned()));
                Ok(if text.is_empty() {
                    Vec::new()
                } else {
                    vec![ChatDelta::Text(text.to_owned())]
                })
            }
            Some("tool_use") => {
                let id = required_string(block, "id")?;
                let name = required_string(block, "name")?;
                let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                let arguments = if input == json!({}) {
                    String::new()
                } else {
                    input.to_string()
                };
                self.tools.insert(
                    index(value)?,
                    PendingTool {
                        id,
                        name,
                        arguments,
                    },
                );
                Ok(Vec::new())
            }
            // Thinking and redacted thinking are never part of the spoken reply.
            Some("thinking" | "redacted_thinking") => Ok(Vec::new()),
            // A search, its results, or a block this adapter doesn't know:
            // the service wants it back as it came.
            _ => {
                self.blocks.insert(
                    index(value)?,
                    Block::Server {
                        block: block.clone(),
                        input: String::new(),
                    },
                );
                self.server_blocks = true;
                Ok(Vec::new())
            }
        }
    }

    fn delta(&mut self, value: &Value) -> Result<Vec<ChatDelta>, ProviderError> {
        let delta = &value["delta"];
        match delta["type"].as_str() {
            Some("text_delta") => {
                let text = required_string(delta, "text")?;
                if let Some(Block::Text(kept)) = self.blocks.get_mut(&index(value)?) {
                    kept.push_str(&text);
                }
                Ok(if text.is_empty() {
                    Vec::new()
                } else {
                    vec![ChatDelta::Text(text)]
                })
            }
            Some("input_json_delta") => {
                let fragment = required_string(delta, "partial_json")?;
                let index = index(value)?;
                if let Some(tool) = self.tools.get_mut(&index) {
                    tool.arguments.push_str(&fragment);
                } else if let Some(Block::Server { input, .. }) = self.blocks.get_mut(&index) {
                    input.push_str(&fragment);
                } else {
                    return Err(protocol_error(PresetId::Anthropic));
                }
                Ok(Vec::new())
            }
            // Thinking deltas, signatures and citations are deliberately
            // dropped: a spoken reply names its source in words.
            _ => Ok(Vec::new()),
        }
    }

    fn stop_block(&mut self, index: usize) -> Result<Vec<ChatDelta>, ProviderError> {
        if let Some(tool) = self.tools.remove(&index) {
            let call = finish_tool(tool);
            self.blocks.insert(index, Block::Call(call.clone()));
            return Ok(vec![ChatDelta::Call(call)]);
        }
        if let Some(Block::Server { block, input }) = self.blocks.get_mut(&index)
            && !input.trim().is_empty()
        {
            block["input"] =
                serde_json::from_str(input).map_err(|_| protocol_error(PresetId::Anthropic))?;
            input.clear();
        }
        Ok(Vec::new())
    }

    /// The round as it goes back, in the order it came.
    fn content(&mut self) -> Result<Value, ProviderError> {
        let mut content = Vec::new();
        for block in std::mem::take(&mut self.blocks).into_values() {
            match block {
                Block::Text(text) if text.is_empty() => {}
                Block::Text(text) => content.push(json!({"type": "text", "text": text})),
                Block::Call(call) => content.push(json!({
                    "type": "tool_use",
                    "id": call.id,
                    "name": call.name,
                    "input": call.args,
                })),
                // A block whose input never stopped is not one to send back.
                Block::Server { input, .. } if !input.trim().is_empty() => {
                    return Err(protocol_error(PresetId::Anthropic));
                }
                Block::Server { block, .. } => content.push(block),
            }
        }
        Ok(Value::Array(content))
    }

    fn record_usage(&mut self, usage: &Value) {
        if let Some(input) = usage["input_tokens"].as_u64() {
            self.input = self.input.max(input);
            self.usage_seen = true;
        }
        if let Some(output) = usage["output_tokens"].as_u64() {
            // Anthropic reports a cumulative output count in each message delta.
            self.output = self.output.max(output);
            self.usage_seen = true;
        }
        if let Some(searches) = usage["server_tool_use"]["web_search_requests"].as_u64() {
            self.searches = self.searches.max(searches);
        }
    }
}

struct PendingTool {
    id: String,
    name: String,
    arguments: String,
}

fn finish_tool(tool: PendingTool) -> ToolCall {
    let raw = if tool.arguments.trim().is_empty() {
        "{}"
    } else {
        &tool.arguments
    };
    let args = serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()));
    ToolCall {
        id: tool.id,
        name: tool.name,
        args,
    }
}

fn index(value: &Value) -> Result<usize, ProviderError> {
    value["index"]
        .as_u64()
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| protocol_error(PresetId::Anthropic))
}

fn required_string(value: &Value, field: &str) -> Result<String, ProviderError> {
    value[field]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| protocol_error(PresetId::Anthropic))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures_util::StreamExt;
    use pinna_http::{ClientKind, client, reqwest::Method};
    use pinna_mcp::ToolSpec;

    use super::*;
    use crate::testing::{FakeResponse, FakeServer};

    fn adapter(server: &FakeServer) -> AnthropicChat {
        let endpoint = Endpoint::new(
            client(ClientKind::Provider { read: None }),
            &server.url(""),
            ChatProtocol::Anthropic.auth(Some(pinna_http::Secret::new("anthropic-test-key"))),
            PresetId::Anthropic,
            || true,
        );
        AnthropicChat::new(endpoint, "claude-test")
    }

    async fn collect(
        chat: &AnthropicChat,
        request: ChatRequest<'_>,
    ) -> Vec<Result<ChatDelta, ProviderError>> {
        chat.stream(request).await.unwrap().collect().await
    }

    fn event(kind: &str, value: Value) -> String {
        format!("event: {kind}\ndata: {value}\n\n")
    }

    #[tokio::test]
    async fn text_is_streamed_thinking_is_dropped_and_usage_is_summed() {
        let server = FakeServer::start().await;
        let chunks = [
            event(
                "message_start",
                json!({"type": "message_start", "message": {"usage": {
                    "input_tokens": 17,
                    "output_tokens": 1
                }}}),
            ),
            event(
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "thinking", "thinking": "hidden"}}),
            ),
            event(
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "thinking_delta", "thinking": "still hidden"}}),
            ),
            event("content_block_stop", json!({"index": 0})),
            event(
                "content_block_start",
                json!({"index": 1, "content_block": {"type": "text", "text": ""}}),
            ),
            event(
                "content_block_delta",
                json!({"index": 1, "delta": {"type": "text_delta", "text": "It is sunny."}}),
            ),
            event("content_block_stop", json!({"index": 1})),
            event(
                "message_delta",
                json!({"delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 5}}),
            ),
            event("message_stop", json!({"type": "message_stop"})),
        ];
        server.script(
            Method::POST,
            "/v1/messages",
            FakeResponse::sse(chunks, Duration::from_millis(1)),
        );

        let deltas = collect(
            &adapter(&server),
            ChatRequest {
                system: "Be brief.",
                messages: &[],
                tools: &[],
                calls_allowed: true,
                max_tokens: 500,
                user: None,
                web_search: false,
            },
        )
        .await;
        assert_eq!(
            deltas,
            vec![
                Ok(ChatDelta::Text("It is sunny.".into())),
                Ok(ChatDelta::Usage {
                    input: 17,
                    output: 5,
                }),
                Ok(ChatDelta::End),
            ]
        );
    }

    #[tokio::test]
    async fn a_tool_call_assembles_input_json_deltas() {
        let server = FakeServer::start().await;
        let chunks = [
            event(
                "content_block_start",
                json!({"index": 2, "content_block": {
                    "type": "tool_use",
                    "id": "toolu-1",
                    "name": "weather",
                    "input": {}
                }}),
            ),
            event(
                "content_block_delta",
                json!({"index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"city\":"}}),
            ),
            event(
                "content_block_delta",
                json!({"index": 2, "delta": {"type": "input_json_delta", "partial_json": "\"Paris\"}"}}),
            ),
            event("content_block_stop", json!({"index": 2})),
            event("message_stop", json!({})),
        ];
        server.script(
            Method::POST,
            "/v1/messages",
            FakeResponse::sse(chunks, Duration::ZERO),
        );

        let deltas = collect(
            &adapter(&server),
            ChatRequest {
                system: "Be brief.",
                messages: &[],
                tools: &[],
                calls_allowed: true,
                max_tokens: 500,
                user: None,
                web_search: false,
            },
        )
        .await;
        assert_eq!(
            deltas,
            vec![
                Ok(ChatDelta::Call(ToolCall {
                    id: "toolu-1".into(),
                    name: "weather".into(),
                    args: json!({"city": "Paris"}),
                })),
                Ok(ChatDelta::End),
            ]
        );
    }

    #[tokio::test]
    async fn tool_results_round_trip_in_one_user_message() {
        let server = FakeServer::start().await;
        server.script(
            Method::POST,
            "/v1/messages",
            FakeResponse::sse([event("message_stop", json!({}))], Duration::ZERO),
        );
        let calls = vec![
            ToolCall {
                id: "toolu-1".into(),
                name: "weather".into(),
                args: json!({"city": "Paris"}),
            },
            ToolCall {
                id: "toolu-2".into(),
                name: "time".into(),
                args: json!({"zone": "UTC"}),
            },
        ];
        let messages = [
            Message::User("Check both.".into()),
            Message::Assistant {
                text: "I will check.".into(),
                calls,
                signature: None,
                content: None,
            },
            Message::ToolResult {
                call_id: "toolu-1".into(),
                name: "weather".into(),
                output: ToolOutput::ok("Sunny"),
            },
            Message::ToolResult {
                call_id: "toolu-2".into(),
                name: "time".into(),
                output: ToolOutput::error("Unknown zone"),
            },
        ];
        let tools = [ToolSpec {
            name: "weather".into(),
            description: "Current weather".into(),
            input_schema: json!({"type": "object"}),
        }];

        let deltas = collect(
            &adapter(&server),
            ChatRequest {
                system: "Speak plainly.",
                messages: &messages,
                tools: &tools,
                calls_allowed: true,
                max_tokens: 500,
                user: None,
                web_search: false,
            },
        )
        .await;
        assert_eq!(deltas, vec![Ok(ChatDelta::End)]);

        let requests = server.requests();
        let request = &requests[0];
        assert_eq!(request.header("x-api-key"), Some("anthropic-test-key"));
        assert_eq!(request.header("anthropic-version"), Some("2023-06-01"));
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["system"], "Speak plainly.");
        assert_eq!(body["tools"][0]["input_schema"], json!({"type": "object"}));
        assert_eq!(body["messages"][1]["content"][0]["type"], "text");
        assert_eq!(body["messages"][1]["content"][1]["type"], "tool_use");
        assert_eq!(
            body["messages"][1]["content"][1]["input"],
            json!({"city": "Paris"})
        );
        assert_eq!(body["messages"][2]["role"], "user");
        let results = body["messages"][2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["tool_use_id"], "toolu-1");
        assert_eq!(results[0]["content"], "Sunny");
        assert_eq!(results[0]["is_error"], false);
        assert_eq!(results[1]["tool_use_id"], "toolu-2");
        assert_eq!(results[1]["content"], "Unknown zone");
        assert_eq!(results[1]["is_error"], true);
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn the_last_round_forbids_calls_but_keeps_the_tools() {
        let server = FakeServer::start().await;
        let tools = [ToolSpec {
            name: "weather".into(),
            description: "Weather".into(),
            input_schema: json!({"type": "object"}),
        }];
        let messages = [Message::User("Hi.".into())];
        let last = ChatRequest {
            system: "Be brief.",
            messages: &messages,
            tools: &tools,
            calls_allowed: false,
            max_tokens: 10,
            user: None,
            web_search: false,
        };
        let body = adapter(&server).request_json(&last);
        assert_eq!(body["tool_choice"], json!({"type": "none"}));
        assert_eq!(body["tools"].as_array().map(Vec::len), Some(1));
        let open = ChatRequest {
            calls_allowed: true,
            ..last
        };
        assert!(
            adapter(&server)
                .request_json(&open)
                .get("tool_choice")
                .is_none()
        );
        let none = ChatRequest { tools: &[], ..last };
        let body = adapter(&server).request_json(&none);
        assert!(body.get("tools").is_none() && body.get("tool_choice").is_none());
    }

    /// Feeds whole events to a fresh decoder, as the stream would.
    fn decode(events: &[(&str, Value)]) -> Vec<ChatDelta> {
        let mut decoder = Decoder::default();
        let mut deltas = Vec::new();
        for (kind, data) in events {
            deltas.extend(
                decoder
                    .parse(Some(SseEvent {
                        event: Some((*kind).into()),
                        data: data.to_string(),
                    }))
                    .unwrap(),
            );
        }
        deltas
    }

    fn search_result() -> Value {
        json!({
            "type": "web_search_tool_result",
            "tool_use_id": "srvtoolu-1",
            "content": [{
                "type": "web_search_result",
                "url": "https://example.com/bakery",
                "title": "Bakery",
                "encrypted_content": "opaque-1",
                "page_age": "1 December 2026"
            }]
        })
    }

    /// A round that thinks, says a sentence, searches, answers with a
    /// citation and calls a device tool, as Anthropic streams it.
    fn searched_round(stop_reason: &str) -> Vec<(&'static str, Value)> {
        vec![
            (
                "message_start",
                json!({"message": {"usage": {"input_tokens": 40, "output_tokens": 1}}}),
            ),
            (
                "content_block_start",
                json!({"index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            ),
            (
                "content_block_delta",
                json!({"index": 0, "delta": {"type": "signature_delta", "signature": "sig"}}),
            ),
            ("content_block_stop", json!({"index": 0})),
            (
                "content_block_start",
                json!({"index": 1, "content_block": {"type": "text", "text": ""}}),
            ),
            (
                "content_block_delta",
                json!({"index": 1, "delta": {"type": "text_delta", "text": "Let me look. "}}),
            ),
            ("content_block_stop", json!({"index": 1})),
            (
                "content_block_start",
                json!({"index": 2, "content_block": {
                    "type": "server_tool_use", "id": "srvtoolu-1", "name": "web_search"
                }}),
            ),
            (
                "content_block_delta",
                json!({"index": 2, "delta": {"type": "input_json_delta", "partial_json": "{\"query\":"}}),
            ),
            (
                "content_block_delta",
                json!({"index": 2, "delta": {"type": "input_json_delta", "partial_json": "\"bakery hours\"}"}}),
            ),
            ("content_block_stop", json!({"index": 2})),
            (
                "content_block_start",
                json!({"index": 3, "content_block": search_result()}),
            ),
            ("content_block_stop", json!({"index": 3})),
            (
                "content_block_start",
                json!({"index": 4, "content_block": {"type": "text", "text": "", "citations": []}}),
            ),
            (
                "content_block_delta",
                json!({"index": 4, "delta": {"type": "citations_delta", "citation": {
                    "type": "web_search_result_location",
                    "url": "https://example.com/bakery",
                    "encrypted_index": "opaque-index"
                }}}),
            ),
            (
                "content_block_delta",
                json!({"index": 4, "delta": {"type": "text_delta", "text": "It closes at six."}}),
            ),
            ("content_block_stop", json!({"index": 4})),
            (
                "content_block_start",
                json!({"index": 5, "content_block": {
                    "type": "tool_use", "id": "toolu-1", "name": "set_timer", "input": {}
                }}),
            ),
            (
                "content_block_delta",
                json!({"index": 5, "delta": {"type": "input_json_delta", "partial_json": "{\"seconds\":60}"}}),
            ),
            ("content_block_stop", json!({"index": 5})),
            (
                "message_delta",
                json!({"delta": {"stop_reason": stop_reason}, "usage": {
                    "output_tokens": 30,
                    "server_tool_use": {"web_search_requests": 1}
                }}),
            ),
            ("message_stop", json!({})),
        ]
    }

    fn timer_call() -> ToolCall {
        ToolCall {
            id: "toolu-1".into(),
            name: "set_timer".into(),
            args: json!({"seconds": 60}),
        }
    }

    fn searched_content() -> Value {
        json!([
            {"type": "text", "text": "Let me look. "},
            {
                "type": "server_tool_use",
                "id": "srvtoolu-1",
                "name": "web_search",
                "input": {"query": "bakery hours"}
            },
            search_result(),
            {"type": "text", "text": "It closes at six."},
            {
                "type": "tool_use",
                "id": "toolu-1",
                "name": "set_timer",
                "input": {"seconds": 60}
            },
        ])
    }

    #[test]
    fn a_searched_round_comes_back_in_order_without_thinking_or_citations() {
        assert_eq!(
            decode(&searched_round("tool_use")),
            vec![
                ChatDelta::Text("Let me look. ".into()),
                ChatDelta::Text("It closes at six.".into()),
                ChatDelta::Call(timer_call()),
                ChatDelta::Content(searched_content()),
                ChatDelta::Usage {
                    input: 40,
                    output: 30,
                },
                ChatDelta::Searches(1),
                ChatDelta::End,
            ]
        );
    }

    #[test]
    fn a_paused_round_ends_with_its_search_unanswered() {
        let mut events = searched_round("pause_turn");
        // Paused after the search was asked for, before its results.
        events.drain(11..events.len() - 2);
        let deltas = decode(&events);
        assert_eq!(
            deltas[1..],
            [
                ChatDelta::Content(json!([
                    {"type": "text", "text": "Let me look. "},
                    {
                        "type": "server_tool_use",
                        "id": "srvtoolu-1",
                        "name": "web_search",
                        "input": {"query": "bakery hours"}
                    },
                ])),
                ChatDelta::Paused,
                ChatDelta::Usage {
                    input: 40,
                    output: 30,
                },
                ChatDelta::Searches(1),
                ChatDelta::End,
            ]
        );
    }

    #[test]
    fn a_server_block_cut_before_its_input_ended_is_a_protocol_error() {
        let mut decoder = Decoder::default();
        for (kind, data) in &searched_round("tool_use")[7..9] {
            decoder
                .parse(Some(SseEvent {
                    event: Some((*kind).into()),
                    data: data.to_string(),
                }))
                .unwrap();
        }
        let stop = decoder.parse(Some(SseEvent {
            event: Some("message_stop".into()),
            data: "{}".into(),
        }));
        assert!(stop.is_err());
    }

    fn offline() -> AnthropicChat {
        let endpoint = Endpoint::new(
            client(ClientKind::Provider { read: None }),
            "http://127.0.0.1:9",
            ChatProtocol::Anthropic.auth(None),
            PresetId::Anthropic,
            || true,
        );
        AnthropicChat::new(endpoint, "claude-test")
    }

    #[test]
    fn web_search_adds_the_server_tool_with_its_limit() {
        let request = ChatRequest {
            system: "Be brief.",
            messages: &[],
            tools: &[],
            calls_allowed: true,
            max_tokens: 500,
            user: None,
            web_search: true,
        };
        let body = offline().request_json(&request);
        assert_eq!(
            body["tools"],
            json!([{"type": "web_search_20250305", "name": "web_search", "max_uses": 2}])
        );
        assert!(body.get("tool_choice").is_none());

        // The last round stops the service's searches too.
        let last = ChatRequest {
            calls_allowed: false,
            ..request
        };
        assert_eq!(
            offline().request_json(&last)["tool_choice"],
            json!({"type": "none"})
        );

        let off = ChatRequest {
            web_search: false,
            ..request
        };
        assert!(offline().request_json(&off).get("tools").is_none());
    }

    #[test]
    fn a_searched_round_goes_back_unchanged_before_its_results() {
        let messages = [
            Message::User("When does the bakery close? Then set a timer.".into()),
            Message::Assistant {
                text: "Let me look. It closes at six.".into(),
                calls: vec![timer_call()],
                signature: None,
                content: Some(searched_content()),
            },
            Message::ToolResult {
                call_id: "toolu-1".into(),
                name: "set_timer".into(),
                output: ToolOutput::ok("Timer set."),
            },
        ];
        let body = offline().request_json(&ChatRequest {
            system: "Be brief.",
            messages: &messages,
            tools: &[],
            calls_allowed: true,
            max_tokens: 500,
            user: None,
            web_search: true,
        });
        assert_eq!(
            body["messages"][1],
            json!({"role": "assistant", "content": searched_content()})
        );
        assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "toolu-1");
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);
    }
}
