//! Persistent shell terminals (bash/sh and PowerShell) using a long-lived
//! stdin/stdout process with per-command marker framing and per-session
//! ownership.

use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use crate::accumulator::OutputAccumulator;
use crate::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES, LocalShell, ShellError, ShellKind, ShellOutput,
    kill_process_tree,
};

const MAX_TERMINALS: usize = 32;
const POLL_INTERVAL: Duration = Duration::from_millis(25);

static NEXT_TERMINAL: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalInfo {
    pub terminal_id: String,
    pub shell: &'static str,
    pub cwd: PathBuf,
    pub commands: u64,
    pub exited: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TerminalOutput {
    pub terminal_id: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub truncated: bool,
    pub full_output_path: Option<PathBuf>,
    pub wall_time_secs: f64,
}

struct State {
    marker_prefix: String,
    accumulator: Option<OutputAccumulator>,
    completion: Option<Option<i32>>,
    exited: bool,
    commands: u64,
}

struct Terminal {
    id: String,
    owner: String,
    shell_name: &'static str,
    powershell: bool,
    cwd: PathBuf,
    pid: u32,
    stdin: Mutex<Box<dyn Write + Send>>,
    state: Mutex<State>,
}

fn registry() -> &'static Mutex<HashMap<String, Arc<Terminal>>> {
    static TERMINALS: OnceLock<Mutex<HashMap<String, Arc<Terminal>>>> = OnceLock::new();
    TERMINALS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

pub fn open(shell: &LocalShell, cwd: &Path, session_id: &str) -> Result<TerminalInfo, ShellError> {
    if !cwd.is_dir() {
        return Err(ShellError::InvalidCwd(cwd.to_path_buf()));
    }
    {
        let mut terminals = lock(registry());
        if terminals.len() >= MAX_TERMINALS {
            let exited: Vec<String> = terminals
                .iter()
                .filter(|(_, terminal)| lock(&terminal.state).exited)
                .map(|(id, _)| id.clone())
                .collect();
            let overflow = terminals.len() + 1 - MAX_TERMINALS;
            for old in exited.into_iter().take(overflow) {
                terminals.remove(&old);
            }
            if terminals.len() >= MAX_TERMINALS {
                return Err(ShellError::Io("too many persistent terminals".into()));
            }
        }
    }
    let spawned = shell.spawn_persistent_child(cwd.to_path_buf())?;
    let mut child = spawned.child;
    let pid = child.id();
    let stdin = spawned
        .stdin
        .ok_or_else(|| ShellError::Io("shell stdin unavailable".into()))?;
    let stdout = spawned.stdout;
    let stderr = spawned.stderr;
    let id = format!(
        "term-{}-{}",
        std::process::id(),
        NEXT_TERMINAL.fetch_add(1, Ordering::Relaxed)
    );
    let terminal = Arc::new(Terminal {
        id: id.clone(),
        owner: session_id.to_owned(),
        shell_name: shell.kind().name(),
        powershell: shell.kind() == ShellKind::PowerShell,
        cwd: cwd.to_path_buf(),
        pid,
        stdin: Mutex::new(stdin),
        state: Mutex::new(State {
            marker_prefix: String::new(),
            accumulator: None,
            completion: None,
            exited: false,
            commands: 0,
        }),
    });
    let (sender, receiver) = mpsc::channel::<Vec<u8>>();
    crate::spawn_reader(stdout, sender.clone());
    crate::spawn_reader(stderr, sender);
    let processor = terminal.clone();
    thread::spawn(move || process_output(processor, receiver));
    thread::spawn(move || {
        let _ = child.wait();
    });
    lock(registry()).insert(id.clone(), terminal);
    Ok(TerminalInfo {
        terminal_id: id,
        shell: shell.kind().name(),
        cwd: cwd.to_path_buf(),
        commands: 0,
        exited: false,
    })
}

fn process_output(terminal: Arc<Terminal>, receiver: mpsc::Receiver<Vec<u8>>) {
    let mut line: Vec<u8> = Vec::new();
    let mut disconnected = false;
    loop {
        match receiver.recv_timeout(POLL_INTERVAL) {
            Ok(chunk) => {
                for byte in chunk {
                    if byte == b'\n' {
                        handle_line(&terminal, &line);
                        line.clear();
                    } else {
                        line.push(byte);
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                disconnected = true;
            }
        }
        if disconnected {
            break;
        }
    }
    if !line.is_empty() {
        handle_line(&terminal, &line);
    }
    let mut state = lock(&terminal.state);
    state.exited = true;
    if state.completion.is_none() {
        state.completion = Some(None);
    }
}

fn handle_line(terminal: &Terminal, raw: &[u8]) {
    let text = String::from_utf8_lossy(raw);
    let line = text.strip_suffix('\r').unwrap_or(&text);
    let mut state = lock(&terminal.state);
    if !state.marker_prefix.is_empty() && line.starts_with(&state.marker_prefix) {
        let rest = &line[state.marker_prefix.len()..];
        let code = if rest.trim().is_empty() {
            None
        } else {
            rest.trim().parse::<i32>().ok()
        };
        state.marker_prefix.clear();
        state.completion = Some(code);
        return;
    }
    if let Some(accumulator) = state.accumulator.as_mut() {
        accumulator.append(line.as_bytes());
        accumulator.append(b"\n");
    }
}

fn lookup(terminal_id: &str, session_id: &str) -> Result<Arc<Terminal>, ShellError> {
    let terminals = lock(registry());
    terminals
        .get(terminal_id)
        .filter(|terminal| terminal.owner == session_id)
        .cloned()
        .ok_or_else(|| ShellError::Io(format!("terminal not found: {terminal_id}")))
}

fn remove_terminal(terminal: &Arc<Terminal>) {
    kill_process_tree(terminal.pid);
    {
        let mut state = lock(&terminal.state);
        state.exited = true;
        if state.completion.is_none() {
            state.completion = Some(None);
        }
    }
    let mut terminals = lock(registry());
    if terminals
        .get(&terminal.id)
        .is_some_and(|existing| Arc::ptr_eq(existing, terminal))
    {
        terminals.remove(&terminal.id);
    }
}

fn abort_command(terminal: &Arc<Terminal>, started: Instant) -> ShellOutput {
    let accumulator = lock(&terminal.state).accumulator.take();
    remove_terminal(terminal);
    let finished = accumulator.map(OutputAccumulator::finish);
    ShellOutput {
        exit_code: None,
        output: finished
            .as_ref()
            .map(|output| output.content.clone())
            .unwrap_or_default(),
        truncated: finished.as_ref().is_some_and(|output| output.truncated),
        full_output_path: finished.and_then(|output| output.full_output_path),
        wall_time_secs: started.elapsed().as_secs_f64(),
    }
}

pub fn send(
    terminal_id: &str,
    session_id: &str,
    command: &str,
    timeout: Option<Duration>,
    cancelled: &dyn Fn() -> bool,
) -> Result<TerminalOutput, ShellError> {
    if command.trim().is_empty() {
        return Err(ShellError::EmptyCommand);
    }
    let terminal = lookup(terminal_id, session_id)?;
    let started = Instant::now();
    let marker_prefix = format!(
        "__GRAPHITE_DONE_{}__",
        NEXT_TERMINAL.fetch_add(1, Ordering::Relaxed)
    );
    {
        let mut state = lock(&terminal.state);
        if state.exited {
            return Err(ShellError::Io("terminal has exited".into()));
        }
        if state.accumulator.is_some() {
            return Err(ShellError::Io("terminal is busy".into()));
        }
        state.marker_prefix = marker_prefix.clone();
        state.accumulator = Some(OutputAccumulator::new(DEFAULT_MAX_LINES, DEFAULT_MAX_BYTES));
        state.completion = None;
        state.commands += 1;
    }
    let wrapped = if terminal.powershell {
        use base64::Engine as _;
        let payload = format!("{marker_prefix}\n{command}");
        format!(
            "{}\n",
            base64::engine::general_purpose::STANDARD.encode(payload.as_bytes())
        )
    } else if terminal.shell_name == "cmd" {
        format!(
            "{command} & set \"__graphite_rc=!errorlevel!\" & echo. & echo {marker_prefix}!__graphite_rc!\r\n"
        )
    } else {
        format!("{command}\nprintf '\\n{marker_prefix}%s\\n' \"$?\"\n")
    };
    let write_result = {
        let mut stdin = lock(&terminal.stdin);
        stdin
            .write_all(wrapped.as_bytes())
            .and_then(|_| stdin.flush())
    };
    if let Err(error) = write_result {
        let accumulator = lock(&terminal.state).accumulator.take();
        remove_terminal(&terminal);
        drop(accumulator);
        return Err(ShellError::Io(format!("cannot write command: {error}")));
    }
    let deadline = timeout.map(|timeout| started + timeout);
    loop {
        {
            let mut state = lock(&terminal.state);
            if let Some(code) = state.completion.take() {
                let accumulator = state.accumulator.take();
                drop(state);
                let finished = accumulator.map(OutputAccumulator::finish);
                return Ok(TerminalOutput {
                    terminal_id: terminal.id.clone(),
                    exit_code: code,
                    output: finished
                        .as_ref()
                        .map(|output| output.content.clone())
                        .unwrap_or_default(),
                    truncated: finished.as_ref().is_some_and(|output| output.truncated),
                    full_output_path: finished.and_then(|output| output.full_output_path),
                    wall_time_secs: started.elapsed().as_secs_f64(),
                });
            }
        }
        if cancelled() {
            let output = abort_command(&terminal, started);
            return Err(ShellError::Cancelled { output });
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            let output = abort_command(&terminal, started);
            return Err(ShellError::TimedOut {
                timeout: timeout.unwrap_or_default(),
                output,
            });
        }
        thread::sleep(POLL_INTERVAL);
    }
}

pub fn close(terminal_id: &str, session_id: &str) -> Result<(), ShellError> {
    let terminal = lookup(terminal_id, session_id)?;
    remove_terminal(&terminal);
    Ok(())
}

pub fn list(session_id: &str) -> Vec<TerminalInfo> {
    let terminals = lock(registry());
    let mut infos: Vec<TerminalInfo> = terminals
        .values()
        .filter(|terminal| terminal.owner == session_id)
        .map(|terminal| {
            let state = lock(&terminal.state);
            TerminalInfo {
                terminal_id: terminal.id.clone(),
                shell: terminal.shell_name,
                cwd: terminal.cwd.clone(),
                commands: state.commands,
                exited: state.exited,
            }
        })
        .collect();
    infos.sort_by(|left, right| left.terminal_id.cmp(&right.terminal_id));
    infos
}
