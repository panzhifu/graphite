//! Google Generative AI (Gemini) adapter (non-streaming transport).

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

#[derive(Debug, Clone, PartialEq)]
pub struct GoogleGenerativeAiConfig {
    pub api_key: Option<String>,
    pub base_url: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

impl GoogleGenerativeAiConfig {
    pub fn generate_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        let model = self.model.trim().trim_start_matches("models/");
        format!("{base}/models/{model}:generateContent")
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

fn gemini_thinking_level(effort: &str) -> Option<&'static str> {
    match effort.trim().to_ascii_lowercase().as_str() {
        "minimal" => Some("minimal"),
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" | "max" => Some("high"),
        "xhigh" => Some("xhigh"),
        _ => None,
    }
}

pub struct GoogleGenerativeAiAdapter {
    config: GoogleGenerativeAiConfig,
}

impl GoogleGenerativeAiAdapter {
    pub fn new(config: GoogleGenerativeAiConfig) -> Self {
        Self { config }
    }

    pub fn build_request_body(
        request: &ModelRequest,
        reasoning_effort: Option<&str>,
    ) -> AgentResult<Value> {
        let mut system = Vec::new();
        let mut contents: Vec<(String, Vec<Value>)> = Vec::new();
        let mut push = |role: &str, part: Value| {
            if let Some((last_role, parts)) = contents.last_mut()
                && last_role == role
            {
                parts.push(part);
            } else {
                contents.push((role.to_owned(), vec![part]));
            }
        };
        for message in &request.messages {
            match message {
                Message::System { text } => {
                    if !text.is_empty() {
                        system.push(text.clone());
                    }
                }
                Message::User { text } => push("user", json!({"text":text})),
                Message::UserWithImages { text, images } => {
                    push("user", json!({"text":text}));
                    for image in images {
                        push(
                            "user",
                            json!({"inlineData":{"mimeType":image.mime,"data":image.data}}),
                        );
                    }
                }
                Message::Assistant { text } => push("model", json!({"text":text})),
                Message::ToolCall {
                    name, arguments, ..
                } => push(
                    "model",
                    json!({"functionCall":{"name":wire_name(name)?,"args":arguments}}),
                ),
                Message::ToolResult {
                    name, output, ok, ..
                } => push(
                    "user",
                    json!({"functionResponse":{
                        "name":wire_name(name)?,
                        "response":{"output":output,"ok":ok}
                    }}),
                ),
                Message::RemoteCompaction { .. } => system.push(
                    "[Earlier conversation is stored in a provider-specific compaction checkpoint that this backend cannot read.]".into(),
                ),
            }
        }
        let contents: Vec<Value> = contents
            .into_iter()
            .map(|(role, parts)| json!({"role":role,"parts":parts}))
            .collect();
        let mut body = json!({"contents": contents});
        if let Some(level) = reasoning_effort
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .and_then(gemini_thinking_level)
        {
            body["generationConfig"] = json!({"thinkingConfig": {"thinkingLevel": level}});
        }
        if !system.is_empty() {
            body["systemInstruction"] = json!({"parts":[{"text": system.join("\n\n")}]});
        }
        if !request.tools.is_empty() {
            let mut declarations = Vec::with_capacity(request.tools.len());
            for tool in &request.tools {
                declarations.push(json!({
                    "name": wire_name(&tool.name)?,
                    "description": tool.description,
                    "parameters": tool.parameters,
                }));
            }
            body["tools"] = json!([{"functionDeclarations": declarations}]);
        }
        Ok(body)
    }

    pub fn parse_response_body(body: &str) -> AgentResult<ModelResponse> {
        let response: GeminiResponse = serde_json::from_str(body).map_err(AgentError::Json)?;
        let candidate = response
            .candidates
            .first()
            .ok_or_else(|| AgentError::InvalidEvent("Gemini response has no candidates".into()))?;
        let stop_reason = StopReason::from_google(candidate.finish_reason.as_deref());
        let mut actions = Vec::new();
        for part in &candidate.content.parts {
            if let Some(text) = part.text.as_ref()
                && !text.trim().is_empty()
            {
                actions.push(ModelAction::Text(text.clone()));
            }
            if let Some(call) = part.function_call.as_ref() {
                actions.push(ModelAction::ToolCall {
                    name: local_name(&call.name)?,
                    arguments: call.args.clone().unwrap_or(Value::Null),
                });
            }
        }
        let usage = response.usage_metadata.map(|usage| TokenUsage {
            input_tokens: usage.prompt_token_count,
            output_tokens: usage.candidates_token_count,
            cache_read_tokens: usage
                .cached_content_token_count
                .min(usage.prompt_token_count),
            cache_write_tokens: 0,
        });
        Ok(ModelResponse {
            actions,
            usage,
            stop_reason,
        })
    }
}

impl ModelAdapter for GoogleGenerativeAiAdapter {
    fn name(&self) -> &str {
        "google-generative-ai"
    }

    fn complete(&self, request: &ModelRequest) -> AgentResult<ModelResponse> {
        self.config.validate()?;
        let body = Self::build_request_body(request, self.config.reasoning_effort.as_deref())?;
        let mut http = ureq::post(&self.config.generate_url())
            .timeout(REQUEST_TIMEOUT)
            .set("Content-Type", "application/json");
        if let Some(key) = self
            .config
            .api_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
        {
            http = http.set("x-goog-api-key", key);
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
struct GeminiResponse {
    #[serde(default)]
    candidates: Vec<GeminiCandidate>,
    #[serde(rename = "usageMetadata")]
    usage_metadata: Option<GeminiUsage>,
}

#[derive(Debug, Deserialize)]
struct GeminiCandidate {
    content: GeminiContent,
    #[serde(rename = "finishReason", default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GeminiContent {
    #[serde(default)]
    parts: Vec<GeminiPart>,
}

#[derive(Debug, Deserialize)]
struct GeminiPart {
    #[serde(default)]
    text: Option<String>,
    #[serde(rename = "functionCall", default)]
    function_call: Option<GeminiFunctionCall>,
}

#[derive(Debug, Deserialize)]
struct GeminiFunctionCall {
    name: String,
    #[serde(default)]
    args: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct GeminiUsage {
    #[serde(rename = "promptTokenCount", default)]
    prompt_token_count: usize,
    #[serde(rename = "candidatesTokenCount", default)]
    candidates_token_count: usize,
    #[serde(rename = "cachedContentTokenCount", default)]
    cached_content_token_count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, ModelRequest};
    use pg_tool_api::{ToolRisk, ToolSpec};

    #[test]
    fn builds_function_calls_and_parses_candidates() {
        let request = ModelRequest {
            messages: vec![
                Message::System { text: "sys".into() },
                Message::User { text: "hi".into() },
                Message::ToolResult {
                    call_id: crate::ToolCallId::new("c1"),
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
        let body = GoogleGenerativeAiAdapter::build_request_body(&request, None).unwrap();
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "sys");
        assert!(body.get("generationConfig").is_none());
        let effort = GoogleGenerativeAiAdapter::build_request_body(&request, Some("max")).unwrap();
        assert_eq!(
            effort["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "high"
        );
        assert_eq!(
            body["contents"][0]["parts"][1]["functionResponse"]["name"],
            "canvas__create_node"
        );
        let response = GoogleGenerativeAiAdapter::parse_response_body(
            r#"{"candidates":[{"content":{"parts":[{"text":"hi"},{"functionCall":{"name":"canvas__create_node","args":{"x":1}}}]}}],"usageMetadata":{"promptTokenCount":2,"candidatesTokenCount":3}}"#,
        )
        .unwrap();
        assert_eq!(response.actions.len(), 2);
        assert_eq!(response.usage.unwrap().input_tokens, 2);
    }
    #[test]
    fn serializes_user_images_as_inline_data_parts() {
        let request = ModelRequest {
            messages: vec![Message::UserWithImages {
                text: "see me".into(),
                images: vec![crate::ModelImage::new("image/png", "AAAA")],
            }],
            tools: Vec::new(),
        };
        let body = GoogleGenerativeAiAdapter::build_request_body(&request, None).unwrap();
        assert_eq!(body["contents"][0]["parts"][0]["text"], "see me");
        assert_eq!(
            body["contents"][0]["parts"][1]["inlineData"]["mimeType"],
            "image/png"
        );
        assert_eq!(
            body["contents"][0]["parts"][1]["inlineData"]["data"],
            "AAAA"
        );
    }
}
