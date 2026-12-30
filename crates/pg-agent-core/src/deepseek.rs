use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    StopReason,
    cancel::CancellationToken,
    chat_wire::{append_name, local_name, request_body},
    error::{AgentError, AgentResult},
    loop_engine::{ModelAction, ModelAdapter, ModelRequest, ModelResponse, TokenUsage},
    streaming::{ModelStreamEvent, ToolCallDelta},
};

#[derive(Debug, Clone, PartialEq)]
pub struct DeepSeekConfig {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

impl DeepSeekConfig {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: "https://api.deepseek.com".into(),
            model: "deepseek-chat".into(),
            reasoning_effort: None,
        }
    }

    pub fn chat_completions_url(&self) -> String {
        format!("{}/chat/completions", self.base_url.trim_end_matches('/'))
    }

    pub fn validate(&self) -> AgentResult<()> {
        if self.api_key.trim().is_empty() {
            return Err(AgentError::MissingApiKey);
        }
        if self.model.trim().is_empty() {
            return Err(AgentError::InvalidEvent("model must not be empty".into()));
        }
        Ok(())
    }
}

pub(crate) fn check_cancelled(token: &CancellationToken) -> AgentResult<()> {
    if token.is_cancelled() {
        return Err(AgentError::Cancelled);
    }
    Ok(())
}

type HttpStreamParser = fn(
    Box<dyn Read + Send + Sync>,
    &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
    &CancellationToken,
) -> AgentResult<ModelResponse>;

// ureq's blocking reader cannot be woken by a token. Keep callbacks on the
// caller's thread and bound the reader's lifetime by the HTTP request timeout.
pub(crate) fn stream_http(
    request: ureq::Request,
    body: Value,
    parse: HttpStreamParser,
    on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
    cancellation: &CancellationToken,
) -> AgentResult<ModelResponse> {
    let token = cancellation.clone();
    let (sender, receiver) = mpsc::sync_channel(0);
    let (resume, ready) = mpsc::sync_channel(1);
    let reader = std::thread::Builder::new()
        .name("agent-sse".into())
        .spawn(move || {
            check_cancelled(&token)?;
            let response = request
                .send_json(body)
                .map_err(|error| AgentError::Http(error.to_string()))?;
            parse(
                response.into_reader(),
                &mut |event| {
                    sender.send(event).map_err(|_| AgentError::Cancelled)?;
                    // Don't start another blocking read if the callback stops the stream.
                    ready.recv().map_err(|_| AgentError::Cancelled)
                },
                &token,
            )
        })?;

    loop {
        let next = receiver.recv_timeout(Duration::from_millis(25));
        check_cancelled(cancellation)?;
        match next {
            Ok(event) => {
                on_event(event)?;
                check_cancelled(cancellation)?;
                let _ = resume.send(());
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return reader
                    .join()
                    .map_err(|_| AgentError::Stream("SSE reader panicked".into()))?;
            }
        }
    }
}

fn parse_tool_arguments(raw: &str, name: &str, stop_reason: StopReason) -> AgentResult<Value> {
    match serde_json::from_str(raw) {
        Ok(value) => Ok(value),
        Err(_) if stop_reason == StopReason::Length => Ok(serde_json::json!({
            "__truncated_arguments": raw,
        })),
        Err(_) => Err(AgentError::InvalidEvent(format!(
            "invalid tool arguments for {name}"
        ))),
    }
}

pub struct DeepSeekAdapter {
    config: DeepSeekConfig,
}

impl DeepSeekAdapter {
    pub fn new(config: DeepSeekConfig) -> Self {
        Self { config }
    }

    pub fn from_env() -> AgentResult<Self> {
        let api_key = std::env::var("DEEPSEEK_API_KEY").map_err(|_| AgentError::MissingApiKey)?;
        let config = DeepSeekConfig {
            api_key,
            base_url: std::env::var("DEEPSEEK_BASE_URL")
                .unwrap_or_else(|_| "https://api.deepseek.com".into()),
            model: std::env::var("DSH_MODEL").unwrap_or_else(|_| "deepseek-chat".into()),
            reasoning_effort: None,
        };
        Ok(Self::new(config))
    }

    pub fn config(&self) -> &DeepSeekConfig {
        &self.config
    }

    /// Returns JSON null for an invalid request. Use try_build_request_body for details.
    pub fn build_request_body(request: &ModelRequest, model: &str) -> Value {
        Self::build_request_body_with_stream(request, model, false)
    }

    /// Returns JSON null for an invalid request. The transport uses the checked builder.
    pub fn build_request_body_with_stream(
        request: &ModelRequest,
        model: &str,
        stream: bool,
    ) -> Value {
        Self::try_build_request_body(request, model, stream, None).unwrap_or(Value::Null)
    }

    pub fn try_build_request_body(
        request: &ModelRequest,
        model: &str,
        stream: bool,
        reasoning_effort: Option<&str>,
    ) -> AgentResult<Value> {
        let effort = reasoning_effort
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let mut body = request_body(request, model, effort.is_none(), stream, effort)?;
        if effort.is_some() {
            body["thinking"] = json!({"type":"enabled"});
        }
        Ok(body)
    }

    pub fn parse_response_body(body: &str) -> AgentResult<ModelResponse> {
        let response: DeepSeekResponse = serde_json::from_str(body).map_err(AgentError::Json)?;

        let mut actions = Vec::new();
        let Some(choice) = response.choices.first() else {
            return Err(AgentError::InvalidEvent(
                "DeepSeek response has no choices".into(),
            ));
        };
        let stop_reason = StopReason::from_openai(choice.finish_reason.as_deref());

        if let Some(content) = choice.message.content.as_ref()
            && !content.trim().is_empty()
        {
            actions.push(ModelAction::Text(content.clone()));
        }

        if let Some(tool_calls) = choice.message.tool_calls.as_ref() {
            for call in tool_calls {
                let arguments = parse_tool_arguments(
                    &call.function.arguments,
                    &call.function.name,
                    stop_reason,
                )?;
                actions.push(ModelAction::ToolCall {
                    name: local_name(&call.function.name)?,
                    arguments,
                });
            }
        }

        let usage = response.usage.map(DeepSeekUsage::into_token_usage);

        Ok(ModelResponse {
            actions,
            usage,
            stop_reason,
        })
    }
}

impl ModelAdapter for DeepSeekAdapter {
    fn name(&self) -> &str {
        "deepseek"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.config.validate()?;

        let body = Self::try_build_request_body(
            request,
            &self.config.model,
            false,
            self.config.reasoning_effort.as_deref(),
        )?;
        let response = ureq::post(&self.config.chat_completions_url())
            .timeout(std::time::Duration::from_secs(120))
            .set("Authorization", &format!("Bearer {}", self.config.api_key))
            .set("Content-Type", "application/json")
            .send_json(body)
            .map_err(|error| AgentError::Http(error.to_string()))?;
        let text = response
            .into_string()
            .map_err(|error| AgentError::Http(error.to_string()))?;
        Self::parse_response_body(&text)
    }

    fn complete_stream(
        &self,
        request: &ModelRequest,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<ModelResponse> {
        self.complete_stream_with_cancel(request, on_event, &CancellationToken::default())
    }

    fn complete_stream_with_cancel(
        &self,
        request: &ModelRequest,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<ModelResponse> {
        self.config.validate()?;
        check_cancelled(cancellation)?;

        let body = Self::try_build_request_body(
            request,
            &self.config.model,
            true,
            self.config.reasoning_effort.as_deref(),
        )?;
        let post = ureq::post(&self.config.chat_completions_url())
            .timeout(std::time::Duration::from_secs(120))
            .set("Authorization", &format!("Bearer {}", self.config.api_key))
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream");

        stream_http(
            post,
            body,
            Self::parse_sse_stream_with_cancel,
            on_event,
            cancellation,
        )
    }
}

#[derive(Debug, Deserialize)]
struct DeepSeekResponse {
    choices: Vec<DeepSeekChoice>,
    usage: Option<DeepSeekUsage>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekChoice {
    message: DeepSeekMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekMessage {
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<DeepSeekToolCall>>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekToolCall {
    function: DeepSeekFunctionCall,
}

#[derive(Debug, Deserialize)]
struct DeepSeekFunctionCall {
    name: String,
    arguments: String,
}

impl DeepSeekAdapter {
    pub fn parse_sse_stream<R: Read>(
        reader: R,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<ModelResponse> {
        Self::parse_sse_stream_with_cancel(reader, on_event, &CancellationToken::default())
    }

    pub fn parse_sse_stream_with_cancel<R: Read>(
        reader: R,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
        cancellation: &CancellationToken,
    ) -> AgentResult<ModelResponse> {
        check_cancelled(cancellation)?;
        let reader = BufReader::new(reader);
        let mut full_text = String::new();
        let mut tool_calls: BTreeMap<usize, StreamToolCallAccumulator> = BTreeMap::new();
        let mut usage = None;
        let mut stop_reason = None;

        for line_result in reader.lines() {
            check_cancelled(cancellation)?;
            let line = line_result.map_err(AgentError::Io)?;
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                break;
            }

            let chunk: DeepSeekStreamChunk =
                serde_json::from_str(data).map_err(AgentError::Json)?;
            if let Some(chunk_usage) = chunk.usage {
                usage = Some(chunk_usage.into_token_usage());
            }

            let Some(choice) = chunk.choices.first() else {
                continue;
            };
            if choice.finish_reason.is_some() {
                stop_reason = choice.finish_reason.clone();
            }

            if let Some(reasoning) = choice.delta.reasoning_content.as_ref()
                && !reasoning.is_empty()
            {
                on_event(ModelStreamEvent::ReasoningDelta(reasoning.clone()))?;
                check_cancelled(cancellation)?;
            }
            if let Some(content) = choice.delta.content.as_ref()
                && !content.is_empty()
            {
                full_text.push_str(content);
                on_event(ModelStreamEvent::TextDelta(content.clone()))?;
                check_cancelled(cancellation)?;
            }

            if let Some(deltas) = choice.delta.tool_calls.as_ref() {
                for delta in deltas {
                    let accumulator = tool_calls.entry(delta.index).or_default();
                    if let Some(name) = delta.function.name.as_ref() {
                        append_name(&mut accumulator.name, name)?;
                    }
                    if let Some(arguments) = delta.function.arguments.as_ref() {
                        accumulator.arguments.push_str(arguments);
                    }
                    on_event(ModelStreamEvent::ToolCallDelta(ToolCallDelta {
                        index: delta.index,
                        name: delta.function.name.clone(),
                        arguments: delta.function.arguments.clone().unwrap_or_default(),
                    }))?;
                    check_cancelled(cancellation)?;
                }
            }
        }

        check_cancelled(cancellation)?;
        let mut actions = Vec::new();
        if !full_text.trim().is_empty() {
            actions.push(ModelAction::Text(full_text));
        }

        let stop_reason = StopReason::from_openai(stop_reason.as_deref());
        for call in tool_calls.into_values() {
            let arguments = parse_tool_arguments(&call.arguments, &call.name, stop_reason)?;
            actions.push(ModelAction::ToolCall {
                name: local_name(&call.name)?,
                arguments,
            });
        }

        let response = ModelResponse {
            actions,
            usage,
            stop_reason,
        };
        check_cancelled(cancellation)?;
        on_event(ModelStreamEvent::Done(response.clone()))?;
        Ok(response)
    }
}

#[derive(Debug, Deserialize)]
struct DeepSeekStreamChunk {
    choices: Vec<DeepSeekStreamChoice>,
    usage: Option<DeepSeekUsage>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekStreamChoice {
    delta: DeepSeekDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekDelta {
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<DeepSeekToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekToolCallDelta {
    index: usize,
    function: DeepSeekFunctionDelta,
}

#[derive(Debug, Deserialize)]
struct DeepSeekFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Debug, Default)]
struct StreamToolCallAccumulator {
    name: String,
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct DeepSeekUsage {
    prompt_tokens: usize,
    completion_tokens: usize,
    #[serde(default)]
    prompt_cache_hit_tokens: Option<usize>,
}

impl DeepSeekUsage {
    fn into_token_usage(self) -> TokenUsage {
        TokenUsage {
            input_tokens: self.prompt_tokens,
            output_tokens: self.completion_tokens,
            cache_read_tokens: self
                .prompt_cache_hit_tokens
                .unwrap_or(0)
                .min(self.prompt_tokens),
            cache_write_tokens: 0,
        }
    }
}

#[cfg(test)]
mod agent_stream_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, ToolRisk, ToolSpec};
    use serde_json::json;

    fn request() -> ModelRequest {
        ModelRequest {
            messages: vec![
                Message::System {
                    text: "system".into(),
                },
                Message::User {
                    text: "hello".into(),
                },
            ],
            tools: vec![ToolSpec {
                name: "echo".into(),
                description: "Echo".into(),
                parameters: json!({"type": "object"}),
                risk: ToolRisk::ReadOnly,
                ..Default::default()
            }],
        }
    }

    #[test]
    fn builds_deepseek_request_body() {
        let body = DeepSeekAdapter::build_request_body(&request(), "deepseek-chat");

        assert_eq!(body["model"], "deepseek-chat");
        assert_eq!(body["stream"], false);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["tools"][0]["function"]["name"], "echo");
        assert_eq!(body["thinking"]["type"], "disabled");
        assert!(body.get("reasoning_effort").is_none());

        let effort = DeepSeekAdapter::try_build_request_body(
            &request(),
            "deepseek-chat",
            false,
            Some("max"),
        )
        .unwrap();
        assert_eq!(effort["thinking"]["type"], "enabled");
        assert_eq!(effort["reasoning_effort"], "max");
    }

    #[test]
    fn parses_text_response() {
        let body = r#"{
            "choices":[{"message":{"content":"hello"}}],
            "usage":{"prompt_tokens":3,"completion_tokens":5}
        }"#;

        let response = DeepSeekAdapter::parse_response_body(body).unwrap();

        assert_eq!(response.actions, vec![ModelAction::Text("hello".into())]);
        assert_eq!(
            response.usage,
            Some(TokenUsage {
                input_tokens: 3,
                output_tokens: 5,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
            })
        );
    }

    #[test]
    fn parses_sse_stream() {
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let mut events = Vec::new();

        let response = DeepSeekAdapter::parse_sse_stream(sse.as_bytes(), &mut |event| {
            events.push(event);
            Ok(())
        })
        .unwrap();

        assert_eq!(response.actions, vec![ModelAction::Text("hello".into())]);
        assert_eq!(
            events,
            vec![
                ModelStreamEvent::TextDelta("hel".into()),
                ModelStreamEvent::TextDelta("lo".into()),
                ModelStreamEvent::Done(response.clone()),
            ]
        );
    }

    #[test]
    fn parses_tool_call_response() {
        let body = r#"{
            "choices":[{"message":{"content":"","tool_calls":[
                {"function":{"name":"echo","arguments":"{\"text\":\"hi\"}"}}
            ]}}]
        }"#;

        let response = DeepSeekAdapter::parse_response_body(body).unwrap();

        assert_eq!(
            response.actions,
            vec![ModelAction::ToolCall {
                name: "echo".into(),
                arguments: json!({"text": "hi"}),
            }]
        );
    }
}
