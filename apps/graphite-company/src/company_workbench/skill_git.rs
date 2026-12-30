//! Git cache helpers for skill market sources.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::skill_market::market_dir;

fn git_command() -> Command {
    let command = Command::new("git");
    #[cfg(windows)]
    let command = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut command = command;
        command.creation_flags(CREATE_NO_WINDOW);
        command
    };
    command
}

fn run_git(args: &[&str]) -> Result<String, String> {
    let output = git_command()
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|error| format!("无法执行 git：{error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git {} 失败：{}", args.join(" "), stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_url(repo: &str) -> String {
    let repo = repo.trim();
    if repo.contains("://")
        || repo.starts_with("git@")
        || Path::new(repo).is_absolute()
        || repo.starts_with('.')
    {
        repo.to_owned()
    } else {
        format!("https://github.com/{repo}.git")
    }
}

pub(super) fn ensure_git_repo(
    config_root: &Path,
    cache_key: &str,
    repo: &str,
    branch: &str,
) -> Result<PathBuf, String> {
    let cache = market_dir(config_root).join(cache_key).join("repo");
    let url = git_url(repo);
    if cache.join(".git").exists() {
        let cache_text = cache.to_string_lossy().into_owned();
        let _ = run_git(&["-C", &cache_text, "remote", "set-url", "origin", &url]);
        if branch.trim().is_empty() {
            run_git(&["-C", &cache_text, "fetch", "--depth", "1", "origin"])?;
        } else {
            run_git(&[
                "-C",
                &cache_text,
                "fetch",
                "--depth",
                "1",
                "origin",
                branch.trim(),
            ])?;
        }
        run_git(&["-C", &cache_text, "reset", "--hard", "FETCH_HEAD"])?;
        return Ok(cache);
    }
    if cache.exists() {
        fs::remove_dir_all(&cache)
            .map_err(|error| format!("清理缓存 {} 失败：{error}", cache.display()))?;
    }
    if let Some(parent) = cache.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建 {} 失败：{error}", parent.display()))?;
    }
    let cache_text = cache.to_string_lossy().into_owned();
    let mut args: Vec<String> = vec!["clone".into(), "--depth".into(), "1".into()];
    if !branch.trim().is_empty() {
        args.push("--branch".into());
        args.push(branch.trim().into());
    }
    args.push(url);
    args.push(cache_text);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(&refs)?;
    Ok(cache)
}
