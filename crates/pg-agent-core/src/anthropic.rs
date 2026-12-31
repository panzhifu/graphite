//! Anthropic Messages API adapter (non-streaming transport).

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    StopReason,
    chat_wire::{local_name, wire_name},
    error::{AgentError, AgentResult},
    loop_engine::{Message, ModelAction, ModelAdapter, ModelRequest, ModelResponse, TokenUsage},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const ANTHROPIC_VERSION: &str = "2023-06-01";

#[derive(Debug, Clone, PartialEq)]
pub struct AnthropicConfig {
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

impl AnthropicConfig {
    pub fn messages_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/v1/messages") {
            base.to_string()
        } else if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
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

pub struct AnthropicMessagesAdapter {
    config: AnthropicConfig,
}

impl AnthropicMessagesAdapter {
    pub fn new(config: AnthropicConfig) -> Self {
        Self { config }
    }

    pub fn build_request_body(
        request: &ModelRequest,
        model: &str,
        reasoning_effort: Option<&str>,
    ) -> AgentResult<Value> {
        let mut system = Vec::new();
        let mut messages: Vec<(String, Vec<Value>)> = Vec::new();
        let mut push = |role: &str, block: Value| {
            if let Some((last_role, blocks)) = messages.last_mut()
                && last_role == role
            {
                blocks.push(block);
            } else {
                messages.push((role.to_owned(), vec![block]));
            }
        };
        for message in &request.messages {
            match message {
                Message::System { text } => {
                    if !text.is_empty() {
                        system.push(text.clone());
                    }
                }
                Message::User { text } => push("user", json!({"type":"text","text":text})),
                Message::UserWithImages { text, images } => {
                    push("user", json!({"type":"text","text":text}));
                    for image in images {
                        push(
                            "user",
                            json!({
                                "type":"image",
                                "source":{
                                    "type":"base64",
                                    "media_type":image.mime,
                                    "data":image.data,
                                }
                            }),
                        );
                    }
                }
                Message::Assistant { text } => {
                    push("assistant", json!({"type":"text","text":text}))
                }
                Message::ToolCall {
                    id,
                    name,
                    arguments,
                } => push(
                    "assistant",
                    json!({
                        "type":"tool_use",
                        "id": id.as_str(),
                        "name": wire_name(name)?,
                        "input": arguments,
                    }),
                ),
                Message::ToolResult {
                    call_id,
                    output,
                    ok,
                    ..
                } => push(
                    "user",
                    json!({
                        "type":"tool_result",
                        "tool_use_id": call_id.as_str(),
                        "content": format!("{}: {}", if *ok { "ok" } else { "error" }, output),
                        "is_error": !ok,
                    }),
                ),
                Message::RemoteCompaction { .. } => system.push(
                    "[Earlier conversation is stored in a provider-specific compaction checkpoint that this backend cannot read.]".into(),
                ),
            }
        }
        let messages: Vec<Value> = messages
            .into_iter()
            .map(|(role, content)| json!({"role":role,"content":content}))
            .collect();
        let mut body = json!({
            "model": model,
            "max_tokens": 8192,
            "messages": messages,
        });
        if let Some(effort) = reasoning_effort
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            body["thinking"] = json!({"type": "adaptive"});
            body["output_config"] = json!({"effort": effort});
        }
        if !system.is_empty() {
            body["system"] = Value::String(system.join("\n\n"));
        }
        if !request.tools.is_empty() {
            let mut tools = Vec::with_capacity(request.tools.len());
            for tool in &request.tools {
                tools.push(json!({
                    "name": wire_name(&tool.name)?,
                    "description": tool.description,
                    "input_schema": tool.parameters,
                }));
            }
            body["tools"] = Value::Array(tools);
        }
        Ok(body)
    }

    pub fn parse_response_body(body: &str) -> AgentResult<ModelResponse> {
        let response: AnthropicResponse = serde_json::from_str(body).map_err(AgentError::Json)?;
        let stop_reason = StopReason::from_anthropic(response.stop_reason.as_deref());
        let mut actions = Vec::new();
        for block in response.content {
            match block.kind.as_str() {
                "text" => {
                    if let Some(text) = block.text
                        && !text.trim().is_empty()
                    {
                        actions.push(ModelAction::Text(text));
                    }
                }
                "tool_use" => {
                    let name = block.name.ok_or_else(|| {
                        AgentError::InvalidEvent("Anthropic tool_use has no name".into())
                    })?;
                    actions.push(ModelAction::ToolCall {
                        name: local_name(&name)?,
                        arguments: block.input.unwrap_or(Value::Null),
                    });
                }
                _ => {}
            }
        }
        let usage = response.usage.map(|usage| {
            let cache_write_tokens = usage.cache_creation_input_tokens;
            let cache_read_tokens = usage.cache_read_input_tokens;
            TokenUsage {
                input_tokens: usage
                    .input_tokens
                    .saturating_add(cache_read_tokens)
                    .saturating_add(cache_write_tokens),
                output_tokens: usage.output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            }
        });
        Ok(ModelResponse {
            actions,
            usage,
            stop_reason,
        })
    }
}

impl ModelAdapter for AnthropicMessagesAdapter {
    fn name(&self) -> &str {
        "anthropic-messages"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.config.validate()?;
        let body = Self::build_request_body(
            request,
            &self.config.model,
            self.config.reasoning_effort.as_deref(),
        )?;
        let mut http = ureq::post(&self.config.messages_url())
            .timeout(REQUEST_TIMEOUT)
            .set("Content-Type", "application/json")
            .set("anthropic-version", ANTHROPIC_VERSION);
        if let Some(key) = self
            .config
            .api_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
        {
            http = http.set("x-api-key", key);
        }
        let response = http
            .send_json(body)
            .map_err(|error| AgentError::Http(error.to_string()))?;
        let text = response
            .into_string()
            .map_err(|error| AgentError::Http(error.to_string()))?;
        Self::parse_response_body(&text)
    }
}

#[derive(Debug, Deserialize)]
struct AnthropicResponse {
    #[serde(default)]
    content: Vec<AnthropicBlock>,
    usage: Option<AnthropicUsage>,
    #[serde(default)]
    stop_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnthropicBlock {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
    name: Option<String>,
    input: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: usize,
    #[serde(default)]
    output_tokens: usize,
    #[serde(default)]
    cache_read_input_tokens: usize,
    #[serde(default)]
    cache_creation_input_tokens: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, ModelRequest, ToolCallId};
    use pg_tool_api::{ToolRisk, ToolSpec};

    #[test]
    fn request_maps_messages_tools_and_parses_tool_use() {
        let request = ModelRequest {
            messages: vec![
                Message::System {
                    text: "system".into(),
                },
                Message::User {
                    text: "hello".into(),
                },
                Message::ToolCall {
                    id: ToolCallId::new("call-1"),
                    name: "canvas.create_node".into(),
                    arguments: json!({"text":"a"}),
                },
                Message::ToolResult {
                    call_id: ToolCallId::new("call-1"),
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
        let body = AnthropicMessagesAdapter::build_request_body(&request, "claude", None).unwrap();
        assert_eq!(body["system"], "system");
        assert!(body.get("thinking").is_none());
        let effort =
            AnthropicMessagesAdapter::build_request_body(&request, "claude", Some("high")).unwrap();
        assert_eq!(effort["thinking"]["type"], "adaptive");
        assert_eq!(effort["output_config"]["effort"], "high");
        assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
        assert_eq!(
            body["messages"][1]["content"][0]["name"],
            "canvas__create_node"
        );
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        let response = AnthropicMessagesAdapter::parse_response_body(
            r#"{"content":[{"type":"text","text":"hi"},{"type":"tool_use","name":"canvas__create_node","input":{"x":1}}],"usage":{"input_tokens":3,"output_tokens":4}}"#,
        )
        .unwrap();
        assert_eq!(response.actions[0], ModelAction::Text("hi".into()));
        assert_eq!(
            response.actions[1],
            ModelAction::ToolCall {
                name: "canvas.create_node".into(),
                arguments: json!({"x":1}),
            }
        );
        assert_eq!(response.usage.unwrap().output_tokens, 4);
    }
    #[test]
    fn serializes_user_images_as_anthropic_image_blocks() {
        let request = ModelRequest {
            messages: vec![Message::UserWithImages {
                text: "see me".into(),
                images: vec![crate::ModelImage::new("image/png", "AAAA")],
            }],
            tools: Vec::new(),
        };
        let body = AnthropicMessagesAdapter::build_request_body(&request, "claude", None).unwrap();
        assert_eq!(body["messages"][0]["content"][0]["type"], "text");
        assert_eq!(body["messages"][0]["content"][1]["type"], "image");
        assert_eq!(
            body["messages"][0]["content"][1]["source"]["media_type"],
            "image/png"
        );
        assert_eq!(body["messages"][0]["content"][1]["source"]["data"], "AAAA");
    }
}
