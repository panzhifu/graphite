use pg_agent_canvas_host::{CallSource, Caller, CanvasText, PluginTool};
use pg_agent_core::{
    AgentError, AgentLoop, Collaboration, MockModelAdapter, ModelResponse, NoTools, Session,
    SessionEvent, SessionId,
};
use pg_model::{
    Action, AgentToolDescriptor, Attributes, Conflict, Decision, EngineError, NodeId, Policy,
    ResolvedCommand, Revision,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use pg_agent_canvas_host::{HostTools, Tool, ToolContext, ToolRegistry, canvas_tool_registry};
use pg_agent_core::{AgentResult, ToolDispatcher, ToolRisk, ToolSpec};
use pg_model::{ActorId, CommandEngine, Document, DocumentId, KindId, Principal, PrincipalKind};
use serde_json::{Value, json};

struct Echo(&'static str);
impl Tool for Echo {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "app.read".into(),
            description: self.0.into(),
            parameters: json!({}),
            risk: ToolRisk::ReadOnly,
        }
    }
    fn execute(&self, _: &mut ToolContext<'_>, _: &Value) -> AgentResult<String> {
        Ok(self.0.to_owned())
    }
}
fn fixture() -> (CommandEngine, ActorId) {
    let mut doc = Document::new(DocumentId::new());
    let actor = ActorId::new();
    doc.register_principal(Principal::new(actor, PrincipalKind::Agent));
    (CommandEngine::new(doc), actor)
}
#[test]
fn ordinary_registration_keeps_first_binding() {
    let mut tools = ToolRegistry::new();
    tools.register(Echo("original"));
    tools.register(Echo("replacement"));
    assert_eq!(tools.specs()[0].description, "original");
}
#[test]
fn registration_alone_grants_neither_discovery_nor_invocation() {
    let (mut engine, actor) = fixture();
    let mut tools = canvas_tool_registry(KindId::new(), vec![]);
    tools.register(Echo("private"));
    let mut ctx = ToolContext::new(&mut engine, actor);
    assert!(tools.execute("app.read", &mut ctx, &json!({})).is_err());
    let host = HostTools::new(tools, engine, actor);
    assert!(host.specs().is_empty());
    assert!(host.risk("app.read").is_none());
    assert!(host.execute("app.read", &json!({})).is_err());
}

fn allow_canvas(e: &mut CommandEngine) {
    e.policies_mut().add(Policy {
        id: "host-test".into(),
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Create, Action::Read, Action::Write],
        effect: Decision::Allow,
    });
}
fn descriptor(name: &str) -> AgentToolDescriptor {
    AgentToolDescriptor {
        plugin_id: "sample".into(),
        id: name.into(),
        label: "label".into(),
        description: "sample op".into(),
        parameters: json!({}),
        kind: Some(KindId::from_u128(3)),
        operation: "sample".into(),
        risk: "write".into(),
    }
}
fn create(tools: &ToolRegistry, engine: &mut CommandEngine, actor: ActorId) -> NodeId {
    let result = tools
        .execute(
            "canvas.create_node",
            &mut ToolContext::new(engine, actor),
            &json!({"x":0,"y":0}),
        )
        .unwrap();
    serde_json::from_str::<Value>(&result).unwrap()["id"]
        .as_str()
        .map(NodeId::parse)
        .unwrap()
        .unwrap()
}

#[test]
fn discovery_and_both_call_paths_check_current_actor_document_and_arguments() {
    let (mut engine, actor) = fixture();
    let document_id = engine.id;
    let live = Arc::new(AtomicBool::new(true));
    let grant = live.clone();
    let mut registry = ToolRegistry::new().with_authorizer(move |caller, spec, args| {
        grant.load(Ordering::Acquire)
            && caller.actor == actor
            && caller.document_id == document_id
            && spec.name == "app.read"
            && args.is_none_or(|a| a == &json!({"field":"visible"}))
    });
    registry.register(Echo("original"));
    registry.register(Echo("replacement"));
    let registry = Arc::new(registry);
    let mut caller = Caller {
        actor,
        document_id,
        source: CallSource::Workflow,
    };
    assert_eq!(registry.discover(caller).len(), 1);
    caller.document_id = DocumentId::new();
    assert!(registry.discover(caller).is_empty());
    let mut ctx = ToolContext::new(&mut engine, actor);
    let ok = json!({"field":"visible"});
    let forged = json!({"actor":actor,"field":"secret"});
    assert_eq!(
        registry.execute("app.read", &mut ctx, &ok).unwrap(),
        "original"
    );
    assert!(registry.execute("app.read", &mut ctx, &forged).is_err());
    let host = HostTools::new(registry.clone(), engine, actor);
    assert_eq!(host.execute("app.read", &ok).unwrap(), "original");
    assert!(!host.allows("app.read", &forged));
    assert!(host.execute("app.read", &forged).is_err());
    live.store(false, Ordering::Release);
    assert!(host.specs().is_empty());
    assert!(host.execute("app.read", &ok).is_err());
}
#[test]
fn plugin_requires_live_binding_even_via_generic_operation_and_cannot_override_query() {
    let (mut e, actor) = fixture();
    allow_canvas(&mut e);
    let active = Arc::new(AtomicBool::new(false));
    let live = active.clone();
    let name = "plugin.sample.op";
    let mut registry = canvas_tool_registry(
        KindId::from_u128(3),
        vec![descriptor(name), descriptor("canvas.query_graph")],
    )
    .with_authorizer(|_, _, _| true)
    .with_plugin_access(move |p| p.plugin_id == "sample" && live.load(Ordering::Acquire));
    assert!(!registry.register_unique(PluginTool::new(descriptor(name))));
    let id = create(&registry, &mut e, actor);
    let caller = Caller {
        actor,
        document_id: e.id,
        source: CallSource::Agent,
    };
    let visible = || registry.discover(caller).iter().any(|s| s.name == name);
    let arguments = json!({"id":id,"payload":{"level":1}});
    let op = json!({"id":id,"operation":"sample","payload":{"level":1}});
    assert!(!visible());
    let mut ctx = ToolContext::new(&mut e, actor);
    assert!(registry.execute(name, &mut ctx, &arguments).is_err());
    active.store(true, Ordering::Release);
    assert!(visible());
    registry.execute(name, &mut ctx, &arguments).unwrap();
    registry
        .execute("canvas.invoke_node_operation", &mut ctx, &op)
        .unwrap();
    active.store(false, Ordering::Release);
    assert!(registry.execute(name, &mut ctx, &arguments).is_err());
    assert!(
        registry
            .execute("canvas.invoke_node_operation", &mut ctx, &op)
            .is_err()
    );
    assert_eq!(e.change_count(), 3);
    e.policies_mut().add(Policy {
        id: "blocked".into(),
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Read],
        effect: Decision::Deny,
    });
    active.store(true, Ordering::Release);
    assert!(
        registry
            .execute(
                "canvas.query_graph",
                &mut ToolContext::new(&mut e, actor),
                &json!({})
            )
            .is_err()
    );
    assert_eq!(e.change_count(), 3);
}
struct Projection(Arc<AtomicUsize>);
impl CanvasText for Projection {
    fn read(&self, _: &Document, _: NodeId, kind: KindId) -> Option<String> {
        self.0.fetch_add(1, Ordering::Relaxed);
        (kind == KindId::from_u128(3)).then(|| "projected".into())
    }
    fn plan(
        &self,
        _: &Document,
        _: NodeId,
        _: KindId,
        _: &str,
        _: Revision,
    ) -> AgentResult<Option<ResolvedCommand>> {
        Err(AgentError::InvalidArguments(
            "private-body C:/secret/file".into(),
        ))
    }
}
#[test]
fn text_is_opt_in_and_checked_before_projection_and_private_errors_are_scrubbed() {
    let (mut e, actor) = fixture();
    allow_canvas(&mut e);
    let tools = canvas_tool_registry(KindId::from_u128(3), vec![]).with_authorizer(|_, _, _| true);
    let id = create(&tools, &mut e, actor);
    let mut ctx = ToolContext::new(&mut e, actor);
    let output = tools
        .execute("canvas.query_graph", &mut ctx, &json!({}))
        .unwrap();
    let graph: Value = serde_json::from_str(&output).unwrap();
    assert!(graph["nodes"][0]["text"].is_null());
    assert_eq!(graph["document_id"], ctx.document().id.to_string());
    assert_eq!(graph["nodes"][0]["version"], 1);
    let create_args = json!({"x":1,"y":2,"text":"private-body"});
    assert!(
        tools
            .execute("canvas.create_node", &mut ctx, &create_args)
            .is_err()
    );
    let reads = Arc::new(AtomicUsize::new(0));
    let tools = tools.with_text_access(Projection(reads.clone()));
    let result = tools
        .execute("canvas.query_graph", &mut ctx, &json!({}))
        .unwrap();
    assert!(result.contains("projected"));
    let error = tools
        .execute(
            "canvas.edit_text",
            &mut ctx,
            &json!({"id":id,"text":"private-body"}),
        )
        .unwrap_err();
    let rejected =
        pg_agent_canvas_host::PortError::Rejected(EngineError::Document(Conflict::Invalid {
            reason: "private-body C:/secret/file".into(),
        }));
    let invalid = tools
        .execute("C:/secret/file", &mut ctx, &json!({}))
        .unwrap_err();
    for message in [error.to_string(), rejected.to_string(), invalid.to_string()] {
        assert!(!message.contains("private-body"));
        assert!(!message.contains("C:/"));
    }
    assert_eq!(e.change_count(), 1);
    e.policies_mut().add(Policy {
        id: "hidden".into(),
        resource: Attributes::new(),
        actor: Attributes::new(),
        actions: vec![Action::Read],
        effect: Decision::Deny,
    });
    assert!(
        tools
            .execute(
                "canvas.query_graph",
                &mut ToolContext::new(&mut e, actor),
                &json!({})
            )
            .is_err()
    );
    assert_eq!(reads.load(Ordering::Relaxed), 1);
}
#[test]
fn child_snapshot_has_no_write_undo_or_plugin_even_if_plugin_claims_read_only() {
    let (mut e, actor) = fixture();
    allow_canvas(&mut e);
    let mut plugin = descriptor("custom");
    plugin.risk = "read".into();
    let registry = Arc::new(
        canvas_tool_registry(KindId::from_u128(3), vec![plugin])
            .with_authorizer(|_, _, _| true)
            .with_plugin_access(|_| true),
    );
    create(&registry, &mut e, actor);
    let snapshot = Arc::new(e.document().clone());
    let child = HostTools::read_only(registry.clone(), snapshot.clone(), actor);
    assert_eq!(child.specs().len(), 1);
    assert!(child.execute("canvas.query_graph", &json!({})).is_ok());
    for name in [
        "canvas.undo",
        "canvas.move_node",
        "custom",
        "canvas.invoke_node_operation",
        "canvas.create_node",
    ] {
        assert!(child.risk(name).is_none());
        assert!(!child.allows(name, &json!({})));
        assert!(child.execute(name, &json!({})).is_err());
    }
    let anonymous = HostTools::read_only(registry, snapshot, ActorId::new());
    assert!(anonymous.specs().is_empty());
    assert!(anonymous.execute("canvas.query_graph", &json!({})).is_err());
}
#[test]
fn collaboration_requires_registration_policy_and_an_active_supervisor() {
    let (e, actor) = fixture();
    let mut registry = ToolRegistry::new().with_authorizer(|_, s, _| s.name == "list_agents");
    assert!(!registry.contains("list_agents"));
    assert_eq!(registry.register_collaboration_tools(), 5);
    assert_eq!(registry.register_collaboration_tools(), 0);
    let host = HostTools::new(registry, e, actor);
    assert_eq!(host.specs().len(), 1);
    assert!(host.execute("list_agents", &json!({})).is_err());
    let adapter = MockModelAdapter::new();
    adapter.push_response(ModelResponse::tool_call("list_agents", json!({})));
    adapter.push_response(ModelResponse::text("done"));
    let agent = AgentLoop::new(Box::new(adapter), host, 3).with_collaboration(Collaboration::new(
        "fixture",
        "mock",
        |_| Box::new(NoTools),
    ));
    let mut session = Session::new(SessionId::generate());
    agent.run_turn(&mut session, "list").unwrap();
    assert!(session.events().any(
        |e| matches!(e,SessionEvent::ToolResult{ok:true,output,..} if output.contains("lead"))
    ));
}
