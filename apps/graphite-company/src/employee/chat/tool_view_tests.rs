use super::*;
use crate::company_workbench::developer_output::{
    CommandDiagnosis, DiffFileOutput, FileEditOutput, FileListEntry, FileListKind,
    PatchOperationOutput, SearchContextLine, SearchMatchOutput, ShellCommandOutput,
    WorktreeChangedFile, WorktreeInfoOutput, WorktreeReviewOutput,
};
use serde_json::json;

fn diff_output() -> WorkspaceDiffOutput {
    WorkspaceDiffOutput {
        workspace: "/repo".into(),
        branch: "main".into(),
        files: vec![DiffFileOutput {
            status: " M".into(),
            path: "src/lib.rs".into(),
            binary: false,
            additions: 1,
            deletions: 1,
            patch: "@@ -1,2 +1,2 @@\n-old\n+new\n context\n".into(),
        }],
        truncated: false,
    }
}

#[test]
fn parses_workspace_diff_into_files_and_line_kinds() {
    let output = serde_json::to_string(&diff_output()).unwrap();
    let view = parse_tool_result("developer.workspace.diff", "{}", &output).unwrap();
    let ToolResultView::Diff(diff) = view else {
        panic!("expected diff view");
    };
    assert_eq!(diff.branch.as_deref(), Some("main"));
    assert_eq!(diff.files.len(), 1);
    let file = &diff.files[0];
    assert_eq!(file.path, "src/lib.rs");
    assert_eq!(file.status.as_deref(), Some(" M"));
    assert_eq!(file.additions, Some(1));
    let kinds: Vec<DiffLineKind> = file.lines.iter().map(|line| line.kind).collect();
    assert_eq!(
        kinds,
        vec![
            DiffLineKind::Hunk,
            DiffLineKind::Delete,
            DiffLineKind::Add,
            DiffLineKind::Context
        ]
    );
}

#[test]
fn parses_shell_command_with_diagnosis_and_background_job() {
    let command = ShellToolOutput::Command(ShellCommandOutput {
        exit_code: Some(1),
        output: "SEC_E_NO_CREDENTIALS".into(),
        truncated: false,
        full_output_path: None,
        wall_time_seconds: 1.5,
        diagnosis: Some(CommandDiagnosis {
            kind: "sandbox-tls".into(),
            hint: "use app tools".into(),
        }),
    });
    let output = serde_json::to_string(&command).unwrap();
    let view = parse_tool_result("developer.shell", "{}", &output).unwrap();
    let ToolResultView::Command(view) = view else {
        panic!("expected command view");
    };
    assert_eq!(view.summary[0], ("退出码".into(), "1".into()));
    assert_eq!(
        view.diagnosis,
        Some(("sandbox-tls".into(), "use app tools".into()))
    );

    let background = ShellToolOutput::Background(ShellBackgroundOutput {
        job_id: "job-1".into(),
        status: "running".into(),
    });
    let output = serde_json::to_string(&background).unwrap();
    let view = parse_tool_result("developer.shell", "{}", &output).unwrap();
    let ToolResultView::Fields(fields) = view else {
        panic!("expected fields view");
    };
    assert_eq!(fields[1], ("后台任务".into(), "job-1".into()));
}

#[test]
fn parses_search_file_list_and_edit_diff() {
    let search = CodeSearchOutput {
        pattern: "needle".into(),
        matches: vec![SearchMatchOutput {
            path: "a.rs".into(),
            line: 3,
            column: 2,
            preview: "x needle".into(),
            context_before: Some(vec![SearchContextLine {
                line: 2,
                text: "prev".into(),
            }]),
            context_after: None,
        }],
        truncated: true,
        full_results_path: Some("/tmp/search.txt".into()),
    };
    let output = serde_json::to_string(&search).unwrap();
    let view = parse_tool_result("developer.code.search", "{}", &output).unwrap();
    let ToolResultView::Search(view) = view else {
        panic!("expected search view");
    };
    assert!(view.truncated);
    assert_eq!(view.hits[0].path, "a.rs");
    assert_eq!(view.hits[0].context[0], (2, "prev".into()));

    let list = FileListOutput {
        workspace: "/repo".into(),
        entries: vec![FileListEntry {
            path: "src".into(),
            kind: FileListKind::Dir,
        }],
        truncated: false,
    };
    let output = serde_json::to_string(&list).unwrap();
    let view = parse_tool_result("developer.file.list", "{}", &output).unwrap();
    let ToolResultView::FileList(view) = view else {
        panic!("expected file list");
    };
    assert_eq!(view.entries[0].kind, FileListKind::Dir);

    let edit = FileEditOutput {
        path: "src/lib.rs".into(),
        replacements: 1,
        bytes: 12,
    };
    let output = serde_json::to_string(&edit).unwrap();
    let arguments = json!({"old_text": "old\nkeep", "new_text": "new\nkeep"}).to_string();
    let view = parse_tool_result("developer.file.edit", &arguments, &output).unwrap();
    let ToolResultView::Diff(diff) = view else {
        panic!("expected edit diff");
    };
    assert_eq!(diff.files[0].path, "src/lib.rs");
    assert_eq!(diff.files[0].additions, Some(1));
    assert_eq!(diff.files[0].deletions, Some(1));
    assert!(
        diff.files[0]
            .lines
            .iter()
            .any(|line| line.kind == DiffLineKind::Add && line.text == "+new")
    );
}

#[test]
fn edit_diff_notes_multiple_replacements() {
    let edit = FileEditOutput {
        path: "a.rs".into(),
        replacements: 3,
        bytes: 20,
    };
    let output = serde_json::to_string(&edit).unwrap();
    let arguments = json!({"old_text": "old", "new_text": "new", "replace_all": true}).to_string();
    let view = parse_tool_result("developer.file.edit", &arguments, &output).unwrap();
    let ToolResultView::Diff(diff) = view else {
        panic!("expected edit diff");
    };
    assert!(diff.note.unwrap().contains("实际替换 3 处"));
}

#[test]
fn parses_patch_tables_and_worktree_review() {
    let patch = ApplyPatchOutput {
        applied: true,
        operations: vec![PatchOperationOutput {
            index: 0,
            kind: "update".into(),
            path: "a.rs".into(),
            status: "completed".into(),
            destination: None,
        }],
    };
    let output = serde_json::to_string(&patch).unwrap();
    let view = parse_tool_result("developer.apply_patch", "{}", &output).unwrap();
    let ToolResultView::Patch(view) = view else {
        panic!("expected patch view");
    };
    assert_eq!(view.rows[0].path, "a.rs");

    let jobs = JobListOutput {
        jobs: vec![
            crate::company_workbench::developer_output::JobSummaryOutput {
                job_id: "job-1".into(),
                command: "cargo test".into(),
                cwd: "/repo".into(),
                status: "running".into(),
                elapsed_secs: 2.5,
            },
        ],
    };
    let output = serde_json::to_string(&jobs).unwrap();
    let view = parse_tool_result("developer.job.list", "{}", &output).unwrap();
    let ToolResultView::Table(table) = view else {
        panic!("expected table view");
    };
    assert_eq!(table.rows[0][0], "job-1");

    let review = WorktreeOutput::Review(WorktreeReviewOutput {
        worktree: WorktreeInfoOutput {
            repo_root: "/repo".into(),
            path: "/wt".into(),
            branch: "company/TSK-1".into(),
            base_branch: "main".into(),
            base_commit: "abc".into(),
        },
        head_commit: "def".into(),
        changed_files: vec![WorktreeChangedFile {
            status: " M".into(),
            path: "src/lib.rs".into(),
        }],
        diff_stat: "1 file changed".into(),
        patch: "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n".into(),
    });
    let output = serde_json::to_string(&review).unwrap();
    let view = parse_tool_result("developer.worktree", "{}", &output).unwrap();
    let ToolResultView::Diff(diff) = view else {
        panic!("expected worktree diff");
    };
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].path, "src/lib.rs");
    assert_eq!(diff.files[0].status.as_deref(), Some(" M"));
    assert!(diff.note.as_deref().unwrap().contains("1 file"));
}

#[test]
fn falls_back_for_unknown_tool_and_invalid_output() {
    assert!(parse_tool_result("company.member.query", "{}", "{}").is_none());
    assert!(parse_tool_result("developer.shell", "{}", "not json").is_none());
    let output = serde_json::to_string(&workspace_diff_output_for_fallback()).unwrap();
    assert!(parse_tool_result("developer.shell", "{}", &output).is_none());
}

fn workspace_diff_output_for_fallback() -> WorkspaceDiffOutput {
    diff_output()
}
