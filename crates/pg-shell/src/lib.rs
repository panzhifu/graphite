//! Local shell execution engine for Graphite developer tools.
//!
//! Runs one command in a fresh shell process, captures merged stdout/stderr
//! with bounded tail truncation, spills the full output to a temporary file
//! when truncated, and stops the whole process tree on timeout or cancellation.

mod accumulator;
pub mod diagnosis;
pub mod jobs;
pub mod permission_rules;
pub mod policy;
mod process;
pub mod sandbox;
mod system_proxy;
pub mod terminal;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows_sandbox;

pub use diagnosis::{Diagnosis, diagnose_failure};
pub use permission_rules::{
    DecisionProvenance, PermissionPolicy, PermissionRule, PolicyDecision, RuleAction, RuleSource,
    RuleTool,
};
pub use policy::{ShellDecision, ShellPolicy};
pub use sandbox::{SandboxBackend, SandboxMode};
pub use system_proxy::inherit_system_proxy;

#[cfg(windows)]
use std::process::{Command, Stdio};
use std::{
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use process::{ShellChild, SpawnSpec, SpawnedChild};

use accumulator::OutputAccumulator;

pub const DEFAULT_MAX_LINES: usize = 2000;
pub const DEFAULT_MAX_BYTES: usize = 50 * 1024;
const EXIT_STDIO_GRACE: Duration = Duration::from_millis(100);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The shell dialect used by a [`LocalShell`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    Sh,
    PowerShell,
    Cmd,
}

impl ShellKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Sh => "sh",
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
        }
    }
}

/// One command to execute in a workspace directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellRequest {
    pub command: String,
    pub cwd: PathBuf,
    pub timeout: Option<Duration>,
    pub max_lines: usize,
    pub max_bytes: usize,
}

impl ShellRequest {
    pub fn new(command: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            command: command.into(),
            cwd: cwd.into(),
            timeout: None,
            max_lines: DEFAULT_MAX_LINES,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }

    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_limits(mut self, max_lines: usize, max_bytes: usize) -> Self {
        self.max_lines = max_lines.max(1);
        self.max_bytes = max_bytes.max(1);
        self
    }
}

/// Result of a finished shell call.
#[derive(Debug, Clone, PartialEq)]
pub struct ShellOutput {
    pub exit_code: Option<i32>,
    /// Tail of the merged stdout/stderr stream (bounded by request limits).
    pub output: String,
    pub truncated: bool,
    /// Present only when output was truncated and the full log could be saved.
    pub full_output_path: Option<PathBuf>,
    pub wall_time_secs: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ShellError {
    EmptyCommand,
    InvalidCwd(PathBuf),
    Spawn(String),
    Io(String),
    TimedOut {
        timeout: Duration,
        output: ShellOutput,
    },
    Cancelled {
        output: ShellOutput,
    },
}

impl std::fmt::Display for ShellError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyCommand => formatter.write_str("command must not be empty"),
            Self::InvalidCwd(path) => {
                write!(
                    formatter,
                    "working directory does not exist: {}",
                    path.display()
                )
            }
            Self::Spawn(message) => write!(formatter, "cannot start shell: {message}"),
            Self::Io(message) => write!(formatter, "shell I/O error: {message}"),
            Self::TimedOut { timeout, .. } => {
                write!(
                    formatter,
                    "command timed out after {}s",
                    timeout.as_secs_f64()
                )
            }
            Self::Cancelled { .. } => formatter.write_str("command cancelled"),
        }
    }
}

impl std::error::Error for ShellError {}

/// Resolved host shell executable and command-flag prefix.
#[derive(Debug, Clone)]
pub struct LocalShell {
    program: PathBuf,
    prefix_args: Vec<OsString>,
    kind: ShellKind,
    sandbox: Option<(SandboxMode, PathBuf)>,
}

impl LocalShell {
    /// Build a shell from an explicit program and flag prefix (before the command).
    pub fn with_shell(
        program: impl Into<PathBuf>,
        prefix_args: impl IntoIterator<Item = impl Into<OsString>>,
        kind: ShellKind,
    ) -> Self {
        Self {
            program: program.into(),
            prefix_args: prefix_args.into_iter().map(Into::into).collect(),
            kind,
            sandbox: None,
        }
    }

    /// Apply the mode-level OS sandbox wrapper for commands run in `workspace`.
    pub fn with_sandbox(mut self, mode: SandboxMode, workspace: impl Into<PathBuf>) -> Self {
        self.sandbox = Some((mode, workspace.into()));
        self
    }

    /// Detect the host shell: `/bin/bash` (or `bash`/`sh`) on Unix, and Git
    /// Bash → PowerShell 7 → Windows PowerShell → cmd on Windows.
    pub fn detect() -> Result<Self, ShellError> {
        detect_shell()
    }

    /// Shell suitable for running under `mode` in `workspace`. On Windows the
    /// restricted-token sandbox uses native PowerShell (`pwsh` → Windows
    /// PowerShell → cmd.exe fallback) so confined calls do not depend on MSYS
    /// `sh.exe` shared memory, matching the DeepSeek harness default.
    pub fn for_sandbox(
        mode: SandboxMode,
        workspace: impl Into<PathBuf>,
    ) -> Result<Self, ShellError> {
        let workspace = workspace.into();
        let shell = Self::detect()?;
        #[cfg(windows)]
        let shell = if mode != SandboxMode::DangerFullAccess {
            match detect_windows_powershell() {
                Some(shell) => shell,
                None => detect_windows_cmd()?,
            }
        } else {
            shell
        };
        Ok(shell.with_sandbox(mode, workspace))
    }

    pub fn kind(&self) -> ShellKind {
        self.kind
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Run one command. `cancelled` is polled cooperatively; when it returns
    /// true the process tree is killed and `ShellError::Cancelled` returned.
    pub fn run(
        &self,
        request: &ShellRequest,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<ShellOutput, ShellError> {
        if request.command.trim().is_empty() {
            return Err(ShellError::EmptyCommand);
        }
        if !request.cwd.is_dir() {
            return Err(ShellError::InvalidCwd(request.cwd.clone()));
        }
        let started = Instant::now();
        let spawned = self.spawn_oneshot(request)?;
        let SpawnedChild {
            child,
            stdout,
            stderr,
            ..
        } = spawned;
        let mut child = child;
        let (sender, receiver) = mpsc::channel::<Vec<u8>>();
        let readers = [
            spawn_reader(stdout, sender.clone()),
            spawn_reader(stderr, sender),
        ];
        let deadline = request.timeout.map(|timeout| started + timeout);
        let mut accumulator = OutputAccumulator::new(request.max_lines, request.max_bytes);
        let mut status: Option<i32> = None;
        let mut readers_done = false;
        let mut last_data = Instant::now();

        loop {
            let mut received = false;
            loop {
                match receiver.recv_timeout(POLL_INTERVAL) {
                    Ok(chunk) => {
                        accumulator.append(&chunk);
                        last_data = Instant::now();
                        received = true;
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        readers_done = true;
                        break;
                    }
                }
            }
            if cancelled() {
                kill_tree(&mut child);
                let status = child.wait().ok().or(status);
                let output = finish_output(accumulator, status, started);
                return Err(ShellError::Cancelled { output });
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                kill_tree(&mut child);
                let status = child.wait().ok().or(status);
                let output = finish_output(accumulator, status, started);
                return Err(ShellError::TimedOut {
                    timeout: request.timeout.unwrap_or_default(),
                    output,
                });
            }
            if status.is_none()
                && let Ok(Some(exit)) = child.try_wait()
            {
                status = Some(exit);
            }
            if status.is_some() && (readers_done || last_data.elapsed() >= EXIT_STDIO_GRACE) {
                break;
            }
            if !received {
                thread::sleep(POLL_INTERVAL);
            }
        }

        if readers_done {
            for reader in readers.into_iter().flatten() {
                let _ = reader.join();
            }
        }
        Ok(finish_output(accumulator, status, started))
    }

    fn wrap(&self, args: Vec<OsString>) -> (PathBuf, Vec<OsString>) {
        match &self.sandbox {
            Some((mode, workspace)) => sandbox::wrap_argv(*mode, workspace, &self.program, args),
            None => (self.program.clone(), args),
        }
    }

    fn spawn_args(
        &self,
        cwd: &Path,
        args: Vec<OsString>,
        stdin_pipe: bool,
        stdout_pipe: bool,
        stderr_pipe: bool,
    ) -> Result<SpawnedChild, ShellError> {
        let (program, args) = self.wrap(args);
        process::spawn(SpawnSpec {
            program,
            args,
            cwd: cwd.to_path_buf(),
            stdin_pipe,
            stdout_pipe,
            stderr_pipe,
            #[cfg(windows)]
            sandbox: self.sandbox.clone(),
        })
    }

    fn spawn_oneshot(&self, request: &ShellRequest) -> Result<SpawnedChild, ShellError> {
        let mut args: Vec<OsString> = self.prefix_args.clone();
        args.push(request.command.clone().into());
        self.spawn_args(&request.cwd, args, false, true, true)
    }

    /// Spawn a persistent shell reading commands from stdin (bash/sh or PowerShell).
    pub(crate) fn spawn_persistent_child(&self, cwd: PathBuf) -> Result<SpawnedChild, ShellError> {
        if !matches!(
            self.kind,
            ShellKind::Bash | ShellKind::Sh | ShellKind::PowerShell | ShellKind::Cmd
        ) {
            return Err(ShellError::Io(format!(
                "persistent terminal does not support {}",
                self.kind.name()
            )));
        }
        if !cwd.is_dir() {
            return Err(ShellError::InvalidCwd(cwd));
        }
        let powershell = self.kind == ShellKind::PowerShell;
        let args: Vec<OsString> = match self.kind {
            ShellKind::PowerShell => {
                let encoded = powershell_encoded_loop();
                vec![
                    "-NoLogo".into(),
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-EncodedCommand".into(),
                    encoded.into(),
                ]
            }
            ShellKind::Cmd => vec!["/Q".into(), "/V:ON".into()],
            _ => Vec::new(),
        };
        self.spawn_args(&cwd, args, true, true, !powershell)
    }
}

/// Child process launched through the host's restricted-token sandbox.
#[cfg(windows)]
pub struct SandboxedChild {
    inner: ShellChild,
}

#[cfg(windows)]
impl SandboxedChild {
    pub fn try_wait(&mut self) -> Option<i32> {
        self.inner.try_wait().ok().flatten()
    }

    pub fn wait(&mut self) -> Option<i32> {
        self.inner.wait().ok()
    }

    pub fn kill(&mut self) {
        self.inner.kill();
    }
}

/// Piped stdio and child handle for one sandboxed launch.
#[cfg(windows)]
pub struct SandboxedProcess {
    pub stdin: Option<Box<dyn std::io::Write + Send>>,
    pub stdout: Option<Box<dyn std::io::Read + Send>>,
    pub stderr: Option<Box<dyn std::io::Read + Send>>,
    pub child: SandboxedChild,
}

/// Spawn an external command under the Windows restricted-token sandbox with
/// piped stdio. The caller closes/drains the pipes and reaps the child.
#[cfg(windows)]
pub fn spawn_sandboxed(
    mode: SandboxMode,
    workspace: &Path,
    program: &Path,
    args: Vec<OsString>,
    cwd: &Path,
) -> Result<SandboxedProcess, ShellError> {
    let spawned = process::spawn(SpawnSpec {
        program: program.to_path_buf(),
        args,
        cwd: cwd.to_path_buf(),
        stdin_pipe: true,
        stdout_pipe: true,
        stderr_pipe: true,
        sandbox: Some((mode, workspace.to_path_buf())),
    })?;
    Ok(SandboxedProcess {
        stdin: spawned.stdin,
        stdout: spawned.stdout,
        stderr: spawned.stderr,
        child: SandboxedChild {
            inner: spawned.child,
        },
    })
}

fn powershell_loop_script() -> &'static str {
    r#"$ProgressPreference = 'SilentlyContinue'
$ErrorActionPreference = 'Continue'
while ($true) {
  $line = [Console]::In.ReadLine()
  if ($null -eq $line) { break }
  if ($line.Length -eq 0) { continue }
  $payload = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($line))
  $split = $payload.IndexOf("`n")
  if ($split -lt 0) { continue }
  $prefix = $payload.Substring(0, $split)
  $code = $payload.Substring($split + 1)
  $global:LASTEXITCODE = 0
  $rc = 0
  try {
    $result = . ([ScriptBlock]::Create($code)) 2>&1
    foreach ($item in @($result)) { Write-Output "$item" }
    if ($LASTEXITCODE -ne 0) { $rc = $LASTEXITCODE } elseif (-not $?) { $rc = 1 }
  } catch {
    Write-Output $_.Exception.Message
    $rc = 1
  }
  Write-Output ""
  Write-Output "$prefix$rc"
  [Console]::Out.Flush()
}"#
}

fn powershell_encoded_loop() -> String {
    use base64::Engine as _;
    let bytes: Vec<u8> = powershell_loop_script()
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn finish_output(
    accumulator: OutputAccumulator,
    status: Option<i32>,
    started: Instant,
) -> ShellOutput {
    let accumulated = accumulator.finish();
    ShellOutput {
        exit_code: status,
        output: accumulated.content,
        truncated: accumulated.truncated,
        full_output_path: accumulated.full_output_path,
        wall_time_secs: started.elapsed().as_secs_f64(),
    }
}

fn spawn_reader(
    stream: Option<impl Read + Send + 'static>,
    sender: mpsc::Sender<Vec<u8>>,
) -> Option<thread::JoinHandle<()>> {
    let mut stream = stream?;
    Some(thread::spawn(move || {
        let mut buffer = [0u8; 8192];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    if sender.send(buffer[..read].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    }))
}

pub(crate) fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(unix)]
    {
        // SAFETY: plain kill(2) syscall; negative pid targets the child's process group.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}

fn kill_tree(child: &mut ShellChild) {
    kill_process_tree(child.id());
    child.kill();
}

fn detect_shell() -> Result<LocalShell, ShellError> {
    #[cfg(windows)]
    {
        detect_windows_shell()
    }
    #[cfg(not(windows))]
    {
        if Path::new("/bin/bash").is_file() {
            return Ok(LocalShell::with_shell("/bin/bash", ["-c"], ShellKind::Bash));
        }
        if let Some(bash) = find_on_path("bash") {
            return Ok(LocalShell::with_shell(bash, ["-c"], ShellKind::Bash));
        }
        if let Some(sh) = find_on_path("sh") {
            return Ok(LocalShell::with_shell(sh, ["-c"], ShellKind::Sh));
        }
        Err(ShellError::Spawn("no shell found".into()))
    }
}

#[cfg(windows)]
fn detect_windows_shell() -> Result<LocalShell, ShellError> {
    for base in [
        std::env::var_os("ProgramFiles"),
        std::env::var_os("ProgramFiles(x86)"),
    ]
    .into_iter()
    .flatten()
    {
        let candidate = PathBuf::from(base).join("Git").join("bin").join("bash.exe");
        if candidate.is_file() {
            return Ok(LocalShell::with_shell(candidate, ["-c"], ShellKind::Bash));
        }
    }
    if let Some(bash) = find_on_path("bash.exe")
        && !is_legacy_wsl_bash(&bash)
    {
        return Ok(LocalShell::with_shell(bash, ["-c"], ShellKind::Bash));
    }
    if let Some(shell) = detect_windows_powershell() {
        return Ok(shell);
    }
    detect_windows_cmd()
}

#[cfg(windows)]
fn detect_windows_powershell() -> Option<LocalShell> {
    let powershell_args = [
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
    ];
    if let Some(pwsh) = find_on_path("pwsh.exe").or_else(|| {
        std::env::var_os("ProgramFiles")
            .map(|base| {
                PathBuf::from(base)
                    .join("PowerShell")
                    .join("7")
                    .join("pwsh.exe")
            })
            .filter(|path| path.is_file())
    }) {
        return Some(LocalShell::with_shell(
            pwsh,
            powershell_args,
            ShellKind::PowerShell,
        ));
    }
    if let Some(powershell) = find_on_path("powershell.exe").or_else(|| {
        std::env::var_os("SystemRoot")
            .map(|root| {
                PathBuf::from(root)
                    .join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe")
            })
            .filter(|path| path.is_file())
    }) {
        return Some(LocalShell::with_shell(
            powershell,
            powershell_args,
            ShellKind::PowerShell,
        ));
    }
    None
}

#[cfg(windows)]
fn detect_windows_cmd() -> Result<LocalShell, ShellError> {
    if let Some(cmd) = find_on_path("cmd.exe").or_else(|| {
        std::env::var_os("SystemRoot")
            .map(|root| PathBuf::from(root).join("System32").join("cmd.exe"))
            .filter(|path| path.is_file())
    }) {
        return Ok(LocalShell::with_shell(cmd, ["/C"], ShellKind::Cmd));
    }
    Err(ShellError::Spawn("no shell found".into()))
}

#[cfg(windows)]
fn is_legacy_wsl_bash(path: &Path) -> bool {
    let Some(system_root) = std::env::var_os("SystemRoot") else {
        return false;
    };
    let root = PathBuf::from(system_root);
    let normalized = path.to_string_lossy().to_lowercase();
    [root.join("System32"), root.join("Sysnative")]
        .iter()
        .any(|dir| dir.join("bash.exe").to_string_lossy().to_lowercase() == normalized)
}

pub(crate) fn find_on_path(executable: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(executable);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
