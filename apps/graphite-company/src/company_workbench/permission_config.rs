//! Optional project-level permission rules loaded from `.graphite/permissions.json`.

use std::path::Path;

use pg_shell::{
    PermissionPolicy, PermissionRule, PolicyDecision, RuleAction, RuleSource, RuleTool,
};
use serde::Deserialize;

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

/// Map a rule decision to a blocking check for shell and file mutations.
pub fn blocked_reason(decision: Option<PolicyDecision>) -> Option<String> {
    decision.and_then(|decision| {
        (decision.action == RuleAction::Deny).then(|| {
            format!(
                "PERMISSION_DENIED: {} ({:?})",
                decision.reason, decision.provenance
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_shell::DecisionProvenance;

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
        assert!(blocked_reason(shell).is_some());
        assert!(blocked_reason(None).is_none());
        assert!(
            policy
                .evaluate_path(RuleTool::Read, Path::new("/etc/passwd"))
                .is_some()
        );
    }
}
