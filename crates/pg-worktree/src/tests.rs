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
fn remotes_push_branch_and_commits_ahead_use_local_remote() {
    let (dir, root, repo) = repo();
    let bare = dir.path().join("remote.git");
    fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare"]);
    git(
        &root,
        &["remote", "add", "origin", bare.to_string_lossy().as_ref()],
    );
    let remotes = repo.remotes().unwrap();
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].name, "origin");
    assert_eq!(remotes[0].url, bare.to_string_lossy());
    repo.ensure_remote("origin", "/ignored").unwrap();
    repo.ensure_remote("upstream", "/tmp/upstream").unwrap();
    assert!(repo.remotes().unwrap().iter().any(|r| r.name == "upstream"));

    let worktree = repo
        .create_worktree(&dir.path().join("worktrees"), &task_branch("PR-1"), None)
        .unwrap();
    assert_eq!(repo.commits_ahead(&worktree).unwrap(), 0);
    fs::write(worktree.path.join("note.txt"), "pr change\n").unwrap();
    let report = repo.prepare_review(&worktree, "pr change").unwrap();
    assert_eq!(repo.commits_ahead(&worktree).unwrap(), 1);
    repo.push_branch(&worktree, "origin").unwrap();
    let remote_head = git_in(
        &bare,
        &["rev-parse", &format!("refs/heads/{}", worktree.branch)],
    )
    .unwrap();
    assert_eq!(remote_head.trim(), report.head_commit);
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
