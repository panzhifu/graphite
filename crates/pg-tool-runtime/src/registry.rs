//! Unified tool registry, authorization, restrictions and execution pipeline.

use std::{collections::BTreeMap, sync::Arc};

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_tool_api::{ToolCapability, ToolDecision, ToolGuardDenial, ToolOutputSpec};
use serde_json::Value;

use crate::policy::{ResolvedToolSet, ToolRestriction};
use crate::tool::{RegisterError, Registration, Tool, ToolCall};

type Authorizer<A> = dyn Fn(&A, &ToolSpec, Option<&Value>) -> bool + Send + Sync;
type Activation<A> = dyn Fn(&A) -> bool + Send + Sync;
type PreExecute<A> = dyn Fn(&A, &ToolSpec, &Value) -> ToolDecision + Send + Sync;
type Guard<A> = dyn Fn(&A, &ToolSpec, &Value) -> Option<ToolGuardDenial> + Send + Sync;
type PostExecute<A> =
    dyn Fn(&A, &ToolSpec, &Value, AgentResult<String>) -> AgentResult<String> + Send + Sync;
type ResultObserver<A> = dyn Fn(&A, &ToolSpec, &Value, &AgentResult<String>) + Send + Sync;

/// One-shot confirmation hook for pre-execute decisions that return `Ask`.
pub trait ToolApproval<A>: Send + Sync {
    fn approve(
        &self,
        access: &A,
        spec: &ToolSpec,
        arguments: &Value,
        call: &ToolCall<'_>,
    ) -> AgentResult<bool>;
}

/// Approval handler that accepts every ask decision. Tests and trusted local
/// hosts can opt into it explicitly.
pub struct AllowAllApproval;

impl<A> ToolApproval<A> for AllowAllApproval {
    fn approve(
        &self,
        _access: &A,
        _spec: &ToolSpec,
        _arguments: &Value,
        _call: &ToolCall<'_>,
    ) -> AgentResult<bool> {
        Ok(true)
    }
}

struct Registered<C, A> {
    generation: u64,
    tool: Box<dyn Tool<C>>,
    spec: ToolSpec,
    capability: Option<ToolCapability>,
    output: ToolOutputSpec,
    when: Option<Arc<Activation<A>>>,
}

/// The single tool registry. Visibility and argument authorization run through
/// the registered authorizer; execution always re-checks live access.
pub struct ToolRegistry<C, A> {
    tools: BTreeMap<String, Registered<C, A>>,
    next_generation: u64,
    authorize: Arc<Authorizer<A>>,
    pre_execute: Vec<Arc<PreExecute<A>>>,
    guards: Vec<Arc<Guard<A>>>,
    post_execute: Vec<Arc<PostExecute<A>>>,
    result_observers: Vec<Arc<ResultObserver<A>>>,
    approval: Option<Arc<dyn ToolApproval<A>>>,
}

impl<C, A> Default for ToolRegistry<C, A> {
    fn default() -> Self {
        Self {
            tools: BTreeMap::new(),
            next_generation: 0,
            authorize: Arc::new(|_, _, _| false),
            pre_execute: Vec::new(),
            guards: Vec::new(),
            post_execute: Vec::new(),
            result_observers: Vec::new(),
            approval: None,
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

    pub fn with_pre_execute(
        mut self,
        hook: impl Fn(&A, &ToolSpec, &Value) -> ToolDecision + Send + Sync + 'static,
    ) -> Self {
        self.pre_execute.push(Arc::new(hook));
        self
    }

    pub fn with_guard(
        mut self,
        guard: impl Fn(&A, &ToolSpec, &Value) -> Option<ToolGuardDenial> + Send + Sync + 'static,
    ) -> Self {
        self.guards.push(Arc::new(guard));
        self
    }

    pub fn with_post_execute(
        mut self,
        hook: impl Fn(&A, &ToolSpec, &Value, AgentResult<String>) -> AgentResult<String>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.post_execute.push(Arc::new(hook));
        self
    }

    pub fn with_result_observer(
        mut self,
        observer: impl Fn(&A, &ToolSpec, &Value, &AgentResult<String>) + Send + Sync + 'static,
    ) -> Self {
        self.result_observers.push(Arc::new(observer));
        self
    }

    pub fn with_approval(mut self, approval: impl ToolApproval<A> + 'static) -> Self {
        self.approval = Some(Arc::new(approval));
        self
    }

    /// Register a native tool. Duplicate names are rejected and the original
    /// binding stays in place.
    pub fn register<T: Tool<C> + 'static>(&mut self, tool: T) -> bool {
        self.register_with_disposer(tool).is_ok()
    }

    pub fn register_unique<T: Tool<C> + 'static>(&mut self, tool: T) -> bool {
        self.register(tool)
    }

    pub fn register_with_disposer<T: Tool<C> + 'static>(
        &mut self,
        tool: T,
    ) -> Result<Registration, RegisterError> {
        self.register_inner(tool, None)
    }

    pub fn register_conditional<T: Tool<C> + 'static>(
        &mut self,
        tool: T,
        when: impl Fn(&A) -> bool + Send + Sync + 'static,
    ) -> Result<Registration, RegisterError> {
        self.register_inner(tool, Some(Arc::new(when)))
    }

    fn register_inner<T: Tool<C> + 'static>(
        &mut self,
        tool: T,
        when: Option<Arc<Activation<A>>>,
    ) -> Result<Registration, RegisterError> {
        let spec = tool.spec();
        if spec.name.trim().is_empty() {
            return Err(RegisterError::EmptyName);
        }
        if self.tools.contains_key(&spec.name) {
            return Err(RegisterError::DuplicateName);
        }
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        let name = spec.name.clone();
        let capability = tool.capability();
        let output = tool.output();
        self.tools.insert(
            name.clone(),
            Registered {
                generation,
                tool: Box::new(tool),
                spec,
                capability,
                output,
                when,
            },
        );
        Ok(Registration { name, generation })
    }

    /// Remove the exact registration generation behind `registration`.
    pub fn unregister(&mut self, registration: &Registration) -> bool {
        let matches = self
            .tools
            .get(&registration.name)
            .is_some_and(|tool| tool.generation == registration.generation);
        if matches {
            self.tools.remove(&registration.name);
        }
        matches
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

    fn active(&self, access: &A, tool: &Registered<C, A>) -> bool {
        tool.when.as_ref().is_none_or(|when| when(access))
            && (self.authorize)(access, &tool.spec, None)
    }

    pub fn discover(&self, access: &A) -> Vec<ToolSpec> {
        self.discover_restricted(access, &ToolRestriction::default())
    }

    pub fn discover_restricted(&self, access: &A, restriction: &ToolRestriction) -> Vec<ToolSpec> {
        self.tools
            .iter()
            .filter(|(name, tool)| restriction.permits(name) && self.active(access, tool))
            .map(|(_, tool)| tool.spec.clone())
            .collect()
    }

    pub fn allows(&self, access: &A, name: &str, arguments: &Value) -> bool {
        self.allows_restricted(access, &ToolRestriction::default(), name, arguments)
    }

    pub fn allows_restricted(
        &self,
        access: &A,
        restriction: &ToolRestriction,
        name: &str,
        arguments: &Value,
    ) -> bool {
        restriction.permits(name)
            && self.tools.get(name).is_some_and(|tool| {
                self.active(access, tool) && (self.authorize)(access, &tool.spec, Some(arguments))
            })
    }

    /// Resolve the step-owned tool set once, filtering restrictions and
    /// conditional activations.
    pub fn resolve(&self, access: &A, restriction: &ToolRestriction) -> ResolvedToolSet {
        let mut specs = Vec::new();
        let mut generations = BTreeMap::new();
        for (name, tool) in &self.tools {
            if restriction.permits(name) && self.active(access, tool) {
                specs.push(tool.spec.clone());
                generations.insert(name.clone(), tool.generation);
            }
        }
        ResolvedToolSet::new(specs, generations)
    }

    pub fn execute(
        &self,
        access: &A,
        name: &str,
        ctx: &mut C,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let restriction = ToolRestriction::default();
        self.execute_inner(
            access,
            ctx,
            call,
            Invocation {
                name,
                arguments,
                expected_generation: None,
                restriction: &restriction,
            },
        )
    }

    pub fn execute_restricted(
        &self,
        access: &A,
        restriction: &ToolRestriction,
        name: &str,
        ctx: &mut C,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        self.execute_inner(
            access,
            ctx,
            call,
            Invocation {
                name,
                arguments,
                expected_generation: None,
                restriction,
            },
        )
    }

    pub fn execute_resolved(
        &self,
        access: &A,
        resolved: &ResolvedToolSet,
        name: &str,
        ctx: &mut C,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let expected_generation = resolved.generation(name);
        let restriction = ToolRestriction::default();
        self.execute_inner(
            access,
            ctx,
            call,
            Invocation {
                name,
                arguments,
                expected_generation,
                restriction: &restriction,
            },
        )
    }

    fn execute_inner(
        &self,
        access: &A,
        ctx: &mut C,
        call: &ToolCall<'_>,
        invocation: Invocation<'_>,
    ) -> AgentResult<String> {
        let Invocation {
            name,
            arguments,
            expected_generation,
            restriction,
        } = invocation;
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| AgentError::UnknownTool(name.into()))?;
        if expected_generation.is_some_and(|generation| tool.generation != generation) {
            return Err(unavailable(name));
        }
        if !self.allows_restricted(access, restriction, name, arguments) {
            return Err(unavailable(name));
        }
        for hook in &self.pre_execute {
            match hook(access, &tool.spec, arguments) {
                ToolDecision::Allow => {}
                ToolDecision::Deny => return Err(denied(name, "tool denied")),
                ToolDecision::Ask => {
                    let approved = match &self.approval {
                        Some(approval) => approval.approve(access, &tool.spec, arguments, call)?,
                        None => false,
                    };
                    if !approved {
                        return Err(denied(name, "approval required"));
                    }
                }
            }
        }
        for guard in &self.guards {
            if let Some(denial) = guard(access, &tool.spec, arguments) {
                return Err(denied(name, denial.reason));
            }
        }
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let mut result = tool.tool.execute(ctx, call, arguments);
        if call.cancellation.is_cancelled() {
            result = Err(AgentError::Cancelled);
        }
        for hook in &self.post_execute {
            result = hook(access, &tool.spec, arguments, result);
        }
        for observer in &self.result_observers {
            observer(access, &tool.spec, arguments, &result);
        }
        result
    }
}

struct Invocation<'a> {
    name: &'a str,
    arguments: &'a Value,
    expected_generation: Option<u64>,
    restriction: &'a ToolRestriction,
}

fn unavailable(name: &str) -> AgentError {
    AgentError::ToolFailed {
        name: name.into(),
        message: "tool unavailable".into(),
    }
}

fn denied(name: &str, reason: impl Into<String>) -> AgentError {
    AgentError::ToolFailed {
        name: name.into(),
        message: reason.into(),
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
        let token = pg_agent_core::CancellationToken::default();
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
        let token = pg_agent_core::CancellationToken::default();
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
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let mut state = State::default();
        assert!(matches!(
            registry.execute(&"agent", "missing", &mut state, &call, &json!({})),
            Err(AgentError::UnknownTool(_))
        ));
        let token = pg_agent_core::CancellationToken::default();
        token.cancel();
        let call = ToolCall::new("s", "c", &token);
        assert!(matches!(
            registry.execute(&"agent", "echo.echo", &mut state, &call, &json!({})),
            Err(AgentError::Cancelled)
        ));
    }

    #[test]
    fn restriction_and_conditional_activation_filter_tools() {
        let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
        registry
            .register_conditional(echo(), |access| *access != "child")
            .unwrap();
        let restriction = ToolRestriction::deny(["echo.echo"]);
        assert!(
            registry
                .discover_restricted(&"agent", &restriction)
                .is_empty()
        );
        assert!(registry.discover(&"child").is_empty());
        assert_eq!(registry.discover(&"agent").len(), 1);
    }

    #[test]
    fn disposer_removes_only_the_registered_generation() {
        let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
        let first = registry.register_with_disposer(echo()).unwrap();
        assert!(registry.unregister(&first));
        let second = registry.register_with_disposer(echo()).unwrap();
        assert!(!registry.unregister(&first));
        assert!(registry.contains("echo.echo"));
        assert!(registry.unregister(&second));
        assert!(!registry.contains("echo.echo"));
    }

    #[test]
    fn pipeline_runs_pre_guard_post_and_result_hooks() {
        let events = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
        let pre = events.clone();
        let guard = events.clone();
        let post = events.clone();
        let observed = events.clone();
        let mut registry = ToolRegistry::<State, &str>::new()
            .with_authorizer(|_, _, _| true)
            .with_pre_execute(move |_, _, _| {
                pre.lock().unwrap().push("pre");
                ToolDecision::Ask
            })
            .with_approval(AllowAllApproval)
            .with_guard(move |_, _, _| {
                guard.lock().unwrap().push("guard");
                None
            })
            .with_post_execute(move |_, _, _, result| {
                post.lock().unwrap().push("post");
                result.map(|text| format!("[{text}]"))
            })
            .with_result_observer(move |_, _, _, _| {
                observed.lock().unwrap().push("result");
            });
        registry.register(echo());
        let token = pg_agent_core::CancellationToken::default();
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
        assert_eq!(out, "[hi]");
        assert_eq!(
            &*events.lock().unwrap(),
            &["pre", "guard", "post", "result"]
        );
    }

    #[test]
    fn pre_deny_and_guard_deny_stop_before_body() {
        let mut registry = ToolRegistry::<State, &str>::new()
            .with_authorizer(|_, _, _| true)
            .with_pre_execute(|_, _, _| ToolDecision::Deny);
        registry.register(echo());
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let mut state = State::default();
        assert!(
            registry
                .execute(&"agent", "echo.echo", &mut state, &call, &json!({}))
                .is_err()
        );
        assert_eq!(state.calls, 0);

        let mut registry = ToolRegistry::<State, &str>::new()
            .with_authorizer(|_, _, _| true)
            .with_guard(move |_, _, _| Some(ToolGuardDenial::new("blocked")));
        registry.register(echo());
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        assert!(
            registry
                .execute(&"agent", "echo.echo", &mut state, &call, &json!({}))
                .is_err()
        );
    }

    #[test]
    fn resolved_set_invalidates_after_replacement() {
        let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
        let first = registry.register_conditional(echo(), |_| true).unwrap();
        let resolved = registry.resolve(&"agent", &ToolRestriction::default());
        assert!(resolved.contains("echo.echo"));
        let token = pg_agent_core::CancellationToken::default();
        let call = ToolCall::new("s", "c", &token);
        let mut state = State::default();
        registry
            .execute_resolved(
                &"agent",
                &resolved,
                "echo.echo",
                &mut state,
                &call,
                &json!({}),
            )
            .unwrap();
        registry.unregister(&first);
        registry.register_with_disposer(echo()).unwrap();
        assert!(
            registry
                .execute_resolved(
                    &"agent",
                    &resolved,
                    "echo.echo",
                    &mut state,
                    &call,
                    &json!({})
                )
                .is_err()
        );
    }
}
