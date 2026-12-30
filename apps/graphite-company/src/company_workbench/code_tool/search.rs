//! Regex/literal code search with context lines and spilled full results.

use std::fs;

use pg_agent_core::AgentResult;

use super::CodeSearchArgs;
use super::workspace::{
    MAX_SEARCH_FILE_BYTES, collect_search_files, invalid, positive_usize, resolve_workspace, spill,
};
use crate::company_workbench::developer_output::{
    CodeSearchOutput, SearchContextLine, SearchMatchOutput,
};
use crate::company_workbench::permission_tool::CompanyPermissionContext;

const MAX_SCAN_FILES: usize = 4000;
const MAX_SCAN_MATCHES: usize = 2000;
const MAX_CONTEXT_LINES: usize = 5;

pub(super) fn search(
    ctx: &CompanyPermissionContext,
    args: &CodeSearchArgs,
) -> AgentResult<CodeSearchOutput> {
    let workspace = resolve_workspace(ctx, &args.workspace)?;
    let pattern = &args.pattern;
    if pattern.is_empty() {
        return Err(invalid("pattern must not be empty"));
    }
    let literal = args.literal.unwrap_or(false);
    let ignore_case = args.ignore_case.unwrap_or(false);
    let context = args
        .context
        .map(|value| (value as usize).min(MAX_CONTEXT_LINES))
        .unwrap_or(0);
    let max_results = positive_usize(args.max_results, "max_results", 50)?.min(200);
    let expression = if literal {
        regex::escape(pattern)
    } else {
        pattern.to_owned()
    };
    let regex = regex::RegexBuilder::new(&expression)
        .case_insensitive(ignore_case)
        .build()
        .map_err(|error| invalid(format!("invalid pattern: {error}")))?;

    let files = collect_search_files(&workspace, MAX_SCAN_FILES);
    let permission_policy = super::super::permission_config::load_project_policy(&workspace);
    let mut matches: Vec<SearchMatchOutput> = Vec::new();
    let mut scan_capped = false;
    'outer: for file in files {
        if permission_policy
            .as_ref()
            .is_some_and(|policy| super::super::permission_config::read_path_skipped(policy, &file))
        {
            continue;
        }
        let Ok(metadata) = fs::metadata(&file) else {
            continue;
        };
        if metadata.len() > MAX_SEARCH_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&file) else { continue };
        if bytes.iter().take(8192).any(|byte| *byte == 0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let rel = file
            .strip_prefix(&workspace)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        for (index, line) in lines.iter().enumerate() {
            let Some(found) = regex.find(line) else {
                continue;
            };
            if matches.len() >= MAX_SCAN_MATCHES {
                scan_capped = true;
                break 'outer;
            }
            let mut entry = SearchMatchOutput {
                path: rel.clone(),
                line: index + 1,
                column: line[..found.start()].chars().count() + 1,
                preview: line.chars().take(240).collect(),
                context_before: None,
                context_after: None,
            };
            if context > 0 {
                entry.context_before = Some(context_slice(&lines, index, context, true));
                entry.context_after = Some(context_slice(&lines, index, context, false));
            }
            matches.push(entry);
        }
    }
    let truncated = matches.len() > max_results || scan_capped;
    let full_results_path = if truncated {
        let mut listing = String::new();
        for entry in &matches {
            listing.push_str(&format!(
                "{}:{}:{}: {}\n",
                entry.path, entry.line, entry.column, entry.preview
            ));
        }
        spill("search", &listing).map(|path| path.display().to_string())
    } else {
        None
    };
    if matches.len() > max_results {
        matches.truncate(max_results);
    }
    Ok(CodeSearchOutput {
        pattern: pattern.clone(),
        matches,
        truncated,
        full_results_path,
    })
}

fn context_slice(
    lines: &[&str],
    index: usize,
    context: usize,
    before: bool,
) -> Vec<SearchContextLine> {
    if before {
        let start = index.saturating_sub(context);
        (start..index)
            .map(|line| SearchContextLine {
                line: line + 1,
                text: lines[line].to_owned(),
            })
            .collect()
    } else {
        let end = (index + 1 + context).min(lines.len());
        (index + 1..end)
            .map(|line| SearchContextLine {
                line: line + 1,
                text: lines[line].to_owned(),
            })
            .collect()
    }
}
