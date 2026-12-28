//! Process-wide background shell jobs with per-session ownership, bounded
//! output snapshots and process-tree termination.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use crate::accumulator::{AccumulatedOutput, OutputAccumulator};
use crate::process::ShellChild;
use crate::{LocalShell, ShellError, ShellRequest, kill_process_tree};

const MAX_JOBS: usize = 64;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const EXIT_STDIO_GRACE: Duration = Duration::from_millis(100);
const KILL_WAIT: Duration = Duration::from_millis(1200);

static NEXT_JOB: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Running,
    Exited { exit_code: i32 },
    Killed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobOutput {
    pub job_id: String,
    pub status: JobStatus,
    pub output: String,
    pub truncated: bool,
    pub full_output_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobSummary {
    pub job_id: String,
    pub command: String,
    pub cwd: PathBuf,
    pub status: JobStatus,
    pub elapsed_secs: f64,
}

struct Shared {
    session_id: String,
    command: String,
    cwd: PathBuf,
    started: Instant,
    pid: u32,
    killed: AtomicBool,
    status: Mutex<JobStatus>,
    accumulator: Mutex<Option<OutputAccumulator>>,
    finished: Mutex<Option<AccumulatedOutput>>,
}

struct Job {
    id: String,
    shared: Arc<Shared>,
}

fn registry() -> &'static Mutex<HashMap<String, Arc<Job>>> {
    static JOBS: OnceLock<Mutex<HashMap<String, Arc<Job>>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn start(
    shell: &LocalShell,
    request: &ShellRequest,
    session_id: &str,
) -> Result<String, ShellError> {
    if request.command.trim().is_empty() {
        return Err(ShellError::EmptyCommand);
    }
    if !request.cwd.is_dir() {
        return Err(ShellError::InvalidCwd(request.cwd.clone()));
    }
    {
        let mut jobs = registry().lock().unwrap_or_else(|error| error.into_inner());
        if jobs.len() >= MAX_JOBS {
            let finished: Vec<String> = jobs
                .iter()
                .filter(|(_, job)| {
                    !matches!(
                        *job.shared
                            .status
                            .lock()
                            .unwrap_or_else(|error| error.into_inner()),
                        JobStatus::Running
                    )
                })
                .map(|(id, _)| id.clone())
                .collect();
            let overflow = jobs.len() + 1 - MAX_JOBS;
            for old in finished.into_iter().take(overflow) {
                jobs.remove(&old);
            }
            if jobs.len() >= MAX_JOBS {
                return Err(ShellError::Io("too many background jobs".into()));
            }
        }
    }
    let spawned = shell.spawn_oneshot(request)?;
    let child = spawned.child;
    let stdout = spawned.stdout;
    let stderr = spawned.stderr;
    let (sender, receiver) = mpsc::channel::<Vec<u8>>();
    crate::spawn_reader(stdout, sender.clone());
    crate::spawn_reader(stderr, sender);
    let id = format!(
        "job-{}-{}",
        std::process::id(),
        NEXT_JOB.fetch_add(1, Ordering::Relaxed)
    );
    let pid = child.id();
    let shared = Arc::new(Shared {
        session_id: session_id.to_owned(),
        command: request.command.clone(),
        cwd: request.cwd.clone(),
        started: Instant::now(),
        pid,
        killed: AtomicBool::new(false),
        status: Mutex::new(JobStatus::Running),
        accumulator: Mutex::new(Some(OutputAccumulator::new(
            request.max_lines,
            request.max_bytes,
        ))),
        finished: Mutex::new(None),
    });
    let job = Arc::new(Job {
        id: id.clone(),
        shared: shared.clone(),
    });
    registry()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(id.clone(), job);
    thread::spawn(move || run_job(child, receiver, shared));
    Ok(id)
}

fn run_job(mut child: ShellChild, receiver: mpsc::Receiver<Vec<u8>>, shared: Arc<Shared>) {
    let mut status: Option<i32> = None;
    let mut readers_done = false;
    let mut last_data = Instant::now();
    loop {
        let mut received = false;
        loop {
            match receiver.recv_timeout(POLL_INTERVAL) {
                Ok(chunk) => {
                    if let Some(accumulator) = shared
                        .accumulator
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .as_mut()
                    {
                        accumulator.append(&chunk);
                    }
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
        if status.is_none()
            && let Ok(Some(code)) = child.try_wait()
        {
            status = Some(code);
        }
        if status.is_some() && (readers_done || last_data.elapsed() >= EXIT_STDIO_GRACE) {
            break;
        }
        if !received {
            thread::sleep(POLL_INTERVAL);
        }
    }
    let final_status = if shared.killed.load(Ordering::Relaxed) {
        JobStatus::Killed
    } else {
        JobStatus::Exited {
            exit_code: status.unwrap_or(1),
        }
    };
    let finished = shared
        .accumulator
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
        .map(OutputAccumulator::finish);
    *shared
        .finished
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = finished;
    *shared
        .status
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = final_status;
}

fn lookup(job_id: &str, session_id: &str) -> Result<Arc<Job>, ShellError> {
    let jobs = registry().lock().unwrap_or_else(|error| error.into_inner());
    jobs.get(job_id)
        .filter(|job| job.shared.session_id == session_id)
        .cloned()
        .ok_or_else(|| ShellError::Io(format!("background job not found: {job_id}")))
}

fn status_of(shared: &Shared) -> JobStatus {
    *shared
        .status
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

fn summary_of(job: &Job) -> JobSummary {
    JobSummary {
        job_id: job.id.clone(),
        command: job.shared.command.clone(),
        cwd: job.shared.cwd.clone(),
        status: status_of(&job.shared),
        elapsed_secs: job.shared.started.elapsed().as_secs_f64(),
    }
}

pub fn output(job_id: &str, session_id: &str) -> Result<JobOutput, ShellError> {
    let job = lookup(job_id, session_id)?;
    let snapshot = job
        .shared
        .accumulator
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
        .map(OutputAccumulator::snapshot);
    let (output, truncated, full_output_path) = match snapshot {
        Some(snapshot) => (
            snapshot.content,
            snapshot.truncated,
            snapshot.full_output_path,
        ),
        None => match job
            .shared
            .finished
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            Some(finished) => (
                finished.content.clone(),
                finished.truncated,
                finished.full_output_path.clone(),
            ),
            None => (String::new(), false, None),
        },
    };
    Ok(JobOutput {
        job_id: job.id.clone(),
        status: status_of(&job.shared),
        output,
        truncated,
        full_output_path,
    })
}

pub fn list(session_id: &str) -> Vec<JobSummary> {
    let jobs = registry().lock().unwrap_or_else(|error| error.into_inner());
    let mut summaries: Vec<JobSummary> = jobs
        .values()
        .filter(|job| job.shared.session_id == session_id)
        .map(|job| summary_of(job))
        .collect();
    summaries.sort_by(|left, right| left.job_id.cmp(&right.job_id));
    summaries
}

pub fn kill(job_id: &str, session_id: &str) -> Result<JobSummary, ShellError> {
    let job = lookup(job_id, session_id)?;
    if status_of(&job.shared) == JobStatus::Running {
        job.shared.killed.store(true, Ordering::Relaxed);
        kill_process_tree(job.shared.pid);
        let deadline = Instant::now() + KILL_WAIT;
        while status_of(&job.shared) == JobStatus::Running && Instant::now() < deadline {
            thread::sleep(POLL_INTERVAL);
        }
    }
    Ok(summary_of(&job))
}
