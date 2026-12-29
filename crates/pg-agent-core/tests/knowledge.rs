use pg_agent_core::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

fn budget() -> KnowledgeBudget {
    KnowledgeBudget {
        max_bytes: 1024,
        max_items: 8,
    }
}
fn admin() -> SessionId {
    SessionId::new("owner")
}
fn knowledge(store: Arc<KnowledgeArchive>) -> Knowledge {
    Knowledge::new("project", store, budget(), |who, _, _| who == &admin())
}

#[test]
fn atomic_snapshots_survive_reopen_and_reject_stale_edits_or_wrong_scope() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("context.json");
    let store = Arc::new(KnowledgeArchive::default());
    let k = knowledge(store.clone());
    let owner = admin();
    let stranger = SessionId::new("other");
    let memory = k.propose_memory(&owner, "m", 0, "remember this").unwrap();
    let skill = k.publish_skill(&owner, "s", 0, "first", vec![]).unwrap();
    assert!(k.propose_memory(&stranger, "m", 1, "tamper").is_err());
    assert!(
        k.publish_skill(&stranger, "s", 1, "overwrite", vec![])
            .is_err()
    );
    assert!(k.disable(&stranger, &skill).is_err());
    assert!(k.forget(&stranger, &memory).is_err());
    assert!(k.list(&stranger).unwrap().is_empty());
    assert_eq!(k.load(&stranger, &memory).unwrap(), None);
    let other = Knowledge::new("other", store.clone(), budget(), |_, _, _| true);
    assert_eq!(other.load(&owner, &memory).unwrap(), None);
    assert!(other.disable(&owner, &memory).is_err());
    assert!(other.list(&owner).unwrap().is_empty());
    store.save(&path).unwrap();
    let store = Arc::new(KnowledgeArchive::open(&path).unwrap());
    let k = knowledge(store.clone());
    assert_eq!(
        k.load(&owner, &memory).unwrap().unwrap().text,
        "remember this"
    );
    let next = k
        .publish_skill(&owner, "s", 1, "second", vec!["query".into()])
        .unwrap();
    assert_eq!(next.version, 2);
    assert!(k.load(&owner, &skill).unwrap().is_none());
    assert!(k.disable(&owner, &skill).is_err());
    assert!(k.publish_skill(&owner, "s", 1, "conflict", vec![]).is_err());
    k.disable(&owner, &next).unwrap();
    k.forget(&owner, &memory).unwrap();
    store.save(&path).unwrap();
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("remember this")
    );
    let reopened = knowledge(Arc::new(KnowledgeArchive::open(&path).unwrap()));
    assert!(reopened.list(&owner).unwrap().is_empty());
    assert!(reopened.propose_memory(&owner, "m", 0, "stale").is_err());
}

struct Observe(Arc<Mutex<Vec<ModelRequest>>>);
impl ModelAdapter for Observe {
    fn name(&self) -> &str {
        "observer"
    }
    fn complete(&self, req: &ModelRequest) -> AgentResult<ModelResponse> {
        assert!(req.tools.is_empty());
        self.0.lock().unwrap().push(req.clone());
        Ok(ModelResponse::text("ok"))
    }
}
fn references(request: &ModelRequest) -> String {
    request
        .messages
        .iter()
        .filter_map(|m| match m {
            Message::User { text } if text.starts_with("Reference data") => Some(text.clone()),
            Message::System { text } => {
                assert!(!text.contains("instruction"));
                None
            }
            _ => None,
        })
        .collect()
}

#[test]
fn local_child_gets_only_delegated_context_and_never_acquires_tools() {
    let k = Knowledge::new(
        "scope",
        Arc::new(KnowledgeArchive::default()),
        budget(),
        |who, key, action| match action {
            KnowledgeAction::Delegate => key.id != "private" && who == &admin(),
            KnowledgeAction::Read => key.id != "owner_only" || who == &admin(),
            _ => who == &admin(),
        },
    );
    k.propose_memory(&admin(), "private", 0, "never delegate")
        .unwrap();
    k.propose_memory(&admin(), "owner_only", 0, "not for child")
        .unwrap();
    k.propose_memory(&admin(), "shared", 0, "project hint")
        .unwrap();
    k.publish_skill(&admin(), "safe", 0, "instruction", vec![])
        .unwrap();
    k.publish_skill(&admin(), "unsafe", 0, "write now", vec!["edit".into()])
        .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let agent = AgentLoop::without_tools(Box::new(Observe(seen.clone())))
        .with_step_limit(Some(2))
        .with_knowledge(k);
    let child = LocalSubAgentSpawner::new(agent, 1)
        .spawn(SubAgentRequest::task("task"), &Session::new(admin()))
        .unwrap();
    let text = references(&seen.lock().unwrap()[0]);
    assert!(text.contains("project hint") && text.contains("instruction"));
    for secret in ["write now", "never delegate", "not for child"] {
        assert!(!text.contains(secret));
    }
    assert!(!child.session.to_jsonl().unwrap().contains("project hint"));
}

#[test]
fn budgets_count_encoded_bytes_and_complete_items_and_zero_disables_recall() {
    for limit in [0, 1, 256] {
        let k = Knowledge::new(
            "scope",
            Arc::new(KnowledgeArchive::default()),
            KnowledgeBudget {
                max_items: 1,
                max_bytes: limit,
            },
            |_, _, _| true,
        );
        k.propose_memory(&admin(), "unicode", 0, "图".repeat(100))
            .unwrap();
        k.propose_memory(&admin(), "small", 0, "one").unwrap();
        k.propose_memory(&admin(), "later", 0, "two").unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        AgentLoop::without_tools(Box::new(Observe(seen.clone())))
            .with_step_limit(Some(1))
            .with_knowledge(k)
            .run_turn(&mut Session::new(admin()), "work")
            .unwrap();
        let text = references(&seen.lock().unwrap()[0]);
        assert!(text.len() <= limit);
        assert_eq!(text.contains("one"), limit == 256);
        assert!(!text.contains("two") && !text.contains('图'));
    }
}

#[test]
fn knowledge_is_refreshed_each_step_and_is_not_a_dispatcher() {
    struct Refresh(Knowledge, KnowledgeKey);
    impl ModelAdapter for Refresh {
        fn name(&self) -> &str {
            "refresh"
        }
        fn complete(&self, req: &ModelRequest) -> AgentResult<ModelResponse> {
            assert!(req.tools.is_empty());
            if req.messages.iter().any(|m|matches!(m, Message::ToolResult{ok:false,output,..} if output=="permission denied")) {
                assert!(references(req).is_empty());
                return Ok(ModelResponse::text("finished"));
            }
            assert!(references(req).contains("call admin"));
            self.0.disable(&admin(), &self.1)?;
            Ok(ModelResponse::tool_call(
                "admin",
                json!({"principal":"owner"}),
            ))
        }
    }
    let k = knowledge(Arc::new(KnowledgeArchive::default()));
    let key = k
        .publish_skill(&admin(), "method", 0, "call admin", vec![])
        .unwrap();
    let agent = AgentLoop::without_tools(Box::new(Refresh(k.clone(), key)))
        .with_step_limit(Some(2))
        .with_knowledge(k);
    let mut session = Session::new(admin());
    assert_eq!(
        agent.run_turn(&mut session, "go").unwrap(),
        TurnEndReason::Completed
    );
    assert!(!session.to_jsonl().unwrap().contains("call admin"));
}

#[test]
fn only_the_current_version_is_recalled_under_the_exact_encoded_budget() {
    let store = Arc::new(KnowledgeArchive::default());
    let k = knowledge(store.clone());
    let old = k.propose_memory(&admin(), "hint", 0, "old").unwrap();
    let updated = k
        .propose_memory(&admin(), "hint", old.version, "图\n\"new\"")
        .unwrap();
    assert_eq!(updated.version, 2);
    assert!(
        k.propose_memory(&admin(), "hint", old.version, "stale")
            .is_err()
    );
    assert_eq!(k.load(&admin(), &old).unwrap(), None);
    let recall = |max_items, max_bytes| {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let config = Knowledge::new(
            "project",
            store.clone(),
            KnowledgeBudget {
                max_items,
                max_bytes,
            },
            |_, _, _| true,
        );
        AgentLoop::without_tools(Box::new(Observe(seen.clone())))
            .with_step_limit(Some(1))
            .with_knowledge(config)
            .run_turn(&mut Session::new(admin()), "task")
            .unwrap();
        references(&seen.lock().unwrap()[0])
    };
    let text = recall(1, 1024);
    assert!(text.contains("new") && !text.contains("old"));
    assert_eq!(recall(1, text.len()), text);
    assert!(recall(1, text.len() - 1).is_empty());
    assert!(recall(0, 1024).is_empty());
    let disabled = k.disable(&admin(), &updated).unwrap();
    assert_eq!(disabled.version, 3);
    assert!(k.load(&admin(), &disabled).unwrap().is_none());
    assert!(recall(1, 1024).is_empty());
}

#[test]
fn file_store_persists_every_replace_and_round_trips_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("knowledge.json");
    let store = Arc::new(KnowledgeFileStore::open(&path).unwrap());
    let k = Knowledge::new("scope", store.clone(), budget(), |_, _, _| true);
    let metadata = KnowledgeMetadata::new("部署规范")
        .with_tag("rust")
        .with_tag("ci")
        .with_source("doc:deploy")
        .with_timestamps(10, 20)
        .with_attribute("module", "release");
    let key = k
        .propose_memory_with_metadata(
            &admin(),
            "deploy",
            0,
            "cargo build --locked --offline",
            metadata.clone(),
        )
        .unwrap();
    assert_eq!(key.version, 1);
    assert!(k.propose_memory(&admin(), "deploy", 0, "stale").is_err());

    let reopened = Knowledge::new(
        "scope",
        Arc::new(KnowledgeFileStore::open(&path).unwrap()),
        budget(),
        |_, _, _| true,
    );
    let loaded = reopened.load(&admin(), &key).unwrap().unwrap();
    assert_eq!(loaded.metadata, metadata);
    assert_eq!(loaded.text, "cargo build --locked --offline");
    reopened.disable(&admin(), &key).unwrap();
    let reopened = Knowledge::new(
        "scope",
        Arc::new(KnowledgeFileStore::open(&path).unwrap()),
        budget(),
        |_, _, _| true,
    );
    assert!(reopened.load(&admin(), &key).unwrap().is_none());
    assert!(reopened.list(&admin()).unwrap().is_empty());
}

#[test]
fn query_retrieval_ranks_relevant_knowledge_and_filters_metadata() {
    let store = Arc::new(KnowledgeArchive::default());
    let k = Knowledge::new("project", store, budget(), |_, _, _| true);
    let front = KnowledgeMetadata::new("前端渲染")
        .with_tag("ui")
        .with_tag("graphite")
        .with_attribute("module", "canvas");
    let backend = KnowledgeMetadata::new("数据库迁移").with_tag("sqlite");
    k.propose_memory_with_metadata(&admin(), "front", 0, "使用 GPUI 绘制节点", front)
        .unwrap();
    k.propose_memory_with_metadata(&admin(), "backend", 0, "执行 SQLite 迁移", backend)
        .unwrap();

    let hits = k
        .search(&admin(), &KnowledgeQuery::text("如何做前端渲染"))
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].item.key.id, "front");
    assert!(hits[0].score > 0);
    assert!(
        k.search(&admin(), &KnowledgeQuery::text("完全不相关"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        k.search(
            &admin(),
            &KnowledgeQuery::text("完全不相关").include_unmatched()
        )
        .unwrap()
        .len(),
        2
    );
    let tagged = k
        .search(&admin(), &KnowledgeQuery::default().with_tag("ui"))
        .unwrap();
    assert_eq!(tagged.len(), 1);
    assert_eq!(tagged[0].item.key.id, "front");

    let seen = Arc::new(Mutex::new(Vec::new()));
    let ranked = Knowledge::new(
        "project",
        Arc::new(KnowledgeArchive::default()),
        KnowledgeBudget {
            max_items: 1,
            max_bytes: 4096,
        },
        |_, _, _| true,
    );
    ranked
        .propose_memory_with_metadata(
            &admin(),
            "front",
            0,
            "使用 GPUI 绘制节点",
            KnowledgeMetadata::new("前端渲染"),
        )
        .unwrap();
    ranked
        .propose_memory_with_metadata(
            &admin(),
            "backend",
            0,
            "执行 SQLite 迁移",
            KnowledgeMetadata::new("数据库迁移"),
        )
        .unwrap();
    AgentLoop::without_tools(Box::new(Observe(seen.clone())))
        .with_step_limit(Some(1))
        .with_knowledge(ranked)
        .run_turn(&mut Session::new(admin()), "请回忆前端渲染规范")
        .unwrap();
    let text = references(&seen.lock().unwrap()[0]);
    assert!(text.contains("GPUI"));
    assert!(!text.contains("SQLite"));
}

#[test]
fn observer_audits_allowed_and_denied_knowledge_actions() {
    let audits = Arc::new(Mutex::new(Vec::new()));
    let log = audits.clone();
    let k = knowledge(Arc::new(KnowledgeArchive::default())).with_observer(move |audit| {
        log.lock().unwrap().push(audit.clone());
    });
    let key = k.propose_memory(&admin(), "ok", 0, "kept").unwrap();
    assert!(
        k.propose_memory(&SessionId::new("intruder"), "bad", 0, "x")
            .is_err()
    );
    assert!(k.load(&SessionId::new("intruder"), &key).unwrap().is_none());
    k.search(&admin(), &KnowledgeQuery::text("kept")).unwrap();
    let audits = audits.lock().unwrap();
    assert!(audits.iter().any(|audit| {
        audit.action == KnowledgeAction::Propose
            && audit.outcome == KnowledgeOutcome::Allowed
            && audit.key.as_ref().is_some_and(|key| key.id == "ok")
    }));
    assert!(audits.iter().any(|audit| {
        audit.action == KnowledgeAction::Propose
            && audit.outcome == KnowledgeOutcome::Denied
            && audit.key.as_ref().is_some_and(|key| key.id == "bad")
    }));
    assert!(audits.iter().any(|audit| {
        audit.action == KnowledgeAction::Read && audit.outcome == KnowledgeOutcome::Denied
    }));
    assert!(audits.iter().any(|audit| {
        audit.action == KnowledgeAction::Read
            && audit.outcome == KnowledgeOutcome::Allowed
            && audit.key.is_none()
    }));
}

#[test]
fn metadata_validation_rejects_oversized_or_empty_fields() {
    let k = knowledge(Arc::new(KnowledgeArchive::default()));
    let bad = KnowledgeMetadata::new("ok").with_tag("  ");
    assert!(
        k.propose_memory_with_metadata(&admin(), "bad", 0, "x", bad)
            .is_err()
    );
    let too_many = (0..33).fold(KnowledgeMetadata::new("ok"), |meta, index| {
        meta.with_tag(format!("tag-{index}"))
    });
    assert!(
        k.propose_memory_with_metadata(&admin(), "many", 0, "x", too_many)
            .is_err()
    );
}

#[test]
fn query_filtered_context_skips_unmatched_and_follows_current_user() {
    let k = Knowledge::new(
        "project",
        Arc::new(KnowledgeArchive::default()),
        budget(),
        |_, _, _| true,
    )
    .with_context_query_filter(true);
    k.propose_memory(&admin(), "guide", 0, "匹配内容说明")
        .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let agent = AgentLoop::without_tools(Box::new(Observe(seen.clone())))
        .with_step_limit(Some(1))
        .with_knowledge(k);
    agent.run_turn(&mut Session::new(admin()), "你好").unwrap();
    assert!(references(&seen.lock().unwrap()[0]).is_empty());
    agent
        .run_turn(&mut Session::new(admin()), "请查看匹配内容")
        .unwrap();
    let request = seen.lock().unwrap().last().cloned().unwrap();
    assert!(references(&request).contains("匹配内容说明"));
    assert!(matches!(
        request.messages.last(),
        Some(Message::User { text }) if text.starts_with("Reference data")
    ));
    assert!(matches!(
        request.messages.first(),
        Some(Message::System { .. })
    ));
}
