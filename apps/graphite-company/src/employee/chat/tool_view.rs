//! Pure presentation model for structured `developer.*` tool results.
//!
//! Parsing lives here (no GPUI) so the chat tool-card renderer stays thin and
//! the mapping from typed tool outputs to view rows is unit-testable.

use crate::company_workbench::developer_output::{
    ApplyPatchOutput, CodeSearchOutput, FileEditOutput, FileListOutput, FileReadOutput,
    FileWriteOutput, JobKillOutput, JobListOutput, JobStatusOutput, SandboxGetOutput,
    SandboxSetOutput, ShellBackgroundOutput, ShellToolOutput, TerminalCloseOutput,
    TerminalListOutput, TerminalOpenOutput, TerminalSendOutput, WorkspaceDiffOutput,
    WorktreeOutput,
};
use serde::Deserialize;
use serde_json::Value;

const MAX_LCS_LINES: usize = 600;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ToolResultView {
    Command(CommandView),
    Diff(DiffView),
    Patch(PatchView),
    Search(SearchView),
    FileList(FileListOutput),
    FileRead(FileReadOutput),
    Table(TableView),
    Fields(Vec<(String, String)>),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CommandView {
    pub summary: Vec<(String, String)>,
    pub output: String,
    pub truncated: bool,
    pub full_output_path: Option<String>,
    pub diagnosis: Option<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffLineKind {
    Add,
    Delete,
    Hunk,
    Meta,
    Context,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiffLine {
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiffFileView {
    pub path: String,
    pub status: Option<String>,
    pub additions: Option<usize>,
    pub deletions: Option<usize>,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiffView {
    pub branch: Option<String>,
    pub note: Option<String>,
    pub files: Vec<DiffFileView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PatchRow {
    pub label: String,
    pub path: String,
    pub destination: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PatchView {
    pub rows: Vec<PatchRow>,
    pub diff: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SearchHitView {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub preview: String,
    pub context: Vec<(usize, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SearchView {
    pub pattern: String,
    pub hits: Vec<SearchHitView>,
    pub truncated: bool,
    pub full_results_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TableView {
    pub headers: Vec<&'static str>,
    pub rows: Vec<Vec<String>>,
    pub note: Option<String>,
}

pub(crate) fn parse_tool_result(
    name: &str,
    arguments: &str,
    output: &str,
) -> Option<ToolResultView> {
    match name {
        "developer.file.list" => {
            parse_output::<FileListOutput>(output).map(ToolResultView::FileList)
        }
        "developer.file.read" => {
            parse_output::<FileReadOutput>(output).map(ToolResultView::FileRead)
        }
        "developer.code.search" => parse_output::<CodeSearchOutput>(output).map(search_view),
        "developer.file.edit" => {
            let output = parse_output::<FileEditOutput>(output)?;
            Some(file_edit_view(output, arguments))
        }
        "developer.file.write" => {
            let output = parse_output::<FileWriteOutput>(output)?;
            Some(ToolResultView::Fields(vec![
                ("路径".into(), output.path),
                (
                    "操作".into(),
                    if output.created { "新建" } else { "覆盖" }.into(),
                ),
                ("字节".into(), output.bytes.to_string()),
            ]))
        }
        "developer.workspace.diff" => {
            parse_output::<WorkspaceDiffOutput>(output).map(workspace_diff_view)
        }
        "developer.apply_patch" => parse_output::<ApplyPatchOutput>(output).map(|output| {
            ToolResultView::Patch(PatchView {
                rows: output
                    .operations
                    .into_iter()
                    .map(|operation| PatchRow {
                        label: operation.kind,
                        path: operation.path,
                        destination: operation.destination,
                        status: operation.status,
                    })
                    .collect(),
                diff: patch_argument_lines(arguments),
            })
        }),
        "developer.shell" => parse_output::<ShellToolOutput>(output).map(|output| match output {
            ShellToolOutput::Command(command) => ToolResultView::Command(CommandView {
                summary: vec![
                    ("退出码".into(), exit_label(command.exit_code)),
                    ("耗时".into(), format!("{:.2}s", command.wall_time_seconds)),
                ],
                output: command.output,
                truncated: command.truncated,
                full_output_path: command.full_output_path,
                diagnosis: command
                    .diagnosis
                    .map(|diagnosis| (diagnosis.kind, diagnosis.hint)),
            }),
            ShellToolOutput::Background(ShellBackgroundOutput { job_id, status }) => {
                ToolResultView::Fields(vec![("状态".into(), status), ("后台任务".into(), job_id)])
            }
        }),
        "developer.job.output" => parse_output::<JobStatusOutput>(output).map(|job| {
            ToolResultView::Command(CommandView {
                summary: vec![
                    ("任务".into(), job.job_id),
                    ("状态".into(), job.status),
                    ("退出码".into(), exit_label(job.exit_code)),
                ],
                output: job.output,
                truncated: job.truncated,
                full_output_path: job.full_output_path,
                diagnosis: job
                    .diagnosis
                    .map(|diagnosis| (diagnosis.kind, diagnosis.hint)),
            })
        }),
        "developer.job.list" => parse_output::<JobListOutput>(output).map(|list| {
            ToolResultView::Table(TableView {
                headers: vec!["任务", "状态", "耗时", "命令", "目录"],
                rows: list
                    .jobs
                    .into_iter()
                    .map(|job| {
                        vec![
                            job.job_id,
                            job.status,
                            format!("{:.1}s", job.elapsed_secs),
                            job.command,
                            job.cwd,
                        ]
                    })
                    .collect(),
                note: None,
            })
        }),
        "developer.job.kill" => parse_output::<JobKillOutput>(output).map(|job| {
            ToolResultView::Fields(vec![
                ("任务".into(), job.job_id),
                ("状态".into(), job.status),
            ])
        }),
        "developer.terminal.open" => parse_output::<TerminalOpenOutput>(output).map(|terminal| {
            ToolResultView::Fields(vec![
                ("终端".into(), terminal.terminal_id),
                ("Shell".into(), terminal.shell),
                ("目录".into(), terminal.cwd),
            ])
        }),
        "developer.terminal.send" => parse_output::<TerminalSendOutput>(output).map(|terminal| {
            ToolResultView::Command(CommandView {
                summary: vec![
                    ("终端".into(), terminal.terminal_id),
                    ("退出码".into(), exit_label(terminal.exit_code)),
                    ("耗时".into(), format!("{:.2}s", terminal.wall_time_seconds)),
                ],
                output: terminal.output,
                truncated: terminal.truncated,
                full_output_path: terminal.full_output_path,
                diagnosis: None,
            })
        }),
        "developer.terminal.close" => parse_output::<TerminalCloseOutput>(output).map(|terminal| {
            ToolResultView::Fields(vec![
                ("终端".into(), terminal.terminal_id),
                ("状态".into(), "已关闭".into()),
            ])
        }),
        "developer.terminal.list" => parse_output::<TerminalListOutput>(output).map(|list| {
            ToolResultView::Table(TableView {
                headers: vec!["终端", "Shell", "目录", "命令数", "状态"],
                rows: list
                    .terminals
                    .into_iter()
                    .map(|terminal| {
                        vec![
                            terminal.terminal_id,
                            terminal.shell,
                            terminal.cwd,
                            terminal.commands.to_string(),
                            if terminal.exited {
                                "已退出"
                            } else {
                                "运行中"
                            }
                            .into(),
                        ]
                    })
                    .collect(),
                note: None,
            })
        }),
        "developer.sandbox.get" => parse_output::<SandboxGetOutput>(output).map(|sandbox| {
            ToolResultView::Fields(vec![
                ("当前模式".into(), sandbox.mode),
                ("后端".into(), sandbox.backend),
                ("默认模式".into(), sandbox.default_mode),
            ])
        }),
        "developer.sandbox.set" => parse_output::<SandboxSetOutput>(output).map(|sandbox| {
            ToolResultView::Fields(vec![
                ("模式".into(), sandbox.mode),
                ("后端".into(), sandbox.backend),
            ])
        }),
        "developer.worktree" => parse_output::<WorktreeOutput>(output).map(worktree_view),
        _ => None,
    }
}

fn parse_output<T: for<'de> Deserialize<'de>>(output: &str) -> Option<T> {
    serde_json::from_str(output).ok()
}

fn exit_label(exit_code: Option<i32>) -> String {
    exit_code
        .map(|code| code.to_string())
        .unwrap_or_else(|| "—".into())
}

fn search_view(search: CodeSearchOutput) -> ToolResultView {
    ToolResultView::Search(SearchView {
        pattern: search.pattern,
        hits: search
            .matches
            .into_iter()
            .map(|hit| {
                let mut context = Vec::new();
                if let Some(lines) = hit.context_before {
                    context.extend(lines.into_iter().map(|line| (line.line, line.text)));
                }
                if let Some(lines) = hit.context_after {
                    context.extend(lines.into_iter().map(|line| (line.line, line.text)));
                }
                SearchHitView {
                    path: hit.path,
                    line: hit.line,
                    column: hit.column,
                    preview: hit.preview,
                    context,
                }
            })
            .collect(),
        truncated: search.truncated,
        full_results_path: search.full_results_path,
    })
}

fn file_edit_view(output: FileEditOutput, arguments: &str) -> ToolResultView {
    let arguments = serde_json::from_str::<Value>(arguments).ok();
    let old_text = arguments
        .as_ref()
        .and_then(|value| value.get("old_text"))
        .and_then(Value::as_str);
    let new_text = arguments
        .as_ref()
        .and_then(|value| value.get("new_text"))
        .and_then(Value::as_str);
    let (Some(old_text), Some(new_text)) = (old_text, new_text) else {
        return ToolResultView::Fields(vec![
            ("路径".into(), output.path),
            ("替换".into(), output.replacements.to_string()),
            ("字节".into(), output.bytes.to_string()),
        ]);
    };
    let lines = line_diff(old_text, new_text);
    let additions = lines
        .iter()
        .filter(|line| line.kind == DiffLineKind::Add)
        .count();
    let deletions = lines
        .iter()
        .filter(|line| line.kind == DiffLineKind::Delete)
        .count();
    ToolResultView::Diff(DiffView {
        branch: None,
        note: (output.replacements > 1).then(|| {
            format!(
                "实际替换 {} 处；卡片仅展示单次 old_text → new_text 差异",
                output.replacements
            )
        }),
        files: vec![DiffFileView {
            path: output.path,
            status: Some(format!("替换 {} 处", output.replacements)),
            additions: Some(additions),
            deletions: Some(deletions),
            lines,
        }],
    })
}

fn workspace_diff_view(diff: WorkspaceDiffOutput) -> ToolResultView {
    ToolResultView::Diff(DiffView {
        branch: Some(diff.branch),
        note: diff.truncated.then(|| "diff 仅包含前 100 个文件".into()),
        files: diff
            .files
            .into_iter()
            .map(|file| DiffFileView {
                path: file.path,
                status: Some(file.status),
                additions: Some(file.additions),
                deletions: Some(file.deletions),
                lines: patch_lines(&file.patch),
            })
            .collect(),
    })
}

fn worktree_view(output: WorktreeOutput) -> ToolResultView {
    match output {
        WorktreeOutput::Create(info) => ToolResultView::Fields(vec![
            ("仓库".into(), info.repo_root),
            ("工作树".into(), info.path),
            ("分支".into(), info.branch),
            ("基线分支".into(), info.base_branch),
            ("基线提交".into(), info.base_commit),
        ]),
        WorktreeOutput::List(list) => ToolResultView::Table(TableView {
            headers: vec!["工作树路径"],
            rows: list.worktrees.into_iter().map(|path| vec![path]).collect(),
            note: None,
        }),
        WorktreeOutput::Review(review) => {
            let mut files = patch_file_views(&review.patch);
            if files.is_empty() {
                files = review
                    .changed_files
                    .into_iter()
                    .map(|file| DiffFileView {
                        path: file.path,
                        status: Some(file.status),
                        additions: None,
                        deletions: None,
                        lines: Vec::new(),
                    })
                    .collect();
            } else {
                for file in &mut files {
                    if let Some(changed) = review
                        .changed_files
                        .iter()
                        .find(|changed| changed.path == file.path)
                    {
                        file.status = Some(changed.status.clone());
                    }
                }
            }
            ToolResultView::Diff(DiffView {
                branch: Some(review.worktree.branch),
                note: (!review.diff_stat.trim().is_empty()).then_some(review.diff_stat),
                files,
            })
        }
        WorktreeOutput::Merged(merged) => ToolResultView::Fields(vec![
            ("结果".into(), merged.outcome),
            ("提交".into(), merged.commit),
            ("移除工作树".into(), merged.worktree_removed.to_string()),
            ("删除分支".into(), merged.branch_deleted.to_string()),
            ("警告".into(), merged.warnings.join("；")),
        ]),
        WorktreeOutput::Conflict(conflict) => ToolResultView::Fields(vec![
            ("结果".into(), conflict.outcome),
            ("原因".into(), conflict.message),
            ("保留工作树".into(), conflict.worktree_kept.to_string()),
        ]),
        WorktreeOutput::Discard(discard) => ToolResultView::Fields(vec![
            ("结果".into(), discard.outcome),
            ("分支".into(), discard.branch),
        ]),
    }
}

fn patch_file_views(patch: &str) -> Vec<DiffFileView> {
    let mut files: Vec<DiffFileView> = Vec::new();
    let mut current: Option<DiffFileView> = None;
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            if let Some(file) = current.take() {
                files.push(file);
            }
            current = Some(DiffFileView {
                path: String::new(),
                status: None,
                additions: None,
                deletions: None,
                lines: Vec::new(),
            });
        }
        if current.is_none() {
            if line.trim().is_empty() && files.is_empty() {
                continue;
            }
            current = Some(DiffFileView {
                path: String::new(),
                status: None,
                additions: None,
                deletions: None,
                lines: Vec::new(),
            });
        }
        let file = current.as_mut().expect("diff file ensured");
        if file.path.is_empty() {
            if let Some(path) = line
                .strip_prefix("+++ b/")
                .or_else(|| line.strip_prefix("+++ "))
                .filter(|path| *path != "/dev/null")
            {
                file.path = path.to_owned();
            } else if let Some(rest) = line.strip_prefix("diff --git ")
                && let Some(path) = rest.split(" b/").nth(1)
            {
                file.path = path.to_owned();
            }
        }
        file.lines.push(diff_line(line));
    }
    if let Some(file) = current {
        files.push(file);
    }
    for file in &mut files {
        if file.path.is_empty() {
            file.path = "diff".into();
        }
    }
    files
}

fn patch_lines(patch: &str) -> Vec<DiffLine> {
    patch.lines().map(diff_line).collect()
}

fn diff_line(text: &str) -> DiffLine {
    let kind = if text.starts_with("@@") {
        DiffLineKind::Hunk
    } else if text.starts_with("diff ")
        || text.starts_with("index ")
        || text.starts_with("---")
        || text.starts_with("+++")
    {
        DiffLineKind::Meta
    } else if text.starts_with('+') {
        DiffLineKind::Add
    } else if text.starts_with('-') {
        DiffLineKind::Delete
    } else {
        DiffLineKind::Context
    };
    DiffLine {
        kind,
        text: text.to_owned(),
    }
}

fn patch_argument_lines(arguments: &str) -> Vec<DiffLine> {
    let patch = serde_json::from_str::<Value>(arguments)
        .ok()
        .and_then(|value| {
            value
                .get("patch")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let Some(patch) = patch else {
        return Vec::new();
    };
    patch
        .lines()
        .map(|line| {
            let kind = if line.starts_with("*** ") || line.starts_with("@@") {
                DiffLineKind::Hunk
            } else if line.starts_with('+') {
                DiffLineKind::Add
            } else if line.starts_with('-') {
                DiffLineKind::Delete
            } else {
                DiffLineKind::Context
            };
            DiffLine {
                kind,
                text: line.to_owned(),
            }
        })
        .collect()
}

fn line_diff(before: &str, after: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    if a.len() > MAX_LCS_LINES || b.len() > MAX_LCS_LINES {
        let mut out: Vec<DiffLine> = Vec::new();
        out.push(diff_line(&format!("[before: {} lines]", a.len())));
        for line in a.iter().take(10) {
            out.push(DiffLine {
                kind: DiffLineKind::Delete,
                text: format!("-{line}"),
            });
        }
        out.push(diff_line(&format!("[after: {} lines]", b.len())));
        for line in b.iter().take(10) {
            out.push(DiffLine {
                kind: DiffLineKind::Add,
                text: format!("+{line}"),
            });
        }
        return out;
    }
    let mut dp = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out.push(DiffLine {
                kind: DiffLineKind::Context,
                text: format!(" {}", a[i]),
            });
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(DiffLine {
                kind: DiffLineKind::Delete,
                text: format!("-{}", a[i]),
            });
            i += 1;
        } else {
            out.push(DiffLine {
                kind: DiffLineKind::Add,
                text: format!("+{}", b[j]),
            });
            j += 1;
        }
    }
    while i < a.len() {
        out.push(DiffLine {
            kind: DiffLineKind::Delete,
            text: format!("-{}", a[i]),
        });
        i += 1;
    }
    while j < b.len() {
        out.push(DiffLine {
            kind: DiffLineKind::Add,
            text: format!("+{}", b[j]),
        });
        j += 1;
    }
    if out.len() > MAX_LCS_LINES {
        out.truncate(MAX_LCS_LINES);
        out.push(diff_line("… diff truncated …"));
    }
    out
}

#[cfg(test)]
#[path = "tool_view_tests.rs"]
mod tests;
