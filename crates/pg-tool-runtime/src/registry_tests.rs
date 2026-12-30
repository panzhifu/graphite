use super::*;
use pg_tool_api::{ToolCapabilities, ToolRisk};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

#[derive(Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct EchoArgs {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    allowed: Option<bool>,
}

#[derive(Default)]
struct State {
    calls: usize,
}

struct Echo {
    capability: Option<ToolCapability>,
}

impl Tool<State> for Echo {
    type Args = EchoArgs;
    type Output = String;

    fn name(&self) -> &str {
        "echo.echo"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "echo".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capability(&self) -> Option<ToolCapability> {
        self.capability.clone()
    }

    fn execute(&self, ctx: &mut State, call: &ToolCall<'_>, args: EchoArgs) -> AgentResult<String> {
        if call.cancellation.is_cancelled() {
            return Err(AgentError::Cancelled);
        }
        let _ = args.allowed;
        ctx.calls += 1;
        Ok(args.text.unwrap_or_default())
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

struct Labeled(&'static str);

impl Tool<State> for Labeled {
    type Args = EchoArgs;
    type Output = String;

    fn name(&self) -> &str {
        "echo.echo"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        self.0.into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn execute(
        &self,
        ctx: &mut State,
        _call: &ToolCall<'_>,
        _args: EchoArgs,
    ) -> AgentResult<String> {
        ctx.calls += 1;
        Ok(self.0.to_owned())
    }

    fn render(&self, _arguments: &Value, output: &str) -> Vec<pg_tool_api::ToolContent> {
        vec![pg_tool_api::ToolContent::text(format!("rendered:{output}"))]
    }
}

#[test]
fn scoped_registration_shadows_global_and_can_be_disposed() {
    let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
    registry.register(echo());
    let scoped = registry
        .register_scoped_with_disposer("boss", Labeled("scoped"))
        .unwrap();
    assert_eq!(scoped.scope(), Some("boss"));
    assert_eq!(registry.specs_in(Some("boss")).len(), 1);
    assert_eq!(registry.specs_in(Some("boss"))[0].description, "scoped");
    assert_eq!(registry.specs_in(None)[0].description, "echo");
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let mut state = State::default();
    assert_eq!(
        registry
            .execute_scoped(&"agent", "boss", "echo.echo", &mut state, &call, &json!({}))
            .unwrap(),
        "scoped"
    );
    assert_eq!(
        registry
            .execute(
                &"agent",
                "echo.echo",
                &mut state,
                &call,
                &json!({"text": "global"})
            )
            .unwrap(),
        "global"
    );
    assert!(registry.unregister(&scoped));
    assert_eq!(
        registry
            .execute_scoped(
                &"agent",
                "boss",
                "echo.echo",
                &mut state,
                &call,
                &json!({"text": "fallback"})
            )
            .unwrap(),
        "fallback"
    );
}

#[test]
fn scoped_restrictions_and_render_projection() {
    let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
    registry.register_scoped("child", Labeled("child"));
    let restriction = ToolRestriction::deny(["echo.echo"]);
    assert!(
        registry
            .discover_in(&"agent", Some("child"), &restriction)
            .is_empty()
    );
    assert_eq!(
        registry
            .render_output(Some("child"), "echo.echo", &json!({}), "ok")
            .unwrap(),
        vec![pg_tool_api::ToolContent::text("rendered:ok")]
    );
}

struct Derived;

impl Tool<State> for Derived {
    type Args = EchoArgs;
    type Output = String;

    fn name(&self) -> &str {
        "derived.tool"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "derived capability".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn execute(
        &self,
        ctx: &mut State,
        _call: &ToolCall<'_>,
        _args: EchoArgs,
    ) -> AgentResult<String> {
        ctx.calls += 1;
        Ok("derived".into())
    }
}

#[test]
fn capability_gate_filters_tools_using_declared_or_derived_capability() {
    use std::collections::BTreeSet;
    let mut registry = ToolRegistry::<State, BTreeSet<ToolCapability>>::new()
        .with_authorizer(|_, _, _| true)
        .with_capability_gate(|access, capability| access.contains(capability));
    registry.register(echo());
    registry.register(Derived);
    let mut allowed = BTreeSet::new();
    allowed.insert(ToolCapability::parse("company.message.send").unwrap());
    assert_eq!(registry.discover(&allowed).len(), 1);
    assert_eq!(registry.discover(&allowed)[0].name, "echo.echo");
    let mut both = allowed.clone();
    both.insert(ToolCapability::parse("derived.tool").unwrap());
    assert_eq!(registry.discover(&both).len(), 2);
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let mut state = State::default();
    assert!(
        registry
            .execute(
                &allowed,
                "echo.echo",
                &mut state,
                &call,
                &json!({"text": "ok"})
            )
            .is_ok()
    );
    assert!(
        registry
            .execute(&allowed, "derived.tool", &mut state, &call, &json!({}))
            .is_err()
    );
}

struct StructuredOutput {
    valid: bool,
}

impl Tool<State> for StructuredOutput {
    type Args = EchoArgs;
    type Output = String;

    fn name(&self) -> &str {
        "structured.output"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "structured output".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn output(&self) -> pg_tool_api::ToolOutputSpec {
        pg_tool_api::ToolOutputSpec {
            schema: json!({
                "type": "object",
                "required": ["ok"],
                "properties": {"ok": {"type": "boolean"}},
                "additionalProperties": false
            }),
        }
    }

    fn execute(
        &self,
        _ctx: &mut State,
        _call: &ToolCall<'_>,
        _args: EchoArgs,
    ) -> AgentResult<String> {
        if self.valid {
            Ok(r#"{"ok":true}"#.into())
        } else {
            Ok(r#"{"ok":"yes","extra":1}"#.into())
        }
    }
}

#[test]
fn output_schema_validation_rejects_nonconforming_output() {
    let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
    registry.register(StructuredOutput { valid: true });
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let mut state = State::default();
    assert!(
        registry
            .execute(&"agent", "structured.output", &mut state, &call, &json!({}))
            .is_ok()
    );

    let mut invalid = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
    invalid.register(StructuredOutput { valid: false });
    let error = invalid
        .execute(&"agent", "structured.output", &mut state, &call, &json!({}))
        .unwrap_err();
    assert!(matches!(error, AgentError::ToolFailed { .. }));
    assert!(error.to_string().contains("invalid tool output"));
}

struct TimedTool;
impl Tool<State> for TimedTool {
    type Args = EchoArgs;
    type Output = String;

    fn name(&self) -> &str {
        "timed.tool"
    }

    fn description(&self, _ctx: &ListToolsContext) -> String {
        "timed".into()
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capabilities(&self) -> ToolCapabilities {
        ToolCapabilities::from_risk(self.risk()).with_timeout_ms(1)
    }

    fn execute(
        &self,
        _ctx: &mut State,
        _call: &ToolCall<'_>,
        _args: EchoArgs,
    ) -> AgentResult<String> {
        std::thread::sleep(std::time::Duration::from_millis(5));
        Ok("late".into())
    }
}

#[test]
fn timeout_and_around_hooks_are_applied_around_the_tool_body() {
    let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
    registry.register(TimedTool);
    let token = pg_agent_core::CancellationToken::default();
    let call = ToolCall::new("s", "c", &token);
    let mut state = State::default();
    let error = registry
        .execute(&"agent", "timed.tool", &mut state, &call, &json!({}))
        .unwrap_err();
    assert!(matches!(error, AgentError::ToolFailed { .. }));
    assert!(error.to_string().contains("timed out"));

    let wrapped = ToolRegistry::<State, &str>::new()
        .with_authorizer(|_, _, _| true)
        .with_around(
            |_: &&str,
             _: &ToolSpec,
             _: &Value,
             _: &ToolCall<'_>,
             next: &mut dyn FnMut() -> AgentResult<String>| {
                let value = next()?;
                Ok(format!("wrapped:{value}"))
            },
        );
    let mut wrapped = wrapped;
    wrapped.register(echo());
    let output = wrapped
        .execute(
            &"agent",
            "echo.echo",
            &mut state,
            &call,
            &json!({"text":"hi"}),
        )
        .unwrap();
    assert_eq!(output, "wrapped:hi");
    assert_eq!(state.calls, 1);
}

struct ContextEcho;

impl Tool<State> for ContextEcho {
    type Args = EchoArgs;
    type Output = String;

    fn name(&self) -> &str {
        "context.echo"
    }

    fn description(&self, ctx: &ListToolsContext) -> String {
        format!("viewer={}", ctx.actor.as_deref().unwrap_or("none"))
    }

    fn risk(&self) -> ToolRisk {
        ToolRisk::ReadOnly
    }

    fn capabilities(&self) -> ToolCapabilities {
        use pg_tool_api::{ToolConcurrency, ToolScope};
        ToolCapabilities {
            read_only: true,
            destructive: false,
            scope: ToolScope::Read,
            concurrency: ToolConcurrency::ParallelSafe,
            timeout_ms: Some(1500),
            supports_cancel: true,
            streaming: true,
        }
    }

    fn should_list(&self, ctx: &ListToolsContext) -> bool {
        ctx.attributes.get("hide").map(String::as_str) != Some("true")
    }

    fn execute(
        &self,
        ctx: &mut State,
        _call: &ToolCall<'_>,
        _args: EchoArgs,
    ) -> AgentResult<String> {
        ctx.calls += 1;
        Ok("context".into())
    }
}

#[test]
fn list_context_drives_description_filtering_and_capabilities() {
    let mut registry = ToolRegistry::<State, &str>::new().with_authorizer(|_, _, _| true);
    registry.register(ContextEcho);
    let visible = ListToolsContext::new().with_actor("alice");
    let specs = registry.discover_with_context(&"agent", &ToolRestriction::default(), &visible);
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].description, "viewer=alice");
    assert_eq!(
        specs[0].capabilities.concurrency,
        pg_tool_api::ToolConcurrency::ParallelSafe
    );
    assert_eq!(specs[0].capabilities.timeout_ms, Some(1500));
    assert!(specs[0].capabilities.supports_cancel);
    assert!(specs[0].capabilities.streaming);

    let hidden = ListToolsContext::new()
        .with_actor("bob")
        .with_attribute("hide", "true");
    assert!(
        registry
            .discover_with_context(&"agent", &ToolRestriction::default(), &hidden)
            .is_empty()
    );
    assert!(
        registry
            .resolve_with_context(&"agent", &ToolRestriction::default(), &hidden)
            .is_empty()
    );
}

#[test]
fn terminal_only_and_progress_stream_items() {
    use crate::{ToolStreamItem, terminal_only, with_progress};
    let items = terminal_only::<String>(Ok("ok".into()));
    assert!(matches!(
        items.as_slice(),
        [ToolStreamItem::Terminal(Ok(value))] if value == "ok"
    ));
    let items = with_progress(
        [pg_tool_api::ToolProgress::text("working")],
        Ok::<String, AgentError>("done".into()),
    );
    assert_eq!(items.len(), 2);
    assert!(matches!(items[0], ToolStreamItem::Progress(_)));
    assert!(matches!(items[1], ToolStreamItem::Terminal(Ok(_))));
}
