//! Optional project-level permission rules loaded from `.graphite/permissions.json`.

use std::path::Path;

use pg_shell::{
    PermissionPolicy, PermissionRule, PolicyDecision, RuleAction, RuleSource, RuleTool,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RulesFile {
    #[serde(default)]
    trusted: bool,
    #[serde(default)]
    rules: Vec<RuleEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleEntry {
    tool: String,
    #[serde(default)]
    pattern: Option<String>,
    action: String,
    #[serde(default)]
    source: Option<String>,
}

/// Load a project's `.graphite/permissions.json`; missing/invalid files are
/// treated as no extra rules (the host's built-in policy still applies).
pub fn load_project_policy(workspace: &Path) -> Option<PermissionPolicy> {
    let path = workspace.join(".graphite").join("permissions.json");
    let text = std::fs::read_to_string(&path).ok()?;
    let file: RulesFile = serde_json::from_str(&text).ok()?;
    let mut rules = Vec::with_capacity(file.rules.len());
    for entry in file.rules {
        let tool = match entry.tool.as_str() {
            "read" => RuleTool::Read,
            "edit" | "write" => RuleTool::Edit,
            "bash" | "shell" => RuleTool::Bash,
            "any" => RuleTool::Any,
            _ => continue,
        };
        let action = match entry.action.as_str() {
            "allow" => RuleAction::Allow,
            "ask" => RuleAction::Ask,
            "deny" => RuleAction::Deny,
            _ => continue,
        };
        let source = match entry.source.as_deref() {
            Some("managed") => RuleSource::Managed,
            Some("user") => RuleSource::User,
            Some("plugin") => RuleSource::Plugin,
            _ => RuleSource::Project,
        };
        rules.push(PermissionRule {
            tool,
            pattern: entry.pattern,
            action,
            source,
        });
    }
    Some(PermissionPolicy::new(rules, file.trusted))
}

fn merge_decision(best: &mut Option<PolicyDecision>, next: Option<PolicyDecision>) {
    let Some(next) = next else {
        return;
    };
    let replace = match best {
        None => true,
        Some(current) => action_rank(next.action) > action_rank(current.action),
    };
    if replace {
        *best = Some(next);
    }
}

fn action_rank(action: RuleAction) -> u8 {
    match action {
        RuleAction::Allow => 0,
        RuleAction::Ask => 1,
        RuleAction::Deny => 2,
    }
}

fn patch_touched_paths(patch: &str) -> Vec<&str> {
    patch
        .lines()
        .filter_map(|line| {
            let line = line.trim_ascii();
            for prefix in [
                "*** Add File: ",
                "*** Delete File: ",
                "*** Update File: ",
                "*** Move to: ",
            ] {
                if let Some(path) = line.strip_prefix(prefix) {
                    let path = path.trim();
                    if !path.is_empty() {
                        return Some(path);
                    }
                }
            }
            None
        })
        .collect()
}

/// Evaluate one company tool call against the workspace permission file.
/// Deny wins over Ask; explicit Allow lets the call continue to host checks.
pub fn evaluate_tool_call(tool: &str, arguments: &Value) -> Option<PolicyDecision> {
    let workspace_text = arguments.get("workspace").and_then(Value::as_str)?;
    let workspace = Path::new(workspace_text);
    let policy = load_project_policy(workspace)?;
    match tool {
        "developer.shell" | "developer.terminal.send" => arguments
            .get("command")
            .and_then(Value::as_str)
            .and_then(|command| policy.evaluate_bash(command)),
        "developer.file.read" | "developer.file.list" | "developer.code.search" => {
            let relative = arguments.get("path").and_then(Value::as_str).unwrap_or("");
            policy.evaluate_path(RuleTool::Read, &workspace.join(relative))
        }
        "developer.file.edit" | "developer.file.write" => {
            let relative = arguments
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| !path.trim().is_empty())?;
            policy.evaluate_path(RuleTool::Edit, &workspace.join(relative))
        }
        "developer.apply_patch" => {
            let patch = arguments.get("patch").and_then(Value::as_str)?;
            let mut decision = None;
            for path in patch_touched_paths(patch) {
                merge_decision(
                    &mut decision,
                    policy.evaluate_path(RuleTool::Edit, &workspace.join(path)),
                );
            }
            decision
        }
        _ => None,
    }
}

/// Evaluate a shell command using the nearest ancestor permission file.
/// Persistent terminals only know their cwd, not the original workspace root.
pub fn evaluate_bash_from(start: &Path, command: &str) -> Option<PolicyDecision> {
    let mut current = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        if current.join(".graphite").join("permissions.json").is_file() {
            let policy = load_project_policy(&current)?;
            return policy.evaluate_bash(command);
        }
        if !current.pop() {
            return None;
        }
    }
}

/// True when a searched file path should be skipped by read rules.
pub fn read_path_skipped(policy: &PermissionPolicy, path: &Path) -> bool {
    policy
        .evaluate_path(RuleTool::Read, path)
        .is_some_and(|decision| decision.action != RuleAction::Allow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_shell::DecisionProvenance;
    use serde_json::json;

    #[test]
    fn loads_project_rules_and_maps_blocking_decisions() {
        let dir = tempfile::tempdir().unwrap();
        let graphite = dir.path().join(".graphite");
        std::fs::create_dir_all(&graphite).unwrap();
        std::fs::write(
            graphite.join("permissions.json"),
            r#"{"trusted":true,"rules":[
                {"tool":"edit","pattern":"**/.env","action":"deny","source":"project"},
                {"tool":"bash","pattern":"rm *","action":"deny","source":"managed"},
                {"tool":"read","pattern":"/etc/**","action":"ask"}
            ]}"#,
        )
        .unwrap();
        let policy = load_project_policy(dir.path()).unwrap();
        let edit = policy.evaluate_path(RuleTool::Edit, Path::new("app/.env"));
        assert_eq!(
            edit.as_ref().map(|decision| decision.action),
            Some(RuleAction::Deny)
        );
        assert_eq!(edit.unwrap().provenance, DecisionProvenance::RuleMatch);
        let shell = policy.evaluate_bash("ls && rm -rf /tmp/x");
        assert_eq!(
            shell.as_ref().map(|decision| decision.action),
            Some(RuleAction::Deny)
        );
        assert_eq!(
            shell.as_ref().map(|decision| decision.action),
            Some(RuleAction::Deny)
        );
        assert!(
            policy
                .evaluate_path(RuleTool::Read, Path::new("/etc/passwd"))
                .is_some()
        );
    }

    #[test]
    fn tool_call_rules_cover_patch_terminal_and_read_skips() {
        let dir = tempfile::tempdir().unwrap();
        let graphite = dir.path().join(".graphite");
        std::fs::create_dir_all(&graphite).unwrap();
        std::fs::write(
            graphite.join("permissions.json"),
            r#"{"trusted":true,"rules":[
                {"tool":"edit","pattern":"**/.env","action":"deny","source":"project"},
                {"tool":"bash","pattern":"rm *","action":"deny","source":"managed"},
                {"tool":"read","pattern":"**/*.secret","action":"deny","source":"project"}
            ]}"#,
        )
        .unwrap();
        let workspace = dir.path().to_string_lossy().into_owned();
        let patch = json!({
            "workspace": workspace,
            "patch": "*** Begin Patch\n*** Add File: .env\n+SECRET=1\n*** End Patch"
        });
        let decision = evaluate_tool_call("developer.apply_patch", &patch).unwrap();
        assert_eq!(decision.action, RuleAction::Deny);
        let read = json!({"workspace": workspace, "path": "app.secret"});
        let decision = evaluate_tool_call("developer.file.read", &read).unwrap();
        assert_eq!(decision.action, RuleAction::Deny);
        let nested = dir.path().join("sub");
        std::fs::create_dir_all(&nested).unwrap();
        let decision = evaluate_bash_from(&nested, "rm -rf x").unwrap();
        assert_eq!(decision.action, RuleAction::Deny);
        assert!(evaluate_bash_from(&nested, "ls").is_none());
        let policy = load_project_policy(dir.path()).unwrap();
        assert!(read_path_skipped(&policy, &dir.path().join("app.secret")));
        assert!(!read_path_skipped(&policy, &dir.path().join("app.txt")));
    }
}
