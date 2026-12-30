//! Concrete hook executor that runs a configured shell command.

use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{HookExecutor, HookInput, HookOutput, HookSpec};

#[derive(Debug, Clone)]
pub struct CommandHookExecutor {
    pub timeout: Duration,
}

impl Default for CommandHookExecutor {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
        }
    }
}

impl HookExecutor for CommandHookExecutor {
    fn run(&self, spec: &HookSpec, input: &HookInput) -> Result<HookOutput, String> {
        let payload = serde_json::to_vec(input).map_err(|error| error.to_string())?;
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("cmd");
            command.arg("/C").arg(&spec.command);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("sh");
            command.arg("-c").arg(&spec.command);
            command
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("spawn hook command: {error}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(&payload)
                .map_err(|error| format!("write hook input: {error}"))?;
        }
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "hook stdout unavailable".to_owned())?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| "hook stderr unavailable".to_owned())?;
        let stdout_reader = thread::spawn(move || {
            let mut buffer = Vec::new();
            stdout.read_to_end(&mut buffer).map(|_| buffer)
        });
        let stderr_reader = thread::spawn(move || {
            let mut buffer = Vec::new();
            stderr.read_to_end(&mut buffer).map(|_| buffer)
        });
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|error| format!("wait hook command: {error}"))?
            {
                break status;
            }
            if started.elapsed() >= self.timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "hook command timed out after {} ms",
                    self.timeout.as_millis()
                ));
            }
            thread::sleep(Duration::from_millis(10));
        };
        let stdout = stdout_reader
            .join()
            .map_err(|_| "hook stdout reader panicked".to_owned())?
            .map_err(|error| format!("read hook stdout: {error}"))?;
        let stderr = stderr_reader
            .join()
            .map_err(|_| "hook stderr reader panicked".to_owned())?
            .map_err(|error| format!("read hook stderr: {error}"))?;
        if !status.success() {
            return Err(format!(
                "hook command exited with {status}: {}",
                String::from_utf8_lossy(&stderr)
            ));
        }
        let text = String::from_utf8(stdout).map_err(|_| "hook stdout is not UTF-8".to_owned())?;
        let text = text.trim();
        if text.is_empty() {
            return Ok(HookOutput::default());
        }
        serde_json::from_str(text).map_err(|error| format!("invalid hook output JSON: {error}"))
    }
}
