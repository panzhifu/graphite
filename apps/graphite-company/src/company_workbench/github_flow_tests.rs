use super::*;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use graphite_company_model::{MemoryCanvasResolver, Priority};
use pg_employee::directory::compat::DirectoryCompany;
use pg_github::{CheckSummary, GitHubError, GitHubRepo};
use tempfile::TempDir;

use crate::company_workbench::canvas_task_repository::CanvasTaskRepository;
use crate::company_workbench::ledger::TaskLedger;
use crate::company_workbench::model::{EmployeeId, ReviewerKind, TaskPullRequestState, TaskStatus};
use crate::company_workbench::task::Task;

#[derive(Default)]
struct FakeGitHub {
    views: Mutex<VecDeque<Result<pg_github::PullRequest, GitHubError>>>,
    creates: Mutex<VecDeque<Result<pg_github::PullRequest, GitHubError>>>,
    events: Mutex<Vec<String>>,
    create_requests: Mutex<Vec<CreatePullRequestRequest>>,
    fail_request_changes: Mutex<bool>,
}

impl FakeGitHub {
    fn push_view(&self, value: pg_github::PullRequest) {
        self.views.lock().unwrap().push_back(Ok(value));
    }

    fn push_create(&self, value: pg_github::PullRequest) {
        self.creates.lock().unwrap().push_back(Ok(value));
    }

    fn fail_request_changes(&self) {
        *self.fail_request_changes.lock().unwrap() = true;
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    fn requests(&self) -> Vec<CreatePullRequestRequest> {
        self.create_requests.lock().unwrap().clone()
    }

    fn record(&self, event: impl Into<String>) {
        self.events.lock().unwrap().push(event.into());
    }
}

impl GitHubOps for FakeGitHub {
    fn view_pull_request(
        &self,
        _repository: &GitHubRepo,
        reference: &str,
    ) -> Result<pg_github::PullRequest, GitHubError> {
        self.record(format!("view:{reference}"));
        self.views
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(GitHubError::Io("missing fake view".into())))
    }

    fn create_pull_request(
        &self,
        request: &CreatePullRequestRequest,
    ) -> Result<pg_github::PullRequest, GitHubError> {
        self.record("create");
        self.create_requests.lock().unwrap().push(request.clone());
        self.creates
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(GitHubError::Io("missing fake create".into())))
    }

    fn merge_pull_request(
        &self,
        _repository: &GitHubRepo,
        number: u64,
        _method: MergeMethod,
    ) -> Result<(), GitHubError> {
        self.record(format!("merge:{number}"));
        Ok(())
    }

    fn review_pull_request(
        &self,
        _repository: &GitHubRepo,
        number: u64,
        action: ReviewAction,
        body: Option<&str>,
    ) -> Result<(), GitHubError> {
        self.record(format!("review:{number}:{action:?}:{}", body.unwrap_or("")));
        if *self.fail_request_changes.lock().unwrap() && action == ReviewAction::RequestChanges {
            return Err(GitHubError::Command {
                command: "gh pr review".into(),
                message: "Can not request changes on your own pull request".into(),
            });
        }
        Ok(())
    }

    fn comment_pull_request(
        &self,
        _repository: &GitHubRepo,
        number: u64,
        body: &str,
    ) -> Result<(), GitHubError> {
        self.record(format!("comment:{number}:{body}"));
        Ok(())
    }

    fn close_pull_request(&self, _repository: &GitHubRepo, number: u64) -> Result<(), GitHubError> {
        self.record(format!("close:{number}"));
        Ok(())
    }

    fn fork_repository(&self, _repository: &GitHubRepo) -> Result<GitHubRepo, GitHubError> {
        Err(GitHubError::Io("fork not used".into()))
    }

    fn clone_repository(&self, _repository: &GitHubRepo, _path: &Path) -> Result<(), GitHubError> {
        Err(GitHubError::Io("clone not used".into()))
    }
}

struct RepoFixture {
    _dir: TempDir,
    root: PathBuf,
    bare: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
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

fn repo_fixture(origin_url: &str, upstream_url: Option<&str>) -> RepoFixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let bare = dir.path().join("remote.git");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare"]);
    git(&root, &["init", "-b", "main"]);
    git(&root, &["config", "user.email", "test@example.com"]);
    git(&root, &["config", "user.name", "Test"]);
    git(&root, &["config", "core.autocrlf", "false"]);
    std::fs::write(root.join("file.txt"), "base\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "initial"]);
    git(&root, &["remote", "add", "origin", origin_url]);
    git(
        &root,
        &[
            "config",
            &format!("url.{}.insteadOf", bare.display()),
            origin_url,
        ],
    );
    if let Some(upstream) = upstream_url {
        git(&root, &["remote", "add", "upstream", upstream]);
    }
    RepoFixture {
        _dir: dir,
        root,
        bare,
    }
}

fn prepare_task(
    config_root: &Path,
    repo_root: &Path,
    awaiting_review: bool,
) -> (TaskId, TaskLedger<CanvasTaskRepository>) {
    let company = DirectoryCompany::open_at(config_root).unwrap();
    let project_id = company
        .add_project(
            "demo",
            repo_root.to_string_lossy().as_ref(),
            "main",
            "test project",
            Priority::Normal,
        )
        .unwrap();
    let data_dir = config_root.join("agent-company");
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut ledger = TaskLedger::new(
        CanvasTaskRepository::open(data_dir.join("company_tasks.graphite")).unwrap(),
    );
    let task = Task::new("Implement PR flow", None, None, Vec::new())
        .unwrap()
        .with_project(Some(project_id));
    let created = ledger.create(task).unwrap();
    ledger.mark_ready(created.id()).unwrap();
    if awaiting_review {
        let resolver = MemoryCanvasResolver::new();
        ledger.start(created.id(), &resolver).unwrap();
        ledger.propose_completion(created.id(), &resolver).unwrap();
    }
    (created.id(), ledger)
}

fn pull_request(
    repository: &str,
    number: u64,
    state: PullRequestState,
    head_ref: &str,
    head_owner: Option<&str>,
) -> pg_github::PullRequest {
    pg_github::PullRequest {
        repository: GitHubRepo::parse(repository).unwrap(),
        number,
        url: format!("https://github.com/{repository}/pull/{number}"),
        title: "Task PR".into(),
        state,
        draft: false,
        head_ref: head_ref.into(),
        base_ref: "main".into(),
        head_sha: "abc123".into(),
        head_repository: head_owner.map(|owner| {
            GitHubRepo::new(owner, repository.split('/').nth(1).unwrap_or("project")).unwrap()
        }),
        merge_commit: (state == PullRequestState::Merged).then(|| "merge123".into()),
        merged_at: None,
        mergeable: Some("MERGEABLE".into()),
        review_decision: None,
        checks: CheckSummary::default(),
        commit_count: 1,
        updated_at: None,
    }
}

fn god_auth() -> ReviewAuthorization {
    ReviewAuthorization::mint(EmployeeId::god(), ReviewerKind::God, None)
}

fn link_open_pr(
    ledger: &mut TaskLedger<CanvasTaskRepository>,
    task_id: TaskId,
    branch: &str,
) -> TaskPullRequest {
    let link = TaskPullRequest::from_snapshot(
        &pull_request("owner/project", 7, PullRequestState::Open, branch, None),
        1,
    );
    ledger.link_pull_request(task_id, link.clone()).unwrap();
    link
}

#[test]
fn create_pull_request_commits_pushes_and_links_snapshot() {
    let fixture = repo_fixture("https://github.com/owner/project.git", None);
    let config = fixture._dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (task_id, ledger) = prepare_task(&config, &fixture.root, false);
    let task = ledger.get(task_id).unwrap();
    let branch = crate::company_workbench::task_project::branch_for_task(&task);
    let worktree = crate::company_workbench::task_project::ensure_worktree(&config, &task).unwrap();
    std::fs::write(worktree.path.join("file.txt"), "changed\n").unwrap();

    let github = FakeGitHub::default();
    github.push_create(pull_request(
        "owner/project",
        7,
        PullRequestState::Open,
        &branch,
        Some("owner"),
    ));
    let updated = create_pull_request_with(
        &config,
        &github,
        task_id,
        &CreatePullRequestInput {
            title: Some("Add PR"),
            body: Some("Body"),
            commit_message: Some("task commit"),
            base_ref: None,
            draft: true,
        },
    )
    .unwrap();
    assert_eq!(updated.pull_request().unwrap().number, 7);
    assert_eq!(updated.pull_request().unwrap().repository, "owner/project");
    assert_eq!(updated.status(), TaskStatus::Ready);
    let requests = github.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].repository.full_name(), "owner/project");
    assert_eq!(requests[0].head_repository.full_name(), "owner/project");
    assert_eq!(requests[0].head_ref, branch);
    assert_eq!(requests[0].base_ref, "main");
    assert_eq!(requests[0].title, "Add PR");
    assert_eq!(requests[0].body, "Body");
    assert!(requests[0].draft);
    let remote_head = Command::new("git")
        .args([
            "-C",
            fixture.bare.to_string_lossy().as_ref(),
            "rev-parse",
            &format!("refs/heads/{branch}"),
        ])
        .output()
        .unwrap();
    assert!(remote_head.status.success());
    let local_head = Command::new("git")
        .args([
            "-C",
            worktree.path.to_string_lossy().as_ref(),
            "rev-parse",
            "HEAD",
        ])
        .output()
        .unwrap();
    assert_eq!(remote_head.stdout, local_head.stdout);
}

#[test]
fn create_pull_request_targets_upstream_for_fork() {
    let fixture = repo_fixture(
        "https://github.com/me/project.git",
        Some("https://github.com/upstream/project.git"),
    );
    let config = fixture._dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (task_id, ledger) = prepare_task(&config, &fixture.root, false);
    let task = ledger.get(task_id).unwrap();
    let branch = crate::company_workbench::task_project::branch_for_task(&task);
    let worktree = crate::company_workbench::task_project::ensure_worktree(&config, &task).unwrap();
    std::fs::write(worktree.path.join("file.txt"), "fork change\n").unwrap();

    let github = FakeGitHub::default();
    github.push_create(pull_request(
        "upstream/project",
        8,
        PullRequestState::Open,
        &branch,
        Some("me"),
    ));
    let updated = create_pull_request_with(
        &config,
        &github,
        task_id,
        &CreatePullRequestInput::default(),
    )
    .unwrap();
    assert_eq!(
        updated.pull_request().unwrap().repository,
        "upstream/project"
    );
    let requests = github.requests();
    assert_eq!(requests[0].repository.full_name(), "upstream/project");
    assert_eq!(requests[0].head_repository.full_name(), "me/project");
    assert_eq!(requests[0].base_ref, "main");
}

#[test]
fn sync_merged_pull_request_completes_task() {
    let fixture = repo_fixture("https://github.com/owner/project.git", None);
    let config = fixture._dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (task_id, mut ledger) = prepare_task(&config, &fixture.root, true);
    let task = ledger.get(task_id).unwrap();
    let branch = crate::company_workbench::task_project::branch_for_task(&task);
    link_open_pr(&mut ledger, task_id, &branch);
    let github = FakeGitHub::default();
    github.push_view(pull_request(
        "owner/project",
        7,
        PullRequestState::Merged,
        &branch,
        None,
    ));
    let updated = sync_pull_request_with(&config, &github, task_id).unwrap();
    assert_eq!(updated.status(), TaskStatus::Completed);
    let link = updated.pull_request().unwrap();
    assert_eq!(link.state, TaskPullRequestState::Merged);
    assert_eq!(link.merge_commit.as_deref(), Some("merge123"));
    let last = updated.events().last().unwrap();
    assert_eq!(last.actor_id.as_deref(), Some("github"));
    assert!(last.note.as_deref().unwrap().contains("PR #7"));
    assert_eq!(github.events(), vec!["view:7".to_owned()]);
}

#[test]
fn accepted_review_merges_pull_request_then_completes_task() {
    let fixture = repo_fixture("https://github.com/owner/project.git", None);
    let config = fixture._dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (task_id, mut ledger) = prepare_task(&config, &fixture.root, true);
    let task = ledger.get(task_id).unwrap();
    let branch = crate::company_workbench::task_project::branch_for_task(&task);
    link_open_pr(&mut ledger, task_id, &branch);
    let github = FakeGitHub::default();
    github.push_view(pull_request(
        "owner/project",
        7,
        PullRequestState::Open,
        &branch,
        None,
    ));
    github.push_view(pull_request(
        "owner/project",
        7,
        PullRequestState::Merged,
        &branch,
        None,
    ));
    let resolver = MemoryCanvasResolver::new();
    let updated = review_task_with(
        &config,
        &github,
        task_id,
        &god_auth(),
        ReviewOutcome::Accepted,
        Some("looks good".into()),
        &resolver,
    )
    .unwrap();
    assert_eq!(updated.status(), TaskStatus::Completed);
    assert_eq!(
        updated.pull_request().unwrap().state,
        TaskPullRequestState::Merged
    );
    assert_eq!(updated.review_history().len(), 1);
    assert_eq!(
        github.events(),
        vec![
            "view:7".to_owned(),
            "merge:7".to_owned(),
            "view:7".to_owned()
        ]
    );
}

#[test]
fn request_changes_falls_back_to_comment_for_own_pull_request() {
    let fixture = repo_fixture("https://github.com/owner/project.git", None);
    let config = fixture._dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (task_id, mut ledger) = prepare_task(&config, &fixture.root, true);
    let task = ledger.get(task_id).unwrap();
    let branch = crate::company_workbench::task_project::branch_for_task(&task);
    link_open_pr(&mut ledger, task_id, &branch);
    let github = FakeGitHub::default();
    github.fail_request_changes();
    github.push_view(pull_request(
        "owner/project",
        7,
        PullRequestState::Open,
        &branch,
        None,
    ));
    github.push_view(pull_request(
        "owner/project",
        7,
        PullRequestState::Open,
        &branch,
        None,
    ));
    let resolver = MemoryCanvasResolver::new();
    let updated = review_task_with(
        &config,
        &github,
        task_id,
        &god_auth(),
        ReviewOutcome::ChangesRequested,
        Some("fix it".into()),
        &resolver,
    )
    .unwrap();
    assert_eq!(updated.status(), TaskStatus::InProgress);
    let events = github.events();
    assert_eq!(events.len(), 4);
    assert_eq!(events[0], "view:7");
    assert!(events[1].starts_with("review:7:RequestChanges:"));
    assert_eq!(events[2], "comment:7:请求修改：fix it");
    assert_eq!(events[3], "view:7");
}

#[test]
fn cancel_task_closes_open_pull_request() {
    let fixture = repo_fixture("https://github.com/owner/project.git", None);
    let config = fixture._dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (task_id, mut ledger) = prepare_task(&config, &fixture.root, true);
    let task = ledger.get(task_id).unwrap();
    let branch = crate::company_workbench::task_project::branch_for_task(&task);
    link_open_pr(&mut ledger, task_id, &branch);
    let github = FakeGitHub::default();
    github.push_view(pull_request(
        "owner/project",
        7,
        PullRequestState::Open,
        &branch,
        None,
    ));
    github.push_view(pull_request(
        "owner/project",
        7,
        PullRequestState::Closed,
        &branch,
        None,
    ));
    let updated = cancel_task_with(&config, &github, task_id, "不再需要").unwrap();
    assert_eq!(updated.status(), TaskStatus::Cancelled);
    assert_eq!(
        updated.pull_request().unwrap().state,
        TaskPullRequestState::Closed
    );
    assert_eq!(
        github.events(),
        vec![
            "view:7".to_owned(),
            "close:7".to_owned(),
            "view:7".to_owned()
        ]
    );
}

#[test]
fn link_pull_request_requires_matching_head_branch() {
    let fixture = repo_fixture("https://github.com/owner/project.git", None);
    let config = fixture._dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    let (task_id, ledger) = prepare_task(&config, &fixture.root, false);
    let task = ledger.get(task_id).unwrap();
    let branch = crate::company_workbench::task_project::branch_for_task(&task);
    let github = FakeGitHub::default();
    github.push_view(pull_request(
        "owner/project",
        7,
        PullRequestState::Open,
        "other-branch",
        None,
    ));
    let error = link_pull_request_with(&config, &github, task_id, "7").unwrap_err();
    assert!(error.message.contains("不一致"), "{error}");
    github.push_view(pull_request(
        "owner/project",
        9,
        PullRequestState::Open,
        &branch,
        None,
    ));
    let updated = link_pull_request_with(
        &config,
        &github,
        task_id,
        "https://github.com/owner/project/pull/9",
    )
    .unwrap();
    assert_eq!(updated.pull_request().unwrap().number, 9);
}
