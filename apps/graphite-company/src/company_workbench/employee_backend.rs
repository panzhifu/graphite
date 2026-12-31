//! Company-side wiring for external employee agent backends.
//!
//! The generic boundary lives in `pg-agent-core::backend`; this module resolves
//! the workspace, host sandbox wrapper, prompt and audit record so company
//! permissions/tasks/audit stay around an external Claude Code, Codex or ACP
//! process.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pg_agent_core::{
    AgentBackendKind, AgentError, AgentResult, BackendChildHandle, BackendProcessSpawner,
    BackendSandboxMode, BackendSpawnedProcess, CommandWrapper, TurnEndReason,
};
use pg_config::{AGENT_BACKEND_BUILTIN, AiConfig};
use pg_employee::directory::EmployeeDirectory;

use super::company_tools::CompanyRuntime;

/// Resolve the configured backend id, falling back to the built-in loop.
pub(crate) fn resolve_kind(value: &str) -> AgentBackendKind {
    AgentBackendKind::parse(value).unwrap_or_default()
}

/// Whether the AI config can dispatch at least one external employee backend.
pub(crate) fn has_external_backend(ai: &AiConfig) -> bool {
    let global = resolve_kind(&ai.agent_backend);
    if global.is_external() {
        return true;
    }
    ai.employee_overrides.iter().any(|entry| {
        entry
            .agent_backend
            .as_deref()
            .is_some_and(|value| resolve_kind(value).is_external())
    })
}

/// Build the external backend settings shared by chat and background turns.
pub(crate) fn settings(
    ai: &AiConfig,
    kind: AgentBackendKind,
) -> pg_agent_core::AgentBackendSettings {
    pg_agent_core::AgentBackendSettings {
        kind,
        command: ai.agent_command.clone(),
        args: ai.agent_args.clone(),
        model: None,
    }
}

/// Map the company shell sandbox mode onto the backend boundary.
pub(crate) fn sandbox_mode(mode: pg_shell::SandboxMode) -> BackendSandboxMode {
    match mode {
        pg_shell::SandboxMode::ReadOnly => BackendSandboxMode::ReadOnly,
        pg_shell::SandboxMode::WorkspaceWrite => BackendSandboxMode::WorkspaceWrite,
        pg_shell::SandboxMode::DangerFullAccess => BackendSandboxMode::DangerFullAccess,
    }
}

/// Resolve the external agent working directory: explicit `ai.agent_workdir`,
/// otherwise the first active company project root, otherwise the config root.
pub(crate) fn resolve_workspace(root: &Path, workdir: &str) -> PathBuf {
    let configured = workdir.trim();
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        return if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
    }
    if let Ok(directory) = EmployeeDirectory::open_at(root)
        && let Ok(snapshot) = directory.snapshot()
        && let Some(project) = snapshot.projects.iter().find(|project| {
            project.status == graphite_company_model::ProjectStatus::Active
                && !project.root_path.trim().is_empty()
                && Path::new(project.root_path.trim()).is_dir()
        })
    {
        return PathBuf::from(project.root_path.trim());
    }
    root.to_path_buf()
}

/// Build the host OS sandbox wrapper for the external agent process.
pub(crate) fn command_wrapper(mode: pg_shell::SandboxMode, workspace: PathBuf) -> CommandWrapper {
    Arc::new(move |program: &Path, args: Vec<OsString>| {
        pg_shell::sandbox::wrap_command(mode, &workspace, program, args)
    })
}

/// Build the Windows restricted-token process spawner for external agents.
pub(crate) fn process_spawner(
    mode: pg_shell::SandboxMode,
    workspace: PathBuf,
) -> Option<Arc<dyn BackendProcessSpawner>> {
    #[cfg(windows)]
    {
        if mode == pg_shell::SandboxMode::DangerFullAccess {
            return None;
        }
        Some(Arc::new(WindowsSandboxSpawner { mode, workspace }))
    }
    #[cfg(not(windows))]
    {
        let _ = (mode, workspace);
        None
    }
}

#[cfg(windows)]
struct WindowsSandboxSpawner {
    mode: pg_shell::SandboxMode,
    workspace: PathBuf,
}

#[cfg(windows)]
struct WindowsSandboxChild(pg_shell::SandboxedChild);

#[cfg(windows)]
impl BackendChildHandle for WindowsSandboxChild {
    fn kill(&mut self) {
        self.0.kill();
    }

    fn wait(&mut self) -> Option<i32> {
        self.0.wait()
    }

    fn try_wait(&mut self) -> Option<i32> {
        self.0.try_wait()
    }
}

#[cfg(windows)]
impl BackendProcessSpawner for WindowsSandboxSpawner {
    fn spawn(
        &self,
        program: &Path,
        args: Vec<std::ffi::OsString>,
        cwd: &Path,
    ) -> AgentResult<BackendSpawnedProcess> {
        let spawned = pg_shell::spawn_sandboxed(self.mode, &self.workspace, program, args, cwd)
            .map_err(|error| {
                AgentError::InvalidArguments(format!("Windows sandbox spawn failed: {error}"))
            })?;
        Ok(BackendSpawnedProcess {
            stdin: spawned.stdin,
            stdout: spawned.stdout.ok_or_else(|| {
                AgentError::Io(std::io::Error::other("sandbox child missing stdout"))
            })?,
            stderr: spawned.stderr.ok_or_else(|| {
                AgentError::Io(std::io::Error::other("sandbox child missing stderr"))
            })?,
            child: Box::new(WindowsSandboxChild(spawned.child)),
        })
    }
}

/// Build the stdio MCP bridge command for one external employee turn.
pub(crate) fn session_events_spool(
    config_root: &Path,
    employee_id: &str,
    session_id: &str,
) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let sanitize = |value: &str| {
        value
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                    ch
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    config_root
        .join("agent-company")
        .join("mcp-session-events")
        .join(format!(
            "{}-{}-{}-{}-{nanos}.jsonl",
            sanitize(employee_id),
            sanitize(session_id),
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn mcp_servers(
    config_root: &Path,
    employee_id: &str,
    session_id: &str,
    task_id: Option<&str>,
    permission_mode: &str,
    approval: Option<&super::mcp_approval::McpApprovalEndpoint>,
    session_events: Option<&Path>,
) -> Vec<pg_agent_core::BackendMcpServer> {
    let Ok(executable) = std::env::current_exe() else {
        return Vec::new();
    };
    let mut args = vec![
        "company-mcp".into(),
        "--config-root".into(),
        config_root.to_string_lossy().into_owned(),
        "--employee".into(),
        employee_id.to_owned(),
        "--session".into(),
        session_id.to_owned(),
        "--permission-mode".into(),
        permission_mode.to_owned(),
    ];
    if let Some(task_id) = task_id.map(str::trim).filter(|value| !value.is_empty()) {
        args.push("--task-id".into());
        args.push(task_id.to_owned());
    }
    if let Some(endpoint) = approval {
        args.push("--approval-addr".into());
        args.push(endpoint.addr.clone());
        args.push("--approval-token".into());
        args.push(endpoint.token.clone());
    }
    if let Some(endpoint) = super::task_activity_notify::endpoint() {
        args.push("--activity-addr".into());
        args.push(endpoint);
    }
    if let Some(events) = session_events {
        args.push("--session-events".into());
        args.push(events.to_string_lossy().into_owned());
    }
    vec![pg_agent_core::BackendMcpServer::new(
        "graphite",
        executable.to_string_lossy().into_owned(),
        args,
    )]
}

/// Record one external backend turn in the company audit log.
pub(crate) fn audit_turn(
    runtime: &mut CompanyRuntime,
    employee_id: &str,
    backend: AgentBackendKind,
    workspace: &Path,
    outcome: &str,
) {
    let detail = format!(
        "backend={} workspace={} outcome={}",
        backend.as_str(),
        workspace.display(),
        outcome
    );
    if let Err(error) = runtime.context.permissions.record_audit(
        employee_id,
        &workspace.display().to_string(),
        "agent.backend.turn",
        None,
        Some(&detail),
    ) {
        log::warn!(target: "company.agent_backend", "failed to record audit: {error}");
    }
}

/// Render one backend outcome for the audit detail.
pub(crate) fn outcome_label(result: &Result<TurnEndReason, pg_agent_core::AgentError>) -> String {
    match result {
        Ok(reason) => format!("{reason:?}"),
        Err(error) => format!("error: {error}"),
    }
}

/// Default backend id label used by settings dropdowns.
pub(crate) fn builtin_id() -> &'static str {
    AGENT_BACKEND_BUILTIN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_kind_with_builtin_fallback() {
        assert_eq!(resolve_kind(""), AgentBackendKind::Builtin);
        assert_eq!(resolve_kind("codex"), AgentBackendKind::Codex);
        assert_eq!(resolve_kind("unknown"), AgentBackendKind::Builtin);
    }

    #[test]
    fn maps_sandbox_modes() {
        assert_eq!(
            sandbox_mode(pg_shell::SandboxMode::ReadOnly),
            BackendSandboxMode::ReadOnly
        );
        assert_eq!(
            sandbox_mode(pg_shell::SandboxMode::WorkspaceWrite),
            BackendSandboxMode::WorkspaceWrite
        );
        assert_eq!(
            sandbox_mode(pg_shell::SandboxMode::DangerFullAccess),
            BackendSandboxMode::DangerFullAccess
        );
    }

    #[test]
    fn workspace_prefers_explicit_setting_and_falls_back_to_root() {
        let dir = tempfile::tempdir().unwrap();
        let explicit = resolve_workspace(dir.path(), dir.path().to_str().unwrap());
        assert_eq!(explicit, dir.path());
        let fallback = resolve_workspace(dir.path(), "");
        assert_eq!(fallback, dir.path());
    }

    #[test]
    fn process_spawner_skips_danger_full_access() {
        let workspace = std::env::temp_dir();
        assert!(process_spawner(pg_shell::SandboxMode::DangerFullAccess, workspace).is_none());
        #[cfg(windows)]
        assert!(
            process_spawner(pg_shell::SandboxMode::WorkspaceWrite, std::env::temp_dir()).is_some()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_spawner_runs_command_under_restricted_token() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        let spawner = process_spawner(
            pg_shell::SandboxMode::WorkspaceWrite,
            dir.path().to_path_buf(),
        )
        .unwrap();
        let mut spawned = spawner
            .spawn(
                Path::new("cmd.exe"),
                vec!["/C".into(), "echo sandbox-ok".into()],
                dir.path(),
            )
            .unwrap();
        drop(spawned.stdin.take());
        let mut output = String::new();
        spawned.stdout.read_to_string(&mut output).unwrap();
        assert!(output.contains("sandbox-ok"), "output: {output}");
        assert_eq!(spawned.child.wait(), Some(0));
    }

    #[test]
    fn session_events_spool_is_unique_under_company_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let first = session_events_spool(dir.path(), "GH-0007", "sess/1");
        let second = session_events_spool(dir.path(), "GH-0007", "sess/1");
        assert_ne!(first, second);
        assert!(first.starts_with(dir.path().join("agent-company").join("mcp-session-events")));
        assert!(
            first
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("GH-0007")
        );
        assert!(!first.to_string_lossy().contains("sess/1"));
    }

    #[test]
    fn detects_external_backend_config() {
        let mut ai = AiConfig::default();
        assert!(!has_external_backend(&ai));
        ai.agent_backend = "acp".into();
        assert!(has_external_backend(&ai));
        let ai = AiConfig {
            employee_overrides: vec![pg_config::AiEmployeeOverride {
                employee_id: "GH-0007".into(),
                agent_backend: Some("codex".into()),
                ..Default::default()
            }],
            ..AiConfig::default()
        };
        assert!(has_external_backend(&ai));
    }
}
