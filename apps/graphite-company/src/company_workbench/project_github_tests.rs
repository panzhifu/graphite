use super::*;

use std::path::Path;
use std::process::Command;
use std::sync::Mutex;

use pg_github::{CreatePullRequestRequest, GitHubError, MergeMethod, PullRequest, ReviewAction};

struct FakeGitHub {
    fork: GitHubRepo,
    forked: Mutex<Vec<String>>,
    cloned: Mutex<Vec<String>>,
}

impl FakeGitHub {
    fn new(fork: &str) -> Self {
        Self {
            fork: GitHubRepo::parse(fork).unwrap(),
            forked: Mutex::new(Vec::new()),
            cloned: Mutex::new(Vec::new()),
        }
    }
}

impl GitHubOps for FakeGitHub {
    fn view_pull_request(
        &self,
        _repository: &GitHubRepo,
        _reference: &str,
    ) -> Result<PullRequest, GitHubError> {
        Err(GitHubError::Io("view not used".into()))
    }

    fn create_pull_request(
        &self,
        _request: &CreatePullRequestRequest,
    ) -> Result<PullRequest, GitHubError> {
        Err(GitHubError::Io("create not used".into()))
    }

    fn merge_pull_request(
        &self,
        _repository: &GitHubRepo,
        _number: u64,
        _method: MergeMethod,
    ) -> Result<(), GitHubError> {
        Err(GitHubError::Io("merge not used".into()))
    }

    fn review_pull_request(
        &self,
        _repository: &GitHubRepo,
        _number: u64,
        _action: ReviewAction,
        _body: Option<&str>,
    ) -> Result<(), GitHubError> {
        Err(GitHubError::Io("review not used".into()))
    }

    fn comment_pull_request(
        &self,
        _repository: &GitHubRepo,
        _number: u64,
        _body: &str,
    ) -> Result<(), GitHubError> {
        Err(GitHubError::Io("comment not used".into()))
    }

    fn close_pull_request(
        &self,
        _repository: &GitHubRepo,
        _number: u64,
    ) -> Result<(), GitHubError> {
        Err(GitHubError::Io("close not used".into()))
    }

    fn fork_repository(&self, repository: &GitHubRepo) -> Result<GitHubRepo, GitHubError> {
        self.forked.lock().unwrap().push(repository.full_name());
        Ok(self.fork.clone())
    }

    fn clone_repository(&self, repository: &GitHubRepo, path: &Path) -> Result<(), GitHubError> {
        self.cloned.lock().unwrap().push(repository.full_name());
        std::fs::create_dir_all(path).map_err(|error| GitHubError::Io(error.to_string()))?;
        run_git(path, &["init", "-b", "main"]);
        run_git(path, &["config", "user.email", "test@example.com"]);
        run_git(path, &["config", "user.name", "Test"]);
        std::fs::write(path.join("README.md"), "cloned\n").unwrap();
        run_git(path, &["add", "."]);
        run_git(path, &["commit", "-m", "initial"]);
        run_git(
            path,
            &[
                "remote",
                "add",
                "origin",
                &format!("https://github.com/{repository}.git"),
            ],
        );
        Ok(())
    }
}

fn run_git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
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

#[test]
fn fork_clone_registers_project_and_sets_upstream_remote() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let root = dir.path().join("projects").join("project");
    let github = FakeGitHub::new("me/project");
    let cloned = clone_project_with(
        &config,
        &github,
        &CloneProjectInput {
            repository: "https://github.com/owner/project",
            root_path: root.to_string_lossy().as_ref(),
            fork: true,
            name: Some("Forked Project"),
            description: Some("third-party fork"),
            default_branch: None,
            priority: Priority::High,
        },
    )
    .unwrap();
    assert_eq!(cloned.project.name, "Forked Project");
    assert_eq!(cloned.project.default_branch, "main");
    assert_eq!(cloned.project.description, "third-party fork");
    assert_eq!(cloned.project.priority, Priority::High);
    assert_eq!(cloned.repository.full_name(), "owner/project");
    assert_eq!(cloned.target_repository.full_name(), "me/project");
    assert!(cloned.fork);
    assert_eq!(*github.forked.lock().unwrap(), vec!["owner/project"]);
    assert_eq!(*github.cloned.lock().unwrap(), vec!["me/project"]);
    let repo = WorktreeRepo::open(&root).unwrap();
    let remotes = repo.remotes().unwrap();
    let origin = remotes
        .iter()
        .find(|remote| remote.name == "origin")
        .unwrap();
    assert_eq!(origin.url, "https://github.com/me/project.git");
    let upstream = remotes
        .iter()
        .find(|remote| remote.name == "upstream")
        .unwrap();
    assert_eq!(upstream.url, "https://github.com/owner/project.git");
}

#[test]
fn non_fork_clone_rejects_non_empty_destination() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("existing.txt"), "x").unwrap();
    let github = FakeGitHub::new("me/project");
    let error = clone_project_with(
        &config,
        &github,
        &CloneProjectInput {
            repository: "owner/project",
            root_path: root.to_string_lossy().as_ref(),
            fork: false,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(error.message.contains("为空"), "{error}");
    assert!(github.cloned.lock().unwrap().is_empty());

    let fresh = dir.path().join("fresh");
    let cloned = clone_project_with(
        &config,
        &github,
        &CloneProjectInput {
            repository: "owner/project",
            root_path: fresh.to_string_lossy().as_ref(),
            fork: false,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(cloned.project.default_branch, "main");
    assert!(!cloned.fork);
    assert_eq!(*github.cloned.lock().unwrap(), vec!["owner/project"]);
    let repo = WorktreeRepo::open(&fresh).unwrap();
    assert!(
        repo.remotes()
            .unwrap()
            .iter()
            .all(|remote| remote.name != "upstream")
    );
}
