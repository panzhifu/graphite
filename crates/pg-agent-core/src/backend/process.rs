//! Child process plumbing shared by the external agent backends.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use crate::error::{AgentError, AgentResult};

use super::{BackendChildHandle, BackendProcessSpawner, BackendSpawnedProcess, CommandWrapper};

const STDERR_TAIL_CAP: usize = 8 * 1024;

pub(super) struct SpawnedProcess {
    pub(super) child: Arc<Mutex<Box<dyn BackendChildHandle>>>,
    pub(super) stdin: Option<Box<dyn Write + Send>>,
    pub(super) stdout: Box<dyn Read + Send>,
    pub(super) stderr_tail: Arc<Mutex<String>>,
}

struct StdChild(Child);

impl BackendChildHandle for StdChild {
    fn kill(&mut self) {
        let _ = self.0.kill();
    }

    fn wait(&mut self) -> Option<i32> {
        self.0.wait().ok().map(|status| status.code().unwrap_or(1))
    }

    fn try_wait(&mut self) -> Option<i32> {
        match self.0.try_wait() {
            Ok(Some(status)) => Some(status.code().unwrap_or(1)),
            _ => None,
        }
    }
}

/// Spawn `program` with `args` in `workspace`, applying the host's sandbox
/// wrapper and optional sandbox spawner, piping all three standard streams.
pub(super) fn spawn(
    program: &str,
    args: &[String],
    workspace: &Path,
    wrapper: Option<&CommandWrapper>,
    spawner: Option<&Arc<dyn BackendProcessSpawner>>,
) -> AgentResult<SpawnedProcess> {
    let (program, args) = platform_command(program, args)?;
    let (program, args) = match wrapper {
        Some(wrap) => wrap(&program, args),
        None => (program, args),
    };
    let spawned = match spawner {
        Some(spawner) => spawner.spawn(&program, args, workspace)?,
        None => std_spawn(&program, args, workspace)?,
    };
    let BackendSpawnedProcess {
        stdin,
        stdout,
        stderr,
        child,
    } = spawned;
    let stderr_tail = Arc::new(Mutex::new(String::new()));
    let tail = stderr_tail.clone();
    std::thread::spawn(move || drain_stderr(stderr, tail));
    Ok(SpawnedProcess {
        child: Arc::new(Mutex::new(child)),
        stdin,
        stdout,
        stderr_tail,
    })
}

fn std_spawn(
    program: &Path,
    args: Vec<OsString>,
    workspace: &Path,
) -> AgentResult<BackendSpawnedProcess> {
    let mut command = Command::new(program);
    command
        .args(&args)
        .current_dir(workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|error| {
        AgentError::InvalidArguments(format!(
            "failed to start external agent `{}`: {error}",
            program.display()
        ))
    })?;
    let stdin = child
        .stdin
        .take()
        .map(|stream| Box::new(stream) as Box<dyn Write + Send>);
    let stdout = child
        .stdout
        .take()
        .map(|stream| Box::new(stream) as Box<dyn Read + Send>)
        .ok_or_else(|| AgentError::Io(std::io::Error::other("missing child stdout")))?;
    let stderr = child
        .stderr
        .take()
        .map(|stream| Box::new(stream) as Box<dyn Read + Send>)
        .ok_or_else(|| AgentError::Io(std::io::Error::other("missing child stderr")))?;
    Ok(BackendSpawnedProcess {
        stdin,
        stdout,
        stderr,
        child: Box::new(StdChild(child)),
    })
}

/// Read stdout lines on a background thread so callers can poll cancellation.
pub(super) fn line_reader(stdout: Box<dyn Read + Send>) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let trimmed = line.trim_end_matches(['\r', '\n']).to_owned();
                    if tx.send(trimmed).is_err() {
                        break;
                    }
                }
            }
        }
    });
    rx
}

pub(super) fn kill(child: &Arc<Mutex<Box<dyn BackendChildHandle>>>) {
    let mut child = child.lock().unwrap_or_else(|error| error.into_inner());
    child.kill();
}

pub(super) fn wait_status(child: &Arc<Mutex<Box<dyn BackendChildHandle>>>) -> Option<i32> {
    let mut child = child.lock().unwrap_or_else(|error| error.into_inner());
    child.wait()
}

/// Give the child `grace` to exit on its own (for example after stdin closes),
/// then kill and reap it so no external agent process leaks between turns.
pub(super) fn shutdown(
    child: &Arc<Mutex<Box<dyn BackendChildHandle>>>,
    grace: std::time::Duration,
) {
    let deadline = std::time::Instant::now() + grace;
    loop {
        {
            let mut child = child.lock().unwrap_or_else(|error| error.into_inner());
            if child.try_wait().is_some() {
                return;
            }
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut child = child.lock().unwrap_or_else(|error| error.into_inner());
    child.kill();
    let _ = child.wait();
}

#[cfg(test)]
pub(super) fn test_python() -> Option<String> {
    for name in ["python", "python3"] {
        let ok = Command::new(name)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if ok {
            return Some(name.to_owned());
        }
    }
    None
}

/// Create a fake executable that forwards its argv to `python -u <script>`.
#[cfg(test)]
pub(super) fn fake_cli(dir: &Path, python: &str, script: &Path) -> String {
    #[cfg(windows)]
    {
        let path = dir.join("fake-cli.cmd");
        let content = format!(
            "@echo off\r\n\"{python}\" -u \"{}\" %*\r\n",
            script.display()
        );
        std::fs::write(&path, content).unwrap();
        path.to_string_lossy().into_owned()
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("fake-cli");
        let content = format!(
            "#!/bin/sh\nexec \"{python}\" -u \"{}\" \"$@\"\n",
            script.display()
        );
        std::fs::write(&path, content).unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).unwrap();
        path.to_string_lossy().into_owned()
    }
}

pub(super) fn stderr_text(tail: &Arc<Mutex<String>>) -> String {
    let tail = tail.lock().unwrap_or_else(|error| error.into_inner());
    tail.trim().to_owned()
}

fn drain_stderr(mut stderr: impl Read, tail: Arc<Mutex<String>>) {
    let mut reader = BufReader::new(stderr.by_ref());
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let mut tail = tail.lock().unwrap_or_else(|error| error.into_inner());
                tail.push_str(&line);
                if tail.len() > STDERR_TAIL_CAP {
                    trim_tail_to_char_boundary(&mut tail, STDERR_TAIL_CAP);
                }
            }
        }
    }
}

fn trim_tail_to_char_boundary(text: &mut String, cap: usize) {
    let mut start = text.len().saturating_sub(cap);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text.drain(..start);
}

/// On Windows npm-style CLIs are often `.cmd` shims that `CreateProcess`
/// cannot start directly; resolve them and run through `cmd /C`.
#[cfg(windows)]
fn platform_command(program: &str, args: &[String]) -> AgentResult<(PathBuf, Vec<OsString>)> {
    let resolved = PathBuf::from(program);
    if is_cmd_shim(&resolved) {
        return Ok((cmd_wrapper(), wrapped_args(args, &resolved)));
    }
    if resolved.extension().is_some() {
        return Ok((resolved, args.iter().map(OsString::from).collect()));
    }
    let extensions = [".exe", ".com", ".cmd", ".bat"];
    let candidate = if program.contains(['/', '\\']) {
        extensions
            .iter()
            .map(|ext| PathBuf::from(format!("{program}{ext}")))
            .find(|path| path.is_file())
    } else {
        let path_var = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path_var).find_map(|dir| {
            extensions
                .iter()
                .map(|ext| dir.join(format!("{program}{ext}")))
                .find(|path| path.is_file())
        })
    };
    let Some(found) = candidate else {
        return Ok((resolved, args.iter().map(OsString::from).collect()));
    };
    if is_cmd_shim(&found) {
        return Ok((cmd_wrapper(), wrapped_args(args, &found)));
    }
    Ok((found, args.iter().map(OsString::from).collect()))
}

#[cfg(windows)]
fn is_cmd_shim(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

#[cfg(windows)]
fn cmd_wrapper() -> PathBuf {
    PathBuf::from(std::env::var_os("COMSPEC").unwrap_or_else(|| "cmd.exe".into()))
}

#[cfg(windows)]
fn wrapped_args(args: &[String], shim: &Path) -> Vec<OsString> {
    let mut wrapped: Vec<OsString> = vec!["/C".into(), shim.as_os_str().to_owned()];
    wrapped.extend(args.iter().map(OsString::from));
    wrapped
}

#[cfg(not(windows))]
fn platform_command(program: &str, args: &[String]) -> AgentResult<(PathBuf, Vec<OsString>)> {
    Ok((
        PathBuf::from(program),
        args.iter().map(OsString::from).collect(),
    ))
}

/// Decode a standard base64 string (as stored in `ModelImage.data`).
pub(super) fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(input.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stderr_drain_keeps_bounded_tail() {
        let long = "x".repeat(STDERR_TAIL_CAP + 100);
        let tail = Arc::new(Mutex::new(String::new()));
        drain_stderr(std::io::Cursor::new(long.into_bytes()), tail.clone());
        let text = tail.lock().unwrap();
        assert!(text.len() <= STDERR_TAIL_CAP);
        assert!(!text.is_empty());
    }

    #[test]
    fn trim_tail_preserves_utf8_boundaries() {
        let mut text = format!("prefix{}", "中".repeat(40));
        trim_tail_to_char_boundary(&mut text, 10);
        assert!(text.is_char_boundary(0));
        assert!(text.is_char_boundary(text.len()));
        assert!(text.chars().count() <= 4);
    }
}
