//! Regex/literal code search with context lines and spilled full results.

use std::fs;

use pg_agent_core::AgentResult;
use serde_json::{Map, Value, json};

use super::workspace::{
    MAX_SEARCH_FILE_BYTES, check_keys, collect_search_files, invalid, positive_usize, required_str,
    resolve_workspace, spill,
};
use crate::company_workbench::permission_tool::CompanyPermissionContext;

const MAX_SCAN_FILES: usize = 4000;
const MAX_SCAN_MATCHES: usize = 2000;
const MAX_CONTEXT_LINES: usize = 5;

pub(super) fn search(
    ctx: &CompanyPermissionContext,
    object: &Map<String, Value>,
) -> AgentResult<Value> {
    check_keys(
        object,
        &[
            "workspace",
            "pattern",
            "literal",
            "ignore_case",
            "context",
            "max_results",
        ],
    )?;
    let workspace = resolve_workspace(ctx, required_str(object, "workspace")?, false)?;
    let pattern = required_str(object, "pattern")?;
    if pattern.is_empty() {
        return Err(invalid("pattern must not be empty"));
    }
    let literal = optional_bool(object, "literal", false)?;
    let ignore_case = optional_bool(object, "ignore_case", false)?;
    let context = match object.get("context") {
        None | Some(Value::Null) => 0,
        Some(value) => value
            .as_u64()
            .map(|value| (value as usize).min(MAX_CONTEXT_LINES))
            .ok_or_else(|| invalid("`context` must be a non-negative integer"))?,
    };
    let max_results = positive_usize(object, "max_results", 50)?.min(200);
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
    let mut matches: Vec<Value> = Vec::new();
    let mut scan_capped = false;
    'outer: for file in files {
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
            let mut entry = json!({
                "path": rel,
                "line": index + 1,
                "column": line[..found.start()].chars().count() + 1,
                "preview": line.chars().take(240).collect::<String>()
            });
            if context > 0 {
                entry["context_before"] = context_slice(&lines, index, context, true);
                entry["context_after"] = context_slice(&lines, index, context, false);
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
                entry["path"].as_str().unwrap_or_default(),
                entry["line"],
                entry["column"],
                entry["preview"].as_str().unwrap_or_default()
            ));
        }
        spill("search", &listing).map(|path| path.display().to_string())
    } else {
        None
    };
    if matches.len() > max_results {
        matches.truncate(max_results);
    }
    Ok(json!({
        "pattern": pattern,
        "matches": matches,
        "truncated": truncated,
        "full_results_path": full_results_path
    }))
}

fn optional_bool(object: &Map<String, Value>, key: &str, default: bool) -> AgentResult<bool> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(invalid(format!("`{key}` must be a boolean"))),
    }
}

fn context_slice(lines: &[&str], index: usize, context: usize, before: bool) -> Value {
    let entries: Vec<Value> = if before {
        let start = index.saturating_sub(context);
        (start..index)
            .map(|line| json!({"line": line + 1, "text": lines[line]}))
            .collect()
    } else {
        let end = (index + 1 + context).min(lines.len());
        (index + 1..end)
            .map(|line| json!({"line": line + 1, "text": lines[line]}))
            .collect()
    };
    Value::Array(entries)
}
