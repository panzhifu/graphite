//! `developer.sandbox.get` / `developer.sandbox.set`: inspect and switch the
//! per-session shell sandbox mode. Setting requires approval (ToolRisk::Shell).

use pg_agent_core::{AgentError, AgentResult, ToolRisk};
use pg_shell::{SandboxMode, sandbox};
use pg_tool_api::{ToolCapability, ToolOutput, ToolOutputSpec};
use pg_tool_runtime::{ListToolsContext, NoArgs, Tool, ToolCall, schema_for_type};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::code_tool::current_mode;
use super::developer_output::{SandboxGetOutput, SandboxSetOutput};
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
                "Read the current session shell sandbox mode, host OS backend and default mode."
            }
            Self::Set => {
                "Switch the session shell sandbox mode (read-only / workspace-write / danger-full-access); requires approval, persisted and audited."
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SandboxSetArgs {
    #[schemars(description = "read-only, workspace-write or danger-full-access")]
    pub mode: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum SandboxArgs {
    Get(NoArgs),
    Set(SandboxSetArgs),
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
    type Args = SandboxArgs;
    type Output = ToolOutput;

    fn name(&self) -> &str {
        self.op.name()
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.op.description().into()
    }

    fn schema(&self, _ctx: &ListToolsContext) -> Value {
        match self.op {
            SandboxOp::Get => schema_for_type::<NoArgs>(),
            SandboxOp::Set => schema_for_type::<SandboxSetArgs>(),
        }
    }

    fn risk(&self) -> ToolRisk {
        self.op.risk()
    }

    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse(capabilities::DEVELOPER_SHELL).ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: match self.op {
                SandboxOp::Get => schema_for_type::<SandboxGetOutput>(),
                SandboxOp::Set => schema_for_type::<SandboxSetOutput>(),
            },
        }
    }

    fn parse_args(&self, arguments: Value) -> AgentResult<SandboxArgs> {
        match self.op {
            SandboxOp::Get => serde_json::from_value::<NoArgs>(arguments)
                .map(SandboxArgs::Get)
                .map_err(|error| invalid(&error.to_string())),
            SandboxOp::Set => serde_json::from_value::<SandboxSetArgs>(arguments)
                .map(SandboxArgs::Set)
                .map_err(|error| invalid(&error.to_string())),
        }
    }

    fn execute(
        &self,
        ctx: &mut CompanyPermissionContext,
        call: &ToolCall<'_>,
        args: SandboxArgs,
    ) -> AgentResult<ToolOutput> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let value = match (self.op, args) {
            (SandboxOp::Get, _) => {
                let mode = current_mode(ctx, call.session_id);
                serde_json::to_value(SandboxGetOutput {
                    mode: mode.as_str().to_owned(),
                    backend: sandbox::backend_name().to_owned(),
                    default_mode: SandboxMode::from_env().as_str().to_owned(),
                })
                .map_err(serialize_error)?
            }
            (SandboxOp::Set, SandboxArgs::Set(SandboxSetArgs { mode })) => {
                let mode = SandboxMode::parse(&mode).ok_or_else(|| {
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
                serde_json::to_value(SandboxSetOutput {
                    mode: mode.as_str().to_owned(),
                    backend: sandbox::backend_name().to_owned(),
                })
                .map_err(serialize_error)?
            }
            _ => return Err(invalid("arguments do not match sandbox operation")),
        };
        Ok(ToolOutput::json(value))
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("developer.sandbox: {message}"))
}

fn serialize_error(error: serde_json::Error) -> AgentError {
    failed(format!("serialize tool output: {error}"))
}

fn failed(message: impl Into<String>) -> AgentError {
    AgentError::ToolFailed {
        name: "developer.sandbox".into(),
        message: message.into(),
    }
}
