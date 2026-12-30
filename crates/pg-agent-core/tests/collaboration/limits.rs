use super::*;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicUsize, Ordering},
};

#[test]
fn deny_and_approval_rejection_prevent_worker_creation() {
    for mode in [PermissionMode::Deny, PermissionMode::Default] {
        let agent=engine(script(|path,step,req,_| {
            assert_eq!(path,"lead");
            if step==1 {
                Ok(actions([spawn("denied"),call("list_agents",json!({})),wait()]))
            } else {
                assert_eq!(req.messages.iter().filter(|m| matches!(m,Message::ToolResult{ok:false,output,..} if output=="permission denied")).count(),3);
                Ok(ModelResponse::text("denied"))
            }
        })).with_permission(mode).with_approval(Box::new(DenyAllApproval));
        let root = execute(&agent);
        assert_eq!(root.agents().len(), 1);
        assert!(messages(&root).is_empty());
    }
}

struct OnlySpawn(Arc<AtomicUsize>);
impl ApprovalResolver for OnlySpawn {
    fn approve(&self, tool: &str, _: &Value) -> AgentResult<bool> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(tool == "spawn_agent")
    }
}

#[test]
fn child_inherits_ask_policy_and_cannot_grant_itself_access() {
    let count = Arc::new(AtomicUsize::default());
    let agent = engine(script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("checked")]),
            ("lead", _) => ModelResponse::text("ok"),
            ("checked", 1) => actions([spawn("nested"), call("list_agents", json!({}))]),
            ("checked", 2..) => {
                assert!(result(req, "permission denied", false));
                ModelResponse::text("checked")
            }
            ("checked/nested", 1) => ModelResponse::text("ok"),
            _ => panic!(),
        })
    }))
    .with_permission(PermissionMode::Default)
    .with_approval(Box::new(OnlySpawn(count.clone())));
    let session = execute(&agent);
    assert_eq!(count.load(Ordering::SeqCst), 3);
    assert_eq!(session.agents().len(), 3);
    assert!(
        session
            .agents()
            .iter()
            .all(|a| a.status == AgentStatus::Idle)
    );
}

struct Probe {
    host: Host,
    writes: Arc<AtomicUsize>,
}
impl ToolDispatcher for Probe {
    fn specs(&self) -> Vec<ToolSpec> {
        let mut specs = self.host.specs();
        for (name, risk) in [
            ("edit", ToolRisk::Write),
            ("plugin.read", ToolRisk::ReadOnly),
            ("history.undo", ToolRisk::ReadOnly),
            ("read", ToolRisk::ReadOnly),
        ] {
            specs.push(ToolSpec {
                name: name.into(),
                risk,
                description: name.into(),
                parameters: json!({}),
                ..Default::default()
            });
        }
        specs
    }
    fn risk(&self, name: &str) -> Option<ToolRisk> {
        self.specs().iter().find(|s| s.name == name).map(|s| s.risk)
    }
    fn execute(&self, name: &str, _: &Value) -> AgentResult<String> {
        Err(AgentError::UnknownTool(name.into()))
    }
    fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
        match call.name {
            "edit" | "plugin.read" | "history.undo" => {
                self.writes.fetch_add(1, Ordering::SeqCst);
                Ok("changed".into())
            }
            "read" => Ok("frozen".into()),
            _ => self.host.execute_with(call),
        }
    }
}

#[test]
fn root_keeps_write_access_children_cannot_write_undo_or_call_plugins() {
    let writes = Arc::new(AtomicUsize::default());
    let tools = Probe {
        host: Host::new("lead"),
        writes: writes.clone(),
    };
    let model = script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([call("edit", json!({})), spawn("reader"), wait()]),
            ("lead", _) => {
                assert!(saw(req, "read-only"));
                ModelResponse::text("done")
            }
            ("reader", 1) => {
                assert!(req.tools.iter().all(|s| s.risk == ToolRisk::ReadOnly
                    && !matches!(s.name.as_str(), "history.undo" | "plugin.read")));
                actions([
                    call("edit", json!({})),
                    call("plugin.read", json!({})),
                    call("history.undo", json!({})),
                    call("read", json!({})),
                ])
            }
            ("reader", 2) => {
                assert_eq!(
                    req.messages
                        .iter()
                        .filter(|m| matches!(m, Message::ToolResult { ok: false, .. }))
                        .count(),
                    3
                );
                assert!(result(req, "frozen", true));
                ModelResponse::text("read-only")
            }
            _ => panic!(),
        })
    });
    let count = writes.clone();
    let agent = AgentLoop::from_shared(model, tools)
        .with_step_limit(Some(6))
        .with_collaboration(
            Collaboration::new("scope", "test", move |info| {
                Box::new(Probe {
                    host: Host::new(&info.path),
                    writes: count.clone(),
                })
            })
            .with_child_access(|_, _| true),
        );
    execute(&agent);
    assert_eq!(writes.load(Ordering::SeqCst), 1);
}

#[test]
fn rejects_spoofed_sender_invalid_path_cross_tree_self_and_oversized_messages() {
    let agent = engine(script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([
                spawn("lead"),
                spawn("outside/child"),
                send("lead", "self"),
                send("unknown", "x"),
                call(
                    "send_message",
                    json!({"agent":"lead","message":"spoof","from":"admin"}),
                ),
                spawn("ok"),
                spawn("ok"),
                send("ok", &"x".repeat(4097)),
            ]),
            ("lead", 2) => {
                assert_eq!(
                    req.messages
                        .iter()
                        .filter(|m| matches!(m, Message::ToolResult { ok: false, .. }))
                        .count(),
                    7
                );
                ModelResponse::text("done")
            }
            _ => ModelResponse::text("ok"),
        })
    }))
    .with_context_budget(ContextBudget::new(64, 24_000, 64));
    let session = execute(&agent);
    assert_eq!(session.agents().len(), 2);
    assert_eq!(messages(&session).len(), 2);
}

#[test]
fn queue_rejects_overflow_and_keeps_room_for_terminal_notices() {
    let hold = Gate::default();
    let started = Gate::default();
    let agent = engine(script(move |path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("busy")]),
            ("lead", 2) => {
                started.wait(1);
                actions(
                    (0..17)
                        .map(|i| send("busy", &format!("item-{i}")))
                        .collect::<Vec<_>>(),
                )
            }
            ("lead", 3) => {
                hold.signal();
                assert!(result(req, "inbox full", false));
                actions([wait()])
            }
            ("lead", 4) => {
                assert!(saw(req, "got-all"));
                ModelResponse::text("done")
            }
            ("busy", 1) => {
                started.signal();
                hold.wait(1);
                ModelResponse::text("pending")
            }
            ("busy", 2) => {
                assert!(saw(req, "item-0") && saw(req, "item-15") && !saw(req, "item-16"));
                ModelResponse::text("got-all")
            }
            _ => panic!(),
        })
    }));
    let session = execute(&agent);
    assert_eq!(
        messages(&session)
            .iter()
            .filter(|m| m.kind == AgentMessageKind::Message)
            .count(),
        16
    );
}

#[test]
fn tree_depth_and_width_and_steps_are_bounded() {
    let model = script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([
                spawn("a"),
                spawn("b"),
                spawn("c"),
                spawn("d"),
                spawn("extra"),
            ]),
            ("lead", _) => {
                assert!(result(req, "tree limit", false));
                ModelResponse::text("done")
            }
            ("a", 1) | ("a/x", 1) | ("a/x/x", 1) => actions([spawn("x")]),
            ("a/x/x", 2) => {
                assert!(result(req, "tree limit", false));
                ModelResponse::text("bottom")
            }
            ("b", _) => actions([call("list_agents", json!({}))]),
            _ => ModelResponse::text("ok"),
        })
    });
    let session = execute(&engine(model));
    assert_eq!(session.agents().len(), 7);
    assert!(
        session
            .agents()
            .iter()
            .any(|a| a.path == "b" && a.status == AgentStatus::MaxSteps)
    );
    assert!(
        messages(&session)
            .iter()
            .any(|m| m.from == "b" && m.kind == AgentMessageKind::MaxSteps)
    );
    assert!(
        !session
            .agents()
            .iter()
            .any(|a| a.status == AgentStatus::Failed)
    );
}

#[test]
fn activation_limit_prevents_repeated_wakeups_in_one_turn() {
    let agent = engine(script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("worker"), wait()]),
            ("lead", 2..=4) => actions([send("worker", "again"), wait()]),
            ("lead", 5) => actions([send("worker", "again")]),
            ("lead", 6) => {
                assert!(result(req, "unavailable", false));
                ModelResponse::text("stop")
            }
            ("worker", _) => ModelResponse::text("ok"),
            _ => panic!(),
        })
    }));
    let session = execute(&agent);
    assert_eq!(
        messages(&session)
            .iter()
            .filter(|m| m.kind == AgentMessageKind::Completed)
            .count(),
        4
    );
}

#[test]
fn tiny_context_keeps_tool_pairs_and_never_promotes_inbox_text() {
    let agent =
        engine(script(|path, step, req, _| {
            Ok(match (path, step) {
                ("lead", 1) => actions([spawn("a"), wait()]),
                ("lead", 2) => {
                    assert!(saw(req, "untrusted-note"));
                    actions([call("list_agents", json!({}))])
                }
                ("lead", 3) => {
                    assert!(!req.messages.iter().any(
                        |m| matches!(m,Message::System{text} if text.contains("untrusted-note"))
                    ));
                    ModelResponse::text("ok")
                }
                _ => ModelResponse::text("untrusted-note"),
            })
        }))
        .with_context_budget(ContextBudget::new(1, 1024, 1));
    let root = execute(&agent);
    let projection = compress_session(&root, ContextBudget::new(8, 1024, 1), "system");
    assert!(
        !projection
            .iter()
            .any(|m| matches!(m,Message::System{text} if text.contains("untrusted-note")))
    );
}

#[test]
fn concurrent_session_and_call_ids_are_unique() {
    let ids = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    (0..1000)
                        .map(|_| (SessionId::generate(), ToolCallId::generate()))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        ids.iter().map(|x| &x.0).collect::<HashSet<_>>().len(),
        ids.len()
    );
    assert_eq!(
        ids.iter().map(|x| &x.1).collect::<HashSet<_>>().len(),
        ids.len()
    );
}

#[test]
fn public_roles_are_discoverable_and_restored_without_disclosing_private_prompts() {
    fn check_list(req: &ModelRequest) {
        let output = req
            .messages
            .iter()
            .find_map(|m| match m {
                Message::ToolResult {
                    name,
                    output,
                    ok: true,
                    ..
                } if name == "list_agents" => Some(output),
                _ => None,
            })
            .unwrap();
        let roster: Value = serde_json::from_str(output).unwrap();
        let agents = roster["agents"].as_array().unwrap();
        assert!(
            agents
                .iter()
                .any(|a| a["path"] == "review" && a["description"] == "检查画布布局")
        );
        assert!(
            agents
                .iter()
                .any(|a| a["path"] == "editor" && a["description"] == "editor")
        );
        assert!(!output.contains("private instructions"));
        assert!(!output.contains("task for editor"));
    }
    let mut root = Session::new(SessionId::generate());
    let first = engine(script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([
                call(
                    "spawn_agent",
                    json!({"name":"review","description":"检查画布布局","prompt":"private instructions"}),
                ),
                spawn("editor"),
                call("list_agents", json!({})),
            ]),
            ("lead", 2) => {
                check_list(req);
                ModelResponse::text("ok")
            }
            _ => ModelResponse::text("ok"),
        })
    }));
    run(&first, &mut root).unwrap();
    let mut restored = Session::from_jsonl(&root.to_jsonl().unwrap()).unwrap();
    assert!(
        restored
            .agents()
            .iter()
            .any(|a| a.path == "review" && a.description == "检查画布布局")
    );
    let next = engine(script(|path, step, req, _| {
        assert_eq!(path, "lead");
        if step == 1 {
            return Ok(actions([call("list_agents", json!({}))]));
        }
        check_list(req);
        Ok(ModelResponse::text("ok"))
    }))
    .with_context_budget(ContextBudget::new(4, 24000, 4));
    assert_eq!(run(&next, &mut restored).unwrap(), TurnEndReason::Completed);
}

#[test]
fn malformed_public_roles_do_not_reserve_slots() {
    let agent = engine(script(|path, step, req, _| {
        assert_eq!(path, "lead");
        if step == 1 {
            return Ok(actions(
                [
                    json!("   "),
                    json!("line\nbreak"),
                    json!("界".repeat(97)),
                    json!(7),
                ]
                .map(|description| {
                    call(
                        "spawn_agent",
                        json!({"name":"review","prompt":"check","description":description}),
                    )
                }),
            ));
        }
        assert_eq!(
            req.messages
                .iter()
                .filter(|m| matches!(m, Message::ToolResult { ok: false, .. }))
                .count(),
            4
        );
        Ok(ModelResponse::text("ok"))
    }));
    assert_eq!(execute(&agent).agents().len(), 1);
}

#[test]
fn directory_capacity_excludes_lead_and_counts_saved_idle_members_at_limit() {
    fn directory(req: &ModelRequest) -> Value {
        let output = req
            .messages
            .iter()
            .rev()
            .find_map(|m| match m {
                Message::ToolResult {
                    name,
                    ok: true,
                    output,
                    ..
                } if name == "list_agents" => Some(output),
                _ => None,
            })
            .unwrap();
        serde_json::from_str(output).unwrap()
    }

    let first = engine(script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([call("list_agents", json!({}))]),
            ("lead", 2) => {
                let empty = directory(req);
                assert_eq!(empty["occupied"], 0);
                assert_eq!(empty["limit"], 8);
                assert_eq!(empty["agents"][0]["path"], "lead");
                actions([spawn("a"), spawn("b"), spawn("c")])
            }
            ("a", 1) => actions([spawn("w"), spawn("x"), spawn("y"), spawn("z")]),
            ("b", 1) => actions([spawn("w")]),
            _ => ModelResponse::text("done"),
        })
    }));
    let mut root = Session::new(SessionId::generate());
    assert_eq!(run(&first, &mut root).unwrap(), TurnEndReason::Completed);
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path());
    store.persist(&root).unwrap();
    let mut restored = store.read(root.id()).unwrap();
    let next = engine(script(|path, step, req, _| {
        assert_eq!(path, "lead");
        if step == 1 {
            // Lead still has room under its own width limit.
            return Ok(actions([spawn("fourth"), call("list_agents", json!({}))]));
        }
        assert!(result(req, "tree limit reached", false));
        let full = directory(req);
        assert_eq!(full["occupied"], 8);
        assert_eq!(full["limit"], 8);
        let agents = full["agents"].as_array().unwrap();
        assert_eq!(agents.len(), 9);
        assert_eq!(agents.iter().filter(|a| a["status"] == "idle").count(), 8);
        Ok(ModelResponse::text("done"))
    }));
    assert_eq!(run(&next, &mut restored).unwrap(), TurnEndReason::Completed);
}

#[test]
fn scope_check_accepts_ordinary_history_and_guards_loaded_collaboration_without_mutation() {
    let ordinary =
        Session::from_jsonl(r#"{"seq":0,"event":{"type":"user","text":"hello"}}"#).unwrap();
    let id = ScopeId::new("scope");
    ordinary.check_collaboration_scope(&id, "offline").unwrap();
    assert_eq!(ordinary.len(), 1);

    let mut root = Session::new(SessionId::generate());
    let agent = engine(script(|path, step, _, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("review"), wait()]),
            _ => ModelResponse::text("done"),
        })
    }));
    run(&agent, &mut root).unwrap();
    let jsonl = root.to_jsonl().unwrap();
    assert!(jsonl.contains(r#""document":"scope""#));
    let mut restored = Session::from_jsonl(&jsonl).unwrap();
    restored.check_collaboration_scope(&id, "test").unwrap();
    assert!(
        restored
            .check_collaboration_scope(&ScopeId::new("other"), "test")
            .is_err()
    );
    assert!(restored.check_collaboration_scope(&id, "other").is_err());
    assert_eq!(restored, root);
    restored.header.id = SessionId::generate();
    assert!(restored.check_collaboration_scope(&id, "test").is_err());
    restored.header.id = root.id().clone();
    restored.header.parent_session = Some(SessionId::generate());
    assert!(restored.check_collaboration_scope(&id, "test").is_err());
}
