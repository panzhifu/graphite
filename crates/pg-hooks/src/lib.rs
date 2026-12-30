//! Lifecycle hooks with matcher, trust and fail-open/fail-closed semantics.

mod config;
mod executor;
pub use config::{HookRuntime, denial_reason, load_runtime};
pub use executor::CommandHookExecutor;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    PreToolUse,
    PostToolUse,
    SessionStart,
    BeforeTurn,
    AfterTurn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookSource {
    Managed,
    User,
    Project,
    Plugin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookSpec {
    pub name: String,
    pub event: HookEvent,
    #[serde(default)]
    pub matcher: Option<String>,
    pub command: String,
    #[serde(default = "default_source")]
    pub source: HookSource,
}

fn default_source() -> HookSource {
    HookSource::User
}

impl HookSpec {
    pub fn new(
        name: impl Into<String>,
        event: HookEvent,
        matcher: Option<&str>,
        command: impl Into<String>,
        source: HookSource,
    ) -> Self {
        Self {
            name: name.into(),
            event,
            matcher: matcher.map(str::to_owned),
            command: command.into(),
            source,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookInput {
    pub event: HookEvent,
    pub tool: Option<String>,
    pub arguments: Value,
    pub session_id: String,
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct HookOutput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deny: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

impl HookOutput {
    pub fn allow() -> Self {
        Self::default()
    }

    pub fn deny(reason: impl Into<String>) -> Self {
        Self {
            deny: Some(reason.into()),
            ..Self::default()
        }
    }

    pub fn ask(reason: impl Into<String>) -> Self {
        Self {
            ask: Some(reason.into()),
            ..Self::default()
        }
    }

    pub fn with_updated_input(mut self, input: Value) -> Self {
        self.updated_input = Some(input);
        self
    }

    pub fn with_context(mut self, context: impl Into<String>) -> Self {
        self.additional_context = Some(context.into());
        self
    }
}

pub trait HookExecutor: Send + Sync {
    fn run(&self, spec: &HookSpec, input: &HookInput) -> Result<HookOutput, String>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum HookDecision {
    Allow,
    Ask(String),
    Deny(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum HookRunStatus {
    Success,
    Denied,
    Asked,
    Failed(String),
    SkippedUntrusted,
    SkippedMatcher,
    SkippedDisabled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookRunResult {
    pub hook: String,
    pub status: HookRunStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DispatchResult {
    pub decision: HookDecision,
    pub updated_input: Option<Value>,
    pub additional_context: Vec<String>,
    pub results: Vec<HookRunResult>,
}

#[derive(Debug, Clone, Default)]
pub struct HookDispatcher {
    hooks: Vec<HookSpec>,
    disabled: Vec<String>,
}

impl HookDispatcher {
    pub fn new(hooks: Vec<HookSpec>) -> Self {
        Self {
            hooks,
            disabled: Vec::new(),
        }
    }

    pub fn disable(mut self, names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.disabled.extend(names.into_iter().map(Into::into));
        self
    }

    pub fn hooks(&self) -> &[HookSpec] {
        &self.hooks
    }

    pub fn runnable_count(
        &self,
        event: HookEvent,
        tool: Option<&str>,
        project_trusted: bool,
    ) -> usize {
        self.hooks
            .iter()
            .filter(|hook| self.eligible(hook, event, tool, project_trusted))
            .count()
    }

    fn eligible(
        &self,
        hook: &HookSpec,
        event: HookEvent,
        tool: Option<&str>,
        project_trusted: bool,
    ) -> bool {
        hook.event == event
            && !self.disabled.contains(&hook.name)
            && (project_trusted || hook.source != HookSource::Project)
            && matcher_allows(hook.matcher.as_deref(), tool)
    }

    /// Dispatch any lifecycle event. Healthy Deny blocks immediately; Ask
    /// never overrides Deny; executor errors fail open so a broken optional
    /// hook does not wedge the agent.
    pub fn dispatch(
        &self,
        input: &HookInput,
        project_trusted: bool,
        executor: &dyn HookExecutor,
    ) -> DispatchResult {
        let mut result = DispatchResult {
            decision: HookDecision::Allow,
            updated_input: None,
            additional_context: Vec::new(),
            results: Vec::new(),
        };
        for hook in &self.hooks {
            if hook.event != input.event {
                continue;
            }
            if !project_trusted && hook.source == HookSource::Project {
                result.results.push(HookRunResult {
                    hook: hook.name.clone(),
                    status: HookRunStatus::SkippedUntrusted,
                });
                continue;
            }
            if self.disabled.contains(&hook.name) {
                result.results.push(HookRunResult {
                    hook: hook.name.clone(),
                    status: HookRunStatus::SkippedDisabled,
                });
                continue;
            }
            if !matcher_allows(hook.matcher.as_deref(), input.tool.as_deref()) {
                result.results.push(HookRunResult {
                    hook: hook.name.clone(),
                    status: HookRunStatus::SkippedMatcher,
                });
                continue;
            }
            match executor.run(hook, input) {
                Ok(output) => {
                    if let Some(reason) = output.additional_context {
                        result.additional_context.push(reason);
                    }
                    if let Some(updated) = output.updated_input {
                        result.updated_input = Some(updated);
                    }
                    if let Some(reason) = output.deny {
                        result.decision = HookDecision::Deny(reason);
                        result.results.push(HookRunResult {
                            hook: hook.name.clone(),
                            status: HookRunStatus::Denied,
                        });
                        break;
                    }
                    if let Some(reason) = output.ask
                        && matches!(result.decision, HookDecision::Allow)
                    {
                        result.decision = HookDecision::Ask(reason);
                    }
                    result.results.push(HookRunResult {
                        hook: hook.name.clone(),
                        status: if matches!(result.decision, HookDecision::Ask(_)) {
                            HookRunStatus::Asked
                        } else {
                            HookRunStatus::Success
                        },
                    });
                }
                Err(error) => {
                    result.results.push(HookRunResult {
                        hook: hook.name.clone(),
                        status: HookRunStatus::Failed(error),
                    });
                }
            }
        }
        result
    }

    /// Dispatch a blocking pre-tool gate.
    pub fn dispatch_pre_tool(
        &self,
        input: &HookInput,
        project_trusted: bool,
        executor: &dyn HookExecutor,
    ) -> DispatchResult {
        self.dispatch(input, project_trusted, executor)
    }

    /// Post-tool hooks can deny/ask or add context but cannot rewrite already
    /// executed tool arguments.
    pub fn dispatch_post_tool(
        &self,
        input: &HookInput,
        project_trusted: bool,
        executor: &dyn HookExecutor,
    ) -> DispatchResult {
        let mut result = self.dispatch(input, project_trusted, executor);
        result.updated_input = None;
        result
    }
}

pub fn matcher_allows(matcher: Option<&str>, tool: Option<&str>) -> bool {
    let Some(pattern) = matcher.map(str::trim).filter(|pattern| !pattern.is_empty()) else {
        return true;
    };
    let Some(tool) = tool else {
        return true;
    };
    if pattern == "*" {
        return true;
    }
    glob_match(pattern, tool)
}

fn glob_match(pattern: &str, value: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let value: Vec<char> = value.chars().collect();
    let (mut p, mut v) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while v < value.len() {
        if p < pattern.len() && pattern[p] == '?' {
            p += 1;
            v += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            p += 1;
            mark = v;
        } else if p < pattern.len() && pattern[p] == value[v] {
            p += 1;
            v += 1;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            mark += 1;
            v = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct MapExecutor {
        outputs: std::collections::HashMap<String, Result<HookOutput, String>>,
    }

    impl HookExecutor for MapExecutor {
        fn run(&self, spec: &HookSpec, _input: &HookInput) -> Result<HookOutput, String> {
            self.outputs
                .get(&spec.name)
                .cloned()
                .unwrap_or_else(|| Ok(HookOutput::allow()))
        }
    }

    fn input() -> HookInput {
        HookInput {
            event: HookEvent::PreToolUse,
            tool: Some("developer.shell".into()),
            arguments: json!({"command":"ls"}),
            session_id: "s".into(),
            cwd: "/tmp".into(),
        }
    }

    #[test]
    fn dispatcher_filters_matcher_trust_disabled_and_collects_context() {
        let hooks = vec![
            HookSpec::new(
                "project",
                HookEvent::PreToolUse,
                Some("developer.*"),
                "project-hook",
                HookSource::Project,
            ),
            HookSpec::new(
                "deny",
                HookEvent::PreToolUse,
                Some("developer.shell"),
                "deny",
                HookSource::User,
            ),
            HookSpec::new(
                "context",
                HookEvent::PreToolUse,
                None,
                "context",
                HookSource::User,
            ),
        ];
        let mut outputs = std::collections::HashMap::new();
        outputs.insert("deny".into(), Ok(HookOutput::deny("blocked")));
        outputs.insert(
            "context".into(),
            Ok(HookOutput::allow()
                .with_context("extra context")
                .with_updated_input(json!({"command":"ls -la"}))),
        );
        let executor = MapExecutor { outputs };
        let dispatcher = HookDispatcher::new(hooks).disable(["disabled"]);
        let trusted = dispatcher.dispatch_pre_tool(&input(), true, &executor);
        assert_eq!(trusted.decision, HookDecision::Deny("blocked".into()));
        assert!(trusted.results.iter().any(|result| matches!(
            result,
            HookRunResult {
                hook,
                status: HookRunStatus::Success
            } if hook == "project"
        )));
        let untrusted = dispatcher.dispatch_pre_tool(&input(), false, &executor);
        assert!(untrusted.results.iter().any(|result| matches!(
            result,
            HookRunResult {
                hook,
                status: HookRunStatus::SkippedUntrusted
            } if hook == "project"
        )));
        assert_eq!(
            dispatcher.runnable_count(HookEvent::PreToolUse, Some("developer.shell"), false),
            2
        );
    }

    #[test]
    fn errors_fail_open_and_deny_beats_ask() {
        let hooks = vec![
            HookSpec::new(
                "broken",
                HookEvent::PreToolUse,
                None,
                "broken",
                HookSource::User,
            ),
            HookSpec::new("ask", HookEvent::PreToolUse, None, "ask", HookSource::User),
            HookSpec::new(
                "deny",
                HookEvent::PreToolUse,
                None,
                "deny",
                HookSource::User,
            ),
        ];
        let mut outputs = std::collections::HashMap::new();
        outputs.insert("broken".into(), Err("executor failed".into()));
        outputs.insert("ask".into(), Ok(HookOutput::ask("approval needed")));
        outputs.insert("deny".into(), Ok(HookOutput::deny("forbidden")));
        let executor = MapExecutor { outputs };
        let dispatcher = HookDispatcher::new(hooks);
        let result = dispatcher.dispatch_pre_tool(&input(), true, &executor);
        assert_eq!(result.decision, HookDecision::Deny("forbidden".into()));
        assert!(result.results.iter().any(|result| matches!(
            result,
            HookRunResult {
                hook,
                status: HookRunStatus::Failed(_)
            } if hook == "broken"
        )));
    }

    #[test]
    fn matcher_supports_globs() {
        assert!(matcher_allows(Some("developer.*"), Some("developer.shell")));
        assert!(matcher_allows(Some("*"), Some("anything")));
        assert!(!matcher_allows(Some("company.*"), Some("developer.shell")));
        assert!(matcher_allows(None, Some("anything")));
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pg-hooks-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|time| time.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn config_loader_filters_untrusted_project_hooks() {
        let root = temp_dir("config");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(workspace.join(".graphite")).unwrap();
        std::fs::write(
            root.join("hooks.json"),
            serde_json::to_string(&json!({
                "hooks": [{
                    "name": "user-hook",
                    "event": "pre_tool_use",
                    "matcher": "developer.shell",
                    "command": "true"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            workspace.join(".graphite/hooks.json"),
            serde_json::to_string(&json!({
                "trusted": false,
                "hooks": [{
                    "name": "project-hook",
                    "event": "pre_tool_use",
                    "matcher": "developer.shell",
                    "command": "true"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let untrusted = load_runtime(&root, Some(&workspace));
        assert_eq!(
            untrusted.runnable_count(HookEvent::PreToolUse, Some("developer.shell")),
            1
        );
        std::fs::write(
            workspace.join(".graphite/hooks.json"),
            serde_json::to_string(&json!({
                "trusted": true,
                "hooks": [{
                    "name": "project-hook",
                    "event": "pre_tool_use",
                    "matcher": "developer.shell",
                    "command": "true"
                }]
            }))
            .unwrap(),
        )
        .unwrap();
        let trusted = load_runtime(&root, Some(&workspace));
        assert_eq!(
            trusted.runnable_count(HookEvent::PreToolUse, Some("developer.shell")),
            2
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn command_executor_parses_json_decision() {
        let hooks = vec![HookSpec::new(
            "deny",
            HookEvent::PreToolUse,
            None,
            "printf '%s' '{\"deny\":\"blocked by script\"}'",
            HookSource::User,
        )];
        let dispatcher = HookDispatcher::new(hooks);
        let result = dispatcher.dispatch_pre_tool(&input(), true, &CommandHookExecutor::default());
        assert_eq!(
            result.decision,
            HookDecision::Deny("blocked by script".into())
        );
    }
}
