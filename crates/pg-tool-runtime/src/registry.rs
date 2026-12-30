//! Unified tool registry, authorization, restrictions and execution pipeline.

use std::{collections::BTreeMap, sync::Arc};

use pg_agent_core::{AgentError, AgentResult, ToolRisk, ToolSpec};
use pg_tool_api::{ToolCapability, ToolContent, ToolDecision, ToolGuardDenial, ToolOutputSpec};
use serde_json::Value;

use crate::around::ToolAround;
use crate::policy::{ResolvedToolSet, ToolRestriction};
use crate::schema::validate_output;
use crate::tool::{
    ListToolsContext, RegisterError, Registration, Tool, ToolAdapter, ToolCall, ToolDispatch,
};

type Authorizer<A> = dyn Fn(&A, &ToolSpec, Option<&Value>) -> bool + Send + Sync;
type CapabilityGate<A> = dyn Fn(&A, &ToolCapability) -> bool + Send + Sync;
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
    tool: Box<dyn ToolDispatch<C>>,
    spec: ToolSpec,
    capability: Option<ToolCapability>,
    output: ToolOutputSpec,
    when: Option<Arc<Activation<A>>>,
}

/// The single tool registry. Visibility and argument authorization run through
/// the registered authorizer; execution always re-checks live access.
pub struct ToolRegistry<C, A> {
    tools: BTreeMap<String, Registered<C, A>>,
    scoped: BTreeMap<String, BTreeMap<String, Registered<C, A>>>,
    next_generation: u64,
    authorize: Arc<Authorizer<A>>,
    capability_gate: Option<Arc<CapabilityGate<A>>>,
    pre_execute: Vec<Arc<PreExecute<A>>>,
    guards: Vec<Arc<Guard<A>>>,
    post_execute: Vec<Arc<PostExecute<A>>>,
    result_observers: Vec<Arc<ResultObserver<A>>>,
    approval: Option<Arc<dyn ToolApproval<A>>>,
    around: Vec<Arc<dyn ToolAround<A>>>,
}

impl<C, A> Default for ToolRegistry<C, A> {
    fn default() -> Self {
        Self {
            tools: BTreeMap::new(),
            scoped: BTreeMap::new(),
            next_generation: 0,
            authorize: Arc::new(|_, _, _| false),
            capability_gate: None,
            pre_execute: Vec::new(),
            guards: Vec::new(),
            post_execute: Vec::new(),
            result_observers: Vec::new(),
            approval: None,
            around: Vec::new(),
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

    /// Optional capability-level gate applied to every discovered or invoked
    /// tool, using the tool's declared capability (or its name as fallback).
    pub fn with_capability_gate(
        mut self,
        check: impl Fn(&A, &ToolCapability) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.capability_gate = Some(Arc::new(check));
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

    /// Add an around wrapper. Wrappers run outermost-first around the tool
    /// body and receive the live call metadata.
    pub fn with_around(mut self, around: impl ToolAround<A> + 'static) -> Self {
        self.around.push(Arc::new(around));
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
        self.register_inner(None, tool, None)
    }

    pub fn register_conditional<T: Tool<C> + 'static>(
        &mut self,
        tool: T,
        when: impl Fn(&A) -> bool + Send + Sync + 'static,
    ) -> Result<Registration, RegisterError> {
        self.register_inner(None, tool, Some(Arc::new(when)))
    }

    pub fn register_scoped<T: Tool<C> + 'static>(
        &mut self,
        scope: impl Into<String>,
        tool: T,
    ) -> bool {
        self.register_scoped_with_disposer(scope, tool).is_ok()
    }

    pub fn register_scoped_with_disposer<T: Tool<C> + 'static>(
        &mut self,
        scope: impl Into<String>,
        tool: T,
    ) -> Result<Registration, RegisterError> {
        let scope = scope.into();
        if scope.trim().is_empty() {
            return Err(RegisterError::EmptyName);
        }
        self.register_inner(Some(scope), tool, None)
    }

    pub fn register_conditional_scoped<T: Tool<C> + 'static>(
        &mut self,
        scope: impl Into<String>,
        tool: T,
        when: impl Fn(&A) -> bool + Send + Sync + 'static,
    ) -> Result<Registration, RegisterError> {
        let scope = scope.into();
        if scope.trim().is_empty() {
            return Err(RegisterError::EmptyName);
        }
        self.register_inner(Some(scope), tool, Some(Arc::new(when)))
    }

    fn register_inner<T: Tool<C> + 'static>(
        &mut self,
        scope: Option<String>,
        tool: T,
        when: Option<Arc<Activation<A>>>,
    ) -> Result<Registration, RegisterError> {
        let tool: Box<dyn ToolDispatch<C>> = Box::new(ToolAdapter::new(tool));
        let spec = tool.spec(&ListToolsContext::default());
        if spec.name.trim().is_empty() {
            return Err(RegisterError::EmptyName);
        }
        let duplicate = match &scope {
            Some(scope) => self
                .scoped
                .get(scope)
                .is_some_and(|layer| layer.contains_key(&spec.name)),
            None => self.tools.contains_key(&spec.name),
        };
        if duplicate {
            return Err(RegisterError::DuplicateName);
        }
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        let name = spec.name.clone();
        let capability = tool.capability();
        let output = tool.output();
        let registered = Registered {
            generation,
            tool,
            spec,
            capability,
            output,
            when,
        };
        if let Some(scope) = &scope {
            self.scoped
                .entry(scope.clone())
                .or_default()
                .insert(name.clone(), registered);
        } else {
            self.tools.insert(name.clone(), registered);
        }
        Ok(Registration {
            name,
            generation,
            scope,
        })
    }

    /// Remove the exact registration generation behind `registration`.
    pub fn unregister(&mut self, registration: &Registration) -> bool {
        let matches = match &registration.scope {
            Some(scope) => self.scoped.get(scope).and_then(|layer| {
                layer
                    .get(&registration.name)
                    .filter(|tool| tool.generation == registration.generation)
                    .map(|_| ())
            }),
            None => self
                .tools
                .get(&registration.name)
                .filter(|tool| tool.generation == registration.generation)
                .map(|_| ()),
        }
        .is_some();
        if matches {
            match &registration.scope {
                Some(scope) => {
                    if let Some(layer) = self.scoped.get_mut(scope) {
                        layer.remove(&registration.name);
                    }
                }
                None => {
                    self.tools.remove(&registration.name);
                }
            }
        }
        matches
    }

    fn get_tool(&self, scope: Option<&str>, name: &str) -> Option<&Registered<C, A>> {
        scope
            .and_then(|scope| self.scoped.get(scope))
            .and_then(|layer| layer.get(name))
            .or_else(|| self.tools.get(name))
    }

    fn visible_tools(&self, scope: Option<&str>) -> BTreeMap<&str, &Registered<C, A>> {
        let mut tools: BTreeMap<_, _> = self
            .tools
            .iter()
            .map(|(name, tool)| (name.as_str(), tool))
            .collect();
        if let Some(scope) = scope
            && let Some(layer) = self.scoped.get(scope)
        {
            for (name, tool) in layer {
                tools.insert(name.as_str(), tool);
            }
        }
        tools
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    pub fn contains_in(&self, scope: Option<&str>, name: &str) -> bool {
        self.get_tool(scope, name).is_some()
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        self.tools.values().map(|tool| tool.spec.clone()).collect()
    }

    pub fn specs_in(&self, scope: Option<&str>) -> Vec<ToolSpec> {
        self.visible_tools(scope)
            .values()
            .map(|tool| tool.spec.clone())
            .collect()
    }

    pub fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.tools.get(name).map(|tool| tool.spec.risk)
    }

    pub fn risk_in(&self, scope: Option<&str>, name: &str) -> Option<ToolRisk> {
        self.get_tool(scope, name).map(|tool| tool.spec.risk)
    }

    pub fn capability(&self, name: &str) -> Option<ToolCapability> {
        self.tools.get(name).and_then(tool_capability)
    }

    pub fn capability_in(&self, scope: Option<&str>, name: &str) -> Option<ToolCapability> {
        self.get_tool(scope, name).and_then(tool_capability)
    }

    pub fn output(&self, name: &str) -> Option<&ToolOutputSpec> {
        self.tools.get(name).map(|tool| &tool.output)
    }

    pub fn output_in(&self, scope: Option<&str>, name: &str) -> Option<&ToolOutputSpec> {
        self.get_tool(scope, name).map(|tool| &tool.output)
    }

    /// Render a successful tool output through the tool's declared projection.
    pub fn render_output(
        &self,
        scope: Option<&str>,
        name: &str,
        arguments: &Value,
        output: &str,
    ) -> AgentResult<Vec<ToolContent>> {
        let tool = self
            .get_tool(scope, name)
            .ok_or_else(|| AgentError::UnknownTool(name.into()))?;
        Ok(tool.tool.render(arguments, output))
    }

    fn active(&self, access: &A, tool: &Registered<C, A>) -> bool {
        if !tool.when.as_ref().is_none_or(|when| when(access))
            || !(self.authorize)(access, &tool.spec, None)
        {
            return false;
        }
        match (&self.capability_gate, tool_capability(tool)) {
            (Some(gate), Some(capability)) => gate(access, &capability),
            (Some(_), None) => false,
            (None, _) => true,
        }
    }

    pub fn discover(&self, access: &A) -> Vec<ToolSpec> {
        self.discover_restricted(access, &ToolRestriction::default())
    }

    pub fn discover_in(
        &self,
        access: &A,
        scope: Option<&str>,
        restriction: &ToolRestriction,
    ) -> Vec<ToolSpec> {
        self.visible_tools(scope)
            .into_iter()
            .filter(|(name, tool)| restriction.permits(name) && self.active(access, tool))
            .map(|(_, tool)| tool.spec.clone())
            .collect()
    }

    pub fn discover_restricted(&self, access: &A, restriction: &ToolRestriction) -> Vec<ToolSpec> {
        self.discover_in(access, None, restriction)
    }

    pub fn discover_with_context(
        &self,
        access: &A,
        restriction: &ToolRestriction,
        context: &ListToolsContext,
    ) -> Vec<ToolSpec> {
        self.discover_in_with_context(access, None, restriction, context)
    }

    pub fn discover_in_with_context(
        &self,
        access: &A,
        scope: Option<&str>,
        restriction: &ToolRestriction,
        context: &ListToolsContext,
    ) -> Vec<ToolSpec> {
        self.visible_tools(scope)
            .into_iter()
            .filter(|(name, tool)| {
                restriction.permits(name)
                    && self.active(access, tool)
                    && tool.tool.should_list(context)
            })
            .map(|(_, tool)| tool.tool.spec(context))
            .collect()
    }

    pub fn allows(&self, access: &A, name: &str, arguments: &Value) -> bool {
        self.allows_in(access, None, &ToolRestriction::default(), name, arguments)
    }

    pub fn allows_in(
        &self,
        access: &A,
        scope: Option<&str>,
        restriction: &ToolRestriction,
        name: &str,
        arguments: &Value,
    ) -> bool {
        restriction.permits(name)
            && self.get_tool(scope, name).is_some_and(|tool| {
                self.active(access, tool) && (self.authorize)(access, &tool.spec, Some(arguments))
            })
    }

    pub fn allows_restricted(
        &self,
        access: &A,
        restriction: &ToolRestriction,
        name: &str,
        arguments: &Value,
    ) -> bool {
        self.allows_in(access, None, restriction, name, arguments)
    }

    /// Resolve the step-owned tool set once, filtering restrictions and
    /// conditional activations.
    pub fn resolve(&self, access: &A, restriction: &ToolRestriction) -> ResolvedToolSet {
        self.resolve_in(access, None, restriction)
    }

    pub fn resolve_with_context(
        &self,
        access: &A,
        restriction: &ToolRestriction,
        context: &ListToolsContext,
    ) -> ResolvedToolSet {
        self.resolve_in_with_context(access, None, restriction, context)
    }

    pub fn resolve_in(
        &self,
        access: &A,
        scope: Option<&str>,
        restriction: &ToolRestriction,
    ) -> ResolvedToolSet {
        self.resolve_in_with_context(access, scope, restriction, &ListToolsContext::default())
    }

    pub fn resolve_in_with_context(
        &self,
        access: &A,
        scope: Option<&str>,
        restriction: &ToolRestriction,
        context: &ListToolsContext,
    ) -> ResolvedToolSet {
        let mut specs = Vec::new();
        let mut generations = BTreeMap::new();
        for (name, tool) in self.visible_tools(scope) {
            if restriction.permits(name)
                && self.active(access, tool)
                && tool.tool.should_list(context)
            {
                specs.push(tool.tool.spec(context));
                generations.insert(name.to_owned(), tool.generation);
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
        self.execute_with_policy(
            access,
            CallPolicy {
                scope: None,
                restriction: &restriction,
                resolved: None,
            },
            name,
            ctx,
            call,
            arguments,
        )
    }

    pub fn execute_scoped(
        &self,
        access: &A,
        scope: &str,
        name: &str,
        ctx: &mut C,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let restriction = ToolRestriction::default();
        self.execute_with_policy(
            access,
            CallPolicy {
                scope: Some(scope),
                restriction: &restriction,
                resolved: None,
            },
            name,
            ctx,
            call,
            arguments,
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
        self.execute_with_policy(
            access,
            CallPolicy {
                scope: None,
                restriction,
                resolved: None,
            },
            name,
            ctx,
            call,
            arguments,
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
        let restriction = ToolRestriction::default();
        self.execute_with_policy(
            access,
            CallPolicy {
                scope: None,
                restriction: &restriction,
                resolved: Some(resolved),
            },
            name,
            ctx,
            call,
            arguments,
        )
    }

    pub fn execute_with_policy(
        &self,
        access: &A,
        policy: CallPolicy<'_>,
        name: &str,
        ctx: &mut C,
        call: &ToolCall<'_>,
        arguments: &Value,
    ) -> AgentResult<String> {
        let expected_generation = policy.resolved.and_then(|set| set.generation(name));
        self.execute_inner(
            access,
            ctx,
            call,
            Invocation {
                scope: policy.scope,
                name,
                arguments,
                expected_generation,
                restriction: policy.restriction,
            },
        )
    }

    fn run_around(
        &self,
        hooks: &[Arc<dyn ToolAround<A>>],
        access: &A,
        spec: &ToolSpec,
        arguments: &Value,
        call: &ToolCall<'_>,
        next: &mut dyn FnMut() -> AgentResult<String>,
    ) -> AgentResult<String> {
        let Some((hook, rest)) = hooks.split_first() else {
            return next();
        };
        let mut inner = || {
            if rest.is_empty() {
                next()
            } else {
                self.run_around(rest, access, spec, arguments, call, next)
            }
        };
        hook.around(access, spec, arguments, call, &mut inner)
    }

    fn execute_inner(
        &self,
        access: &A,
        ctx: &mut C,
        call: &ToolCall<'_>,
        invocation: Invocation<'_>,
    ) -> AgentResult<String> {
        let Invocation {
            scope,
            name,
            arguments,
            expected_generation,
            restriction,
        } = invocation;
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let tool = self
            .get_tool(scope, name)
            .ok_or_else(|| AgentError::UnknownTool(name.into()))?;
        if expected_generation.is_some_and(|generation| tool.generation != generation) {
            return Err(unavailable(name));
        }
        if !self.allows_in(access, scope, restriction, name, arguments) {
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
        let mut invoke = || tool.tool.execute(ctx, call, arguments);
        let started = std::time::Instant::now();
        let mut result = if self.around.is_empty() {
            invoke()
        } else {
            self.run_around(
                &self.around,
                access,
                &tool.spec,
                arguments,
                call,
                &mut invoke,
            )
        };
        if let Some(limit) = tool.tool.timeout()
            && started.elapsed() > limit
        {
            result = Err(AgentError::ToolFailed {
                name: tool.spec.name.clone(),
                message: format!("tool timed out after {} ms", limit.as_millis()),
            });
        }
        if call.cancellation.is_cancelled() {
            result = Err(AgentError::Cancelled);
        }
        if let Ok(output) = &result
            && let Err(reason) = validate_output(output, &tool.output.schema)
        {
            result = Err(AgentError::ToolFailed {
                name: tool.spec.name.clone(),
                message: format!("invalid tool output: {reason}"),
            });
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

/// Execution scope and restriction for one call.
#[derive(Clone, Copy)]
pub struct CallPolicy<'a> {
    pub scope: Option<&'a str>,
    pub restriction: &'a ToolRestriction,
    pub resolved: Option<&'a ResolvedToolSet>,
}

struct Invocation<'a> {
    scope: Option<&'a str>,
    name: &'a str,
    arguments: &'a Value,
    expected_generation: Option<u64>,
    restriction: &'a ToolRestriction,
}

fn tool_capability<C, A>(tool: &Registered<C, A>) -> Option<ToolCapability> {
    tool.capability
        .clone()
        .or_else(|| ToolCapability::parse(&tool.spec.name).ok())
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
#[path = "registry_tests.rs"]
mod tests;
