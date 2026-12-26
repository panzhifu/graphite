//! Unified tool registry and dispatch foundation.
//!
//! The runtime is generic over the host execution context `C` and access
//! identity `A`, so canvas, company, workflow and developer tools can share
//! one registry without coupling the runtime to canvas types.

use std::{collections::BTreeMap, sync::Arc};

use pg_agent_core::{AgentError, AgentResult, CancellationToken, ToolRisk, ToolSpec};
use pg_tool_api::{ToolCapability, ToolOutputSpec};
use serde_json::Value;

/// Per-call identity and cancellation passed to every tool body.
pub struct ToolCall<'a> {
    pub session_id: &'a str,
    pub call_id: &'a str,
    pub cancellation: &'a CancellationToken,
}

impl<'a> ToolCall<'a> {
    pub fn new(session_id: &'a str, call_id: &'a str, cancellation: &'a CancellationToken) -> Self {
        Self {
            session_id,
            call_id,
            cancellation,
        }
    }
}

/// A native tool implementation bound to a host context type.
pub trait Tool<C>: Send + Sync {
    fn spec(&self) -> ToolSpec;

    /// Capability required to see and invoke this tool. Defaults to the tool
    /// name when omitted; the permission layer may override this per host.
    fn capability(&self) -> Option<ToolCapability> {
        None
    }

    /// Declared canonical output contract. Defaults to a JSON string.
    fn output(&self) -> ToolOutputSpec {
        ToolOutputSpec::default()
    }

    fn execute(&self, ctx: &mut C, call: &ToolCall<'_>, arguments: &Value) -> AgentResult<String>;
}

type Authorizer<A> = dyn Fn(&A, &ToolSpec, Option<&Value>) -> bool + Send + Sync;

struct Registered<C> {
    tool: Box<dyn Tool<C>>,
    spec: ToolSpec,
    capability: Option<ToolCapability>,
    output: ToolOutputSpec,
}

/// The single tool registry. Visibility and argument authorization run through
/// the registered authorizer; execution always re-checks live access.
pub struct ToolRegistry<C, A> {
    tools: BTreeMap<String, Registered<C>>,
    authorize: Arc<Authorizer<A>>,
}

impl<C, A> Default for ToolRegistry<C, A> {
    fn default() -> Self {
        Self {
            tools: BTreeMap::new(),
            authorize: Arc::new(|_, _, _| false),
        }
    }
}

impl<C, A> ToolRegistry<C, A> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_authorizer(
        mut self,
        check: impl Fn(&A, &ToolSpec, Option<&Value>) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.authorize = Arc::new(check);
        self
    }

    /// Register a native tool. Duplicate names are rejected and the original
    /// binding stays in place.
    pub fn register<T: Tool<C> + 'static>(&mut self, tool: T) -> bool {
        let spec = tool.spec();
        if spec.name.trim().is_empty() || self.tools.contains_key(&spec.name) {
            return false;
        }
        let capability = tool.capability();
        let output = tool.output();
        self.tools.insert(
            spec.name.clone(),
            Registered {
                tool: Box::new(tool),
                spec,
                capability,
                output,
            },
        );
        true
    }

    pub fn register_unique<T: Tool<C> + 'static>(&mut self, tool: T) -> bool {
        self.register(tool)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools.values().map(|tool| tool.spec.clone()).collect()
    }

    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.tools.get(name).map(|tool| tool.spec.risk)
    }

    pub fn capability(&self, name: &str) -> Option<ToolCapability> {
        self.tools.get(name).and_then(|tool| {
            tool.capability
                .clone()
                .or_else(|| ToolCapability::parse(&tool.spec.name).ok())
        })
    }

    pub fn output(&self, name: &str) -> Option<&ToolOutputSpec> {
        self.tools.get(name).map(|tool| &tool.output)
    }

    /// Tools visible to `access`, sorted by stable tool name.
    pub fn discover(&self, access: &A) -> Vec<ToolSpec> {
        self.tools
            .values()
            .filter(|tool| (self.authorize)(access, &tool.spec, None))
            .map(|tool| tool.spec.clone())
            .collect()
    }

    /// Visibility plus argument-level authorization. Execution uses the same
    /// check again immediately before invoking the tool body.
    pub fn allows(&self, access: &A, name: &str, arguments: &Value) -> bool {
        self.tools.get(name).is_some_and(|tool| {
            (self.authorize)(access, &tool.spec, None)
                && (self.authorize)(access, &tool.spec, Some(arguments))
        })
    }

    pub fn execute(
        &self,
        access: &A,
        name: &str,
        ctx: &mut C,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| AgentError::UnknownTool(name.into()))?;
        if !self.allows(access, name, arguments) {
            return Err(AgentError::ToolFailed {
                name: name.into(),
                message: "tool unavailable".into(),
            });
        }
        let result = tool.tool.execute(ctx, call, arguments);
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_tool_api::ToolRisk;
    use serde_json::json;

    #[derive(Default)]
    struct State {
        calls: usize,
    }

    struct Echo {
        capability: Option<ToolCapability>,
    }

    impl Tool<State> for Echo {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "echo.echo".into(),
                description: "echo".into(),
                parameters: json!({"type": "object"}),
                risk: ToolRisk::ReadOnly,
            }
        }

        fn capability(&self) -> Option<ToolCapability> {
            self.capability.clone()
        }

        fn execute(
            &self,
            ctx: &mut State,
            call: &ToolCall<'_>,
            arguments: &Value,
        ) -> AgentResult<String> {
            if call.cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            ctx.calls += 1;
            Ok(arguments["text"].as_str().unwrap_or("").to_owned())
        }
    }

    fn echo() -> Echo {
        Echo {
            capability: Some(ToolCapability::parse("company.message.send").unwrap()),
        }
    }

    #[test]
    fn registers_and_executes_with_context() {
        let mut registry =
            ToolRegistry::<State, &str>::new().with_authorizer(|access, _, _| *access == "agent");
        assert!(registry.register(echo()));
        assert!(!registry.register(echo()));
        let token = CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let mut state = State::default();
        let out = registry
            .execute(
                &"agent",
                "echo.echo",
                &mut state,
                &call,
                &json!({"text": "hi"}),
            )
            .unwrap();
        assert_eq!(out, "hi");
        assert_eq!(state.calls, 1);
        assert!(
            registry
                .execute(&"child", "echo.echo", &mut state, &call, &json!({}))
                .is_err()
        );
        assert_eq!(state.calls, 1);
    }

    #[test]
    fn discovery_and_capability_are_exposed() {
        let mut registry =
            ToolRegistry::<State, &str>::new().with_authorizer(|access, _, _| *access == "agent");
        registry.register(echo());
        assert_eq!(registry.discover(&"agent").len(), 1);
        assert!(registry.discover(&"child").is_empty());
        assert_eq!(
            registry.capability("echo.echo").unwrap().as_str(),
            "company.message.send"
        );
        assert_eq!(registry.risk("echo.echo"), Some(ToolRisk::ReadOnly));
        assert!(registry.output("echo.echo").is_some());
    }

    #[test]
    fn argument_level_deny_blocks_execution() {
        let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|access, _, args| {
            *access == "agent" && args.is_none_or(|args| args.get("allowed") == Some(&json!(true)))
        });
        registry.register(echo());
        let token = CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let mut state = State::default();
        assert!(
            registry
                .execute(
                    &"agent",
                    "echo.echo",
                    &mut state,
                    &call,
                    &json!({"allowed": false})
                )
                .is_err()
        );
        assert_eq!(state.calls, 0);
        assert!(
            registry
                .execute(
                    &"agent",
                    "echo.echo",
                    &mut state,
                    &call,
                    &json!({"allowed": true})
                )
                .is_ok()
        );
    }

    #[test]
    fn cancellation_and_unknown_tool_are_structured_errors() {
        let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
        registry.register(echo());
        let token = CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let mut state = State::default();
        assert!(matches!(
            registry.execute(&"agent", "missing", &mut state, &call, &json!({})),
            Err(AgentError::UnknownTool(_))
        ));
        let token = CancellationToken::default();
        token.cancel();
        let call = ToolCall::new("s", "c", &token);
        assert!(matches!(
            registry.execute(&"agent", "echo.echo", &mut state, &call, &json!({})),
            Err(AgentError::Cancelled)
        ));
    }
}
