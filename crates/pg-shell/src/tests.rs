use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use super::*;

fn host_shell() -> LocalShell {
    LocalShell::detect().expect("host shell")
}

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn echo_command(kind: ShellKind, text: &str) -> String {
    match kind {
        ShellKind::Bash | ShellKind::Sh => format!("echo {text}"),
        ShellKind::PowerShell => format!("Write-Output '{text}'"),
        ShellKind::Cmd => format!("echo {text}"),
    }
}

fn stderr_command(kind: ShellKind) -> String {
    match kind {
        ShellKind::Bash | ShellKind::Sh => "echo out; echo err 1>&2".into(),
        ShellKind::PowerShell => "Write-Output 'out'; [Console]::Error.WriteLine('err')".into(),
        ShellKind::Cmd => "echo out & echo err 1>&2".into(),
    }
}

fn lines_command(kind: ShellKind, count: usize) -> String {
    match kind {
        ShellKind::Bash | ShellKind::Sh => {
            let items = (1..=count)
                .map(|index| index.to_string())
                .collect::<Vec<_>>();
            format!("for i in {}; do echo line$i; done", items.join(" "))
        }
        ShellKind::PowerShell => {
            format!("1..{count} | ForEach-Object {{ Write-Output \"line$_\" }}")
        }
        ShellKind::Cmd => format!("for /L %i in (1,1,{count}) do @echo line%i"),
    }
}

fn sleep_command(kind: ShellKind) -> String {
    match kind {
        ShellKind::Bash | ShellKind::Sh => "sleep 5".into(),
        ShellKind::PowerShell => "Start-Sleep -Seconds 5".into(),
        ShellKind::Cmd => "ping -n 6 127.0.0.1 >NUL".into(),
    }
}

#[test]
fn runs_command_and_captures_output() {
    let shell = host_shell();
    let work = dir();
    let request = ShellRequest::new(echo_command(shell.kind(), "hello"), work.path());
    let output = shell.run(&request, &|| false).unwrap();
    assert_eq!(output.exit_code, Some(0));
    assert!(
        output.output.contains("hello"),
        "output: {:?}",
        output.output
    );
    assert!(!output.truncated);
    assert!(output.full_output_path.is_none());
    assert!(output.wall_time_secs >= 0.0);
}

#[test]
fn reports_nonzero_exit_code() {
    let shell = host_shell();
    let work = dir();
    let request = ShellRequest::new("exit 3", work.path());
    let output = shell.run(&request, &|| false).unwrap();
    assert_eq!(output.exit_code, Some(3));
}

#[test]
fn merges_stdout_and_stderr() {
    let shell = host_shell();
    let work = dir();
    let request = ShellRequest::new(stderr_command(shell.kind()), work.path());
    let output = shell.run(&request, &|| false).unwrap();
    assert!(output.output.contains("out"), "output: {:?}", output.output);
    assert!(output.output.contains("err"), "output: {:?}", output.output);
}

#[test]
fn truncates_long_output_and_spills_full_log() {
    let shell = host_shell();
    let work = dir();
    let request =
        ShellRequest::new(lines_command(shell.kind(), 10), work.path()).with_limits(3, 64 * 1024);
    let output = shell.run(&request, &|| false).unwrap();
    assert!(output.truncated);
    assert_eq!(output.output, "line8\nline9\nline10\n");
    let path = output.full_output_path.expect("spill file");
    let full = std::fs::read_to_string(&path).unwrap();
    assert_eq!(full.lines().count(), 10);
    assert!(full.starts_with("line1"));
    let _ = std::fs::remove_file(path);
}

#[test]
fn times_out_and_stops_the_process() {
    let shell = host_shell();
    let work = dir();
    let request = ShellRequest::new(sleep_command(shell.kind()), work.path())
        .with_timeout(Some(Duration::from_millis(200)));
    let started = Instant::now();
    let error = shell.run(&request, &|| false).unwrap_err();
    assert!(matches!(error, ShellError::TimedOut { .. }), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn cancellation_stops_the_process() {
    let shell = host_shell();
    let work = dir();
    let request = ShellRequest::new(sleep_command(shell.kind()), work.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let trigger = cancel.clone();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(150));
        trigger.store(true, Ordering::Relaxed);
    });
    let started = Instant::now();
    let error = shell
        .run(&request, &|| cancel.load(Ordering::Relaxed))
        .unwrap_err();
    canceller.join().unwrap();
    assert!(matches!(error, ShellError::Cancelled { .. }), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn rejects_empty_command_and_missing_directory() {
    let shell = host_shell();
    let work = dir();
    let empty = ShellRequest::new("   ", work.path());
    assert_eq!(
        shell.run(&empty, &|| false).unwrap_err(),
        ShellError::EmptyCommand
    );
    let missing = work.path().join("does-not-exist");
    let request = ShellRequest::new("echo hi", &missing);
    assert_eq!(
        shell.run(&request, &|| false).unwrap_err(),
        ShellError::InvalidCwd(missing)
    );
}

#[test]
fn spawn_failure_is_reported() {
    let shell = LocalShell::with_shell(
        "graphite-shell-binary-that-does-not-exist",
        ["-c"],
        ShellKind::Sh,
    );
    let work = dir();
    let request = ShellRequest::new("echo hi", work.path());
    assert!(matches!(
        shell.run(&request, &|| false).unwrap_err(),
        ShellError::Spawn(_)
    ));
}

#[cfg(unix)]
#[test]
fn signal_exit_uses_128_plus_signal() {
    let shell = host_shell();
    let work = dir();
    let request = ShellRequest::new("kill -KILL $$", work.path());
    let output = shell.run(&request, &|| false).unwrap();
    assert_eq!(output.exit_code, Some(137));
}

fn unique_session(name: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{name}-{nanos}")
}

fn wait_job(job_id: &str, session: &str) -> jobs::JobOutput {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let output = jobs::output(job_id, session).unwrap();
        if output.status != jobs::JobStatus::Running {
            return output;
        }
        assert!(Instant::now() < deadline, "job did not finish in time");
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn background_job_runs_and_isolates_sessions() {
    let shell = host_shell();
    let work = dir();
    let session = unique_session("bg-ok");
    let request = ShellRequest::new(echo_command(shell.kind(), "job-hello"), work.path());
    let id = jobs::start(&shell, &request, &session).unwrap();
    let output = wait_job(&id, &session);
    assert_eq!(output.status, jobs::JobStatus::Exited { exit_code: 0 });
    assert!(
        output.output.contains("job-hello"),
        "output: {:?}",
        output.output
    );
    assert!(!output.truncated);
    assert!(jobs::output(&id, "other-session").is_err());
    let listed = jobs::list(&session);
    assert!(listed.iter().any(|job| job.job_id == id));
    assert!(jobs::list("other-session").is_empty());
}

#[test]
fn background_job_can_be_killed() {
    let shell = host_shell();
    let work = dir();
    let session = unique_session("bg-kill");
    let request = ShellRequest::new(sleep_command(shell.kind()), work.path());
    let started = Instant::now();
    let id = jobs::start(&shell, &request, &session).unwrap();
    let summary = jobs::kill(&id, &session).unwrap();
    assert_eq!(summary.status, jobs::JobStatus::Killed);
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(jobs::kill(&id, "other-session").is_err());
}

#[test]
fn background_job_spills_truncated_output() {
    let shell = host_shell();
    let work = dir();
    let session = unique_session("bg-spill");
    let request =
        ShellRequest::new(lines_command(shell.kind(), 10), work.path()).with_limits(2, 64 * 1024);
    let id = jobs::start(&shell, &request, &session).unwrap();
    let output = wait_job(&id, &session);
    assert!(output.truncated);
    let path = output.full_output_path.expect("spill path");
    assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 10);
    let _ = std::fs::remove_file(path);
}

fn bash_terminal_shell() -> Option<LocalShell> {
    let shell = host_shell();
    matches!(shell.kind(), ShellKind::Bash | ShellKind::Sh).then_some(shell)
}

#[test]
fn persistent_terminal_keeps_state_and_isolates_sessions() {
    let Some(shell) = bash_terminal_shell() else {
        return;
    };
    let work = dir();
    let session = unique_session("term-state");
    let info = terminal::open(&shell, work.path(), &session).unwrap();
    let first = terminal::send(&info.terminal_id, &session, "X=graphite-42", None, &|| {
        false
    })
    .unwrap();
    assert_eq!(first.exit_code, Some(0));
    let second = terminal::send(&info.terminal_id, &session, "echo value=$X", None, &|| {
        false
    })
    .unwrap();
    assert_eq!(second.exit_code, Some(0));
    assert!(
        second.output.contains("value=graphite-42"),
        "output: {:?}",
        second.output
    );
    assert!(
        terminal::send(
            &info.terminal_id,
            "other-session",
            "echo nope",
            None,
            &|| false
        )
        .is_err()
    );
    let listed = terminal::list(&session);
    assert!(
        listed
            .iter()
            .any(|entry| entry.terminal_id == info.terminal_id)
    );
    terminal::close(&info.terminal_id, &session).unwrap();
    assert!(terminal::list(&session).is_empty());
    assert!(terminal::send(&info.terminal_id, &session, "echo gone", None, &|| false).is_err());
}

#[test]
fn persistent_terminal_times_out_and_removes_terminal() {
    let Some(shell) = bash_terminal_shell() else {
        return;
    };
    let work = dir();
    let session = unique_session("term-timeout");
    let info = terminal::open(&shell, work.path(), &session).unwrap();
    let started = Instant::now();
    let error = terminal::send(
        &info.terminal_id,
        &session,
        sleep_command(shell.kind()).as_str(),
        Some(Duration::from_millis(200)),
        &|| false,
    )
    .unwrap_err();
    assert!(matches!(error, ShellError::TimedOut { .. }), "{error:?}");
    assert!(started.elapsed() < Duration::from_secs(4));
    assert!(terminal::send(&info.terminal_id, &session, "echo gone", None, &|| false).is_err());
}

#[cfg(windows)]
#[test]
fn cmd_persistent_terminal_keeps_state() {
    let shell = LocalShell::with_shell("cmd.exe", ["/C"], ShellKind::Cmd);
    let work = dir();
    let session = unique_session("cmd-term");
    let info = terminal::open(&shell, work.path(), &session).unwrap();
    let first =
        terminal::send(&info.terminal_id, &session, "set X=cmd-42", None, &|| false).unwrap();
    assert_eq!(first.exit_code, Some(0));
    let second =
        terminal::send(&info.terminal_id, &session, "echo val=%X%", None, &|| false).unwrap();
    assert_eq!(second.exit_code, Some(0));
    assert!(
        second.output.contains("val=cmd-42"),
        "output: {:?}",
        second.output
    );
    terminal::close(&info.terminal_id, &session).unwrap();
}

#[cfg(windows)]
#[test]
fn powershell_persistent_terminal_keeps_state() {
    let shell = LocalShell::with_shell("powershell.exe", Vec::<&str>::new(), ShellKind::PowerShell);
    let work = dir();
    let session = unique_session("ps-term");
    let info = match terminal::open(&shell, work.path(), &session) {
        Ok(info) => info,
        Err(_) => return,
    };
    let first = terminal::send(&info.terminal_id, &session, "$X = 42", None, &|| false).unwrap();
    assert_eq!(first.exit_code, Some(0));
    let second = terminal::send(
        &info.terminal_id,
        &session,
        "Write-Output \"val=$X\"",
        None,
        &|| false,
    )
    .unwrap();
    assert_eq!(second.exit_code, Some(0));
    assert!(
        second.output.contains("val=42"),
        "output: {:?}",
        second.output
    );
    let failed = terminal::send(&info.terminal_id, &session, "throw \"boom\"", None, &|| {
        false
    })
    .unwrap();
    assert_eq!(failed.exit_code, Some(1));
    assert!(
        failed.output.contains("boom"),
        "output: {:?}",
        failed.output
    );
    terminal::close(&info.terminal_id, &session).unwrap();
}

#[cfg(windows)]
#[test]
fn windows_confined_sandbox_uses_powershell() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/pg-shell-sandbox-pwsh-test");
    let workspace = root.join(unique_session("ws"));
    std::fs::create_dir_all(&workspace).unwrap();
    let shell = LocalShell::for_sandbox(SandboxMode::WorkspaceWrite, &workspace).unwrap();
    assert_eq!(shell.kind(), ShellKind::PowerShell);
    let request = ShellRequest::new("Write-Output 'pwsh-sandbox-ok'", &workspace)
        .with_timeout(Some(Duration::from_secs(15)));
    let output = shell.run(&request, &|| false).expect("powershell sandbox");
    let git =
        ShellRequest::new("git --version", &workspace).with_timeout(Some(Duration::from_secs(15)));
    let git_output = shell
        .run(&git, &|| false)
        .expect("git --version in powershell sandbox");
    let read_only = LocalShell::for_sandbox(SandboxMode::ReadOnly, &workspace).unwrap();
    let read_request = ShellRequest::new("Write-Output 'ro-ok'", &workspace)
        .with_timeout(Some(Duration::from_secs(15)));
    let read_output = read_only
        .run(&read_request, &|| false)
        .expect("read-only powershell sandbox");
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(output.exit_code, Some(0), "output: {:?}", output.output);
    assert!(output.output.contains("pwsh-sandbox-ok"));
    assert_eq!(
        git_output.exit_code,
        Some(0),
        "output: {:?}",
        git_output.output
    );
    assert!(git_output.output.contains("git version"));
    assert_eq!(
        read_output.exit_code,
        Some(0),
        "output: {:?}",
        read_output.output
    );
    assert!(read_output.output.contains("ro-ok"));
}

#[cfg(windows)]
#[test]
fn windows_sandbox_can_run_git_version() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/pg-shell-sandbox-git-test");
    let workspace = root.join(unique_session("ws"));
    std::fs::create_dir_all(&workspace).unwrap();
    let shell = LocalShell::with_shell("cmd.exe", ["/C"], ShellKind::Cmd)
        .with_sandbox(SandboxMode::WorkspaceWrite, &workspace);
    let request =
        ShellRequest::new("git --version", &workspace).with_timeout(Some(Duration::from_secs(10)));
    let result = shell.run(&request, &|| false);
    let _ = std::fs::remove_dir_all(&root);
    let output = result.expect("git version should run in sandbox");
    assert_eq!(output.exit_code, Some(0), "output: {:?}", output.output);
    assert!(
        output.output.contains("git version"),
        "output: {:?}",
        output.output
    );
}

#[cfg(windows)]
#[test]
fn windows_restricted_token_sandbox_enforces_writes() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/pg-shell-sandbox-test");
    let workspace = root.join(unique_session("ws"));
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("existing.txt"), "old\r\n").unwrap();
    let ws_display = workspace.to_string_lossy().into_owned();
    let base = LocalShell::with_shell("cmd.exe", ["/C"], ShellKind::Cmd);

    let writable = base
        .clone()
        .with_sandbox(SandboxMode::WorkspaceWrite, &workspace);
    let request = ShellRequest::new(format!("echo new> {ws_display}\\existing.txt"), &workspace);
    let output = writable
        .run(&request, &|| false)
        .expect("workspace-write sandbox spawn");
    assert_eq!(output.exit_code, Some(0), "output: {:?}", output.output);
    assert_eq!(
        std::fs::read_to_string(workspace.join("existing.txt")).unwrap(),
        "new\r\n"
    );
    let request = ShellRequest::new(format!("echo ok> {ws_display}\\inside.txt"), &workspace);
    let output = writable.run(&request, &|| false).unwrap();
    assert_eq!(output.exit_code, Some(0), "output: {:?}", output.output);
    assert!(workspace.join("inside.txt").exists());

    let outside = std::env::temp_dir().join(format!(
        "graphite-sandbox-denied-{}.txt",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&outside);
    let outside_display = outside.to_string_lossy().into_owned();
    let request = ShellRequest::new(format!("echo bad> {outside_display}"), &workspace);
    let output = writable.run(&request, &|| false).unwrap();
    assert_ne!(
        output.exit_code,
        Some(0),
        "write outside workspace must fail: {:?}",
        output.output
    );
    assert!(!outside.exists());

    let read_only = base.with_sandbox(SandboxMode::ReadOnly, &workspace);
    let request = ShellRequest::new(format!("echo bad> {ws_display}\\ro.txt"), &workspace);
    let output = read_only.run(&request, &|| false).unwrap();
    assert_ne!(
        output.exit_code,
        Some(0),
        "read-only write must fail: {:?}",
        output.output
    );
    assert!(!workspace.join("ro.txt").exists());
    let request = ShellRequest::new("echo read-ok", &workspace);
    let output = read_only.run(&request, &|| false).unwrap();
    assert_eq!(output.exit_code, Some(0));
    assert!(output.output.contains("read-ok"));

    let _ = std::fs::remove_dir_all(&root);
}
