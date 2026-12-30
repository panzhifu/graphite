//! OpenAI-compatible Chat Completions adapter (also used for Ollama).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::{
    StopReason,
    cancel::CancellationToken,
    chat_wire::{append_name, local_name, request_body},
    deepseek::{check_cancelled, stream_http},
    error::{AgentError, AgentResult},
    loop_engine::{ModelAction, ModelAdapter, ModelRequest, ModelResponse, TokenUsage},
    streaming::{ModelStreamEvent, ToolCallDelta},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq)]
pub struct OpenAiCompatibleConfig {
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
    pub thinking_disabled: bool,
    pub reasoning_effort: Option<String>,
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

    /// Returns JSON null for an invalid request. Use try_build_request_body for details.
    pub fn build_request_body(
        request: &ModelRequest,
        model: &str,
        thinking_disabled: bool,
        reasoning_effort: Option<&str>,
    ) -> Value {
        Self::build_request_body_with_stream(
            request,
            model,
            thinking_disabled,
            false,
            reasoning_effort,
        )
    }

    /// Returns JSON null for an invalid request. The transport uses the checked builder.
    pub fn build_request_body_with_stream(
        request: &ModelRequest,
        model: &str,
        thinking_disabled: bool,
        stream: bool,
        reasoning_effort: Option<&str>,
    ) -> Value {
        Self::try_build_request_body(request, model, thinking_disabled, stream, reasoning_effort)
            .unwrap_or(Value::Null)
    }

    pub fn try_build_request_body(
        request: &ModelRequest,
        model: &str,
        thinking_disabled: bool,
        stream: bool,
        reasoning_effort: Option<&str>,
    ) -> AgentResult<Value> {
        request_body(request, model, thinking_disabled, stream, reasoning_effort)
    }

    pub fn parse_response_body(body: &str) -> AgentResult<ModelResponse> {
        let response: OpenAiResponse = serde_json::from_str(body).map_err(AgentError::Json)?;
        let Some(choice) = response.choices.first() else {
            return Err(AgentError::InvalidEvent(
                "OpenAI-compatible response has no choices".into(),
            ));
        };

        let stop_reason = StopReason::from_openai(choice.finish_reason.as_deref());
        let mut actions = Vec::new();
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

        let usage = response.usage.map(OpenAiUsage::into_token_usage);
        Ok(ModelResponse {
            actions,
            usage,
            stop_reason,
        })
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

            let chunk: OpenAiStreamChunk = serde_json::from_str(data).map_err(AgentError::Json)?;
            if let Some(chunk_usage) = chunk.usage {
                usage = Some(chunk_usage.into_token_usage());
            }

            let Some(choice) = chunk.choices.first() else {
                continue;
            };
            if choice.finish_reason.is_some() {
                stop_reason = choice.finish_reason.clone();
            }
            if let Some(reasoning) = choice
                .delta
                .reasoning_content
                .as_deref()
                .or(choice.delta.reasoning.as_deref())
                && !reasoning.is_empty()
            {
                on_event(ModelStreamEvent::ReasoningDelta(reasoning.to_owned()))?;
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

impl ModelAdapter for OpenAiCompatibleAdapter {
    fn name(&self) -> &str {
        "openai-compatible"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.config.validate()?;
        let body = Self::try_build_request_body(
            request,
            &self.config.model,
            self.config.thinking_disabled,
            false,
            self.config.reasoning_effort.as_deref(),
        )?;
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
        check_cancelled(cancellation)?;
        let body = Self::try_build_request_body(
            request,
            &self.config.model,
            self.config.thinking_disabled,
            true,
            self.config.reasoning_effort.as_deref(),
        )?;
        stream_http(
            self.post(true),
            body,
            Self::parse_sse_stream_with_cancel,
            on_event,
            cancellation,
        )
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
    #[serde(default)]
    finish_reason: Option<String>,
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
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiDelta {
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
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
    #[serde(default)]
    prompt_tokens_details: Option<OpenAiPromptTokensDetails>,
    #[serde(default)]
    prompt_cache_hit_tokens: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct OpenAiPromptTokensDetails {
    #[serde(default)]
    cached_tokens: Option<usize>,
}

impl OpenAiUsage {
    fn into_token_usage(self) -> TokenUsage {
        let cache_read_tokens = self
            .prompt_tokens_details
            .and_then(|details| details.cached_tokens)
            .or(self.prompt_cache_hit_tokens)
            .unwrap_or(0)
            .min(self.prompt_tokens);
        TokenUsage {
            input_tokens: self.prompt_tokens,
            output_tokens: self.completion_tokens,
            cache_read_tokens,
            cache_write_tokens: 0,
        }
    }
}

#[derive(Debug, Default)]
struct StreamToolCallAccumulator {
    name: String,
    arguments: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, ToolRisk, ToolSpec};
    use serde_json::json;

    fn config() -> OpenAiCompatibleConfig {
        OpenAiCompatibleConfig {
            api_key: Some("sk-test".into()),
            base_url: "https://api.example.com".into(),
            model: "gpt-test".into(),
            thinking_disabled: false,
            reasoning_effort: None,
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
                ..Default::default()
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
        let body = OpenAiCompatibleAdapter::build_request_body(&request(), "gpt-test", false, None);
        assert_eq!(body["model"], "gpt-test");
        assert_eq!(body["stream"], false);
        assert!(body.get("thinking").is_none());
        assert_eq!(body["tools"][0]["function"]["name"], "canvas__create_node");

        let body = OpenAiCompatibleAdapter::build_request_body(&request(), "gpt-test", true, None);
        assert_eq!(body["thinking"]["type"], "disabled");

        let streamed = OpenAiCompatibleAdapter::build_request_body_with_stream(
            &request(),
            "gpt-test",
            false,
            true,
            None,
        );
        assert_eq!(streamed["stream"], true);
        assert_eq!(streamed["stream_options"]["include_usage"], true);
        assert!(streamed.get("reasoning_effort").is_none());

        let effort =
            OpenAiCompatibleAdapter::build_request_body(&request(), "gpt-test", false, Some("max"));
        assert_eq!(effort["reasoning_effort"], "max");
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
                output_tokens: 4,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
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
                output_tokens: 2,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
            })
        );
        assert!(matches!(events.last(), Some(ModelStreamEvent::Done(_))));
    }

    #[test]
    fn parses_cached_prompt_tokens_from_openai_and_deepseek_fields() {
        let openai = r#"{"choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":80}}}"#;
        let usage = OpenAiCompatibleAdapter::parse_response_body(openai)
            .unwrap()
            .usage
            .unwrap();
        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.cache_read_tokens, 80);

        let deepseek = r#"{"choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_cache_hit_tokens":75}}"#;
        let usage = OpenAiCompatibleAdapter::parse_response_body(deepseek)
            .unwrap()
            .usage
            .unwrap();
        assert_eq!(usage.cache_read_tokens, 75);
    }

    #[test]
    fn streams_reasoning_without_adding_it_to_reply_text() {
        let sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"想\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning\":\"一下\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"答\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let mut events = Vec::new();
        let response = OpenAiCompatibleAdapter::parse_sse_stream(sse.as_bytes(), &mut |event| {
            events.push(event);
            Ok(())
        })
        .unwrap();

        assert_eq!(response.actions, vec![ModelAction::Text("答".into())]);
        assert_eq!(
            events,
            vec![
                ModelStreamEvent::ReasoningDelta("想".into()),
                ModelStreamEvent::ReasoningDelta("一下".into()),
                ModelStreamEvent::TextDelta("答".into()),
                ModelStreamEvent::Done(response.clone()),
            ]
        );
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
    #[test]
    fn serializes_user_images_as_image_url_content_parts() {
        let request = ModelRequest {
            messages: vec![Message::UserWithImages {
                text: "see me".into(),
                images: vec![crate::ModelImage::new("image/png", "AAAA")],
            }],
            tools: Vec::new(),
        };
        let body = OpenAiCompatibleAdapter::build_request_body(&request, "vision", false, None);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"][0]["type"], "text");
        assert_eq!(body["messages"][0]["content"][1]["type"], "image_url");
        assert_eq!(
            body["messages"][0]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AAAA"
        );
    }

    #[test]
    fn finish_reason_length_marks_truncated_tool_arguments() {
        let body = r#"{
            "choices": [{
                "finish_reason": "length",
                "message": {
                    "content": null,
                    "tool_calls": [{
                        "function": {"name": "developer__file__write", "arguments": "{\"path\":\"a"}
                    }]
                }
            }]
        }"#;
        let response = OpenAiCompatibleAdapter::parse_response_body(body).unwrap();
        assert_eq!(response.stop_reason, StopReason::Length);
        assert!(matches!(
            response.actions.first(),
            Some(ModelAction::ToolCall { name, arguments })
                if name == "developer.file.write"
                    && arguments.get("__truncated_arguments").is_some()
        ));
    }
}
