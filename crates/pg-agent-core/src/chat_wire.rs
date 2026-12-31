use crate::{AgentError, AgentResult, Message, ModelRequest};
use serde_json::{Value, json};
use std::collections::HashSet;

const MAX_NAME: usize = 64;

fn wire_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

// Ordinary namespace separators retain the historical wire spelling. A leading
// double underscore is disjoint from that grammar and marks escaped names.
pub(crate) fn wire_name(local: &str) -> AgentResult<String> {
    if local.len() > MAX_NAME
        || local
            .split('.')
            .any(|part| part.is_empty() || !part.bytes().all(wire_byte))
    {
        return Err(AgentError::InvalidArguments(
            "invalid local tool name".into(),
        ));
    }
    let wire = if local.contains("__") || local.contains("_.") || local.contains("._") {
        format!("__{}", local.replace('-', "--").replace('.', "-d"))
    } else {
        local.replace('.', "__")
    };
    if wire.len() > MAX_NAME {
        return Err(AgentError::InvalidArguments(
            "encoded tool name exceeds 64 bytes".into(),
        ));
    }
    Ok(wire)
}

fn invalid_wire() -> AgentError {
    AgentError::InvalidEvent("invalid model tool name".into())
}

pub(crate) fn append_name(name: &mut String, part: &str) -> AgentResult<()> {
    if part.len() > MAX_NAME - name.len() || !part.bytes().all(wire_byte) {
        return Err(invalid_wire());
    }
    name.push_str(part);
    Ok(())
}

pub(crate) fn local_name(wire: &str) -> AgentResult<String> {
    if wire.is_empty() || wire.len() > MAX_NAME || !wire.bytes().all(wire_byte) {
        return Err(invalid_wire());
    }
    let local = if let Some(escaped) = wire.strip_prefix("__") {
        let mut chars = escaped.chars();
        let mut decoded = String::new();
        while let Some(ch) = chars.next() {
            decoded.push(if ch == '-' {
                match chars.next() {
                    Some('-') => '-',
                    Some('d') => '.',
                    _ => return Err(invalid_wire()),
                }
            } else {
                ch
            });
        }
        decoded
    } else {
        wire.replace("__", ".")
    };
    if wire_name(&local).as_deref().ok() != Some(wire) {
        return Err(invalid_wire());
    }
    Ok(local)
}

pub(crate) fn request_body(
    request: &ModelRequest,
    model: &str,
    thinking_disabled: bool,
    stream: bool,
    reasoning_effort: Option<&str>,
) -> AgentResult<Value> {
    let mut messages = Vec::with_capacity(request.messages.len());
    for message in &request.messages {
        messages.push(match message {
            Message::System { text } => json!({"role":"system","content":text}),
            Message::User { text } => json!({"role":"user","content":text}),
            Message::UserWithImages { text, images } => {
                let mut content = vec![json!({"type":"text","text":text})];
                for image in images {
                    content.push(json!({
                        "type":"image_url",
                        "image_url":{"url":format!("data:{};base64,{}", image.mime, image.data)}
                    }));
                }
                json!({"role":"user","content":content})
            }
            Message::Assistant { text } => json!({"role":"assistant","content":text}),
            Message::ToolCall {
                id,
                name,
                arguments,
            } => json!({
                "role":"assistant", "content":null,
                "tool_calls":[{"id":id,"type":"function",
                    "function":{"name":wire_name(name)?,"arguments":arguments.to_string()}}]
            }),
            Message::ToolResult {
                call_id,
                output,
                ok,
                ..
            } => json!({
                "role":"tool","tool_call_id":call_id,
                "content":format!("{}: {}", if *ok {"ok"} else {"error"},output),
            }),
            Message::RemoteCompaction { .. } => json!({
                "role":"system",
                "content":"[Earlier conversation is stored in a provider-specific compaction checkpoint that this backend cannot read.]",
            }),
        });
    }
    let mut tools = Vec::with_capacity(request.tools.len());
    let mut names = HashSet::new();
    for tool in &request.tools {
        if !names.insert(&tool.name) {
            return Err(AgentError::InvalidArguments("duplicate tool name".into()));
        }
        tools.push(json!({"type":"function","function":{
            "name":wire_name(&tool.name)?,"description":tool.description,"parameters":tool.parameters,
        }}));
    }
    let mut body = json!({"model":model,"messages":messages,"tools":tools,"stream":stream});
    if stream {
        body["stream_options"] = json!({"include_usage": true});
    }
    if thinking_disabled {
        body["thinking"] = json!({"type":"disabled"});
    }
    if let Some(effort) = reasoning_effort
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        body["reasoning_effort"] = json!(effort);
    }
    Ok(body)
}
