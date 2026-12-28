//! Independent Git worktree management for company developer tasks.
//!
//! The manager owns repository checks, worktree creation, review snapshots and
//! God-controlled merge/discard operations. It never writes Graphite documents
//! or company data; callers decide which task may use a worktree.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

mod diff;

pub use diff::{DiffFile, WorkingDiff};

/// Build a Git command with console-window suppression on Windows so GUI
/// callers (project registration, Git Diff panel, worktree tools) never flash
/// or accumulate console windows for each Git invocation.
pub(crate) fn git_command() -> Command {
    let mut command = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

pub const BRANCH_PREFIX: &str = "company/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeError {
    InvalidArgument(String),
    NotGitRepository(PathBuf),
    DirtyRepository(PathBuf),
    WorktreePathExists(PathBuf),
    BranchExists(String),
    BranchNotFound(String),
    RepoNotOnBaseBranch { expected: String, actual: String },
    CleanupFailed(String),
    Git { command: String, message: String },
    Io(String),
}

impl std::fmt::Display for WorktreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArgument(message) => write!(f, "invalid worktree argument: {message}"),
            Self::NotGitRepository(path) => {
                write!(f, "not a git repository: {}", path.display())
            }
            Self::DirtyRepository(path) => {
                write!(f, "repository has uncommitted changes: {}", path.display())
            }
            Self::WorktreePathExists(path) => {
                write!(f, "worktree path already exists: {}", path.display())
            }
            Self::BranchExists(branch) => write!(f, "git branch already exists: {branch}"),
            Self::BranchNotFound(branch) => write!(f, "git branch not found: {branch}"),
            Self::RepoNotOnBaseBranch { expected, actual } => write!(
                f,
                "repository must be on base branch '{expected}' to merge (currently '{actual}')"
            ),
            Self::CleanupFailed(message) => write!(f, "worktree cleanup failed: {message}"),
            Self::Git { command, message } => {
                if message.trim().is_empty() {
                    write!(f, "git command failed: {command}")
                } else {
                    write!(f, "git command failed ({command}): {message}")
                }
            }
            Self::Io(message) => write!(f, "worktree I/O error: {message}"),
        }
    }
}

impl std::error::Error for WorktreeError {}

impl From<std::io::Error> for WorktreeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub repo_root: PathBuf,
    pub path: PathBuf,
    pub branch: String,
    pub base_branch: String,
    pub base_commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// Two-character porcelain status, e.g. ` M`, `A `, `??`.
    pub status: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewReport {
    pub worktree: Worktree,
    pub head_commit: String,
    pub changed_files: Vec<ChangedFile>,
    pub diff_stat: String,
    pub patch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    Merged {
        commit: String,
        worktree_removed: bool,
        branch_deleted: bool,
        warnings: Vec<String>,
    },
    Conflict {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOptions {
    pub remove_worktree: bool,
    pub delete_branch: bool,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            remove_worktree: true,
            delete_branch: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorktreeRepo {
    root: PathBuf,
}

impl WorktreeRepo {
    /// Open and canonicalize an existing Git working tree.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, WorktreeError> {
        let root = root.as_ref();
        if !root.is_dir() {
            return Err(WorktreeError::NotGitRepository(root.to_path_buf()));
        }
        let output = git_in(root, &["rev-parse", "--is-inside-work-tree"])?;
        if output.trim() != "true" {
            return Err(WorktreeError::NotGitRepository(root.to_path_buf()));
        }
        let top = git_in(root, &["rev-parse", "--show-toplevel"])?;
        let top = PathBuf::from(top.trim());
        let root = fs::canonicalize(&top).unwrap_or(top);
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn current_branch(&self) -> Result<String, WorktreeError> {
        let branch = git_in(&self.root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        let branch = branch.trim().to_owned();
        if branch == "HEAD" {
            return Err(WorktreeError::InvalidArgument(
                "detached HEAD is not supported as a base branch".into(),
            ));
        }
        Ok(branch)
    }

    pub fn head_commit(&self) -> Result<String, WorktreeError> {
        Ok(git_in(&self.root, &["rev-parse", "HEAD"])?
            .trim()
            .to_owned())
    }

    pub fn ensure_clean(&self) -> Result<(), WorktreeError> {
        let status = git_in(&self.root, &["status", "--porcelain"])?;
        if status.trim().is_empty() {
            Ok(())
        } else {
            Err(WorktreeError::DirtyRepository(self.root.clone()))
        }
    }

    /// Create an isolated branch and worktree for one task.
    ///
    /// The main repository must be clean. `branch` must be a valid branch name;
    /// callers usually build it with [`task_branch`].
    pub fn create_worktree(
        &self,
        worktree_root: &Path,
        branch: &str,
        base_ref: Option<&str>,
    ) -> Result<Worktree, WorktreeError> {
        validate_branch(branch)?;
        self.ensure_clean()?;
        let base_branch = match base_ref {
            Some(value) if !value.trim().is_empty() => value.trim().to_owned(),
            _ => self.current_branch()?,
        };
        if branch == base_branch {
            return Err(WorktreeError::InvalidArgument(
                "worktree branch must differ from its base branch".into(),
            ));
        }
        if branch_exists(&self.root, branch)? {
            return Err(WorktreeError::BranchExists(branch.to_owned()));
        }
        let base_commit = self.resolve_commit(&base_branch)?;
        let worktree_path = worktree_root.join(safe_branch_dir(branch));
        if worktree_path.exists() {
            return Err(WorktreeError::WorktreePathExists(worktree_path));
        }
        if let Some(parent) = worktree_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let path_text = worktree_path.to_string_lossy().into_owned();
        let output = git_command()
            .args([
                "-C",
                &self.root.to_string_lossy(),
                "worktree",
                "add",
                "-b",
                branch,
                &path_text,
                &base_commit,
            ])
            .output()?;
        if !output.status.success() {
            return Err(git_error("worktree add", &output));
        }
        Ok(Worktree {
            repo_root: self.root.clone(),
            path: worktree_path,
            branch: branch.to_owned(),
            base_branch,
            base_commit,
        })
    }

    /// Read the current changed files and diff relative to the recorded base.
    pub fn review(&self, worktree: &Worktree) -> Result<ReviewReport, WorktreeError> {
        if !worktree.path.is_dir() {
            return Err(WorktreeError::InvalidArgument(format!(
                "worktree directory is missing: {}",
                worktree.path.display()
            )));
        }
        let head_commit = git_in(&worktree.path, &["rev-parse", "HEAD"])?
            .trim()
            .to_owned();
        let changed_files = parse_status(&git_in(&worktree.path, &["status", "--porcelain"])?);
        let diff_stat = git_in(&worktree.path, &["diff", "--stat", &worktree.base_commit])?;
        let patch = git_in(&worktree.path, &["diff", &worktree.base_commit])?;
        Ok(ReviewReport {
            worktree: worktree.clone(),
            head_commit,
            changed_files,
            diff_stat: diff_stat.trim_end().to_owned(),
            patch,
        })
    }

    /// Stage and commit all changes in the worktree so they can be reviewed
    /// and merged as one branch commit. Returns the review snapshot.
    pub fn prepare_review(
        &self,
        worktree: &Worktree,
        message: &str,
    ) -> Result<ReviewReport, WorktreeError> {
        if message.trim().is_empty() {
            return Err(WorktreeError::InvalidArgument(
                "commit message must not be empty".into(),
            ));
        }
        if !worktree.path.is_dir() {
            return Err(WorktreeError::InvalidArgument(format!(
                "worktree directory is missing: {}",
                worktree.path.display()
            )));
        }
        git_in(&worktree.path, &["add", "-A"])?;
        let staged = git_in(&worktree.path, &["status", "--porcelain"])?;
        if !staged.trim().is_empty() {
            let output = git_command()
                .args([
                    "-C",
                    &worktree.path.to_string_lossy(),
                    "commit",
                    "-m",
                    message.trim(),
                ])
                .output()?;
            if !output.status.success() {
                return Err(git_error("commit", &output));
            }
        }
        self.review(worktree)
    }

    /// Merge a prepared worktree branch into its recorded base branch.
    ///
    /// Conflicts are checked with `git merge-tree --write-tree` before the base
    /// branch is touched, so a conflict leaves the main worktree unchanged and
    /// keeps the task branch/worktree for manual resolution.
    pub fn merge(
        &self,
        worktree: &Worktree,
        options: &MergeOptions,
    ) -> Result<MergeOutcome, WorktreeError> {
        let current_branch = self.current_branch()?;
        if current_branch != worktree.base_branch {
            return Err(WorktreeError::RepoNotOnBaseBranch {
                expected: worktree.base_branch.clone(),
                actual: current_branch,
            });
        }
        self.ensure_clean()?;
        if !branch_exists(&self.root, &worktree.branch)? {
            return Err(WorktreeError::BranchNotFound(worktree.branch.clone()));
        }
        let branch_head = self.resolve_commit(&worktree.branch)?;
        if branch_head == worktree.base_commit {
            return Err(WorktreeError::InvalidArgument(
                "worktree branch has no new commit to merge".into(),
            ));
        }
        let tree = git_command()
            .args([
                "-C",
                &self.root.to_string_lossy(),
                "merge-tree",
                "--write-tree",
                &worktree.base_branch,
                &worktree.branch,
            ])
            .output()?;
        if !tree.status.success() {
            if tree.status.code() == Some(1) {
                let message = String::from_utf8_lossy(&tree.stdout).trim().to_owned();
                return Ok(MergeOutcome::Conflict {
                    message: if message.is_empty() {
                        "merge conflict".into()
                    } else {
                        message
                    },
                });
            }
            return Err(git_error("merge-tree", &tree));
        }
        let merge = git_command()
            .args([
                "-C",
                &self.root.to_string_lossy(),
                "merge",
                "--no-ff",
                "--no-edit",
                &worktree.branch,
            ])
            .output()?;
        if !merge.status.success() {
            let message = String::from_utf8_lossy(&merge.stderr).trim().to_owned();
            if message.contains("CONFLICT") || message.contains("Automatic merge failed") {
                return Ok(MergeOutcome::Conflict { message });
            }
            return Err(git_error("merge", &merge));
        }
        let commit = self.head_commit()?;
        let mut warnings = Vec::new();
        let mut worktree_removed = false;
        let mut branch_deleted = false;
        if options.remove_worktree {
            match self.remove_worktree(&worktree.path) {
                Ok(()) => worktree_removed = true,
                Err(error) => warnings.push(error.to_string()),
            }
        }
        if options.delete_branch && worktree_removed {
            match self.delete_branch(&worktree.branch) {
                Ok(()) => branch_deleted = true,
                Err(error) => warnings.push(error.to_string()),
            }
        } else if options.delete_branch && !worktree_removed {
            warnings.push("branch kept because worktree was not removed".into());
        }
        Ok(MergeOutcome::Merged {
            commit,
            worktree_removed,
            branch_deleted,
            warnings,
        })
    }

    /// Discard a worktree and its branch without touching the base branch.
    pub fn discard(&self, worktree: &Worktree) -> Result<(), WorktreeError> {
        if worktree.path.exists() {
            self.remove_worktree(&worktree.path)?;
        }
        if branch_exists(&self.root, &worktree.branch)? {
            self.delete_branch(&worktree.branch)?;
        }
        Ok(())
    }

    /// Reconstruct an existing task worktree from its branch name.
    ///
    /// `base_branch` defaults to the repository's current branch. The base
    /// commit is derived from the branch's merge-base with the base branch.
    pub fn find_worktree(
        &self,
        branch: &str,
        base_branch: Option<&str>,
    ) -> Result<Worktree, WorktreeError> {
        let path = self
            .worktree_path_for_branch(branch)?
            .ok_or_else(|| WorktreeError::BranchNotFound(branch.to_owned()))?;
        let base_branch = match base_branch {
            Some(value) if !value.trim().is_empty() => value.trim().to_owned(),
            _ => self.current_branch()?,
        };
        let base_commit = git_in(&self.root, &["merge-base", &base_branch, branch])?
            .trim()
            .to_owned();
        Ok(Worktree {
            repo_root: self.root.clone(),
            path,
            branch: branch.to_owned(),
            base_branch,
            base_commit,
        })
    }

    /// Resolve the filesystem path of the worktree checked out on `branch`.
    pub fn worktree_path_for_branch(&self, branch: &str) -> Result<Option<PathBuf>, WorktreeError> {
        let output = git_in(&self.root, &["worktree", "list", "--porcelain"])?;
        let expected = format!("branch refs/heads/{branch}");
        let mut path: Option<PathBuf> = None;
        for line in output.lines() {
            if let Some(value) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(value));
            } else if line == expected {
                return Ok(path);
            } else if line.is_empty() {
                path = None;
            }
        }
        Ok(None)
    }

    pub fn list_worktrees(&self) -> Result<Vec<PathBuf>, WorktreeError> {
        let output = git_in(&self.root, &["worktree", "list", "--porcelain"])?;
        let mut paths = Vec::new();
        for line in output.lines() {
            if let Some(path) = line.strip_prefix("worktree ") {
                paths.push(PathBuf::from(path));
            }
        }
        Ok(paths)
    }

    fn resolve_commit(&self, reference: &str) -> Result<String, WorktreeError> {
        let output = git_command()
            .args([
                "-C",
                &self.root.to_string_lossy(),
                "rev-parse",
                "--verify",
                &format!("{reference}^{{commit}}"),
            ])
            .output()?;
        if !output.status.success() {
            return Err(WorktreeError::BranchNotFound(reference.to_owned()));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    fn remove_worktree(&self, path: &Path) -> Result<(), WorktreeError> {
        let output = git_command()
            .args([
                "-C",
                &self.root.to_string_lossy(),
                "worktree",
                "remove",
                "--force",
                &path.to_string_lossy(),
            ])
            .output()?;
        if output.status.success() || !path.exists() {
            Ok(())
        } else {
            Err(git_error("worktree remove", &output))
        }
    }

    fn delete_branch(&self, branch: &str) -> Result<(), WorktreeError> {
        let output = git_command()
            .args(["-C", &self.root.to_string_lossy(), "branch", "-D", branch])
            .output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(git_error("branch delete", &output))
        }
    }
}

pub fn task_branch(task_code: &str) -> String {
    format!("{BRANCH_PREFIX}{}", task_code.trim())
}

fn safe_branch_dir(branch: &str) -> String {
    branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn validate_branch(branch: &str) -> Result<(), WorktreeError> {
    let branch = branch.trim();
    if branch.is_empty() || branch.starts_with('-') || branch.chars().any(char::is_control) {
        return Err(WorktreeError::InvalidArgument(
            "branch name is invalid".into(),
        ));
    }
    let status = git_command()
        .args(["check-ref-format", "--branch", branch])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(WorktreeError::InvalidArgument(format!(
            "branch name is invalid: {branch}"
        )));
    }
    Ok(())
}

fn branch_exists(root: &Path, branch: &str) -> Result<bool, WorktreeError> {
    let status = git_command()
        .args([
            "-C",
            &root.to_string_lossy(),
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(status.success())
}

fn parse_status(output: &str) -> Vec<ChangedFile> {
    output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (status, rest) = if line.len() >= 3 {
                (&line[..2], &line[3..])
            } else {
                (line, "")
            };
            let path = rest
                .split_once(" -> ")
                .map(|(_, new)| new)
                .unwrap_or(rest)
                .to_owned();
            ChangedFile {
                status: status.to_owned(),
                path,
            }
        })
        .collect()
}

fn git_in(root: &Path, args: &[&str]) -> Result<String, WorktreeError> {
    let output = git_command().arg("-C").arg(root).args(args).output()?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(git_error(&args.join(" "), &output))
    }
}

fn git_error(command: &str, output: &std::process::Output) -> WorktreeError {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let message = if !stderr.is_empty() { stderr } else { stdout };
    WorktreeError::Git {
        command: command.to_owned(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let output = git_command()
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}{}",
            args,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repo() -> (tempfile::TempDir, PathBuf, WorktreeRepo) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "main"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "user.name", "Test"]);
        git(&root, &["config", "core.autocrlf", "false"]);
        fs::write(root.join("note.txt"), "base\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-m", "initial"]);
        let repo = WorktreeRepo::open(&root).unwrap();
        (dir, root, repo)
    }

    #[test]
    fn create_review_merge_and_cleanup_worktree() {
        let (dir, root, repo) = repo();
        let worktrees = dir.path().join("worktrees");
        let branch = task_branch("TSK-000001.1");
        let worktree = repo.create_worktree(&worktrees, &branch, None).unwrap();
        assert!(worktree.path.is_dir());
        assert_eq!(worktree.base_branch, "main");
        assert_eq!(repo.list_worktrees().unwrap().len(), 2);

        fs::write(worktree.path.join("note.txt"), "changed\n").unwrap();
        fs::write(worktree.path.join("new.txt"), "new\n").unwrap();
        let report = repo.review(&worktree).unwrap();
        assert!(report.changed_files.iter().any(|f| f.path == "note.txt"));
        assert!(report.changed_files.iter().any(|f| f.path == "new.txt"));

        let report = repo.prepare_review(&worktree, "task work").unwrap();
        assert!(report.diff_stat.contains("note.txt"));
        assert!(report.patch.contains("+changed"));

        let outcome = repo.merge(&worktree, &MergeOptions::default()).unwrap();
        let MergeOutcome::Merged {
            worktree_removed,
            branch_deleted,
            ..
        } = outcome
        else {
            panic!("expected merge success, got {outcome:?}");
        };
        assert!(worktree_removed && branch_deleted);
        assert_eq!(
            fs::read_to_string(root.join("note.txt")).unwrap(),
            "changed\n"
        );
        assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "new\n");
        assert!(!worktree.path.exists());
        assert!(!branch_exists(&root, &branch).unwrap());
    }

    #[test]
    fn discard_removes_worktree_without_touching_base() {
        let (dir, root, repo) = repo();
        let branch = task_branch("TSK-000002");
        let worktree = repo
            .create_worktree(&dir.path().join("worktrees"), &branch, None)
            .unwrap();
        fs::write(worktree.path.join("note.txt"), "discard me\n").unwrap();
        repo.discard(&worktree).unwrap();
        assert!(!worktree.path.exists());
        assert!(!branch_exists(&root, &branch).unwrap());
        assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), "base\n");
    }

    #[test]
    fn conflict_is_detected_before_touching_base_branch() {
        let (dir, root, repo) = repo();
        let worktree = repo
            .create_worktree(&dir.path().join("worktrees"), &task_branch("TSK-3"), None)
            .unwrap();
        fs::write(worktree.path.join("note.txt"), "branch change\n").unwrap();
        repo.prepare_review(&worktree, "branch change").unwrap();

        fs::write(root.join("note.txt"), "main change\n").unwrap();
        git(&root, &["add", "note.txt"]);
        git(&root, &["commit", "-m", "main change"]);

        let outcome = repo.merge(&worktree, &MergeOptions::default()).unwrap();
        assert!(matches!(outcome, MergeOutcome::Conflict { .. }));
        assert_eq!(
            fs::read_to_string(root.join("note.txt")).unwrap(),
            "main change\n"
        );
        assert!(worktree.path.exists());
        assert!(branch_exists(&root, &worktree.branch).unwrap());
    }

    #[test]
    fn rejects_dirty_repo_and_existing_branch() {
        let (dir, root, repo) = repo();
        fs::write(root.join("dirty.txt"), "x").unwrap();
        assert!(matches!(
            repo.create_worktree(&dir.path().join("worktrees"), &task_branch("TSK-4"), None),
            Err(WorktreeError::DirtyRepository(_))
        ));
        fs::remove_file(root.join("dirty.txt")).unwrap();
        let worktree = repo
            .create_worktree(&dir.path().join("worktrees"), &task_branch("TSK-5"), None)
            .unwrap();
        let error = repo
            .create_worktree(&dir.path().join("worktrees"), &task_branch("TSK-5"), None)
            .unwrap_err();
        assert!(matches!(error, WorktreeError::BranchExists(_)));
        repo.discard(&worktree).unwrap();
    }

    #[test]
    fn parses_porcelain_status_and_renames() {
        let files = parse_status(" M note.txt\n?? new.txt\nR  old.txt -> newname.txt\n");
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].path, "note.txt");
        assert_eq!(files[1].status, "??");
        assert_eq!(files[2].path, "newname.txt");
    }

    #[test]
    fn working_diff_shows_modified_added_deleted_and_untracked_files() {
        let (_dir, root, repo) = repo();
        fs::write(root.join("removed.txt"), "remove\n").unwrap();
        git(&root, &["add", "removed.txt"]);
        git(&root, &["commit", "-m", "add removed"]);
        fs::remove_file(root.join("removed.txt")).unwrap();
        fs::write(root.join("note.txt"), "base\nchanged\n").unwrap();
        fs::write(root.join("added.txt"), "added\n").unwrap();
        git(&root, &["add", "added.txt"]);
        fs::write(root.join("untracked.txt"), "line one\nline two\n").unwrap();
        let diff = repo.working_diff().unwrap();
        assert_eq!(diff.branch, "main");
        assert_eq!(diff.files.len(), 4);
        let file = |path: &str| {
            diff.files
                .iter()
                .find(|file| file.path == path)
                .unwrap_or_else(|| panic!("missing {path}"))
        };
        assert!(file("note.txt").status.contains('M'));
        assert!(file("note.txt").patch.contains("+changed"));
        assert!(file("note.txt").additions >= 1);
        assert!(file("removed.txt").status.contains('D'));
        assert!(file("removed.txt").patch.contains("-remove"));
        assert!(file("added.txt").status.contains('A'));
        assert!(file("untracked.txt").status == "??");
        assert_eq!(file("untracked.txt").additions, 2);
        assert!(file("untracked.txt").patch.contains("+line two"));
    }
}
