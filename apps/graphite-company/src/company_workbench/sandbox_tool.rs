//! `developer.sandbox.get` / `developer.sandbox.set`: inspect and switch the
//! per-session shell sandbox mode. Setting requires approval (ToolRisk::Shell).

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_shell::{SandboxMode, sandbox};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Map, Value, json};

use super::code_tool::current_mode;
use super::permission_tool::CompanyPermissionContext;
use super::permissions::capabilities;
use super::shell_tool::audit_action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxOp {
    Get,
    Set,
}

impl SandboxOp {
    pub const ALL: [Self; 2] = [Self::Get, Self::Set];

    pub fn name(self) -> &'static str {
        match self {
            Self::Get => "developer.sandbox.get",
            Self::Set => "developer.sandbox.set",
        }
    }

    fn risk(self) -> ToolRisk {
        match self {
            Self::Get => ToolRisk::ReadOnly,
            Self::Set => ToolRisk::Shell,
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Get => {
                "Read the current session shell sandbox mode, the host OS sandbox backend and the default mode. Requires developer.shell."
            }
            Self::Set => {
                "Switch the current session shell sandbox mode between read-only, workspace-write and danger-full-access. Requires user approval and developer.shell; the change is persisted for this session and audited."
            }
        }
    }

    fn parameters(self) -> Value {
        match self {
            Self::Get => json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            Self::Set => json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["read-only", "workspace-write", "danger-full-access"]
                    }
                },
                "required": ["mode"],
                "additionalProperties": false
            }),
        }
    }
}

pub struct SandboxModeTool {
    op: SandboxOp,
}

impl SandboxModeTool {
    pub fn all() -> Vec<Self> {
        SandboxOp::ALL.into_iter().map(|op| Self { op }).collect()
    }
}

impl Tool<CompanyPermissionContext> for SandboxModeTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.op.name().into(),
            description: self.op.description().into(),
            parameters: self.op.parameters(),
            risk: self.op.risk(),
        }
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::DEVELOPER_SHELL).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: json!({"type": "object"}),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let value = match self.op {
            SandboxOp::Get => {
                check_keys(object, &[])?;
                let mode = current_mode(ctx, call.session_id);
                json!({
                    "mode": mode.as_str(),
                    "backend": sandbox::backend_name(),
                    "default_mode": SandboxMode::from_env().as_str()
                })
            }
            SandboxOp::Set => {
                check_keys(object, &["mode"])?;
                let raw = required_str(object, "mode")?;
                let mode = SandboxMode::parse(raw).ok_or_else(|| {
                    invalid("mode must be read-only, workspace-write or danger-full-access")
                })?;
                ctx.permissions
                    .set_sandbox_mode(call.session_id, mode.as_str())
                    .map_err(|error| failed(error.to_string()))?;
                if let Some(sink) = &ctx.session_events {
                    sink.lock().unwrap_or_else(|error| error.into_inner()).push(
                        pg_agent_core::SessionEvent::SandboxMode {
                            mode: mode.as_str().to_owned(),
                        },
                    );
                }
                audit_action(
                    ctx,
                    "sandbox:mode",
                    "sandbox.mode.set",
                    &format!("mode={}", mode.as_str()),
                );
                json!({"mode": mode.as_str(), "backend": sandbox::backend_name()})
            }
        };
        Ok(value.to_string())
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("developer.sandbox: {message}"))
}

fn failed(message: impl Into<String>) -> AgentError {
    AgentError::ToolFailed {
        name: "developer.sandbox".into(),
        message: message.into(),
    }
}

fn check_keys(object: &Map<String, Value>, allowed: &[&str]) -> AgentResult<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(&format!("unexpected argument field `{key}`")));
    }
    Ok(())
}

fn required_str<'a>(object: &'a Map<String, Value>, key: &str) -> AgentResult<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}
