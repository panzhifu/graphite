//! Adapter from a resolved tool set to the `pg-agent-core` dispatcher trait.

use std::sync::Mutex;

use pg_agent_core::{AgentError, AgentResult, ToolDispatcher, ToolInvocation, ToolRisk, ToolSpec};
use serde_json::Value;

use crate::{ResolvedToolSet, ToolCall, ToolRegistry};

/// Step-bound dispatcher: the resolved set fixes which tools this model step
/// may call, while the registry re-checks live authorization on execution.
pub struct StepDispatcher<'a, C: Send, A: Send + Sync> {
    registry: &'a ToolRegistry<C, A>,
    access: &'a A,
    resolved: ResolvedToolSet,
    ctx: Mutex<C>,
}

impl<'a, C: Send, A: Send + Sync> StepDispatcher<'a, C, A> {
    pub fn new(
        registry: &'a ToolRegistry<C, A>,
        access: &'a A,
        resolved: ResolvedToolSet,
        ctx: C,
    ) -> Self {
        Self {
            registry,
            access,
            resolved,
            ctx: Mutex::new(ctx),
        }
    }

    pub fn resolved(&self) -> &ResolvedToolSet {
        &self.resolved
    }
}

impl<C: Send, A: Send + Sync> ToolDispatcher for StepDispatcher<'_, C, A> {
    fn specs(&self) -> Vec<ToolSpec> {
        self.resolved.specs().to_vec()
    }

    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.resolved
            .specs()
            .iter()
            .find(|spec| spec.name == name)
            .map(|spec| spec.risk)
    }

    fn execute(&self, name: &str, arguments: &Value) -> AgentResult<String> {
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("", "", &token);
        let mut ctx = self.ctx.lock().map_err(|_| unavailable(name))?;
        self.registry.execute_resolved(
            self.access,
            &self.resolved,
            name,
            &mut *ctx,
            &call,
            arguments,
        )
    }

    fn allows(&self, name: &str, arguments: &Value) -> bool {
        self.resolved.contains(name) && self.registry.allows(self.access, name, arguments)
    }

    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        let tool_call = ToolCall::new(
            call.session_id.as_str(),
            call.call_id.as_str(),
            call.cancellation,
        )
        .with_invocation(call);
        let mut ctx = self.ctx.lock().map_err(|_| unavailable(call.name))?;
        self.registry.execute_resolved(
            self.access,
            &self.resolved,
            call.name,
            &mut *ctx,
            &tool_call,
            call.arguments,
        )
    }
}

fn unavailable(name: &str) -> AgentError {
    AgentError::ToolFailed {
        name: name.into(),
        message: "tool unavailable".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_tool_api::{ToolOutputSpec, ToolRisk};
    use serde_json::json;

    struct Counter;

    impl Counter {
        fn new() -> Self {
            Self
        }
    }

    #[derive(Default, serde::Deserialize, schemars::JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct CounterArgs {
        #[serde(default)]
        text: Option<String>,
    }

    impl crate::Tool<u32> for Counter {
        type Args = CounterArgs;
        type Output = String;

        fn name(&self) -> &str {
            "test.echo"
        }

        fn description(&self, _ctx: &crate::ListToolsContext) -> String {
            "echo".into()
        }

        fn risk(&self) -> ToolRisk {
            ToolRisk::ReadOnly
        }

        fn output(&self) -> ToolOutputSpec {
            ToolOutputSpec::default()
        }

        fn execute(
            &self,
            ctx: &mut u32,
            _call: &ToolCall<'_>,
            args: CounterArgs,
        ) -> AgentResult<String> {
            *ctx += 1;
            Ok(args.text.unwrap_or_default())
        }
    }

    #[test]
    fn dispatches_against_resolved_set_and_context() {
        let mut registry = ToolRegistry::<u32, &str>::new().with_authorizer(|access, _, args| {
            *access == "agent" && args.is_none_or(|args| args.get("deny") != Some(&json!(true)))
        });
        registry.register(Counter::new());
        let restriction = crate::ToolRestriction::default();
        let resolved = registry.resolve(&"agent", &restriction);
        let dispatcher = StepDispatcher::new(&registry, &"agent", resolved, 0);
        assert_eq!(dispatcher.specs().len(), 1);
        assert_eq!(dispatcher.risk("test.echo"), Some(ToolRisk::ReadOnly));
        assert!(dispatcher.allows("test.echo", &json!({"text": "a"})));
        assert!(!dispatcher.allows("test.echo", &json!({"deny": true})));
        let result = dispatcher
            .execute("test.echo", &json!({"text": "ok"}))
            .unwrap();
        assert_eq!(result, "ok");
    }
}
