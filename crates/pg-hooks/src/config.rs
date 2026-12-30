//! Hook configuration loading and turn-scoped runtime wrapper.

use std::{fs, path::Path, sync::Arc};

use serde::Deserialize;

use crate::{
    CommandHookExecutor, HookDecision, HookDispatcher, HookEvent, HookExecutor, HookInput,
    HookSource, HookSpec,
};

#[derive(Deserialize)]
#[serde(untagged)]
enum RawConfig {
    List(Vec<HookSpec>),
    Table(RawTable),
}

#[derive(Default, Deserialize)]
struct RawTable {
    #[serde(default)]
    trusted: bool,
    #[serde(default)]
    hooks: Vec<HookSpec>,
}

fn read_hooks_file(path: &Path, project_file: bool) -> Option<(Vec<HookSpec>, bool)> {
    let text = fs::read_to_string(path).ok()?;
    let raw: RawConfig = serde_json::from_str(&text).ok()?;
    let (trusted, mut hooks) = match raw {
        RawConfig::List(hooks) => (true, hooks),
        RawConfig::Table(table) => (table.trusted, table.hooks),
    };
    for hook in &mut hooks {
        if project_file {
            hook.source = HookSource::Project;
        } else if hook.source == HookSource::Project {
            hook.source = HookSource::User;
        }
    }
    Some((hooks, project_file && trusted))
}

/// Runtime hooks loaded from user config and an optional project workspace.
#[derive(Clone)]
pub struct HookRuntime {
    dispatcher: HookDispatcher,
    executor: Arc<dyn HookExecutor>,
    project_trusted: bool,
    cwd: String,
}

impl HookRuntime {
    pub fn new(
        dispatcher: HookDispatcher,
        executor: Arc<dyn HookExecutor>,
        project_trusted: bool,
    ) -> Self {
        Self {
            dispatcher,
            executor,
            project_trusted,
            cwd: ".".into(),
        }
    }

    pub fn with_cwd(mut self, cwd: impl Into<String>) -> Self {
        self.cwd = cwd.into();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.dispatcher.hooks().is_empty()
    }

    pub fn cwd(&self) -> &str {
        &self.cwd
    }

    pub fn project_trusted(&self) -> bool {
        self.project_trusted
    }

    pub fn runnable_count(&self, event: HookEvent, tool: Option<&str>) -> usize {
        self.dispatcher
            .runnable_count(event, tool, self.project_trusted)
    }

    fn hook_input(
        &self,
        event: HookEvent,
        tool: Option<&str>,
        arguments: serde_json::Value,
        session_id: &str,
    ) -> HookInput {
        HookInput {
            event,
            tool: tool.map(str::to_owned),
            arguments,
            session_id: session_id.to_owned(),
            cwd: self.cwd.clone(),
        }
    }

    pub fn dispatch(
        &self,
        event: HookEvent,
        tool: Option<&str>,
        arguments: serde_json::Value,
        session_id: &str,
    ) -> crate::DispatchResult {
        let input = self.hook_input(event, tool, arguments, session_id);
        self.dispatcher
            .dispatch(&input, self.project_trusted, self.executor.as_ref())
    }

    pub fn dispatch_pre_tool(
        &self,
        tool: &str,
        arguments: serde_json::Value,
        session_id: &str,
    ) -> crate::DispatchResult {
        let input = self.hook_input(HookEvent::PreToolUse, Some(tool), arguments, session_id);
        self.dispatcher
            .dispatch_pre_tool(&input, self.project_trusted, self.executor.as_ref())
    }

    pub fn dispatch_post_tool(
        &self,
        tool: &str,
        arguments: serde_json::Value,
        session_id: &str,
    ) -> crate::DispatchResult {
        let input = self.hook_input(HookEvent::PostToolUse, Some(tool), arguments, session_id);
        self.dispatcher
            .dispatch_post_tool(&input, self.project_trusted, self.executor.as_ref())
    }
}

/// Load user hooks from `<config_root>/hooks.json` and trusted project hooks
/// from `<workspace>/.graphite/hooks.json`.
pub fn load_runtime(config_root: &Path, workspace: Option<&Path>) -> HookRuntime {
    let mut hooks = Vec::new();
    if let Some((mut loaded, _)) = read_hooks_file(&config_root.join("hooks.json"), false) {
        hooks.append(&mut loaded);
    }
    let mut project_trusted = false;
    if let Some(workspace) = workspace
        && let Some((mut loaded, trusted)) =
            read_hooks_file(&workspace.join(".graphite").join("hooks.json"), true)
    {
        project_trusted = trusted;
        hooks.append(&mut loaded);
    }
    let cwd = workspace.unwrap_or(config_root);
    HookRuntime::new(
        HookDispatcher::new(hooks),
        Arc::new(CommandHookExecutor::default()),
        project_trusted,
    )
    .with_cwd(cwd.display().to_string())
}

/// Map a hook decision to a pre-tool blocking reason, if any.
pub fn denial_reason(decision: &HookDecision, prefix: &str) -> Option<String> {
    match decision {
        HookDecision::Allow => None,
        HookDecision::Ask(reason) => Some(format!("{prefix}_ASK: {reason}")),
        HookDecision::Deny(reason) => Some(format!("{prefix}_DENIED: {reason}")),
    }
}
