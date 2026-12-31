//! OpenAI Responses API adapter (non-streaming transport).

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    StopReason,
    chat_wire::{local_name, wire_name},
    error::{AgentError, AgentResult},
    loop_engine::{
        Message, ModelAction, ModelAdapter, ModelRequest, ModelResponse, RemoteCompaction,
        RemoteCompactionKind, RemoteCompactionResponse, TokenUsage,
    },
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, PartialEq)]
pub struct OpenAiResponsesConfig {
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
    /// Enables Responses API compaction (`compaction_trigger` / opaque checkpoint
    /// items) for OpenAI, Azure, Bedrock and Vertex Responses backends.
    pub remote_compaction: bool,
}

impl OpenAiResponsesConfig {
    pub fn responses_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/responses") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/responses")
        } else {
            format!("{base}/v1/responses")
        }
    }

    fn validate(&self) -> AgentResult<()> {
        if self.model.trim().is_empty() {
            return Err(AgentError::InvalidArguments(
                "model must not be empty".into(),
            ));
        }
        Ok(())
    }
}

pub struct OpenAiResponsesAdapter {
    config: OpenAiResponsesConfig,
}

impl OpenAiResponsesAdapter {
    pub fn new(config: OpenAiResponsesConfig) -> Self {
        Self { config }
    }

    pub fn build_request_body(
        request: &ModelRequest,
        model: &str,
        reasoning_effort: Option<&str>,
    ) -> AgentResult<Value> {
        let mut instructions = Vec::new();
        let mut input = Vec::new();
        for message in &request.messages {
            match message {
                Message::System { text } => {
                    if !text.is_empty() {
                        instructions.push(text.clone());
                    }
                }
                Message::User { text } => {
                    input.push(json!({"role":"user","content":text}));
                }
                Message::UserWithImages { text, images } => {
                    let mut content = vec![json!({"type":"input_text","text":text})];
                    for image in images {
                        content.push(json!({
                            "type":"input_image",
                            "image_url":format!("data:{};base64,{}", image.mime, image.data)
                        }));
                    }
                    input.push(json!({"role":"user","content":content}));
                }
                Message::Assistant { text } => {
                    input.push(json!({"role":"assistant","content":text}));
                }
                Message::ToolCall {
                    id,
                    name,
                    arguments,
                } => {
                    input.push(json!({
                        "type":"function_call",
                        "call_id": id.as_str(),
                        "name": wire_name(name)?,
                        "arguments": arguments.to_string(),
                    }));
                }
                Message::ToolResult {
                    call_id,
                    output,
                    ok,
                    ..
                } => {
                    input.push(json!({
                        "type":"function_call_output",
                        "call_id": call_id.as_str(),
                        "output": format!("{}: {}", if *ok { "ok" } else { "error" }, output),
                    }));
                }
                Message::RemoteCompaction {
                    kind,
                    id,
                    encrypted_content,
                } => {
                    let item_type = match kind {
                        RemoteCompactionKind::Compaction => "compaction",
                        RemoteCompactionKind::ContextCompaction => "context_compaction",
                    };
                    let mut item = json!({
                        "type": item_type,
                        "encrypted_content": encrypted_content,
                    });
                    if let Some(id) = id {
                        item["id"] = json!(id);
                    }
                    input.push(item);
                }
            }
        }
        let mut body = json!({
            "model": model,
            "input": input,
        });
        if let Some(effort) = reasoning_effort
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            body["reasoning"] = json!({"effort": effort});
        }
        if !instructions.is_empty() {
            body["instructions"] = Value::String(instructions.join("\n\n"));
        }
        if !request.tools.is_empty() {
            let mut tools = Vec::with_capacity(request.tools.len());
            for tool in &request.tools {
                tools.push(json!({
                    "type":"function",
                    "name": wire_name(&tool.name)?,
                    "description": tool.description,
                    "parameters": tool.parameters,
                }));
            }
            body["tools"] = Value::Array(tools);
        }
        Ok(body)
    }

    pub fn parse_compaction_response_body(body: &str) -> AgentResult<RemoteCompactionResponse> {
        let response: ResponsesResponse = serde_json::from_str(body).map_err(AgentError::Json)?;
        let ResponsesResponse { output, usage, .. } = response;
        let mut compactions = output.into_iter().filter_map(|item| {
            let kind = match item.kind.as_deref() {
                Some("compaction") => RemoteCompactionKind::Compaction,
                Some("context_compaction") => RemoteCompactionKind::ContextCompaction,
                _ => return None,
            };
            Some((kind, item))
        });
        let Some((kind, item)) = compactions.next() else {
            return Err(AgentError::InvalidEvent(
                "responses remote compaction returned no compaction item".into(),
            ));
        };
        if compactions.next().is_some() {
            return Err(AgentError::InvalidEvent(
                "responses remote compaction returned more than one compaction item".into(),
            ));
        }
        let encrypted_content = item.encrypted_content.unwrap_or_default();
        if encrypted_content.trim().is_empty() {
            return Err(AgentError::InvalidEvent(
                "responses remote compaction item has empty encrypted_content".into(),
            ));
        }
        let id = item.id.and_then(|id| (!id.trim().is_empty()).then_some(id));
        Ok(RemoteCompactionResponse {
            compaction: RemoteCompaction {
                kind,
                id,
                encrypted_content,
            },
            usage: parse_usage(usage),
        })
    }

    pub fn parse_response_body(body: &str) -> AgentResult<ModelResponse> {
        let response: ResponsesResponse = serde_json::from_str(body).map_err(AgentError::Json)?;
        let stop_reason = if response.status.as_deref() == Some("incomplete") {
            match response
                .incomplete_details
                .as_ref()
                .and_then(|details| details.reason.as_deref())
            {
                Some("max_output_tokens") => StopReason::Length,
                Some("content_filter") => StopReason::ContentFilter,
                _ => StopReason::Other,
            }
        } else {
            StopReason::Stop
        };
        let mut actions = Vec::new();
        for item in response.output {
            match item.kind.as_deref() {
                Some("message") => {
                    for content in item.content.unwrap_or_default() {
                        if content.kind.as_deref() == Some("output_text")
                            && let Some(text) = content.text
                            && !text.trim().is_empty()
                        {
                            actions.push(ModelAction::Text(text));
                        }
                    }
                }
                Some("function_call") => {
                    let name = item.name.ok_or_else(|| {
                        AgentError::InvalidEvent("Responses function_call has no name".into())
                    })?;
                    let arguments = item
                        .arguments
                        .as_deref()
                        .map(serde_json::from_str)
                        .transpose()
                        .map_err(|_| {
                            AgentError::InvalidEvent("invalid Responses tool arguments".into())
                        })?
                        .unwrap_or(Value::Null);
                    actions.push(ModelAction::ToolCall {
                        name: local_name(&name)?,
                        arguments,
                    });
                }
                _ => {}
            }
        }
        let usage = parse_usage(response.usage);
        Ok(ModelResponse {
            actions,
            usage,
            stop_reason,
        })
    }
}

fn parse_usage(usage: Option<ResponsesUsage>) -> Option<TokenUsage> {
    usage.map(|usage| {
        let cache_read_tokens = usage
            .input_tokens_details
            .and_then(|details| details.cached_tokens)
            .unwrap_or(0)
            .min(usage.input_tokens);
        TokenUsage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens,
            cache_write_tokens: 0,
        }
    })
}

impl OpenAiResponsesAdapter {
    fn post_json(&self, body: Value) -> AgentResult<String> {
        self.config.validate()?;
        let mut http = ureq::post(&self.config.responses_url())
            .timeout(REQUEST_TIMEOUT)
            .set("Content-Type", "application/json");
        if let Some(key) = self
            .config
            .api_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
        {
            http = http.set("Authorization", &format!("Bearer {key}"));
        }
        let response = http
            .send_json(body)
            .map_err(|error| AgentError::Http(error.to_string()))?;
        response
            .into_string()
            .map_err(|error| AgentError::Http(error.to_string()))
    }
}

impl ModelAdapter for OpenAiResponsesAdapter {
    fn name(&self) -> &str {
        "openai-responses"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.config.validate()?;
        let body = Self::build_request_body(
            request,
            &self.config.model,
            self.config.reasoning_effort.as_deref(),
        )?;
        let text = self.post_json(body)?;
        Self::parse_response_body(&text)
    }

    fn supports_remote_compaction(&self) -> bool {
        self.config.remote_compaction
    }

    fn remote_compact(&self, request: &ModelRequest) -> AgentResult<RemoteCompactionResponse> {
        if !self.config.remote_compaction {
            return Err(AgentError::InvalidArguments(
                "remote compaction is not enabled for this Responses endpoint".into(),
            ));
        }
        let mut body = Self::build_request_body(
            request,
            &self.config.model,
            self.config.reasoning_effort.as_deref(),
        )?;
        let input = body
            .get_mut("input")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| {
                AgentError::InvalidEvent("Responses request has no input array".into())
            })?;
        input.push(json!({"type": "compaction_trigger"}));
        let text = self.post_json(body)?;
        Self::parse_compaction_response_body(&text)
    }
}

#[derive(Debug, Deserialize)]
struct ResponsesResponse {
    #[serde(default)]
    output: Vec<ResponsesItem>,
    usage: Option<ResponsesUsage>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    incomplete_details: Option<ResponsesIncomplete>,
}

#[derive(Debug, Deserialize)]
struct ResponsesIncomplete {
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResponsesItem {
    #[serde(rename = "type")]
    kind: Option<String>,
    id: Option<String>,
    encrypted_content: Option<String>,
    content: Option<Vec<ResponsesContent>>,
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResponsesContent {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResponsesUsage {
    #[serde(default)]
    input_tokens: usize,
    #[serde(default)]
    output_tokens: usize,
    #[serde(default)]
    input_tokens_details: Option<ResponsesInputTokensDetails>,
}

#[derive(Debug, Deserialize)]
struct ResponsesInputTokensDetails {
    #[serde(default)]
    cached_tokens: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, ModelRequest, ToolCallId};
    use pg_tool_api::{ToolRisk, ToolSpec};

    #[test]
    fn builds_input_tools_and_parses_output_items() {
        let request = ModelRequest {
            messages: vec![
                Message::System { text: "sys".into() },
                Message::User { text: "hi".into() },
                Message::ToolCall {
                    id: ToolCallId::new("c1"),
                    name: "canvas.create_node".into(),
                    arguments: json!({"x":1}),
                },
                Message::ToolResult {
                    call_id: ToolCallId::new("c1"),
                    name: "canvas.create_node".into(),
                    output: "ok".into(),
                    ok: true,
                },
            ],
            tools: vec![ToolSpec {
                name: "canvas.create_node".into(),
                description: "create".into(),
                parameters: json!({"type":"object"}),
                risk: ToolRisk::Write,
                ..Default::default()
            }],
        };
        let body = OpenAiResponsesAdapter::build_request_body(&request, "gpt", None).unwrap();
        assert_eq!(body["instructions"], "sys");
        assert!(body.get("reasoning").is_none());
        let effort =
            OpenAiResponsesAdapter::build_request_body(&request, "gpt", Some("high")).unwrap();
        assert_eq!(effort["reasoning"]["effort"], "high");
        assert_eq!(body["input"][1]["type"], "function_call");
        assert_eq!(body["input"][1]["name"], "canvas__create_node");
        assert_eq!(body["input"][2]["type"], "function_call_output");
        let response = OpenAiResponsesAdapter::parse_response_body(
            r#"{"output":[{"type":"message","content":[{"type":"output_text","text":"hello"}]},{"type":"function_call","name":"canvas__create_node","arguments":"{\"x\":1}"}],"usage":{"input_tokens":5,"output_tokens":6}}"#,
        )
        .unwrap();
        assert_eq!(response.actions[0], ModelAction::Text("hello".into()));
        assert_eq!(response.usage.unwrap().output_tokens, 6);
    }
    #[test]
    fn replays_remote_compaction_items_in_input() {
        let request = ModelRequest {
            messages: vec![
                Message::System { text: "sys".into() },
                Message::RemoteCompaction {
                    kind: RemoteCompactionKind::Compaction,
                    id: Some("cmp_1".into()),
                    encrypted_content: "opaque".into(),
                },
                Message::User {
                    text: "tail".into(),
                },
            ],
            tools: Vec::new(),
        };
        let body = OpenAiResponsesAdapter::build_request_body(&request, "gpt", None).unwrap();
        assert_eq!(body["input"][0]["type"], "compaction");
        assert_eq!(body["input"][0]["id"], "cmp_1");
        assert_eq!(body["input"][0]["encrypted_content"], "opaque");
        assert_eq!(body["input"][1], json!({"role":"user","content":"tail"}));

        let context = ModelRequest {
            messages: vec![Message::RemoteCompaction {
                kind: RemoteCompactionKind::ContextCompaction,
                id: None,
                encrypted_content: "ctx".into(),
            }],
            tools: Vec::new(),
        };
        let body = OpenAiResponsesAdapter::build_request_body(&context, "gpt", None).unwrap();
        assert_eq!(body["input"][0]["type"], "context_compaction");
        assert!(body["input"][0].get("id").is_none());
    }

    #[test]
    fn parses_remote_compaction_checkpoint_and_usage() {
        let response = OpenAiResponsesAdapter::parse_compaction_response_body(
            r#"{"output":[{"type":"compaction","id":"cmp_9","encrypted_content":"opaque"}],"usage":{"input_tokens":12,"output_tokens":3}}"#,
        )
        .unwrap();
        assert_eq!(
            response.compaction,
            RemoteCompaction {
                kind: RemoteCompactionKind::Compaction,
                id: Some("cmp_9".into()),
                encrypted_content: "opaque".into(),
            }
        );
        assert_eq!(response.usage.unwrap().input_tokens, 12);

        let missing = OpenAiResponsesAdapter::parse_compaction_response_body(
            r#"{"output":[{"type":"message","content":[{"type":"output_text","text":"x"}]}]}"#,
        )
        .unwrap_err();
        assert!(missing.to_string().contains("no compaction item"));
        let duplicate = OpenAiResponsesAdapter::parse_compaction_response_body(
            r#"{"output":[{"type":"compaction","encrypted_content":"a"},{"type":"compaction","encrypted_content":"b"}]}"#,
        )
        .unwrap_err();
        assert!(
            duplicate
                .to_string()
                .contains("more than one compaction item")
        );
        let empty = OpenAiResponsesAdapter::parse_compaction_response_body(
            r#"{"output":[{"type":"compaction","encrypted_content":"  "}]}"#,
        )
        .unwrap_err();
        assert!(empty.to_string().contains("empty encrypted_content"));
        let context = OpenAiResponsesAdapter::parse_compaction_response_body(
            r#"{"output":[{"type":"context_compaction","id":"ctx_1","encrypted_content":"opaque"}]}"#,
        )
        .unwrap();
        assert_eq!(
            context.compaction.kind,
            RemoteCompactionKind::ContextCompaction
        );
    }

    #[test]
    fn serializes_user_images_as_input_image_parts() {
        let request = ModelRequest {
            messages: vec![Message::UserWithImages {
                text: "see me".into(),
                images: vec![crate::ModelImage::new("image/png", "AAAA")],
            }],
            tools: Vec::new(),
        };
        let body = OpenAiResponsesAdapter::build_request_body(&request, "gpt", None).unwrap();
        assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(body["input"][0]["content"][1]["type"], "input_image");
        assert_eq!(
            body["input"][0]["content"][1]["image_url"],
            "data:image/png;base64,AAAA"
        );
    }
}
