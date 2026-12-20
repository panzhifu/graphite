//! Silent self-replacement helper for Graphite updates.
//!
//! Usage:
//!   graphite-updater-apply <parent_pid> <target_exe> <new_exe> <version> <sha256> <restart 0|1>
//!
//! The host spawns this process after it has downloaded and verified an
//! update. The helper waits until the running executable can be renamed,
//! replaces it, and optionally relaunches it. No elevation or installer is
//! involved.

use pg_error::{AppError, AppResult, ErrorCode};
use pg_updater::{sha256_hex, verify_hash};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

const RETRY_TIMEOUT: Duration = Duration::from_secs(20);
const RETRY_INTERVAL: Duration = Duration::from_millis(200);

struct Args {
    target: PathBuf,
    new: PathBuf,
    version: String,
    sha256: String,
    restart: bool,
}

fn update_error(message: impl Into<String>) -> AppError {
    AppError::new(ErrorCode::UpdateFailed, message)
}

fn parse_args() -> AppResult<Args> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 6 {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            "usage: graphite-updater-apply <parent_pid> <target_exe> <new_exe> <version> <sha256> <restart 0|1>",
        ));
    }
    let _parent_pid = args[0]
        .parse::<u32>()
        .map_err(|_| AppError::new(ErrorCode::InvalidArgument, "invalid parent pid"))?;
    let restart = match args[5].as_str() {
        "0" => false,
        "1" => true,
        _ => {
            return Err(AppError::new(
                ErrorCode::InvalidArgument,
                "restart must be 0 or 1",
            ));
        }
    };
    Ok(Args {
        target: PathBuf::from(&args[1]),
        new: PathBuf::from(&args[2]),
        version: args[3].clone(),
        sha256: args[4].clone(),
        restart,
    })
}

fn backup_path(target: &Path) -> PathBuf {
    let mut backup = target.as_os_str().to_owned();
    backup.push(".old");
    PathBuf::from(backup)
}

fn wait_until_replaceable(target: &Path, backup: &Path) -> AppResult<()> {
    let started = Instant::now();
    loop {
        match fs::rename(target, backup) {
            Ok(()) => return Ok(()),
            Err(error) if started.elapsed() < RETRY_TIMEOUT => {
                let _ = error;
                thread::sleep(RETRY_INTERVAL);
            }
            Err(error) => {
                return Err(update_error("target exe stayed locked")
                    .with_source(error)
                    .with_field("target", target.display().to_string()));
            }
        }
    }
}

fn restore_backup(backup: &Path, target: &Path) {
    if backup.exists() && !target.exists() {
        let _ = fs::rename(backup, target);
    }
}

fn apply(args: Args) -> AppResult<()> {
    let new_bytes = fs::read(&args.new).map_err(|error| {
        update_error("cannot read new exe")
            .with_source(error)
            .with_field("path", args.new.display().to_string())
    })?;
    verify_hash(&new_bytes, &args.sha256)
        .map_err(|error| update_error("new exe failed verification").with_source(error))?;

    let backup = backup_path(&args.target);
    if backup.exists() {
        fs::remove_file(&backup).map_err(|error| {
            update_error("cannot remove stale backup")
                .with_source(error)
                .with_field("path", backup.display().to_string())
        })?;
    }
    wait_until_replaceable(&args.target, &backup)?;

    match fs::copy(&args.new, &args.target) {
        Ok(_) => {
            let installed = fs::read(&args.target).map_err(|error| {
                update_error("cannot read installed exe")
                    .with_source(error)
                    .with_field("path", args.target.display().to_string())
            })?;
            if let Err(error) = verify_hash(&installed, &args.sha256) {
                restore_backup(&backup, &args.target);
                return Err(update_error("installed exe failed verification").with_source(error));
            }
        }
        Err(error) => {
            restore_backup(&backup, &args.target);
            return Err(update_error("cannot install new exe")
                .with_source(error)
                .with_field("target", args.target.display().to_string()));
        }
    }

    let _ = fs::remove_file(&backup);
    println!("installed {} ({})", args.version, sha256_hex(&new_bytes));

    if args.restart {
        let cwd = args
            .target
            .parent()
            .ok_or_else(|| update_error("installed exe has no parent directory"))?;
        Command::new(&args.target)
            .current_dir(cwd)
            .spawn()
            .map_err(|error| update_error("installed but restart failed").with_source(error))?;
    }
    Ok(())
}

fn main() {
    if let Err(error) = parse_args().and_then(apply) {
        eprintln!("updater failed: {error}");
        std::process::exit(1);
    }
}
