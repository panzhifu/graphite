//! Cross-platform child process spawning with an optional Windows restricted
//! token sandbox (WRITE_RESTRICTED + restricting SID).

use std::{
    ffi::OsString,
    io::{self, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
};

#[cfg(windows)]
use crate::SandboxMode;
use crate::ShellError;

pub(crate) struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub stdin_pipe: bool,
    pub stdout_pipe: bool,
    pub stderr_pipe: bool,
    #[cfg(windows)]
    pub sandbox: Option<(SandboxMode, PathBuf)>,
}

pub(crate) struct SpawnedChild {
    pub child: ShellChild,
    pub stdin: Option<Box<dyn Write + Send>>,
    pub stdout: Option<Box<dyn Read + Send>>,
    pub stderr: Option<Box<dyn Read + Send>>,
}

pub(crate) struct ShellChild {
    inner: Inner,
}

enum Inner {
    Std(std::process::Child),
    #[cfg(windows)]
    Sandbox(crate::windows_sandbox::WindowsChild),
}

fn normalize_cwd(path: &std::path::Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

pub(crate) fn spawn(mut spec: SpawnSpec) -> Result<SpawnedChild, ShellError> {
    // Windows shells such as cmd.exe reject extended-length `\\?\` paths as
    // their working directory and silently fall back to the Windows directory.
    spec.cwd = normalize_cwd(&spec.cwd);
    #[cfg(windows)]
    if let Some((mode, workspace)) = &spec.sandbox
        && *mode != SandboxMode::DangerFullAccess
    {
        let sandboxed = crate::windows_sandbox::spawn(&crate::windows_sandbox::WindowsSpawnSpec {
            program: &spec.program,
            args: &spec.args,
            cwd: &spec.cwd,
            stdin_pipe: spec.stdin_pipe,
            stdout_pipe: spec.stdout_pipe,
            stderr_pipe: spec.stderr_pipe,
            mode: *mode,
            workspace,
        })?;
        return Ok(SpawnedChild {
            child: ShellChild {
                inner: Inner::Sandbox(sandboxed.child),
            },
            stdin: sandboxed.stdin,
            stdout: sandboxed.stdout,
            stderr: sandboxed.stderr,
        });
    }
    spawn_std(spec)
}

fn spawn_std(spec: SpawnSpec) -> Result<SpawnedChild, ShellError> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .stdin(if spec.stdin_pipe {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if spec.stdout_pipe {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(if spec.stderr_pipe {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setpgid` is async-signal-safe and touches no shared state.
        unsafe {
            command.pre_exec(|| {
                if libc::setpgid(0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let mut child = command
        .spawn()
        .map_err(|error| ShellError::Spawn(format!("{}: {error}", spec.program.display())))?;
    let stdin = child
        .stdin
        .take()
        .map(|stdin| Box::new(stdin) as Box<dyn Write + Send>);
    let stdout = child
        .stdout
        .take()
        .map(|stdout| Box::new(stdout) as Box<dyn Read + Send>);
    let stderr = child
        .stderr
        .take()
        .map(|stderr| Box::new(stderr) as Box<dyn Read + Send>);
    Ok(SpawnedChild {
        child: ShellChild {
            inner: Inner::Std(child),
        },
        stdin,
        stdout,
        stderr,
    })
}

impl ShellChild {
    pub(crate) fn id(&self) -> u32 {
        match &self.inner {
            Inner::Std(child) => child.id(),
            #[cfg(windows)]
            Inner::Sandbox(child) => child.pid,
        }
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<i32>> {
        match &mut self.inner {
            Inner::Std(child) => child
                .try_wait()
                .map(|status| status.map(normalize_std_status)),
            #[cfg(windows)]
            Inner::Sandbox(child) => child.try_wait(),
        }
    }

    pub(crate) fn wait(&mut self) -> io::Result<i32> {
        match &mut self.inner {
            Inner::Std(child) => child.wait().map(normalize_std_status),
            #[cfg(windows)]
            Inner::Sandbox(child) => child.wait(),
        }
    }

    pub(crate) fn kill(&mut self) {
        match &mut self.inner {
            Inner::Std(child) => {
                let _ = child.kill();
            }
            #[cfg(windows)]
            Inner::Sandbox(child) => child.kill(),
        }
    }
}

fn normalize_std_status(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn normalizes_windows_extended_length_cwd() {
        assert_eq!(
            normalize_cwd(std::path::Path::new(r"\\?\C:\projects\demo")),
            PathBuf::from(r"C:\projects\demo")
        );
        assert_eq!(
            normalize_cwd(std::path::Path::new(r"\\?\UNC\server\share\demo")),
            PathBuf::from(r"\\server\share\demo")
        );
        assert_eq!(
            normalize_cwd(std::path::Path::new(r"C:\projects\demo")),
            PathBuf::from(r"C:\projects\demo")
        );
    }
}
