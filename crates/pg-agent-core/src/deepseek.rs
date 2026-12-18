use std::io::{BufRead, BufReader};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error::{AgentError, AgentResult},
    loop_engine::{Message, ModelAction, ModelAdapter, ModelRequest, ModelResponse, TokenUsage},
    streaming::{ModelStreamEvent, ToolCallDelta},
};

#[derive(Debug, Clone, PartialEq)]
pub struct DeepSeekConfig {
    pub api_key: String,
    pub base_url: String,
    pub model: String,
}

impl DeepSeekConfig {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url: "https://api.deepseek.com".into(),
            model: "deepseek-chat".into(),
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

pub(crate) fn wire_name(name: &str) -> String {
    name.replacen("canvas.", "canvas__", 1)
}
pub(crate) fn local_name(name: &str) -> String {
    name.replacen("canvas__", "canvas.", 1)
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
        };
        Ok(Self::new(config))
    }

    pub fn config(&self) -> &DeepSeekConfig {
        &self.config
    }

    pub fn build_request_body(request: &ModelRequest, model: &str) -> Value {
        Self::build_request_body_with_stream(request, model, false)
    }

    pub fn build_request_body_with_stream(
        request: &ModelRequest,
        model: &str,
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
                    "role":"assistant","content":null,"tool_calls":[{"id":id,"type":"function",
                    "function":{"name":wire_name(name),"arguments":arguments.to_string()}}]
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

        json!({
            "model": model,
            "thinking":{"type":"disabled"},
            "messages": messages,
            "tools": tools,
            "stream": stream,
        })
    }

    pub fn parse_response_body(body: &str) -> AgentResult<ModelResponse> {
        let response: DeepSeekResponse = serde_json::from_str(body).map_err(AgentError::Json)?;

        let mut actions = Vec::new();
        let Some(choice) = response.choices.first() else {
            return Err(AgentError::InvalidEvent(
                "DeepSeek response has no choices".into(),
            ));
        };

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
}

impl ModelAdapter for DeepSeekAdapter {
    fn name(&self) -> &str {
        "deepseek"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.config.validate()?;

        let body = Self::build_request_body(request, &self.config.model);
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
        self.config.validate()?;

        let body = Self::build_request_body_with_stream(request, &self.config.model, true);
        let response = ureq::post(&self.config.chat_completions_url())
            .timeout(std::time::Duration::from_secs(120))
            .set("Authorization", &format!("Bearer {}", self.config.api_key))
            .set("Content-Type", "application/json")
            .set("Accept", "text/event-stream")
            .send_json(body)
            .map_err(|error| AgentError::Http(error.to_string()))?;

        Self::parse_sse_stream(response.into_reader(), on_event)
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
    pub fn parse_sse_stream<R: std::io::Read>(
        reader: R,
        on_event: &mut dyn FnMut(ModelStreamEvent) -> AgentResult<()>,
    ) -> AgentResult<ModelResponse> {
        let reader = BufReader::new(reader);
        let mut full_text = String::new();
        let mut tool_calls: Vec<StreamToolCallAccumulator> = Vec::new();
        let mut usage = None;

        for line_result in reader.lines() {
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

#[derive(Debug, Deserialize)]
struct DeepSeekStreamChunk {
    choices: Vec<DeepSeekStreamChoice>,
    usage: Option<DeepSeekUsage>,
}

#[derive(Debug, Deserialize)]
struct DeepSeekStreamChoice {
    delta: DeepSeekDelta,
}

#[derive(Debug, Deserialize)]
struct DeepSeekDelta {
    content: Option<String>,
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolRisk, ToolSpec};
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
