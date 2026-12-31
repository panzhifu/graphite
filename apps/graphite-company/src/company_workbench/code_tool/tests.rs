use super::workspace::{atomic_write, collect_search_files, safe_relative};
use crate::company_workbench::company_tools::{
    CompanyProfile, CompanyRuntime, CompanyToolRegistry,
};
use crate::company_workbench::permission_policy::PermissionAccess;
use crate::company_workbench::permission_tool::CompanyPermissionContext;
use graphite_company_model::Priority;
use pg_agent_core::{AgentResult, CancellationToken};
use pg_tool_runtime::ToolCall;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
}

struct Fixture {
    _config: tempfile::TempDir,
    _holder: tempfile::TempDir,
    repo: String,
    worktree: String,
    registry: Arc<CompanyToolRegistry>,
    profile: CompanyProfile,
    access: PermissionAccess,
    context: CompanyPermissionContext,
    session: String,
}

fn fixture() -> Fixture {
    let config = tempfile::tempdir().unwrap();
    let holder = tempfile::tempdir().unwrap();
    let repo = holder.path().join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    fs::write(repo.join("file.txt"), "line1\nline2\nline3\n").unwrap();
    fs::write(repo.join("data.txt"), "alpha1\nbeta2\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);
    let repo_str = repo.to_string_lossy().into_owned();
    let worktree_path = holder.path().join("wt");
    let worktree_str = worktree_path.to_string_lossy().into_owned();
    git(
        &repo,
        &["worktree", "add", "-b", "company/TSK-1", &worktree_str],
    );
    pg_employee::directory::compat::DirectoryCompany::open_at(config.path())
        .unwrap()
        .add_project("demo", &repo_str, "", "", Priority::Normal)
        .unwrap();
    let CompanyRuntime {
        profile,
        access,
        context,
        registry,
        ..
    } = CompanyRuntime::open_at(config.path(), "GH-0001").unwrap();
    let worktree = worktree_path
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let repo = repo.canonicalize().unwrap().to_string_lossy().into_owned();
    let session = format!("test-session-{worktree}");
    Fixture {
        _config: config,
        _holder: holder,
        repo,
        worktree,
        registry,
        profile,
        access,
        context,
        session,
    }
}

impl Fixture {
    fn call(&mut self, tool: &str, args: Value) -> AgentResult<String> {
        let token = CancellationToken::default();
        let call = ToolCall::new(&self.session, "call", &token);
        let registry = self.registry.clone();
        registry.execute(
            self.profile,
            &self.access,
            tool,
            &mut self.context,
            &call,
            &args,
        )
    }

    fn ok(&mut self, tool: &str, args: Value) -> Value {
        let output = self.call(tool, args).unwrap();
        serde_json::from_str(&output).unwrap()
    }

    fn file(&self, relative: &str) -> std::path::PathBuf {
        Path::new(&self.worktree).join(relative)
    }

    fn read(&mut self, relative: &str) {
        self.ok(
            "developer.file.read",
            json!({"workspace": self.worktree, "path": relative}),
        );
    }
}

#[test]
fn file_read_content_uses_real_tabs_and_newlines() {
    let mut fixture = fixture();
    let value = fixture.ok(
        "developer.file.read",
        json!({"workspace": fixture.worktree, "path": "file.txt"}),
    );
    let content = value["content"].as_str().unwrap();
    assert_eq!(content, "1\tline1\n2\tline2\n3\tline3\n");
    assert!(!content.contains("\\n") && !content.contains("\\t"));
}

#[test]
fn file_read_supports_offset_limit_ledger_and_change_detection() {
    let mut fixture = fixture();
    let long_text: String = (1..=1500)
        .map(|index| format!("line-{index:04} {}\n", "x".repeat(240)))
        .collect();
    assert!(long_text.len() > 256 * 1024);
    fs::write(fixture.file("large.txt"), &long_text).unwrap();

    let first = fixture.ok(
        "developer.file.read",
        json!({
            "workspace": fixture.worktree,
            "path": "large.txt",
            "offset": 1,
            "limit": 5,
            "reason": "inspect header"
        }),
    );
    assert_eq!(first["total_lines"], 1500);
    assert_eq!(first["start_line"], 1);
    assert_eq!(first["end_line"], 5);
    assert_eq!(first["truncated"], true);
    assert_eq!(first["next_offset"], 6);
    assert_eq!(first["already_read"], false);
    assert_eq!(first["reason"], "inspect header");
    assert_eq!(first["file_hash"].as_str().unwrap().len(), 64);
    assert_eq!(first["read_ranges"], json!(["1-5"]));
    assert!(first["content"].as_str().unwrap().contains("1\tline-0001"));
    assert!(!first["content"].as_str().unwrap().contains("6\tline-0006"));

    let second = fixture.ok(
        "developer.file.read",
        json!({
            "workspace": fixture.worktree,
            "path": "large.txt",
            "offset": 6,
            "limit": 5
        }),
    );
    assert_eq!(second["start_line"], 6);
    assert_eq!(second["end_line"], 10);
    assert_eq!(second["already_read"], false);
    assert_eq!(second["read_ranges"], json!(["1-10"]));
    assert_eq!(second["file_hash"], first["file_hash"]);

    let repeated = fixture.ok(
        "developer.file.read",
        json!({
            "workspace": fixture.worktree,
            "path": "large.txt",
            "offset": 1,
            "limit": 5
        }),
    );
    assert_eq!(repeated["already_read"], true);
    assert_eq!(repeated["read_ranges"], json!(["1-10"]));

    let changed_hash = repeated["file_hash"].as_str().unwrap();
    fs::write(
        fixture.file("large.txt"),
        format!("{long_text}appended line\n"),
    )
    .unwrap();
    let after_change = fixture.ok(
        "developer.file.read",
        json!({
            "workspace": fixture.worktree,
            "path": "large.txt",
            "offset": 1,
            "limit": 5
        }),
    );
    assert_eq!(after_change["already_read"], false);
    assert_ne!(after_change["file_hash"], changed_hash);
    assert_eq!(after_change["total_lines"], 1501);
    assert_eq!(after_change["read_ranges"], json!(["1-5"]));
}

#[test]
fn file_read_truncates_long_lines_and_reports_empty_files() {
    let mut fixture = fixture();
    fs::write(
        fixture.file("long-line.txt"),
        format!("{}\n", "y".repeat(2500)),
    )
    .unwrap();
    let long = fixture.ok(
        "developer.file.read",
        json!({"workspace": fixture.worktree, "path": "long-line.txt"}),
    );
    let content = long["content"].as_str().unwrap();
    assert!(content.contains("line truncated to 2000 chars"));
    assert!(content.chars().count() < 2300);

    fs::write(fixture.file("empty.txt"), "").unwrap();
    let empty = fixture.ok(
        "developer.file.read",
        json!({"workspace": fixture.worktree, "path": "empty.txt"}),
    );
    assert_eq!(empty["total_lines"], 0);
    assert_eq!(empty["content"], "");
    assert_eq!(empty["truncated"], false);
}

#[test]
fn relative_paths_reject_parent_and_absolute() {
    assert!(safe_relative("../secret").is_err());
    assert!(safe_relative("/etc/passwd").is_err());
    assert!(safe_relative("src/lib.rs").is_ok());
}

#[test]
fn walk_collects_nested_files_and_skips_target() {
    let dir = std::env::temp_dir().join(format!(
        "graphite-code-tool-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("target")).unwrap();
    fs::write(dir.join("src/lib.rs"), "hello").unwrap();
    fs::write(dir.join("target/out"), "skip").unwrap();
    let files = collect_search_files(&dir, 100);
    let names: Vec<String> = files
        .iter()
        .map(|path| {
            path.strip_prefix(&dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(names, vec!["src/lib.rs"]);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn atomic_write_replaces_existing_file() {
    let dir = std::env::temp_dir().join(format!(
        "graphite-code-write-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.txt");
    fs::write(&path, "old").unwrap();
    atomic_write(&path, b"new").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn edits_require_read_and_detect_stale_versions() {
    let mut fixture = fixture();
    let workspace = fixture.worktree.clone();
    let unread = fixture.call(
        "developer.file.edit",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "old_text": "line2",
            "new_text": "changed"
        }),
    );
    assert!(
        unread.unwrap_err().to_string().contains("FS_NOT_OBSERVED"),
        "edit before read must be rejected"
    );
    fixture.read("file.txt");
    fixture.ok(
        "developer.file.edit",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "old_text": "line2",
            "new_text": "changed"
        }),
    );
    assert_eq!(
        fs::read_to_string(fixture.file("file.txt")).unwrap(),
        "line1\nchanged\nline3\n"
    );
    fixture.ok(
        "developer.file.edit",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "old_text": "line3",
            "new_text": "again"
        }),
    );
    fs::write(fixture.file("file.txt"), "external\n").unwrap();
    let stale = fixture.call(
        "developer.file.edit",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "old_text": "external",
            "new_text": "nope"
        }),
    );
    assert!(
        stale.unwrap_err().to_string().contains("FS_STALE_VERSION"),
        "externally modified file must be stale"
    );
}

#[test]
fn writes_create_and_require_read_before_overwrite() {
    let mut fixture = fixture();
    let workspace = fixture.worktree.clone();
    let created = fixture.ok(
        "developer.file.write",
        json!({
            "workspace": workspace,
            "path": "new/created.txt",
            "content": "hello\n"
        }),
    );
    assert_eq!(created["created"], true);
    assert_eq!(
        fs::read_to_string(fixture.file("new/created.txt")).unwrap(),
        "hello\n"
    );
    let blind = fixture.call(
        "developer.file.write",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "content": "replaced\n",
            "overwrite": true
        }),
    );
    assert!(
        blind.unwrap_err().to_string().contains("FS_NOT_OBSERVED"),
        "overwrite without read must be rejected"
    );
    fixture.read("file.txt");
    let no_flag = fixture.call(
        "developer.file.write",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "content": "replaced\n"
        }),
    );
    assert!(no_flag.unwrap_err().to_string().contains("overwrite=true"));
    let replaced = fixture.ok(
        "developer.file.write",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "content": "replaced\n",
            "overwrite": true
        }),
    );
    assert_eq!(replaced["created"], false);
    assert_eq!(
        fs::read_to_string(fixture.file("file.txt")).unwrap(),
        "replaced\n"
    );
    let root = fixture.ok(
        "developer.file.write",
        json!({
            "workspace": fixture.repo,
            "path": "root.txt",
            "content": "written at project root"
        }),
    );
    assert_eq!(root["created"], true);
    assert_eq!(
        fs::read_to_string(Path::new(&fixture.repo).join("root.txt")).unwrap(),
        "written at project root"
    );
    fixture.ok(
        "developer.apply_patch",
        json!({
            "workspace": fixture.repo,
            "patch": "*** Begin Patch\n*** Add File: notes.md\n+# Notes\n+root patch\n*** End Patch"
        }),
    );
    assert_eq!(
        fs::read_to_string(Path::new(&fixture.repo).join("notes.md")).unwrap(),
        "# Notes\nroot patch\n"
    );
}

#[test]
fn search_supports_regex_literal_context_and_spill() {
    let mut fixture = fixture();
    let workspace = fixture.worktree.clone();
    fs::create_dir_all(fixture.file("src")).unwrap();
    fs::write(fixture.file("src/lib.rs"), "fn Alpha() {}\ndot.line\n").unwrap();
    let regex = fixture.ok(
        "developer.code.search",
        json!({"workspace": workspace, "pattern": "(alpha|beta)\\d", "ignore_case": true}),
    );
    let matches = regex["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 2);
    assert!(matches.iter().any(|entry| entry["path"] == "data.txt"));
    assert_eq!(regex["truncated"], false);
    assert!(regex["full_results_path"].is_null());
    let literal = fixture.ok(
        "developer.code.search",
        json!({"workspace": workspace, "pattern": "dot.line", "literal": true}),
    );
    assert_eq!(literal["matches"].as_array().unwrap().len(), 1);
    let context = fixture.ok(
        "developer.code.search",
        json!({"workspace": workspace, "pattern": "beta2", "context": 1}),
    );
    let entry = &context["matches"][0];
    assert_eq!(entry["context_before"][0]["line"], 1);
    assert!(entry["context_after"].as_array().unwrap().is_empty());
    let many = fixture.ok(
        "developer.code.search",
        json!({"workspace": workspace, "pattern": ".", "max_results": 2}),
    );
    assert_eq!(many["matches"].as_array().unwrap().len(), 2);
    assert_eq!(many["truncated"], true);
    fs::write(fixture.file(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(fixture.file("ignored.txt"), "findme\n").unwrap();
    fs::write(fixture.file("kept.txt"), "findme\n").unwrap();
    let ignored = fixture.ok(
        "developer.code.search",
        json!({"workspace": workspace, "pattern": "findme"}),
    );
    let paths: Vec<_> = ignored["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(paths, vec!["kept.txt"]);
    let spill_path = many["full_results_path"].as_str().unwrap();
    let listing = fs::read_to_string(spill_path).unwrap();
    assert!(listing.lines().count() > 2);
    let _ = fs::remove_file(spill_path);
}

#[test]
fn patch_preflights_and_applies_multi_file_operations() {
    let mut fixture = fixture();
    let workspace = fixture.worktree.clone();
    fixture.read("file.txt");
    fixture.read("data.txt");
    let patch = "\
*** Begin Patch
*** Update File: file.txt
@@
 line1
-line2
+LINE2
 line3
*** Add File: extra/new.txt
+hello
+world
*** Delete File: data.txt
*** End Patch
";
    let result = fixture.ok(
        "developer.apply_patch",
        json!({"workspace": workspace, "patch": patch}),
    );
    assert_eq!(result["applied"], true);
    assert_eq!(result["operations"].as_array().unwrap().len(), 3);
    assert_eq!(
        fs::read_to_string(fixture.file("file.txt")).unwrap(),
        "line1\nLINE2\nline3\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.file("extra/new.txt")).unwrap(),
        "hello\nworld\n"
    );
    assert!(!fixture.file("data.txt").exists());
}

#[test]
fn patch_moves_files_and_refuses_before_writing() {
    let mut fixture = fixture();
    let workspace = fixture.worktree.clone();
    let refused = fixture.call(
        "developer.apply_patch",
        json!({
            "workspace": workspace,
            "patch": "*** Begin Patch\n*** Update File: file.txt\n@@\n-line2\n+two\n*** Add File: side.txt\n+side\n*** End Patch\n"
        }),
    );
    let message = refused.unwrap_err().to_string();
    assert!(
        message.contains("patch refused before writing"),
        "{message}"
    );
    assert!(message.contains("FS_NOT_OBSERVED"), "{message}");
    assert!(!fixture.file("side.txt").exists());
    fixture.read("file.txt");
    let escaped = fixture.call(
        "developer.apply_patch",
        json!({
            "workspace": workspace,
            "patch": "*** Begin Patch\n*** Add File: ../escape.txt\n+bad\n*** End Patch\n"
        }),
    );
    assert!(escaped.is_err());
    let moved = fixture.ok(
        "developer.apply_patch",
        json!({
            "workspace": workspace,
            "patch": "*** Begin Patch\n*** Update File: file.txt\n*** Move to: moved/file.txt\n@@\n line1\n-line2\n+LINE2\n line3\n*** End Patch\n"
        }),
    );
    assert_eq!(moved["applied"], true);
    assert!(!fixture.file("file.txt").exists());
    assert_eq!(
        fs::read_to_string(fixture.file("moved/file.txt")).unwrap(),
        "line1\nLINE2\nline3\n"
    );
    fs::write(fixture.file("moved/file.txt"), "external\n").unwrap();
    let stale = fixture.call(
        "developer.apply_patch",
        json!({
            "workspace": workspace,
            "patch": "*** Begin Patch\n*** Update File: moved/file.txt\n@@\n-external\n+fresh\n*** End Patch\n"
        }),
    );
    assert!(stale.unwrap_err().to_string().contains("FS_STALE_VERSION"));
}

#[test]
fn read_only_sandbox_blocks_file_mutations() {
    let mut fixture = fixture();
    let workspace = fixture.worktree.clone();
    fixture.read("file.txt");
    fixture
        .context
        .permissions
        .set_sandbox_mode(&fixture.session, "read-only")
        .unwrap();
    let edit = fixture.call(
        "developer.file.edit",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "old_text": "line2",
            "new_text": "blocked"
        }),
    );
    assert!(edit.unwrap_err().to_string().contains("SANDBOX_DENIED"));
    let write = fixture.call(
        "developer.file.write",
        json!({
            "workspace": workspace,
            "path": "new.txt",
            "content": "no"
        }),
    );
    assert!(write.unwrap_err().to_string().contains("SANDBOX_DENIED"));
    let patch = fixture.call(
        "developer.apply_patch",
        json!({
            "workspace": workspace,
            "patch": "*** Begin Patch\n*** Add File: p.txt\n+x\n*** End Patch\n"
        }),
    );
    assert!(patch.unwrap_err().to_string().contains("SANDBOX_DENIED"));
    fixture
        .context
        .permissions
        .set_sandbox_mode(&fixture.session, "workspace-write")
        .unwrap();
    fixture.ok(
        "developer.file.edit",
        json!({
            "workspace": workspace,
            "path": "file.txt",
            "old_text": "line2",
            "new_text": "allowed"
        }),
    );
}
