//! `developer.pi` tool: run one coding task through the Pi developer backend.

use pg_agent_core::{AgentError, AgentResult, CancellationToken, ToolRisk, ToolSpec};
use pg_developer::{CancelSignal, DeveloperBackend, DeveloperError, DeveloperRequest, PiBackend};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use pg_tool_runtime::{Tool, ToolCall};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const NAME: &str = "developer.pi";
const DEFAULT_TIMEOUT_SECS: u64 = 300;
const MAX_TIMEOUT_SECS: u64 = 3600;

pub(crate) struct DeveloperPiTool {
    backend: PiBackend,
}

impl DeveloperPiTool {
    pub(crate) fn new() -> Self {
        Self {
            backend: PiBackend::new(),
        }
    }

    #[cfg(test)]
    fn with_backend(backend: PiBackend) -> Self {
        Self { backend }
    }

    #[cfg(test)]
    fn run(&self, arguments: &Value) -> AgentResult<String> {
        self.run_with_cancel(arguments, None)
    }

    fn run_with_cancel(
        &self,
        arguments: &Value,
        cancellation: Option<&CancellationToken>,
    ) -> AgentResult<String> {
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            return Err(AgentError::Cancelled);
        }
        let object = arguments
            .as_object()
            .ok_or_else(|| invalid("arguments must be an object"))?;
        let allowed = [
            "workspace",
            "prompt",
            "model",
            "provider",
            "thinking",
            "session_id",
            "timeout_secs",
        ];
        if object.keys().any(|key| !allowed.contains(&key.as_str())) {
            return Err(invalid("unexpected argument field"));
        }
        let workspace = required_string(object, "workspace")?;
        let path = PathBuf::from(&workspace);
        if !path.is_absolute() {
            return Err(invalid("workspace must be an absolute path"));
        }
        if !path.is_dir() {
            return Err(invalid("workspace directory does not exist"));
        }
        let prompt = required_string(object, "prompt")?;
        let mut request = DeveloperRequest::new(path, prompt);
        request.model = optional_string(object, "model")?;
        request.provider = optional_string(object, "provider")?;
        request.thinking = optional_string(object, "thinking")?;
        request.session_id = optional_string(object, "session_id")?;
        let timeout = match object.get("timeout_secs") {
            None => DEFAULT_TIMEOUT_SECS,
            Some(value) => value
                .as_u64()
                .filter(|seconds| (1..=MAX_TIMEOUT_SECS).contains(seconds))
                .ok_or_else(|| invalid("timeout_secs must be between 1 and 3600"))?,
        };
        request.timeout = Some(Duration::from_secs(timeout));
        let done = Arc::new(AtomicBool::new(false));
        let watcher = cancellation.map(|token| {
            let token = token.clone();
            let signal = CancelSignal::new();
            request.cancel = Some(signal.clone());
            let stop = done.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if token.is_cancelled() {
                        signal.cancel();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        });
        let result = self.backend.run(&request, &mut |_| {});
        done.store(true, Ordering::Relaxed);
        if let Some(watcher) = watcher {
            let _ = watcher.join();
        }
        let result = result.map_err(map_error)?;
        Ok(json!({
            "backend": result.backend,
            "session_id": result.session_id,
            "text": result.final_text,
            "exit_code": result.exit_code,
        })
        .to_string())
    }
}

fn invalid(message: &str) -> AgentError {
    AgentError::InvalidArguments(format!("{NAME}: {message}"))
}

fn required_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<String, AgentError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid(&format!("{key} must be a non-empty string")))
}

fn optional_string(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, AgentError> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.trim().to_owned())),
        Some(_) => Err(invalid(&format!("{key} must be a non-empty string"))),
    }
}

fn map_error(error: DeveloperError) -> AgentError {
    AgentError::ToolFailed {
        name: NAME.into(),
        message: error.to_string(),
    }
}

impl<C> Tool<C> for DeveloperPiTool {
    fn capability(&self) -> Option<ToolCapability> {
        ToolCapability::parse("developer.pi").ok()
    }

    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec {
            schema: serde_json::json!({"type": "object"}),
        }
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: "Run one coding task with the Pi coding-agent CLI in an existing project or git worktree. Returns Pi's final response and session id. Requires approval."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "workspace": {"type": "string", "description": "Absolute path of the project or isolated git worktree."},
                    "prompt": {"type": "string", "description": "Coding task or instruction for Pi."},
                    "model": {"type": "string", "description": "Optional Pi model pattern."},
                    "provider": {"type": "string", "description": "Optional provider; requires model."},
                    "thinking": {"type": "string", "description": "Optional thinking level."},
                    "session_id": {"type": "string", "description": "Optional Pi session id to resume."},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT_SECS}
                },
                "required": ["workspace", "prompt"],
                "additionalProperties": false
            }),
            risk: ToolRisk::Shell,
        }
    }

    fn execute(&self, _ctx: &mut C, call: &ToolCall<'_>, arguments: &Value) -> AgentResult<String> {
        self.run_with_cancel(arguments, Some(call.cancellation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[cfg(unix)]
    fn fake_tool(script: &str) -> (tempfile::TempDir, PathBuf, DeveloperPiTool) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("fake-pi");
        let mut file = std::fs::File::create(&executable).unwrap();
        file.write_all(script.as_bytes()).unwrap();
        let mut permissions = std::fs::metadata(&executable).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&executable, permissions).unwrap();
        let workspace = dir.path().join("work");
        std::fs::create_dir(&workspace).unwrap();
        (
            dir,
            workspace,
            DeveloperPiTool::with_backend(PiBackend::with_executable(executable)),
        )
    }

    #[cfg(unix)]
    #[test]
    fn executes_pi_and_returns_json() {
        let script = r#"#!/bin/sh
printf '%s\n' \
'{"type":"session","id":"sess-9"}' \
'{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"done"}],"stopReason":"stop"}}' \
'{"type":"agent_settled","aborted":false}'
"#;
        let (_dir, workspace, tool) = fake_tool(script);
        let output = tool
            .run(&json!({"workspace": workspace, "prompt": "fix it"}))
            .unwrap();
        let value: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(value["backend"], "pi");
        assert_eq!(value["session_id"], "sess-9");
        assert_eq!(value["text"], "done");
    }

    #[test]
    fn rejects_relative_workspace_and_unknown_fields() {
        let tool = DeveloperPiTool::new();
        assert!(matches!(
            tool.run(&json!({"workspace": "relative", "prompt": "x"})),
            Err(AgentError::InvalidArguments(_))
        ));
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            tool.run(&json!({"workspace": dir.path(), "prompt": "x", "extra": 1})),
            Err(AgentError::InvalidArguments(_))
        ));
    }
}
