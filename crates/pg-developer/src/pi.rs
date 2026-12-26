//! Pi coding-agent CLI adapter (`pi --mode json`).

use crate::{DeveloperBackend, DeveloperError, DeveloperEvent, DeveloperRequest, DeveloperResult};
use serde_json::Value;
use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const STDERR_LIMIT: usize = 64 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Debug, Clone)]
pub struct PiBackend {
    executable: PathBuf,
}

impl Default for PiBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl PiBackend {
    pub fn new() -> Self {
        Self {
            executable: "pi".into(),
        }
    }

    pub fn with_executable(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
        }
    }

    fn validate(&self, request: &DeveloperRequest) -> Result<(), DeveloperError> {
        if request.prompt.trim().is_empty() {
            return Err(DeveloperError::InvalidRequest(
                "prompt must not be empty".into(),
            ));
        }
        if !request.workspace.is_dir() {
            return Err(DeveloperError::WorkspaceMissing(request.workspace.clone()));
        }
        if request.provider.is_some() && request.model.is_none() {
            return Err(DeveloperError::InvalidRequest(
                "provider requires an explicit model".into(),
            ));
        }
        if let Some(tools) = &request.tools
            && (tools.is_empty() || tools.iter().any(|tool| tool.trim().is_empty()))
        {
            return Err(DeveloperError::InvalidRequest(
                "tools must be a non-empty list of names".into(),
            ));
        }
        Ok(())
    }

    fn args(&self, request: &DeveloperRequest) -> Result<Vec<OsString>, DeveloperError> {
        self.validate(request)?;
        let mut args: Vec<OsString> = vec!["--mode".into(), "json".into()];
        if request.trust_project {
            args.push("--approve".into());
        } else {
            args.push("--no-approve".into());
        }
        if !request.load_extensions {
            args.push("--no-extensions".into());
        }
        if !request.load_mcp {
            args.push("--no-mcp".into());
        }
        if !request.load_skills {
            args.push("--no-skills".into());
        }
        if let Some(session_id) = &request.session_id {
            args.push("--session-id".into());
            args.push(session_id.into());
        } else if !request.persist_session {
            args.push("--no-session".into());
        }
        if let Some(model) = &request.model {
            args.push("--model".into());
            args.push(model.into());
        }
        if let Some(provider) = &request.provider {
            args.push("--provider".into());
            args.push(provider.into());
        }
        if let Some(thinking) = &request.thinking {
            args.push("--thinking".into());
            args.push(thinking.into());
        }
        if let Some(tools) = &request.tools {
            args.push("--tools".into());
            args.push(tools.join(",").into());
        }
        args.push("--".into());
        args.push(request.prompt.clone().into());
        Ok(args)
    }
}

#[derive(Default)]
struct ParsedState {
    session_id: Option<String>,
    final_text: String,
    aborted: bool,
    settled: bool,
    assistant_error: Option<String>,
}

fn optional_string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn assistant_text(message: &Value) -> String {
    let Some(content) = message.get("content") else {
        return String::new();
    };
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("")
}

fn parse_record(
    value: &Value,
    state: &mut ParsedState,
) -> Result<Option<DeveloperEvent>, DeveloperError> {
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return Ok(None);
    };
    match kind {
        "session" => {
            let id = optional_string(value, "id")
                .ok_or_else(|| DeveloperError::Protocol("session record missing id".into()))?;
            let cwd = optional_string(value, "cwd").map(PathBuf::from);
            state.session_id = Some(id.clone());
            Ok(Some(DeveloperEvent::Session { id, cwd }))
        }
        "agent_start" => Ok(Some(DeveloperEvent::AgentStart)),
        "message_update" => {
            let Some(update) = value.get("assistantMessageEvent") else {
                return Ok(None);
            };
            if update.get("type").and_then(Value::as_str) == Some("text_delta") {
                let delta = update
                    .get("delta")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if !delta.is_empty() {
                    return Ok(Some(DeveloperEvent::TextDelta(delta)));
                }
            }
            Ok(None)
        }
        "message_end" => {
            let Some(message) = value.get("message") else {
                return Ok(None);
            };
            if message.get("role").and_then(Value::as_str) != Some("assistant") {
                return Ok(None);
            }
            match message.get("stopReason").and_then(Value::as_str) {
                Some("aborted") => state.aborted = true,
                Some("error") => {
                    state.assistant_error = Some(
                        optional_string(message, "errorMessage")
                            .unwrap_or_else(|| "assistant response failed".into()),
                    );
                }
                _ => {}
            }
            let text = assistant_text(message);
            if !text.is_empty() {
                state.final_text = text.clone();
                Ok(Some(DeveloperEvent::AssistantMessage { text }))
            } else {
                Ok(None)
            }
        }
        "tool_execution_start" => {
            let id = optional_string(value, "toolCallId")
                .ok_or_else(|| DeveloperError::Protocol("tool start missing toolCallId".into()))?;
            let name = optional_string(value, "toolName")
                .ok_or_else(|| DeveloperError::Protocol("tool start missing toolName".into()))?;
            let arguments = value
                .get("args")
                .cloned()
                .unwrap_or(Value::Object(Default::default()));
            Ok(Some(DeveloperEvent::ToolStart {
                id,
                name,
                arguments,
            }))
        }
        "tool_execution_end" => {
            let id = optional_string(value, "toolCallId")
                .ok_or_else(|| DeveloperError::Protocol("tool end missing toolCallId".into()))?;
            let name = optional_string(value, "toolName")
                .ok_or_else(|| DeveloperError::Protocol("tool end missing toolName".into()))?;
            let ok = !value
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let duration_ms = value
                .get("durationMs")
                .and_then(Value::as_f64)
                .filter(|value| *value >= 0.0)
                .map(|value| value.round() as u64);
            Ok(Some(DeveloperEvent::ToolEnd {
                id,
                name,
                ok,
                duration_ms,
            }))
        }
        "agent_settled" => {
            let aborted = value
                .get("aborted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            state.aborted |= aborted;
            state.settled = true;
            Ok(Some(DeveloperEvent::AgentSettled { aborted }))
        }
        _ => Ok(None),
    }
}

fn collect_stderr(mut stderr: impl Read + Send + 'static) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            match stderr.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if bytes.len() < STDERR_LIMIT {
                        let remaining = STDERR_LIMIT - bytes.len();
                        let keep = read.min(remaining);
                        bytes.extend_from_slice(&buffer[..keep]);
                    }
                }
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

fn read_stdout(
    stdout: impl Read + Send + 'static,
) -> (
    mpsc::Receiver<Result<String, DeveloperError>>,
    thread::JoinHandle<()>,
) {
    let (tx, rx) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.strip_suffix(b"\n").unwrap_or(&line);
                    let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
                    if trimmed.is_empty() {
                        continue;
                    }
                    let text = String::from_utf8_lossy(trimmed).into_owned();
                    if tx.send(Ok(text)).is_err() {
                        break;
                    }
                }
            }
        }
    });
    (rx, handle)
}

fn kill_child(child: &mut Child) {
    let pid = child.id();
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

impl DeveloperBackend for PiBackend {
    fn id(&self) -> &'static str {
        "pi"
    }

    fn run(
        &self,
        request: &DeveloperRequest,
        on_event: &mut dyn FnMut(DeveloperEvent),
    ) -> Result<DeveloperResult, DeveloperError> {
        let args = self.args(request)?;
        let mut command = Command::new(&self.executable);
        command
            .args(&args)
            .current_dir(&request.workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = {
            let mut attempt = 0;
            loop {
                match command.spawn() {
                    Ok(child) => break child,
                    Err(error) if error.raw_os_error() == Some(26) && attempt < 20 => {
                        attempt += 1;
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => {
                        return Err(DeveloperError::Spawn(format!(
                            "{}: {error}",
                            self.executable.display()
                        )));
                    }
                }
            }
        };
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| DeveloperError::Spawn("stdout pipe unavailable".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| DeveloperError::Spawn("stderr pipe unavailable".into()))?;
        let stderr = collect_stderr(stderr);
        let (lines, reader) = read_stdout(stdout);
        let deadline = request.timeout.map(|timeout| Instant::now() + timeout);
        let mut state = ParsedState::default();

        let outcome: Result<(), DeveloperError> = loop {
            if request
                .cancel
                .as_ref()
                .is_some_and(|cancel| cancel.is_cancelled())
            {
                break Err(DeveloperError::Cancelled);
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break Err(DeveloperError::Timeout(request.timeout.unwrap_or_default()));
            }
            match lines.recv_timeout(POLL_INTERVAL) {
                Ok(Ok(line)) => {
                    let value: Value = match serde_json::from_str(&line) {
                        Ok(value) => value,
                        Err(error) => {
                            break Err(DeveloperError::Protocol(format!(
                                "invalid JSONL record: {error}"
                            )));
                        }
                    };
                    match parse_record(&value, &mut state) {
                        Ok(Some(event)) => on_event(event),
                        Ok(None) => {}
                        Err(error) => break Err(error),
                    }
                }
                Ok(Err(error)) => break Err(error),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break Ok(()),
            }
        };

        if outcome.is_err() {
            kill_child(&mut child);
        }
        let status = match outcome {
            Ok(()) => child.wait().ok(),
            Err(error) => {
                let _ = reader.join();
                let stderr_text = stderr.join().unwrap_or_default();
                return Err(if stderr_text.trim().is_empty() {
                    error
                } else {
                    match error {
                        DeveloperError::Process { code, .. } => DeveloperError::Process {
                            code,
                            stderr: stderr_text.trim().to_owned(),
                        },
                        other => other,
                    }
                });
            }
        };
        let _ = reader.join();
        let stderr_text = stderr.join().unwrap_or_default();
        if request
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.is_cancelled())
        {
            return Err(DeveloperError::Cancelled);
        }
        if let Some(error) = state.assistant_error {
            return Err(DeveloperError::Failed(error));
        }
        if state.aborted {
            return Err(DeveloperError::Cancelled);
        }
        let code = status.and_then(|status| status.code());
        if !status.is_some_and(|status| status.success()) {
            return Err(DeveloperError::Process {
                code,
                stderr: stderr_text.trim().to_owned(),
            });
        }
        if !state.settled && state.session_id.is_none() && state.final_text.is_empty() {
            return Err(DeveloperError::Protocol(
                "backend produced no session records".into(),
            ));
        }
        Ok(DeveloperResult {
            backend: self.id().to_owned(),
            session_id: state.session_id,
            final_text: state.final_text,
            exit_code: code,
            aborted: state.aborted,
        })
    }
}

#[cfg(test)]
fn make_executable(path: &std::path::Path, contents: &str) {
    use std::io::Write as _;
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(contents.as_bytes()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_backend(script: &str) -> (tempfile::TempDir, PathBuf, PiBackend) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake-pi");
        make_executable(&path, script);
        let workspace = dir.path().join("work");
        std::fs::create_dir(&workspace).unwrap();
        (dir, workspace, PiBackend::with_executable(path))
    }

    #[test]
    fn args_follow_request_flags() {
        let backend = PiBackend::new();
        let mut request = DeveloperRequest::new("/tmp", "do work");
        request.model = Some("provider/model".into());
        request.thinking = Some("high".into());
        request.tools = Some(vec!["read".into(), "edit".into()]);
        request.session_id = Some("sess-1".into());
        let args: Vec<String> = backend
            .args(&request)
            .unwrap()
            .into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"--no-approve".into()));
        assert!(args.contains(&"--no-extensions".into()));
        assert!(args.contains(&"--no-mcp".into()));
        assert!(args.contains(&"--session-id".into()));
        assert!(args.contains(&"sess-1".into()));
        assert!(args.contains(&"--model".into()));
        assert!(args.contains(&"--thinking".into()));
        assert!(args.contains(&"--tools".into()));
        assert!(args.contains(&"read,edit".into()));
        assert_eq!(args.last().unwrap(), "do work");
        assert!(!args.contains(&"--no-session".into()));
    }

    #[test]
    fn runs_json_protocol_and_normalizes_events() {
        let script = r#"#!/bin/sh
printf '%s\n' \
'{"type":"session","id":"sess-1","cwd":"/tmp/work"}' \
'{"type":"agent_start"}' \
'{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"hel"}}' \
'{"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"echo hi"}}' \
'{"type":"tool_execution_end","toolCallId":"c1","toolName":"bash","isError":false,"durationMs":12}' \
'{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"hello"}],"stopReason":"stop"}}' \
'{"type":"agent_settled","aborted":false}'
"#;
        let (_dir, workspace, backend) = fake_backend(script);
        let request = DeveloperRequest::new(&workspace, "say hello");
        let mut events = Vec::new();
        let result = backend
            .run(&request, &mut |event| events.push(event))
            .unwrap();
        assert_eq!(result.session_id.as_deref(), Some("sess-1"));
        assert_eq!(result.final_text, "hello");
        assert_eq!(result.exit_code, Some(0));
        assert!(matches!(events[0], DeveloperEvent::Session { .. }));
        assert!(matches!(events[1], DeveloperEvent::AgentStart));
        assert!(matches!(events[2], DeveloperEvent::TextDelta(ref text) if text == "hel"));
        assert!(matches!(events[3], DeveloperEvent::ToolStart { .. }));
        assert!(matches!(
            events[4],
            DeveloperEvent::ToolEnd {
                ok: true,
                duration_ms: Some(12),
                ..
            }
        ));
        assert!(
            matches!(events[5], DeveloperEvent::AssistantMessage { ref text } if text == "hello")
        );
        assert!(matches!(
            events[6],
            DeveloperEvent::AgentSettled { aborted: false }
        ));
    }

    #[test]
    fn cancellation_terminates_running_process() {
        let script = "#!/bin/sh\nprintf '%s\\n' '{\"type\":\"session\",\"id\":\"s\"}'\nsleep 5\n";
        let (_dir, workspace, backend) = fake_backend(script);
        let cancel = crate::CancelSignal::new();
        let mut request = DeveloperRequest::new(&workspace, "wait");
        request.cancel = Some(cancel.clone());
        let trigger = cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(120));
            trigger.cancel();
        });
        let started = Instant::now();
        let error = backend.run(&request, &mut |_| {}).unwrap_err();
        assert_eq!(error, DeveloperError::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn timeout_terminates_running_process() {
        let script = "#!/bin/sh\nprintf '%s\\n' '{\"type\":\"session\",\"id\":\"s\"}'\nsleep 5\n";
        let (_dir, workspace, backend) = fake_backend(script);
        let mut request = DeveloperRequest::new(&workspace, "wait");
        request.timeout = Some(Duration::from_millis(120));
        let error = backend.run(&request, &mut |_| {}).unwrap_err();
        assert!(matches!(error, DeveloperError::Timeout(_)), "{error:?}");
    }

    #[test]
    fn nonzero_exit_includes_stderr_tail() {
        let script = "#!/bin/sh\necho 'boom failure' >&2\nexit 3\n";
        let (_dir, workspace, backend) = fake_backend(script);
        let request = DeveloperRequest::new(&workspace, "fail");
        let error = backend.run(&request, &mut |_| {}).unwrap_err();
        assert!(
            matches!(error, DeveloperError::Process { code: Some(3), ref stderr } if stderr.contains("boom failure"))
        );
    }

    #[test]
    fn rejects_missing_workspace_and_empty_prompt() {
        let backend = PiBackend::new();
        let request = DeveloperRequest::new("/definitely/missing", "x");
        assert!(matches!(
            backend.run(&request, &mut |_| {}),
            Err(DeveloperError::WorkspaceMissing(_))
        ));
        let (_dir, workspace, backend) = fake_backend("#!/bin/sh\nexit 0\n");
        let request = DeveloperRequest::new(&workspace, " ");
        assert!(matches!(
            backend.run(&request, &mut |_| {}),
            Err(DeveloperError::InvalidRequest(_))
        ));
    }
}
