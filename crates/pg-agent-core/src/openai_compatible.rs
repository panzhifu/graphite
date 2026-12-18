//! OpenAI-compatible Chat Completions adapter (also used for Ollama).

use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    cancel::CancellationToken,
    deepseek::{local_name, wire_name},
    error::{AgentError, AgentResult},
    loop_engine::{Message, ModelAction, ModelAdapter, ModelRequest, ModelResponse, TokenUsage},
    streaming::{ModelStreamEvent, ToolCallDelta},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq)]
pub struct OpenAiCompatibleConfig {
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
    pub thinking_disabled: bool,
}

impl OpenAiCompatibleConfig {
    pub fn chat_completions_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/chat/completions")
        } else {
            format!("{base}/v1/chat/completions")
        }
    }

    pub fn validate(&self) -> AgentResult<()> {
        if self.model.trim().is_empty() {
            return Err(AgentError::InvalidArguments(
                "model must not be empty".into(),
            ));
        }
        Ok(())
    }
}

pub struct OpenAiCompatibleAdapter {
    config: OpenAiCompatibleConfig,
}

impl OpenAiCompatibleAdapter {
    pub fn new(config: OpenAiCompatibleConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &OpenAiCompatibleConfig {
        &self.config
    }

    fn post(&self, stream: bool) -> ureq::Request {
        let mut request = ureq::post(&self.config.chat_completions_url())
            .timeout(REQUEST_TIMEOUT)
            .set("Content-Type", "application/json");
        if stream {
            request = request.set("Accept", "text/event-stream");
        }
        if let Some(key) = &self.config.api_key {
            request = request.set("Authorization", &format!("Bearer {key}"));
        }
        request
    }

    pub fn build_request_body(
        request: &ModelRequest,
        model: &str,
        thinking_disabled: bool,
    ) -> Value {
        Self::build_request_body_with_stream(request, model, thinking_disabled, false)
    }

    pub fn build_request_body_with_stream(
        request: &ModelRequest,
        model: &str,
        thinking_disabled: bool,
        stream: bool,
    ) -> Value {
        let messages: Vec<Value> = request
            .messages
            .iter()
            .map(|message| match message {
                Message::System { text } => json!({"role": "system", "content": text}),
                Message::User { text } => json!({"role": "user", "content": text}),
                Message::Assistant { text } => json!({"role": "assistant", "content": text}),
                Message::ToolCall {
                    id,
                    name,
                    arguments,
                } => json!({
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": wire_name(name),
                            "arguments": arguments.to_string()
                        }
                    }]
                }),
                Message::ToolResult {
                    call_id,
                    output,
                    ok,
                    ..
                } => json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": format!("{}: {}", if *ok { "ok" } else { "error" }, output),
                }),
            })
            .collect();

        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": wire_name(&tool.name),
                        "description": tool.description,
                        "parameters": tool.parameters,
                    }
                })
            })
            .collect();

        let mut body = json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "stream": stream,
        });
        if thinking_disabled {
            body["thinking"] = json!({"type": "disabled"});
        }
        body
    }

    pub fn parse_response_body(body: &str) -> AgentResult<ModelResponse> {
        let response: OpenAiResponse = serde_json::from_str(body).map_err(AgentError::Json)?;
        let Some(choice) = response.choices.first() else {
            return Err(AgentError::InvalidEvent(
                "OpenAI-compatible response has no choices".into(),
            ));
        };

        let mut actions = Vec::new();
        if let Some(content) = choice.message.content.as_ref()
            && !content.trim().is_empty()
        {
            actions.push(ModelAction::Text(content.clone()));
        }
        if let Some(tool_calls) = choice.message.tool_calls.as_ref() {
            for call in tool_calls {
                let arguments: Value =
                    serde_json::from_str(&call.function.arguments).map_err(|_| {
                        AgentError::InvalidEvent(format!(
                            "invalid tool arguments for {}",
                            call.function.name
                        ))
                    })?;
                actions.push(ModelAction::ToolCall {
                    name: local_name(&call.function.name),
                    arguments,
                });
            }
        }

        let usage = response.usage.map(|usage| TokenUsage {
            input_tokens: usage.prompt_tokens,
            output_tokens: usage.completion_tokens,
        });
        Ok(ModelResponse { actions, usage })
    }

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
        let reader = BufReader::new(reader);
        let mut full_text = String::new();
        let mut tool_calls: Vec<StreamToolCallAccumulator> = Vec::new();
        let mut usage = None;

        for line_result in reader.lines() {
            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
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

            let chunk: OpenAiStreamChunk = serde_json::from_str(data).map_err(AgentError::Json)?;
            if let Some(chunk_usage) = chunk.usage {
                usage = Some(TokenUsage {
                    input_tokens: chunk_usage.prompt_tokens,
                    output_tokens: chunk_usage.completion_tokens,
                });
            }

            let Some(choice) = chunk.choices.first() else {
                continue;
            };
            if let Some(content) = choice.delta.content.as_ref()
                && !content.is_empty()
            {
                full_text.push_str(content);
                on_event(ModelStreamEvent::TextDelta(content.clone()))?;
            }
            if let Some(deltas) = choice.delta.tool_calls.as_ref() {
                for delta in deltas {
                    while tool_calls.len() <= delta.index {
                        tool_calls.push(StreamToolCallAccumulator::default());
                    }
                    let accumulator = &mut tool_calls[delta.index];
                    if let Some(name) = delta.function.name.as_ref() {
                        accumulator.name.push_str(name);
                    }
                    if let Some(arguments) = delta.function.arguments.as_ref() {
                        accumulator.arguments.push_str(arguments);
                    }
                    on_event(ModelStreamEvent::ToolCallDelta(ToolCallDelta {
                        index: delta.index,
                        name: delta.function.name.clone(),
                        arguments: delta.function.arguments.clone().unwrap_or_default(),
                    }))?;
                }
            }
        }

        if cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }

        let mut actions = Vec::new();
        if !full_text.trim().is_empty() {
            actions.push(ModelAction::Text(full_text));
        }
        for call in tool_calls {
            let arguments: Value = serde_json::from_str(&call.arguments).map_err(|_| {
                AgentError::InvalidEvent(format!(
                    "invalid streamed tool arguments for {}",
                    call.name
                ))
            })?;
            actions.push(ModelAction::ToolCall {
                name: local_name(&call.name),
                arguments,
            });
        }

        let response = ModelResponse { actions, usage };
        on_event(ModelStreamEvent::Done(response.clone()))?;
        Ok(response)
    }
}

impl ModelAdapter for OpenAiCompatibleAdapter {
    fn name(&self) -> &str {
        "openai-compatible"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.config.validate()?;
        let body =
            Self::build_request_body(request, &self.config.model, self.config.thinking_disabled);
        let response = self
            .post(false)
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
        if cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let body = Self::build_request_body_with_stream(
            request,
            &self.config.model,
            self.config.thinking_disabled,
            true,
        );
        let response = self
            .post(true)
            .send_json(body)
            .map_err(|error| AgentError::Http(error.to_string()))?;
        Self::parse_sse_stream_with_cancel(response.into_reader(), on_event, cancellation)
    }
}

#[derive(Debug, Deserialize)]
struct OpenAiResponse {
    choices: Vec<OpenAiChoice>,
    usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    message: OpenAiMessage,
}

#[derive(Debug, Deserialize)]
struct OpenAiMessage {
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<OpenAiToolCall>>,
}

#[derive(Debug, Deserialize)]
struct OpenAiToolCall {
    function: OpenAiFunctionCall,
}

#[derive(Debug, Deserialize)]
struct OpenAiFunctionCall {
    name: String,
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamChunk {
    #[serde(default)]
    choices: Vec<OpenAiStreamChoice>,
    usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamChoice {
    delta: OpenAiDelta,
}

#[derive(Debug, Deserialize)]
struct OpenAiDelta {
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<OpenAiToolCallDelta>>,
}

#[derive(Debug, Deserialize)]
struct OpenAiToolCallDelta {
    index: usize,
    function: OpenAiFunctionDelta,
}

#[derive(Debug, Deserialize)]
struct OpenAiFunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiUsage {
    prompt_tokens: usize,
    completion_tokens: usize,
}

#[derive(Debug, Default)]
struct StreamToolCallAccumulator {
    name: String,
    arguments: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolRisk, ToolSpec};

    fn config() -> OpenAiCompatibleConfig {
        OpenAiCompatibleConfig {
            api_key: Some("sk-test".into()),
            base_url: "https://api.example.com".into(),
            model: "gpt-test".into(),
            thinking_disabled: false,
        }
    }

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
                name: "canvas.create_node".into(),
                description: "Create".into(),
                parameters: json!({"type": "object"}),
                risk: ToolRisk::Write,
            }],
        }
    }

    #[test]
    fn url_appends_v1_chat_completions() {
        let mut cfg = config();
        assert_eq!(
            cfg.chat_completions_url(),
            "https://api.example.com/v1/chat/completions"
        );
        cfg.base_url = "https://api.example.com/v1".into();
        assert_eq!(
            cfg.chat_completions_url(),
            "https://api.example.com/v1/chat/completions"
        );
        cfg.base_url = "https://api.example.com/v1/chat/completions/".into();
        assert_eq!(
            cfg.chat_completions_url(),
            "https://api.example.com/v1/chat/completions"
        );
    }

    #[test]
    fn request_body_respects_thinking_and_wire_names() {
        let body = OpenAiCompatibleAdapter::build_request_body(&request(), "gpt-test", false);
        assert_eq!(body["model"], "gpt-test");
        assert_eq!(body["stream"], false);
        assert!(body.get("thinking").is_none());
        assert_eq!(body["tools"][0]["function"]["name"], "canvas__create_node");

        let body = OpenAiCompatibleAdapter::build_request_body(&request(), "gpt-test", true);
        assert_eq!(body["thinking"]["type"], "disabled");
    }

    #[test]
    fn parses_text_tool_calls_and_usage() {
        let body = r#"{
            "choices":[{"message":{"content":"hello","tool_calls":[
                {"function":{"name":"canvas__create_node","arguments":"{\"x\":1}"}}
            ]}}],
            "usage":{"prompt_tokens":2,"completion_tokens":4}
        }"#;
        let response = OpenAiCompatibleAdapter::parse_response_body(body).unwrap();
        assert_eq!(response.actions[0], ModelAction::Text("hello".into()));
        assert_eq!(
            response.actions[1],
            ModelAction::ToolCall {
                name: "canvas.create_node".into(),
                arguments: json!({"x": 1}),
            }
        );
        assert_eq!(
            response.usage,
            Some(TokenUsage {
                input_tokens: 2,
                output_tokens: 4
            })
        );
    }

    #[test]
    fn parses_sse_stream() {
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"canvas__x\",\"arguments\":\"{\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"}\"}}]}}]}\n\n",
            "data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2}}\n\n",
            "data: [DONE]\n\n"
        );
        let mut events = Vec::new();
        let response = OpenAiCompatibleAdapter::parse_sse_stream(sse.as_bytes(), &mut |event| {
            events.push(event);
            Ok(())
        })
        .unwrap();

        assert!(matches!(response.actions[0], ModelAction::Text(ref text) if text == "hel"));
        assert!(matches!(
            response.actions[1],
            ModelAction::ToolCall { ref name, .. } if name == "canvas.x"
        ));
        assert_eq!(
            response.usage,
            Some(TokenUsage {
                input_tokens: 1,
                output_tokens: 2
            })
        );
        assert!(matches!(events.last(), Some(ModelStreamEvent::Done(_))));
    }

    #[test]
    fn cancelled_sse_stream_returns_cancelled() {
        let token = CancellationToken::default();
        token.cancel();
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n";
        let error = OpenAiCompatibleAdapter::parse_sse_stream_with_cancel(
            sse.as_bytes(),
            &mut |_| Ok(()),
            &token,
        )
        .unwrap_err();
        assert!(matches!(error, AgentError::Cancelled));
    }
}
