//! Shell sandbox modes and best-effort OS wrappers (Linux bwrap, macOS
//! sandbox-exec). Hosts without a wrapper fall back to the policy-only layer.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::OnceLock,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxMode {
    /// Only policy-allowed read-only commands and no file mutations.
    ReadOnly,
    /// Default: workspace-scoped file mutations and approved shell commands.
    #[default]
    WorkspaceWrite,
    /// No mode-level restrictions (approval and command policy still apply).
    DangerFullAccess,
}

impl SandboxMode {
    pub const ENV_VAR: &'static str = "GRAPHITE_SANDBOX_MODE";

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "read-only" | "readonly" => Some(Self::ReadOnly),
            "workspace-write" | "workspace" => Some(Self::WorkspaceWrite),
            "danger-full-access" | "danger" => Some(Self::DangerFullAccess),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::DangerFullAccess => "danger-full-access",
        }
    }

    /// Mode configured for a new session through `GRAPHITE_SANDBOX_MODE`.
    pub fn from_env() -> Self {
        std::env::var(Self::ENV_VAR)
            .ok()
            .and_then(|value| Self::parse(&value))
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxBackend {
    Bwrap,
    SandboxExec,
    WindowsRestrictedToken,
    PolicyOnly,
}

impl SandboxBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bwrap => "bwrap",
            Self::SandboxExec => "sandbox-exec",
            Self::WindowsRestrictedToken => "windows-restricted-token",
            Self::PolicyOnly => "policy-only",
        }
    }
}

struct Detected {
    backend: SandboxBackend,
    path: PathBuf,
}

fn detected() -> &'static Detected {
    static DETECTED: OnceLock<Detected> = OnceLock::new();
    DETECTED.get_or_init(detect_backend)
}

#[cfg(windows)]
fn detect_backend() -> Detected {
    Detected {
        backend: SandboxBackend::WindowsRestrictedToken,
        path: PathBuf::new(),
    }
}

#[cfg(not(windows))]
fn detect_backend() -> Detected {
    #[cfg(target_os = "linux")]
    {
        if let Some(path) = crate::find_on_path("bwrap") {
            return Detected {
                backend: SandboxBackend::Bwrap,
                path,
            };
        }
    }
    #[cfg(target_os = "macos")]
    {
        let path = PathBuf::from("/usr/bin/sandbox-exec");
        if path.is_file() {
            return Detected {
                backend: SandboxBackend::SandboxExec,
                path,
            };
        }
    }
    Detected {
        backend: SandboxBackend::PolicyOnly,
        path: PathBuf::new(),
    }
}

/// OS sandbox backend available on this host.
pub fn backend() -> SandboxBackend {
    detected().backend
}

pub fn backend_name() -> &'static str {
    backend().as_str()
}

/// Wrap a host program invocation with the active OS sandbox backend.
///
/// Windows' restricted-token backend currently applies only inside the shell
/// runner, so external commands there fall through unchanged.
pub fn wrap_command(
    mode: SandboxMode,
    workspace: &Path,
    program: &Path,
    args: Vec<OsString>,
) -> (PathBuf, Vec<OsString>) {
    wrap_argv(mode, workspace, program, args)
}

pub(crate) fn wrap_argv(
    mode: SandboxMode,
    workspace: &Path,
    program: &Path,
    args: Vec<OsString>,
) -> (PathBuf, Vec<OsString>) {
    let detected = detected();
    wrap_for_backend(
        detected.backend,
        &detected.path,
        mode,
        workspace,
        program,
        args,
    )
}

fn wrap_for_backend(
    backend: SandboxBackend,
    wrapper: &Path,
    mode: SandboxMode,
    workspace: &Path,
    program: &Path,
    args: Vec<OsString>,
) -> (PathBuf, Vec<OsString>) {
    if backend == SandboxBackend::PolicyOnly || mode == SandboxMode::DangerFullAccess {
        return (program.to_path_buf(), args);
    }
    match backend {
        SandboxBackend::Bwrap => {
            let workspace = workspace.to_string_lossy().into_owned();
            let mut wrapped: Vec<OsString> = vec![
                "--die-with-parent".into(),
                // The root bind must come first: a later `--ro-bind / /`
                // would shadow the fresh /dev and /proc mounts and make
                // /dev/null unwritable inside the sandbox.
                "--ro-bind".into(),
                "/".into(),
                "/".into(),
                "--dev".into(),
                "/dev".into(),
                "--proc".into(),
                "/proc".into(),
            ];
            if mode != SandboxMode::ReadOnly {
                wrapped.extend([
                    OsString::from("--bind"),
                    OsString::from(&workspace),
                    OsString::from(&workspace),
                    OsString::from("--tmpfs"),
                    OsString::from("/tmp"),
                ]);
            } else {
                wrapped.push("--unshare-net".into());
            }
            wrapped.push("--".into());
            wrapped.push(program.into());
            wrapped.extend(args);
            (wrapper.to_path_buf(), wrapped)
        }
        SandboxBackend::SandboxExec => {
            let profile = sandbox_exec_profile(mode, workspace);
            let mut wrapped: Vec<OsString> = vec!["-p".into(), profile.into(), program.into()];
            wrapped.extend(args);
            (wrapper.to_path_buf(), wrapped)
        }
        SandboxBackend::WindowsRestrictedToken | SandboxBackend::PolicyOnly => {
            (program.to_path_buf(), args)
        }
    }
}

fn sandbox_exec_profile(mode: SandboxMode, workspace: &Path) -> String {
    let workspace = workspace
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let mut profile = String::from(
        "(version 1)\n(allow default)\n(deny file-write*)\n\
         (allow file-write* (subpath \"/private/tmp\"))\n\
         (allow file-write* (subpath \"/tmp\"))\n\
         (allow file-write* (subpath \"/private/var/folders\"))\n\
         (allow file-write* (subpath \"/var/folders\"))\n\
         (allow file-write* (literal \"/dev/null\"))\n",
    );
    if mode != SandboxMode::ReadOnly {
        profile.push_str(&format!("(allow file-write* (subpath \"{workspace}\"))\n"));
    } else {
        profile.push_str("(deny network*)\n");
    }
    profile
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(names: &[&str]) -> Vec<OsString> {
        names.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_modes_and_defaults_to_workspace_write() {
        assert_eq!(SandboxMode::parse("read-only"), Some(SandboxMode::ReadOnly));
        assert_eq!(
            SandboxMode::parse("workspace-write"),
            Some(SandboxMode::WorkspaceWrite)
        );
        assert_eq!(
            SandboxMode::parse("danger-full-access"),
            Some(SandboxMode::DangerFullAccess)
        );
        assert_eq!(SandboxMode::parse("other"), None);
        assert_eq!(SandboxMode::default(), SandboxMode::WorkspaceWrite);
        assert_eq!(SandboxMode::ReadOnly.as_str(), "read-only");
    }

    #[test]
    fn bwrap_wraps_workspace_write_and_read_only() {
        let workspace = Path::new("/work/project");
        let (program, args) = wrap_for_backend(
            SandboxBackend::Bwrap,
            Path::new("/usr/bin/bwrap"),
            SandboxMode::WorkspaceWrite,
            workspace,
            Path::new("/bin/bash"),
            os(&["-c", "echo hi"]),
        );
        assert_eq!(program, Path::new("/usr/bin/bwrap"));
        let args: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"/work/project".into()));
        assert!(args.contains(&"--tmpfs".into()));
        let ro = args.iter().position(|arg| arg == "--ro-bind").unwrap();
        let dev = args.iter().position(|arg| arg == "--dev").unwrap();
        assert!(ro < dev, "root bind must not shadow /dev: {args:?}");
        assert_eq!(args.last().map(String::as_str), Some("echo hi"));
        let read_only = wrap_for_backend(
            SandboxBackend::Bwrap,
            Path::new("/usr/bin/bwrap"),
            SandboxMode::ReadOnly,
            workspace,
            Path::new("/bin/bash"),
            os(&["-c", "ls"]),
        );
        let read_args: Vec<String> = read_only
            .1
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(!read_args.contains(&"--bind".into()));
        assert!(!read_args.contains(&"--tmpfs".into()));
        assert!(read_args.contains(&"--unshare-net".into()));
    }

    #[test]
    fn sandbox_exec_profile_limits_writes_to_workspace_only() {
        let workspace = Path::new("/Users/dev/work");
        let (program, args) = wrap_for_backend(
            SandboxBackend::SandboxExec,
            Path::new("/usr/bin/sandbox-exec"),
            SandboxMode::WorkspaceWrite,
            workspace,
            Path::new("/bin/bash"),
            os(&["-c", "echo hi"]),
        );
        assert_eq!(program, Path::new("/usr/bin/sandbox-exec"));
        let profile = args[1].to_string_lossy();
        assert!(profile.contains("(deny file-write*)"));
        assert!(profile.contains("(subpath \"/Users/dev/work\")"));
        let read_only = wrap_for_backend(
            SandboxBackend::SandboxExec,
            Path::new("/usr/bin/sandbox-exec"),
            SandboxMode::ReadOnly,
            workspace,
            Path::new("/bin/bash"),
            os(&["-c", "ls"]),
        );
        let read_profile = read_only.1[1].to_string_lossy();
        assert!(!read_profile.contains("/Users/dev/work"));
        assert!(read_profile.contains("(deny network*)"));
    }

    #[test]
    fn policy_only_and_danger_mode_pass_through() {
        let (program, args) = wrap_for_backend(
            SandboxBackend::PolicyOnly,
            Path::new(""),
            SandboxMode::ReadOnly,
            Path::new("/work"),
            Path::new("/bin/bash"),
            os(&["-c", "ls"]),
        );
        assert_eq!(program, Path::new("/bin/bash"));
        assert_eq!(args, os(&["-c", "ls"]));
        let (program, _) = wrap_for_backend(
            SandboxBackend::Bwrap,
            Path::new("/usr/bin/bwrap"),
            SandboxMode::DangerFullAccess,
            Path::new("/work"),
            Path::new("/bin/bash"),
            os(&["-c", "ls"]),
        );
        assert_eq!(program, Path::new("/bin/bash"));
    }
}
