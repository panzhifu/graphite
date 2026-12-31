//! External agent CLI probes (install/version/auth/model catalog/usage) and
//! terminal launchers for login and self-update.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pg_config::{AGENT_BACKEND_ACP, AGENT_BACKEND_CLAUDE_CODE, AGENT_BACKEND_CODEX, AiConfig};
use serde_json::{Value, json};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(4);
const APP_SERVER_TIMEOUT: Duration = Duration::from_secs(6);

fn configured_program(ai: &AiConfig, kind: &str) -> String {
    let configured = ai.agent_command.trim();
    if !configured.is_empty() && ai.agent_backend.trim().eq_ignore_ascii_case(kind) {
        return configured.to_owned();
    }
    match kind {
        AGENT_BACKEND_CLAUDE_CODE => "claude".into(),
        AGENT_BACKEND_CODEX => "codex".into(),
        other => other.to_owned(),
    }
}

#[cfg(windows)]
fn resolve_command(program: &str, args: &[String]) -> (PathBuf, Vec<String>) {
    let path = Path::new(program);
    let mut resolved = None;
    if path.components().count() > 1 || path.is_absolute() {
        if path.is_file() {
            resolved = Some(path.to_path_buf());
        }
    } else if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for ext in ["exe", "cmd", "bat", "com"] {
                let candidate = dir.join(format!("{program}.{ext}"));
                if candidate.is_file() {
                    resolved = Some(candidate);
                    break;
                }
            }
            if resolved.is_some() {
                break;
            }
        }
    }
    let Some(resolved) = resolved else {
        return (PathBuf::from(program), args.to_vec());
    };
    let extension = resolved
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "cmd" || extension == "bat" {
        let mut shim_args = vec!["/C".to_owned(), resolved.to_string_lossy().into_owned()];
        shim_args.extend(args.iter().cloned());
        (
            std::env::var_os("COMSPEC")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("cmd.exe")),
            shim_args,
        )
    } else {
        (resolved, args.to_vec())
    }
}

#[cfg(not(windows))]
fn resolve_command(program: &str, args: &[String]) -> (PathBuf, Vec<String>) {
    (PathBuf::from(program), args.to_vec())
}

fn run_capture(program: &str, args: &[String]) -> Result<String, String> {
    let (resolved, resolved_args) = resolve_command(program, args);
    let mut command = Command::new(resolved);
    command
        .args(&resolved_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    let child = command
        .spawn()
        .map_err(|error| format!("无法启动 `{program}`：{error}"))?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    let output = rx
        .recv_timeout(COMMAND_TIMEOUT)
        .map_err(|_| "命令探测超时".to_owned())?
        .map_err(|error| format!("命令执行失败：{error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if !output.status.success() && stdout.is_empty() {
        return Err(if stderr.is_empty() {
            format!("退出码 {}", output.status.code().unwrap_or(-1))
        } else {
            stderr
        });
    }
    if stdout.is_empty() {
        Ok(stderr)
    } else {
        Ok(stdout)
    }
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn parse_claude_auth(text: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(text.trim())
        && let Some(logged_in) = value.get("loggedIn").and_then(Value::as_bool)
    {
        if logged_in {
            let method = value
                .get("authMethod")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            return format!("已登录（{method}）");
        }
        return "未登录（在终端运行 `claude auth login`）".into();
    }
    let line = first_line(text);
    if line.is_empty() {
        "登录状态未知".into()
    } else {
        line
    }
}

fn parse_codex_auth(text: &str) -> String {
    let line = first_line(text);
    let lower = line.to_ascii_lowercase();
    if lower.contains("not logged in") {
        "未登录（在终端运行 `codex login`）".into()
    } else if lower.contains("logged in") {
        line
    } else if line.is_empty() {
        "登录状态未知".into()
    } else {
        line
    }
}

fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        value.to_owned()
    } else {
        let mut text: String = value.chars().take(limit).collect();
        text.push('…');
        text
    }
}

fn codex_app_server_probe(program: &str) -> (Vec<String>, Option<String>) {
    let args = vec!["app-server".to_owned()];
    let (resolved, resolved_args) = resolve_command(program, &args);
    let mut command = Command::new(resolved);
    command
        .args(&resolved_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    let Ok(mut child) = command.spawn() else {
        return (Vec::new(), None);
    };
    let mut stdin = child.stdin.take();
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return (Vec::new(), None);
    };
    let requests = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": {
                    "name": "graphite-company",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        json!({ "jsonrpc": "2.0", "method": "initialized" }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "model/list",
            "params": { "includeHidden": false, "limit": 50 }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "account/rateLimits/read",
            "params": {}
        }),
    ];
    if let Some(pipe) = stdin.as_mut() {
        for request in &requests {
            if writeln!(pipe, "{request}").is_err() {
                break;
            }
        }
        let _ = pipe.flush();
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + APP_SERVER_TIMEOUT;
    let mut models = Vec::new();
    let mut usage = None;
    let mut got_models = false;
    let mut got_usage = false;
    while Instant::now() < deadline && !(got_models && got_usage) {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => {
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                match message.get("id").and_then(Value::as_u64) {
                    Some(2) => {
                        got_models = true;
                        if let Some(data) =
                            message.pointer("/result/data").and_then(Value::as_array)
                        {
                            for item in data {
                                let name = item
                                    .get("displayName")
                                    .and_then(Value::as_str)
                                    .or_else(|| item.get("id").and_then(Value::as_str))
                                    .or_else(|| item.get("model").and_then(Value::as_str));
                                if let Some(name) = name {
                                    let name = name.to_owned();
                                    if !models.contains(&name) {
                                        models.push(name);
                                    }
                                }
                            }
                        }
                    }
                    Some(3) => {
                        got_usage = true;
                        if let Some(limits) = message.pointer("/result/rateLimits")
                            && !limits.is_null()
                        {
                            usage = Some(truncate(&limits.to_string(), 160));
                        }
                    }
                    _ => {}
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    drop(stdin);
    (models, usage)
}

fn probe_claude(ai: &AiConfig) -> String {
    let program = configured_program(ai, AGENT_BACKEND_CLAUDE_CODE);
    let version = match run_capture(&program, &["--version".into()]) {
        Ok(version) => first_line(&version),
        Err(error) => return format!("Claude Code: 未安装或不可用（{error}）"),
    };
    let auth = match run_capture(&program, &["auth".into(), "status".into()]) {
        Ok(output) => parse_claude_auth(&output),
        Err(error) => format!("登录状态未知（{error}）"),
    };
    let model = if ai.model.trim().is_empty() {
        "跟随 CLI".to_owned()
    } else {
        ai.model.trim().to_owned()
    };
    format!("Claude Code: {version} · {auth} · 模型目录由 CLI 管理（当前配置：{model}）")
}

fn probe_codex(ai: &AiConfig) -> String {
    let program = configured_program(ai, AGENT_BACKEND_CODEX);
    let version = match run_capture(&program, &["--version".into()]) {
        Ok(version) => first_line(&version),
        Err(error) => return format!("Codex: 未安装或不可用（{error}）"),
    };
    let auth = match run_capture(&program, &["login".into(), "status".into()]) {
        Ok(output) => parse_codex_auth(&output),
        Err(error) => parse_codex_auth(&error),
    };
    let (models, usage) = codex_app_server_probe(&program);
    let mut line = format!("Codex: {version} · {auth}");
    if !models.is_empty() {
        line.push_str(&format!(" · 模型：{}", truncate(&models.join("、"), 120)));
    }
    if let Some(usage) = usage {
        line.push_str(&format!(" · 额度：{usage}"));
    }
    line
}

/// Summary used by the settings page: install/version, login state, model
/// catalog and rate-limit snapshot for the external agent CLIs.
pub(crate) fn probe_summary(ai: &AiConfig) -> String {
    let mut lines = vec![probe_claude(ai), probe_codex(ai)];
    if ai
        .agent_backend
        .trim()
        .eq_ignore_ascii_case(AGENT_BACKEND_ACP)
    {
        let command = ai.agent_command.trim();
        let line = if command.is_empty() {
            "ACP Agent: 未配置 ACP 启动命令".to_owned()
        } else {
            match run_capture(command, &["--version".into()]) {
                Ok(output) => format!("ACP Agent: {} · 命令 `{command}`", first_line(&output)),
                Err(_) => {
                    format!("ACP Agent: 命令 `{command}`（--version 不可用，按 ACP 协议运行）")
                }
            }
        };
        lines.push(line);
    }
    lines.join("\n")
}

fn open_terminal(program: &str, args: &[String]) -> Result<(), String> {
    let command_line = if program.contains(' ') {
        format!("\"{program}\" {}", args.join(" "))
    } else {
        format!("{program} {}", args.join(" "))
    };
    #[cfg(windows)]
    {
        Command::new("cmd")
            .args(["/C", "start", "", "cmd", "/K", &command_line])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("无法打开终端：{error}"))
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "tell application \"Terminal\" to do script \"{}\"",
            command_line.replace('\\', "\\\\").replace('"', "\\\"")
        );
        Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("无法打开终端：{error}"))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let candidates: [(&str, &[&str]); 4] = [
            ("x-terminal-emulator", &["-e"]),
            ("gnome-terminal", &["--"]),
            ("konsole", &["-e"]),
            ("xterm", &["-e"]),
        ];
        for (terminal, prefix) in candidates {
            let mut command = Command::new(terminal);
            command.args(prefix).arg(program).args(args);
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Ok(_child) = command.spawn() {
                return Ok(());
            }
        }
        Err("未找到可用终端模拟器".into())
    }
}

pub(crate) fn open_login_terminal(ai: &AiConfig, kind: &str) -> Result<(), String> {
    let program = configured_program(ai, kind);
    let args: Vec<String> = match kind {
        AGENT_BACKEND_CLAUDE_CODE => vec!["auth".into(), "login".into()],
        AGENT_BACKEND_CODEX => vec!["login".into()],
        _ => return Err("未知的外部 Agent 后端".into()),
    };
    open_terminal(&program, &args)
}

pub(crate) fn open_update_terminal(ai: &AiConfig, kind: &str) -> Result<(), String> {
    let program = configured_program(ai, kind);
    let args: Vec<String> = match kind {
        AGENT_BACKEND_CLAUDE_CODE | AGENT_BACKEND_CODEX => vec!["update".into()],
        _ => return Err("该 Agent 后端不支持自动更新".into()),
    };
    open_terminal(&program, &args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_auth_status_json() {
        let logged_in = r#"{"loggedIn":true,"authMethod":"oauth_token"}"#;
        assert_eq!(parse_claude_auth(logged_in), "已登录（oauth_token）");
        let logged_out = r#"{"loggedIn":false}"#;
        assert!(parse_claude_auth(logged_out).starts_with("未登录"));
    }

    #[test]
    fn parses_codex_login_status_text() {
        assert!(parse_codex_auth("Not logged in").starts_with("未登录"));
        assert_eq!(
            parse_codex_auth("Logged in with API key"),
            "Logged in with API key"
        );
    }

    #[test]
    #[ignore = "requires local claude/codex CLIs"]
    fn probes_local_environment_smoke() {
        let report = probe_summary(&AiConfig::default());
        println!("{report}");
        assert!(!report.is_empty());
    }

    #[test]
    fn configured_command_is_used_only_for_matching_backend() {
        let ai = AiConfig {
            agent_backend: AGENT_BACKEND_CODEX.into(),
            agent_command: "/opt/codex".into(),
            ..AiConfig::default()
        };
        assert_eq!(configured_program(&ai, AGENT_BACKEND_CODEX), "/opt/codex");
        assert_eq!(configured_program(&ai, AGENT_BACKEND_CLAUDE_CODE), "claude");
    }
}
