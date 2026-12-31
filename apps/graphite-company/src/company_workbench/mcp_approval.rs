//! Local approval broker between an external agent's `company-mcp` subprocess
//! and the Graphite host's [`ApprovalResolver`].

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use pg_agent_core::ApprovalResolver;
use serde_json::{Value, json};

const READ_TIMEOUT: Duration = Duration::from_secs(10);
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct McpApprovalEndpoint {
    pub(crate) addr: String,
    pub(crate) token: String,
}

pub(crate) struct McpApprovalBroker {
    endpoint: McpApprovalEndpoint,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl McpApprovalBroker {
    pub(crate) fn start(approval: Arc<dyn ApprovalResolver>) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
        listener
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        let addr = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .to_string();
        let token = new_token();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = stop.clone();
        let thread_token = token.clone();
        let accept = std::thread::Builder::new()
            .name("company-mcp-approval".into())
            .spawn(move || {
                while !thread_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let approval = approval.clone();
                            let token = thread_token.clone();
                            let _ = std::thread::Builder::new()
                                .name("company-mcp-approval-call".into())
                                .spawn(move || {
                                    handle_connection(stream, &token, approval.as_ref());
                                });
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            endpoint: McpApprovalEndpoint { addr, token },
            stop,
            accept: Some(accept),
        })
    }

    pub(crate) fn endpoint(&self) -> &McpApprovalEndpoint {
        &self.endpoint
    }
}

impl Drop for McpApprovalBroker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
    }
}

fn new_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!(
        "{:x}{:x}{:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed),
        nanos
    )
}

fn handle_connection(stream: TcpStream, token: &str, approval: &dyn ApprovalResolver) {
    // Accepted sockets may inherit the listener's nonblocking flag on Windows,
    // which would make the request read return early and reset the client.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let response = match serde_json::from_str::<Value>(&line) {
        Ok(request) => {
            let request_token = request
                .get("token")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if request_token != token {
                json!({ "error": "invalid approval token" })
            } else {
                let tool = request
                    .get("tool")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let arguments = request.get("arguments").cloned().unwrap_or(Value::Null);
                match approval.approve(tool, &arguments) {
                    Ok(allowed) => json!({ "allowed": allowed }),
                    Err(error) => json!({ "error": error.to_string() }),
                }
            }
        }
        Err(error) => json!({ "error": format!("invalid approval request: {error}") }),
    };
    let stream = reader.get_mut();
    let _ = serde_json::to_writer(&mut *stream, &response);
    let _ = stream.write_all(b"\n");
    let _ = stream.flush();
}

pub(crate) fn request_approval(
    endpoint: &McpApprovalEndpoint,
    tool: &str,
    arguments: &Value,
) -> Result<bool, String> {
    let mut stream = TcpStream::connect(&endpoint.addr)
        .map_err(|error| format!("无法连接 Graphite 审批服务：{error}"))?;
    let _ = stream.set_read_timeout(Some(APPROVAL_TIMEOUT));
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let request = json!({
        "token": endpoint.token,
        "tool": tool,
        "arguments": arguments,
    });
    serde_json::to_writer(&mut stream, &request).map_err(|error| error.to_string())?;
    stream.write_all(b"\n").map_err(|error| error.to_string())?;
    stream.flush().map_err(|error| error.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|error| format!("读取审批结果失败：{error}"))?;
    let response: Value =
        serde_json::from_str(line.trim()).map_err(|error| format!("审批结果无效：{error}"))?;
    if let Some(error) = response.get("error").and_then(Value::as_str) {
        return Err(error.to_owned());
    }
    Ok(response
        .get("allowed")
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_agent_core::{AgentResult, AllowAllApproval, DenyAllApproval};

    struct RecordingApproval {
        allowed: bool,
        seen: std::sync::Mutex<Vec<(String, Value)>>,
    }

    impl ApprovalResolver for RecordingApproval {
        fn approve(&self, tool: &str, arguments: &Value) -> AgentResult<bool> {
            self.seen
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push((tool.to_owned(), arguments.clone()));
            Ok(self.allowed)
        }
    }

    #[test]
    fn broker_allow_and_deny_round_trip() {
        let allow = McpApprovalBroker::start(Arc::new(AllowAllApproval)).unwrap();
        assert!(
            request_approval(
                allow.endpoint(),
                "developer.shell",
                &json!({"command": "cargo test"})
            )
            .unwrap()
        );
        let deny = McpApprovalBroker::start(Arc::new(DenyAllApproval)).unwrap();
        assert!(
            !request_approval(
                deny.endpoint(),
                "developer.shell",
                &json!({"command": "cargo test"})
            )
            .unwrap()
        );
    }

    #[test]
    fn broker_forwards_tool_arguments_and_rejects_bad_token() {
        let approval = Arc::new(RecordingApproval {
            allowed: true,
            seen: std::sync::Mutex::new(Vec::new()),
        });
        let broker = McpApprovalBroker::start(approval.clone()).unwrap();
        let arguments = json!({"mode": "danger-full-access"});
        assert!(request_approval(broker.endpoint(), "developer.sandbox.set", &arguments).unwrap());
        let seen = approval.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "developer.sandbox.set");
        assert_eq!(seen[0].1, arguments);

        let mut bad = broker.endpoint().clone();
        bad.token = "wrong".into();
        assert!(request_approval(&bad, "developer.sandbox.set", &arguments).is_err());
    }

    #[test]
    fn broker_surfaces_resolver_errors() {
        struct FailingApproval;
        impl ApprovalResolver for FailingApproval {
            fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
                Err(pg_agent_core::AgentError::Cancelled)
            }
        }
        let broker = McpApprovalBroker::start(Arc::new(FailingApproval)).unwrap();
        let error = request_approval(broker.endpoint(), "x", &json!({})).unwrap_err();
        assert!(error.contains("cancelled"), "unexpected error: {error}");
    }
}
