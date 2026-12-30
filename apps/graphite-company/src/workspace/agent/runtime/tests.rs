use super::*;
use crate::app_state::tests::test_state;
use pg_agent_canvas_host::PluginTool;
use pg_agent_core::{CancellationToken, SessionId};
use pg_model::{KindId, NodeId};

fn turn(state: &mut AppState, input: &str, allow: bool) -> (bool, String) {
    let (events, rx) = async_channel::bounded(8);
    let snapshot = state.engine.document().clone();
    let version = snapshot.change_count();
    let input = input.to_owned();
    let worker = std::thread::spawn(move || {
        let mut session = Session::new(SessionId::generate());
        Turn::default()
            .run(
                input,
                snapshot,
                Point2D::ORIGIN,
                &events,
                &mut session,
                &CancellationToken::default(),
            )
            .unwrap();
        session
    });
    let mut called = None;
    let mut asked = false;

    while let Ok(event) = rx.recv_blocking() {
        match event {
            Event::Stream(AgentStreamEvent::ToolCall { name, arguments }) => {
                called = Some((name, arguments))
            }
            Event::Ask(reply) => {
                assert!(!asked);
                assert_eq!(reply.origin, Origin::Main);
                assert_eq!(
                    called.take(),
                    Some((reply.tool.clone(), reply.arguments.clone()))
                );
                asked = true;
                assert_eq!(reply.respond(allow), Some(allow));
            }
            Event::Apply(edit, reply) => {
                assert!(asked && allow);
                reply
                    .send(
                        edit.apply(state, version)
                            .map(|_| state.engine.document().clone()),
                    )
                    .unwrap();
            }
            _ => {}
        }
    }
    let session = worker.join().unwrap();
    assert!(asked);
    session
        .events()
        .find_map(|event| match event {
            SessionEvent::ToolResult { ok, output, .. } => Some((*ok, output.clone())),
            _ => None,
        })
        .unwrap()
}

fn user_node(state: &mut AppState) -> NodeId {
    let id = state.create_kind_at(
        KindId::from_u128(crate::node_registry::IMAGE),
        Point2D::ORIGIN,
    );
    assert!(state.engine.nodes().contains(id));
    id
}

fn note_text(doc: &Document, id: NodeId) -> String {
    crate::node_ui::cell_text(doc.nodes().get(id).unwrap(), crate::node_ui::NOTE_TITLE)
}

fn agent_node(state: &mut AppState) -> NodeId {
    let (ok, output) = turn(state, "新建 测试", true);
    assert!(ok, "{output}");
    let data: Value = serde_json::from_str(&output).unwrap();
    NodeId::parse(data["id"].as_str().unwrap()).unwrap()
}

#[test]
fn approved_creation_is_one_shared_undo_unit() {
    let mut state = test_state();
    let before = state.engine.nodes().len();
    let id = agent_node(&mut state);
    assert_eq!(
        state.engine.nodes().get(id).unwrap().kind,
        graphite_notes::SIMPLE_NOTE_KIND
    );
    assert_eq!(note_text(state.engine.document(), id), "测试");
    assert_eq!(
        state.engine.event_log().entries().last().unwrap().actor,
        agent_id()
    );
    assert_ne!(state.actor, agent_id());
    assert!(state.dirty);
    assert_eq!(state.engine.nodes().len(), before + 1);
    state.drain_external_edits();
    assert!(state.undo());
    assert_eq!(state.engine.nodes().len(), before);
    assert!(!state.history.can_undo(&state.engine));
    assert!(state.redo());
    assert!(turn(&mut state, "撤销", true).0);
    assert_eq!(state.engine.nodes().len(), before);
}

#[test]
fn explicit_node_kind_retains_text_buffer_and_history() {
    let mut state = test_state();
    let args =
        json!({"kind": crate::node_registry::IMAGE_ID.to_string(),"text":"初始","x":0,"y":0});
    let (ok, output) = turn(&mut state, &format!("canvas.create_node {args}"), true);
    assert!(ok, "{output}");
    let data: Value = serde_json::from_str(&output).unwrap();
    let id = NodeId::parse(data["id"].as_str().unwrap()).unwrap();
    assert_eq!(state.engine.text_of(id), "初始");
    state.set_node_text(id, "新文本");
    assert!(state.undo());
    assert_eq!(state.engine.text_of(id), "初始");
    assert!(state.undo());
    assert!(!state.engine.nodes().contains(id));
    assert!(state.redo());
    assert_eq!(state.engine.text_of(id), "初始");
}

#[test]
fn mixed_edits_undo_and_redo_in_canvas_order() {
    let mut state = test_state();
    let first = user_node(&mut state);
    let second = agent_node(&mut state);
    crate::node_ui::set_cell_text(
        &mut state,
        second,
        crate::node_ui::NOTE_TITLE,
        "用户修改".into(),
    )
    .unwrap();
    assert_eq!(note_text(state.engine.document(), second), "用户修改");
    state.drain_external_edits();

    let (ok, output) = turn(&mut state, "撤销", true);
    assert!(ok, "{output}");
    assert_eq!(note_text(state.engine.document(), second), "测试");
    assert!(state.engine.nodes().contains(first));
    assert!(state.undo());
    assert!(
        !state.engine.nodes().contains(second),
        "应先撤销 Agent 创建"
    );
    assert!(state.engine.nodes().contains(first));
    assert!(state.undo());
    assert!(!state.engine.nodes().contains(first));
    assert!(!state.history.can_undo(&state.engine));

    assert!(state.redo());
    assert!(state.engine.nodes().contains(first));
    assert!(!state.engine.nodes().contains(second));
    assert!(state.redo());
    assert_eq!(note_text(state.engine.document(), second), "测试");
    assert!(state.redo());
    assert_eq!(note_text(state.engine.document(), second), "用户修改");
    assert!(!state.history.can_redo(&state.engine));
}

#[test]
fn rejected_creation_and_undo_preserve_both_history_branches() {
    let mut state = test_state();
    let first = user_node(&mut state);
    let second = user_node(&mut state);
    assert!(state.undo());
    assert!(state.history.can_undo(&state.engine));
    assert!(state.history.can_redo(&state.engine));
    state.dirty = false;
    let before = state.engine.document().clone();
    for input in ["新建 不应写入", "撤销"] {
        assert_eq!(
            turn(&mut state, input, false),
            (false, "permission denied".into())
        );
        assert_eq!(state.engine.document(), &before);
        assert!(!state.dirty);
    }
    assert!(state.redo());
    assert!(state.engine.nodes().contains(second));
    assert!(state.undo());
    assert!(!state.engine.nodes().contains(second));
    assert!(state.engine.nodes().contains(first));
    assert!(state.undo());
    assert!(!state.engine.nodes().contains(first));
}

#[test]
fn mixed_transactions_keep_user_and_agent_identities_distinct() {
    let mut state = test_state();
    let user = state.actor;
    let agent = agent_id();
    assert_ne!(user, agent);
    let editor = state.engine.principals()[&user.get().as_u128()].clone();
    let start = state.engine.event_log().len();
    let first = user_node(&mut state);
    let agent_start = state.engine.event_log().len();
    agent_node(&mut state);
    assert_eq!(state.actor, user);
    assert_eq!(state.engine.local_actor(), user);
    let user_start = state.engine.event_log().len();
    state.set_node_text(first, "编辑者");
    let events = state.engine.event_log().entries();
    for (batch, actor) in [
        (&events[start..agent_start], user),
        (&events[agent_start..user_start], agent),
        (&events[user_start..], user),
    ] {
        assert!(!batch.is_empty());
        for event in batch {
            assert_eq!(event.actor, actor);
            assert_eq!(event.revision.peer(), actor);
        }
    }
    let principals = state.engine.principals();
    assert_eq!(principals[&user.get().as_u128()], editor);
    let registered = &principals[&agent.get().as_u128()];
    assert_eq!(registered.id, agent);
    assert_eq!(registered.kind, PrincipalKind::Agent);
    assert_eq!(
        registered.attributes.get("role"),
        Some(&AttrValue::Str("agent".into()))
    );
}

#[test]
fn stale_approval_cannot_undo_a_newer_edit() {
    let mut state = test_state();
    let version = state.engine.change_count();
    assert!(turn(&mut state, "新建", true).0);
    assert!(Edit::Undo.apply(&mut state, version).is_err());
    assert!(state.history.can_undo(&state.engine));
}

#[test]
fn approval_does_not_override_editor_only_delete() {
    let mut state = test_state();
    let (ok, args) = turn(&mut state, "新建", true);
    assert!(ok, "{args}");
    let before = state.engine.change_count();
    let (ok, output) = turn(&mut state, &format!("canvas.delete_node {args}"), true);
    assert!(!ok && output.contains("request rejected"), "{output}");
    assert_eq!(state.engine.change_count(), before);
}

#[test]
fn approved_query_checks_node_read_access() {
    let mut state = test_state();
    assert!(turn(&mut state, "新建 秘密", true).0);
    let (ok, output) = turn(&mut state, "查询", true);
    assert!(!ok && !output.contains("秘密"));
    grant_read(&mut state);
    let (ok, output) = turn(&mut state, "查询", true);
    assert!(ok && output.contains("秘密"), "{output}");
}

#[test]
fn agent_edit_uses_the_visible_note_field_and_undo_restores_it() {
    let mut state = test_state();
    let id = agent_node(&mut state);
    grant_read(&mut state);
    let args = json!({"id":id.to_string(),"text":"修改后"});
    let (ok, output) = turn(&mut state, &format!("canvas.edit_text {args}"), true);
    assert!(ok, "{output}");
    assert_eq!(note_text(state.engine.document(), id), "修改后");
    assert!(state.engine.text_buffer(id).is_none());
    assert!(state.undo());
    assert_eq!(note_text(state.engine.document(), id), "测试");
}

#[test]
fn denied_calls_do_not_reach_canvas_or_return_graph() {
    let mut state = test_state();
    let before = state.engine.change_count();
    for input in ["新建 hello", "查询", "撤销"] {
        assert_eq!(
            turn(&mut state, input, false),
            (false, "permission denied".into())
        );
    }
    assert_eq!(state.engine.change_count(), before);
}

#[test]
fn invalid_arguments_and_disconnected_ui_are_recoverable() {
    let mut state = test_state();
    let registry = base_tools(vec![]);
    assert!(response("canvas.create_node {", Point2D::ORIGIN, &registry).is_err());
    assert!(response("canvas.unknown {}", Point2D::ORIGIN, &registry).is_err());
    assert!(!turn(&mut state, "canvas.create_node {}", true).0);
    let (events, rx) = async_channel::bounded(8);
    drop(rx);
    assert!(
        Turn::default()
            .run(
                "新建".into(),
                state.engine.document().clone(),
                Point2D::ORIGIN,
                &events,
                &mut Session::new(SessionId::generate()),
                &CancellationToken::default(),
            )
            .is_err()
    );
}

#[test]
fn approved_agent_edits_sync_with_history_without_entering_remote_stack() {
    use pg_storage::{CloudStore, InMemoryCloud};
    let mut state = test_state();
    let mut peer = state.engine.document().clone();
    peer.set_local_actor(ActorId::new());
    let mut cloud = InMemoryCloud::new();
    let (ok, output) = turn(&mut state, "新建 跨端验收", true);
    assert!(ok, "{output}");
    let data: Value = serde_json::from_str(&output).unwrap();
    let id = pg_model::NodeId::parse(data["id"].as_str().unwrap()).unwrap();
    for step in 0..3 {
        if step == 1 {
            assert!(state.undo());
        } else if step == 2 {
            assert!(state.redo());
        }
        let delta = state.engine.changes_since_vv(peer.version_vector());
        assert!(!delta.is_empty());
        cloud.push(state.engine.local_actor(), &delta).unwrap();
        let incoming = cloud.pull_since_vv(peer.version_vector()).unwrap();
        let bytes = serde_json::to_vec(&incoming).unwrap();
        let decoded = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(peer.apply_changes(&decoded).unwrap(), delta.events.len());
        assert_eq!(peer.apply_changes(&decoded).unwrap(), 0);
        assert_eq!(peer.nodes(), state.engine.nodes());
        assert_eq!(peer.frontiers(), state.engine.frontiers());
        assert!(!peer.undo_manager().can_undo());
        if step != 1 {
            assert_eq!(note_text(&peer, id), "跨端验收");
        }
    }
}

#[test]
fn deepseek_stream_uses_history_refreshes_canvas_and_returns_child_result() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = ModelProviderConfig {
        provider: pg_config::AI_PROVIDER_DEEPSEEK.into(),
        api: "openai-completions".into(),
        api_key: Some("local-test-only".into()),
        base_url: format!("http://{}", listener.local_addr().unwrap()),
        model: "deepseek-v4-flash".into(),
        reasoning_effort: None,
    };
    let server = std::thread::spawn(move || {
        let mut bodies = vec![];
        for step in 0..5 {
            let (mut sock, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&sock);
            let mut len = 0;
            let mut auth = false;
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    len = value.trim().parse().unwrap();
                }
                auth |= line.trim() == "Authorization: Bearer local-test-only";
            }
            assert!(auth);
            let mut data = vec![0; len];
            reader.read_exact(&mut data).unwrap();
            bodies.push(serde_json::from_slice::<Value>(&data).unwrap());
            let delta = match step {
                0 | 1 => {
                    json!({"tool_calls":[{"index":0,"function":{"name":"canvas__create_node","arguments":json!({"text":"测试","x":step*200,"y":0}).to_string()}}]})
                }
                2 => json!({"content":"已创建两个节点"}),
                3 => json!({"content":"独立任务完成"}),
                _ => json!({"content":"总结完成"}),
            };
            let body = format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"delta":delta}]})
            );
            write!(sock,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        }
        bodies
    });
    let mut state = test_state();
    let before = state.engine.nodes().len();
    let snapshot = state.engine.document().clone();
    let mut version = snapshot.change_count();
    let (events, rx) = async_channel::bounded(8);
    let worker = std::thread::spawn(move || {
        let mut session = Session::new(SessionId::generate());

        for (delegate, input) in [(false, "创建两个节点"), (true, "分析"), (false, "总结")]
        {
            Turn {
                config: Some(config.clone()),
                mode: if delegate {
                    Mode::Delegate
                } else {
                    Mode::Single
                },
                ..Turn::default()
            }
            .run(
                input.into(),
                snapshot.clone(),
                Point2D::ORIGIN,
                &events,
                &mut session,
                &CancellationToken::default(),
            )
            .unwrap();
        }
        session
    });
    let mut approvals = 0;
    while let Ok(event) = rx.recv_blocking() {
        match event {
            Event::Ask(reply) => {
                approvals += 1;
                assert_eq!(reply.respond(true), Some(true));
            }
            Event::Apply(edit, reply) => {
                edit.apply(&mut state, version).unwrap();
                version = state.engine.change_count();
                reply.send(Ok(state.engine.document().clone())).unwrap();
            }
            _ => {}
        }
    }
    let session = worker.join().unwrap();
    let requests = server.join().unwrap();
    assert_eq!(approvals, 2);
    assert_eq!(state.engine.nodes().len(), before + 2);
    assert!(!session.to_jsonl().unwrap().contains("local-test-only"));
    let messages = &requests[2]["messages"];
    for i in [2, 4] {
        let call = &messages[i]["tool_calls"][0];
        assert_eq!(call["function"]["name"], "canvas__create_node");
        assert_eq!(messages[i + 1]["role"], "tool");
        assert_eq!(messages[i + 1]["tool_call_id"], call["id"]);
    }
    assert!(
        !requests[3]["messages"]
            .to_string()
            .contains("已创建两个节点")
    );
    let context = requests[4]["messages"].to_string();
    assert!(context.contains("已创建两个节点") && context.contains("独立任务完成"));
}

#[test]
fn denied_child_edit_is_reported_without_mutating_canvas() {
    let snapshot = test_state().engine.document().clone();
    let (events, rx) = async_channel::bounded(8);
    let worker = std::thread::spawn(move || {
        let mut parent = Session::new(SessionId::generate());
        Turn {
            mode: Mode::Delegate,
            config: None,
            ..Turn::default()
        }
        .run(
            "新建 任务".into(),
            snapshot,
            Point2D::ORIGIN,
            &events,
            &mut parent,
            &CancellationToken::default(),
        )
        .unwrap();
        parent
    });
    while let Ok(event) = rx.recv_blocking() {
        match event {
            Event::Ask(_) => panic!("read-only delegate requested a write approval"),
            Event::Apply(..) => panic!("denied delegation reached the canvas"),
            _ => {}
        }
    }
    let session = worker.join().unwrap();
    assert!(session.events().any(|e|matches!(e,SessionEvent::Assistant{text} if text.contains("canvas.create_node") && text.contains("失败"))));
}

pub(super) fn fake_plugin_tool() -> AgentToolDescriptor {
    AgentToolDescriptor {
        plugin_id: "test-plugin".into(),
        id: "plugin.test-plugin.echo".into(),
        label: "Echo".into(),
        description: "Echo test".into(),
        parameters: json!({"type": "object"}),
        kind: None,
        operation: "echo".into(),
        risk: "read".into(),
    }
}

#[test]
fn cancelled_token_rejects_turn_before_work() {
    let state = test_state();
    let (events, _rx) = async_channel::bounded(8);
    let token = CancellationToken::default();
    token.cancel();
    let result = Turn::default().run(
        "新建 不应执行".into(),
        state.engine.document().clone(),
        Point2D::ORIGIN,
        &events,
        &mut Session::new(SessionId::generate()),
        &token,
    );
    assert!(matches!(result, Err(AgentError::Cancelled)));
}

#[test]
fn port_registers_agent_principal_in_snapshot() {
    let (events, _rx) = async_channel::bounded(8);
    let port = Port::new(
        test_state().engine.document().clone(),
        events,
        CancellationToken::default(),
    );
    assert!(
        port.document()
            .principals()
            .contains_key(&agent_id().get().as_u128())
    );
}

#[test]
fn port_refuses_writes_after_cancel() {
    let (events, _rx) = async_channel::bounded(8);
    let token = CancellationToken::default();
    let mut port = Port {
        snapshot: test_state().engine.document().clone(),
        events,
        cancel: token.clone(),
    };
    token.cancel();
    assert!(
        port.submit(Transaction::new(
            pg_model::TransactionId::new(),
            agent_id(),
            vec![],
        ))
        .is_err()
    );
    assert!(port.undo_last().is_err());
}

#[test]
fn tool_specs_are_sorted_and_include_connect_nodes() {
    let specs = tool_specs(vec![fake_plugin_tool()], pg_model::DocumentId::new());
    let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
    assert!(names.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(names.contains(&"canvas.connect_nodes"));
    assert!(names.contains(&"plugin.test-plugin.echo"));
}

#[test]
fn queued_undo_cannot_cross_cancellation_document_or_version_boundaries() {
    let mut state = test_state();
    user_node(&mut state);
    let old = state.engine.document().clone();
    let pending = |cancel| PendingEdit {
        edit: Edit::Undo,
        document: old.id,
        version: old.change_count(),
        cancel,
    };
    let token = CancellationToken::default();
    let edit = pending(token.clone());
    token.cancel();
    assert!(matches!(
        edit.apply(&mut state, old.change_count()),
        Err(PortError::Closed)
    ));
    assert_eq!(state.engine.document(), &old);
    let mut other = pending(CancellationToken::default());
    other.document = pg_model::DocumentId::new();
    assert!(other.apply(&mut state, old.change_count()).is_err());
    assert_eq!(state.engine.document(), &old);
    user_node(&mut state);
    let newer = state.engine.document().clone();
    assert!(
        pending(CancellationToken::default())
            .apply(&mut state, newer.change_count())
            .is_err()
    );
    assert_eq!(state.engine.document(), &newer);
}

#[test]
fn offline_response_recognizes_plugin_tools() {
    let tool = fake_plugin_tool();
    let mut registry = CanvasToolkit::new();
    registry.register(PluginTool::new(tool));
    let response = response(
        "plugin.test-plugin.echo {\"text\":\"hi\"}",
        Point2D::ORIGIN,
        &registry,
    )
    .unwrap();
    let call = response.actions.first().unwrap();
    match call {
        pg_agent_core::ModelAction::ToolCall { name, .. } => {
            assert_eq!(name, "plugin.test-plugin.echo");
        }
        other => panic!("expected tool call, got {other:?}"),
    }
}

#[cfg(feature = "workflow")]
#[test]
fn offline_response_recognizes_workflow_tools() {
    let host = std::sync::Arc::new(pg_workflow::WorkflowHost::default());
    let (events, _rx) = async_channel::bounded(8);
    let mut registry = CanvasToolkit::new();
    crate::workspace::agent::workflow_tools::register_workflow_tools(&mut registry, host, events);
    let response = response(
        "workflow.status {\"run_id\":\"00000000-0000-0000-0000-000000000001\"}",
        Point2D::ORIGIN,
        &registry,
    )
    .unwrap();
    match response.actions.first().unwrap() {
        pg_agent_core::ModelAction::ToolCall { name, .. } => {
            assert_eq!(name, "workflow.status");
        }
        other => panic!("expected tool call, got {other:?}"),
    }
}

#[test]
fn turn_registers_plugin_tools_without_error() {
    let state = test_state();
    let (events, rx) = async_channel::bounded(8);
    let token = CancellationToken::default();
    let worker = std::thread::spawn(move || {
        let mut session = Session::new(SessionId::generate());
        Turn {
            plugin_tools: vec![fake_plugin_tool()],
            ..Turn::default()
        }
        .run(
            "查询".into(),
            state.engine.document().clone(),
            Point2D::ORIGIN,
            &events,
            &mut session,
            &token,
        )
        .unwrap();
        session
    });
    while let Ok(event) = rx.recv_blocking() {
        if let Event::Ask(reply) = event {
            assert_eq!(reply.respond(true), Some(true));
        }
    }
    worker.join().unwrap();
}

fn grant_read(state: &mut AppState) {
    state.engine.policies_mut().add(pg_model::Policy {
        id: "test-read".into(),
        effect: pg_model::Decision::Allow,
        resource: Default::default(),
        actor: Default::default(),
        actions: vec![Action::Read],
    });
}

#[test]
fn empty_and_cleared_titles_stay_in_content_without_side_channels() {
    let mut s = test_state();
    grant_read(&mut s);
    for kind in [
        graphite_notes::SIMPLE_NOTE_KIND,
        graphite_notes::COMPOSITE_KIND,
    ] {
        let args = json!({"kind":kind.to_string(),"x":1,"y":2});
        let (ok, out) = turn(&mut s, &format!("canvas.create_node {args}"), true);
        assert!(ok, "{out}");
        let data: Value = serde_json::from_str(&out).unwrap();
        let id = NodeId::parse(data["id"].as_str().unwrap()).unwrap();
        let initial = s.engine.nodes().get(id).unwrap().content.clone();
        let edit = |s: &mut AppState, text: &str| {
            turn(
                s,
                &format!(
                    "canvas.edit_text {}",
                    json!({"id":id.to_string(),"text":text})
                ),
                true,
            )
            .0
        };
        assert!(edit(&mut s, "标题"));
        assert!(edit(&mut s, ""));
        let before = s.engine.change_count();
        assert!(edit(&mut s, ""));
        for key in ["note.title", "blocks", "graphite.composite.blocks"] {
            let args = json!({"id":id.to_string(),"key":key,"value":"invalid"});
            assert!(!turn(&mut s, &format!("canvas.set_attribute {args}"), true).0);
        }
        assert_eq!(s.engine.change_count(), before);
        let node = s.engine.nodes().get(id).unwrap();
        assert_eq!(node.content, initial);
        assert!(node.attributes.get("note.title").is_none());
        assert!(s.engine.text_buffer(id).is_none());
        assert!(s.undo());
        assert_eq!(note_text(s.engine.document(), id), "标题");
    }
}

#[test]
fn agent_respects_read_permissions_and_unknown_note_versions() {
    let mut s = test_state();
    let id = agent_node(&mut s);
    let args = json!({"id":id.to_string(),"text":"replace"});
    let input = format!("canvas.edit_text {args}");
    assert!(!turn(&mut s, &input, true).0);
    assert_eq!(note_text(s.engine.document(), id), "测试");
    grant_read(&mut s);
    let content = pg_model::NodeContent::new(89, b"sensitive".to_vec());
    s.submit_payload(ResolvedCommand::SetNodeContent {
        id,
        content: content.clone(),
        expected_version: s.engine.version_of(id),
    });
    let before = s.engine.change_count();
    let (ok, output) = turn(&mut s, "查询", true);
    assert!(ok && !output.contains("sensitive"));
    let graph: Value = serde_json::from_str(&output).unwrap();
    assert!(graph["nodes"][0]["text"].is_null());
    assert!(!turn(&mut s, &input, true).0);
    assert_eq!(s.engine.change_count(), before);
    assert_eq!(s.engine.nodes().get(id).unwrap().content, content);
}

#[test]
fn company_edits_use_content_and_cannot_replace_employee_references() {
    let mut s = test_state();
    grant_read(&mut s);
    let task = s.create_registered_kind(
        KindId::from_u128(crate::node_registry::DOCUMENT),
        Point2D::ORIGIN,
    );
    let reference = s
        .create_employee_reference("GH-9876".parse().unwrap(), Point2D::ORIGIN)
        .unwrap();
    let edit = |id: NodeId| {
        format!(
            "canvas.edit_text {}",
            json!({"id":id.to_string(),"text":"审核"})
        )
    };
    assert!(turn(&mut s, &edit(task), true).0);
    let node = s.engine.nodes().get(task).unwrap();
    assert_eq!(crate::node_ui::cell_text(node, "document.title"), "审核");
    assert!(s.engine.text_buffer(task).is_none());
    let before = s.engine.change_count();
    assert!(!turn(&mut s, &edit(reference), true).0);
    let spoof = json!({"id":task.to_string(),"key":"document.title","value":"覆盖"});
    assert!(!turn(&mut s, &format!("canvas.set_attribute {spoof}"), true).0);
    assert_eq!(s.engine.change_count(), before);
    assert!(s.undo());
    assert_eq!(
        crate::node_ui::cell_text(s.engine.nodes().get(task).unwrap(), "document.title"),
        "新文档"
    );
}
