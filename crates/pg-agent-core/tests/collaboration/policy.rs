use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn configuration_alone_neither_advertises_nor_executes_collaboration() {
    let model = script(|path, step, req, _| {
        assert_eq!(path, "lead");
        assert!(req.tools.is_empty());
        if step == 1 {
            return Ok(actions([spawn("unregistered")]));
        }
        assert!(result(req, "permission denied", false));
        Ok(ModelResponse::text("done"))
    });
    let agent = AgentLoop::from_shared(model, NoTools)
        .with_step_limit(Some(2))
        .with_collaboration(config());
    let root = execute(&agent);
    assert_eq!(root.agents().len(), 1);
}

#[test]
fn expiration_prevents_execution_after_a_positive_member_approval() {
    struct Expired(Arc<Mutex<Vec<(String, SessionId, ToolCallId)>>>);
    impl ApprovalResolver for Expired {
        fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
            panic!()
        }
        fn approve_request(&self, req: &ApprovalRequest<'_>) -> AgentResult<bool> {
            assert_eq!(req.tool, "spawn_agent");
            assert_eq!(req.arguments["name"], "late");
            assert!(req.expires_at <= std::time::Instant::now());
            self.0.lock().unwrap().push((
                req.agent.into(),
                req.session_id.clone(),
                req.call_id.clone(),
            ));
            Ok(true)
        }
    }
    let seen = Arc::new(Mutex::new(vec![]));
    let agent = engine(script(|_, step, req, _| {
        if step == 1 {
            return Ok(actions([spawn("late")]));
        }
        assert!(result(req, "permission denied", false));
        Ok(ModelResponse::text("done"))
    }))
    .with_permission(PermissionMode::Default)
    .with_approval_timeout(Duration::ZERO)
    .with_approval(Box::new(Expired(seen.clone())));
    let root = execute(&agent);
    let id = root
        .events()
        .find_map(|e| match e {
            SessionEvent::ToolCall { id, .. } => Some(id.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![("lead".into(), root.id().clone(), id)]
    );
    assert_eq!(root.agents().len(), 1);
}

#[test]
fn revoked_grant_is_rechecked_after_approval() {
    struct Revocable(Host, Arc<AtomicBool>);
    impl ToolDispatcher for Revocable {
        fn specs(&self) -> Vec<ToolSpec> {
            if self.1.load(Ordering::SeqCst) {
                self.0.specs()
            } else {
                vec![]
            }
        }
        fn risk(&self, n: &str) -> Option<ToolRisk> {
            self.0.risk(n)
        }
        fn execute(&self, _: &str, _: &Value) -> AgentResult<String> {
            panic!("revoked tool ran")
        }
    }
    struct Revoke(Arc<AtomicBool>);
    impl ApprovalResolver for Revoke {
        fn approve(&self, _: &str, _: &Value) -> AgentResult<bool> {
            self.0.store(false, Ordering::SeqCst);
            Ok(true)
        }
    }
    let active = Arc::new(AtomicBool::new(true));
    let model = script(|_, step, req, _| {
        if step == 1 {
            return Ok(actions([spawn("revoked")]));
        }
        assert!(req.tools.is_empty());
        assert!(result(req, "permission denied", false));
        Ok(ModelResponse::text("done"))
    });
    let agent = AgentLoop::from_shared(model, Revocable(Host::new("lead"), active.clone()))
        .with_step_limit(Some(2))
        .with_collaboration(config())
        .with_permission(PermissionMode::Default)
        .with_approval(Box::new(Revoke(active.clone())));
    execute(&agent);
    assert!(!active.load(Ordering::SeqCst));
}

#[test]
fn child_skill_requires_visible_operations_and_delivery_is_filtered() {
    let k = Knowledge::new(
        "scope",
        Arc::new(KnowledgeArchive::default()),
        KnowledgeBudget {
            max_items: 4,
            max_bytes: 2048,
        },
        |_, key, action| action != KnowledgeAction::Delegate || key.id != "private",
    );
    let owner = SessionId::new("owner");
    k.propose_memory(&owner, "private", 0, "lead hint").unwrap();
    k.propose_memory(&owner, "public", 0, "allowed hint")
        .unwrap();
    k.publish_skill(
        &owner,
        "compose",
        0,
        "method text",
        vec!["send_message".into()],
    )
    .unwrap();
    k.publish_skill(
        &owner,
        "stop",
        0,
        "restricted method",
        vec!["interrupt_agent".into()],
    )
    .unwrap();
    let model = script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => {
                assert!(saw(req, "lead hint") && saw(req, "restricted method"));
                actions([spawn("worker"), wait()])
            }
            ("worker", 1) => {
                assert!(saw(req, "allowed hint") && saw(req, "method text"));
                assert!(!saw(req, "lead hint") && !saw(req, "restricted method"));
                assert!(!req.tools.iter().any(|s| s.name == "interrupt_agent"));
                actions([send("lead", "hidden message")])
            }
            ("worker", 2) => {
                assert!(result(req, "delivery denied", false));
                ModelResponse::text("hidden summary")
            }
            ("lead", _) => {
                assert!(!saw(req, "hidden"));
                ModelResponse::text("done")
            }
            _ => panic!(),
        })
    });
    let agent = engine(model).with_knowledge(k).with_collaboration(
        config()
            .with_child_access(|_, s| s.name != "interrupt_agent")
            .with_delivery_policy(|_, _, text| !text.contains("hidden")),
    );
    let root = execute(&agent);
    assert!(
        root.agents()
            .iter()
            .all(|info| info.status == AgentStatus::Idle)
    );
    assert!(
        messages(&root)
            .iter()
            .all(|msg| !msg.text.contains("hidden"))
    );
}

#[test]
fn nested_worker_cannot_bypass_its_parent_target_restriction() {
    struct Parent(Host);
    impl ToolDispatcher for Parent {
        fn specs(&self) -> Vec<ToolSpec> {
            self.0.specs()
        }
        fn risk(&self, name: &str) -> Option<ToolRisk> {
            self.0.risk(name)
        }
        fn allows(&self, name: &str, args: &Value) -> bool {
            name != "send_message" || args["agent"] != "lead"
        }
        fn execute(&self, name: &str, args: &Value) -> AgentResult<String> {
            self.0.execute(name, args)
        }
        fn execute_with(&self, call: &ToolInvocation<'_>) -> AgentResult<String> {
            self.0.execute_with(call)
        }
    }
    let cfg = Collaboration::new("scope", "test", |info| {
        let host = Host::new(&info.path);
        if info.path == "parent" {
            Box::new(Parent(host))
        } else {
            Box::new(host)
        }
    });
    let model = script(|path, step, req, _| {
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("parent"), wait()]),
            ("parent", 1) => actions([spawn("child"), wait()]),
            ("parent/child", 1) => {
                assert!(req.tools.iter().any(|s| s.name == "send_message"));
                actions([send("lead", "not delegated")])
            }
            ("parent/child", 2) => {
                assert!(result(req, "permission denied", false));
                ModelResponse::text("blocked")
            }
            ("parent", _) => {
                assert!(saw(req, "blocked"));
                ModelResponse::text("checked")
            }
            ("lead", _) => {
                assert!(saw(req, "checked"));
                ModelResponse::text("ok")
            }
            _ => panic!(),
        })
    });
    let root = execute(&engine(model).with_collaboration(cfg));
    assert!(messages(&root).iter().all(|m| m.text != "not delegated"));
    assert!(
        root.agents()
            .iter()
            .all(|info| info.status == AgentStatus::Idle)
    );
}

#[test]
fn knowledge_requires_every_ancestors_current_read_and_delegation_grants() {
    let root_id = SessionId::new("root");
    let lead = root_id.clone();
    let delegating = Arc::new(AtomicBool::new(true));
    let active = delegating.clone();
    let knowledge = Knowledge::new(
        "scope",
        Arc::new(KnowledgeArchive::default()),
        KnowledgeBudget {
            max_items: 4,
            max_bytes: 2048,
        },
        move |who, key, action| match action {
            KnowledgeAction::Read => who != &lead || key.id != "not_leads",
            KnowledgeAction::Delegate if who == &lead => active.load(Ordering::SeqCst),
            KnowledgeAction::Delegate => key.id != "parent_only",
            _ => who == &lead,
        },
    );
    knowledge
        .propose_memory(&root_id, "not_leads", 0, "hidden memory")
        .unwrap();
    knowledge
        .propose_memory(&root_id, "parent_only", 0, "parent hint")
        .unwrap();
    knowledge
        .publish_skill(
            &root_id,
            "shared",
            0,
            "delegated skill",
            vec!["list_agents".into()],
        )
        .unwrap();
    let model = script(move |path, step, req, _| {
        assert!(!saw(req, "hidden memory"));
        Ok(match (path, step) {
            ("lead", 1) => actions([spawn("parent"), wait()]),
            ("parent", 1) => {
                assert!(saw(req, "parent hint"));
                actions([spawn("child"), wait()])
            }
            ("parent/child", 1) => {
                assert!(!saw(req, "parent hint"));
                assert!(saw(req, "delegated skill"));
                delegating.store(false, Ordering::SeqCst);
                actions([call("list_agents", json!({}))])
            }
            ("parent/child", 2) => {
                assert!(!saw(req, "delegated skill"));
                ModelResponse::text("checked")
            }
            ("parent", _) => {
                assert!(saw(req, "checked"));
                assert!(!saw(req, "parent hint"));
                ModelResponse::text("verified")
            }
            ("lead", _) => {
                assert!(saw(req, "verified"));
                ModelResponse::text("done")
            }
            _ => panic!(),
        })
    });
    let agent = engine(model).with_knowledge(knowledge);
    let mut root = Session::new(root_id);
    assert_eq!(run(&agent, &mut root).unwrap(), TurnEndReason::Completed);
    assert_eq!(root.agents().len(), 3);
    assert!(
        root.agents()
            .iter()
            .all(|info| info.status == AgentStatus::Idle)
    );
    assert!(!root.to_jsonl().unwrap().contains("delegated skill"));
}
