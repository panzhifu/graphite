//! Working-tree diff extraction for project inspection UI.

use super::{WorktreeError, WorktreeRepo, git_error, git_in};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    /// Two-character porcelain status, e.g. ` M`, `A `, `??`.
    pub status: String,
    pub path: String,
    pub patch: String,
    pub binary: bool,
    pub additions: usize,
    pub deletions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingDiff {
    pub branch: String,
    pub files: Vec<DiffFile>,
}

const MAX_DIFF_BYTES: usize = 512 * 1024;

impl WorktreeRepo {
    /// Diff the repository working tree (staged + unstaged + untracked files)
    /// against `HEAD`, one file at a time for UI inspection.
    pub fn working_diff(&self) -> Result<WorkingDiff, WorktreeError> {
        let branch = git_in(&self.root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .map(|branch| branch.trim().to_owned())
            .unwrap_or_else(|_| "HEAD".into());
        let raw = git_bytes(
            &self.root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        )?;
        let mut tokens = raw.split(|byte| *byte == 0);
        let mut files = Vec::new();
        while let Some(entry) = tokens.next() {
            if entry.len() < 4 {
                continue;
            }
            let status = String::from_utf8_lossy(&entry[..2]).into_owned();
            let path = String::from_utf8_lossy(&entry[3..]).into_owned();
            let old_path = if status.contains('R') || status.contains('C') {
                tokens
                    .next()
                    .filter(|token| !token.is_empty())
                    .map(|token| String::from_utf8_lossy(token).into_owned())
            } else {
                None
            };
            let file = if status == "??" {
                untracked_diff(&self.root, &path)?
            } else {
                tracked_diff(&self.root, &status, &path, old_path.as_deref())?
            };
            files.push(file);
        }
        files.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(WorkingDiff { branch, files })
    }
}

fn git_bytes(root: &Path, args: &[&str]) -> Result<Vec<u8>, WorktreeError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(git_error(&args.join(" "), &output))
    }
}

fn cap_patch(mut patch: String) -> String {
    if patch.len() > MAX_DIFF_BYTES {
        let mut cut = MAX_DIFF_BYTES;
        while cut > 0 && !patch.is_char_boundary(cut) {
            cut -= 1;
        }
        patch.truncate(cut);
        patch.push_str("\n…（diff 过长，已截断）");
    }
    patch
}

fn count_changes(patch: &str) -> (usize, usize) {
    let mut additions = 0;
    let mut deletions = 0;
    for line in patch.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            additions += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            deletions += 1;
        }
    }
    (additions, deletions)
}

fn tracked_diff(
    root: &Path,
    status: &str,
    path: &str,
    old_path: Option<&str>,
) -> Result<DiffFile, WorktreeError> {
    let mut args: Vec<&str> = vec!["diff", "--no-color", "--unified=3", "HEAD", "--", path];
    if let Some(old) = old_path {
        args.push(old);
    }
    let raw = git_bytes(root, &args)?;
    let binary =
        raw.windows(2).any(|pair| pair == b"Binary files") || std::str::from_utf8(&raw).is_err();
    let patch = cap_patch(String::from_utf8_lossy(&raw).into_owned());
    let (additions, deletions) = count_changes(&patch);
    Ok(DiffFile {
        status: status.to_owned(),
        path: path.to_owned(),
        patch,
        binary,
        additions,
        deletions,
    })
}

fn untracked_diff(root: &Path, path: &str) -> Result<DiffFile, WorktreeError> {
    let full = root.join(path);
    let bytes = fs::read(&full)?;
    let text = if bytes.len() > MAX_DIFF_BYTES || bytes.contains(&0) {
        None
    } else {
        String::from_utf8(bytes).ok()
    };
    let Some(text) = text else {
        return Ok(DiffFile {
            status: "??".into(),
            path: path.to_owned(),
            patch: "Binary file (not shown)".into(),
            binary: true,
            additions: 0,
            deletions: 0,
        });
    };
    let lines: Vec<&str> = text.lines().collect();
    let additions = lines.len();
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n"
    );
    if additions == 0 {
        patch.push_str("@@ -0,0 +0,0 @@\n");
    } else {
        patch.push_str(&format!("@@ -0,0 +1,{additions} @@\n"));
        for line in lines {
            patch.push('+');
            patch.push_str(line);
            patch.push('\n');
        }
    }
    Ok(DiffFile {
        status: "??".into(),
        path: path.to_owned(),
        patch,
        binary: false,
        additions,
        deletions: 0,
    })
}
