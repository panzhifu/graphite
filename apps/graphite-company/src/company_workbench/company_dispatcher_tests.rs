use super::*;
use crate::company_workbench::company_tools::CompanyToolRegistry;
use crate::company_workbench::permission_policy::PermissionAccess;
use crate::company_workbench::permission_tool::CompanyPermissionContext;
use crate::company_workbench::permissions::CompanyPermissions;
use crate::company_workbench::tool_search::TOOL_SEARCH_NAME;
use crate::company_workbench::workspace_store::CompanyWorkspace;
use pg_agent_core::ToolDispatcher;
use pg_tool_api::ToolExposure;
use serde_json::{Value, json};

fn dispatcher(registry: &Arc<CompanyToolRegistry>) -> CompanyDispatcher {
    registry.dispatcher(
        CompanyProfile::Boss,
        PermissionAccess::operator(),
        CompanyPermissionContext {
            actor: "GH-0001".into(),
            permissions: CompanyPermissions::in_memory().unwrap(),
            org: super::super::permission_policy::OrganizationPolicy::new(),
            workspace: CompanyWorkspace::default(),
            message_depth: 0,
            session_events: None,
        },
    )
}

fn search(registry: &Arc<CompanyToolRegistry>, query: &str) -> Value {
    let output = dispatcher(registry)
        .execute(TOOL_SEARCH_NAME, &json!({"query": query}))
        .unwrap();
    serde_json::from_str(&output).unwrap()
}

fn loaded_contains(value: &Value, name: &str) -> bool {
    value["loaded"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item == name))
}

#[test]
fn every_deferred_tool_is_discoverable_by_exact_name() {
    let registry = Arc::new(CompanyToolRegistry::new());
    let resolved = registry.resolve(CompanyProfile::Boss, &PermissionAccess::operator());
    let deferred: Vec<String> = resolved
        .specs()
        .iter()
        .filter(|spec| spec.exposure() == ToolExposure::Deferred)
        .map(|spec| spec.name.clone())
        .collect();
    assert!(deferred.len() >= 20, "deferred catalog unexpectedly small");
    for name in deferred {
        let value = search(&registry, &name);
        assert_eq!(
            value["loaded"],
            json!([name.clone()]),
            "exact query {name}: {value}"
        );
    }
}

#[test]
fn representative_queries_find_expected_deferred_tools() {
    let registry = Arc::new(CompanyToolRegistry::new());
    let cases: &[(&str, &[&str])] = &[
        ("形象", &["company.avatar.spec", "company.avatar.save"]),
        ("成员", &["company.member.query", "company.member.recruit"]),
        ("消息", &["company.message.query", "company.message.send"]),
        ("记忆", &["company.memory.query", "company.memory.propose"]),
        ("部门", &["company.department.query"]),
        ("项目优先级", &["company.project.update"]),
        ("github issue", &["company.github.query"]),
        ("技能市场", &["company.skill.search"]),
        ("插件安装", &["company.plugin.install"]),
        ("终端", &["developer.terminal.open"]),
        ("任务匹配", &["company.task.match"]),
        ("project register", &["company.project.register"]),
        (
            "帮我把 Tide 项目的优先级调到最高",
            &["company.project.update"],
        ),
        ("给所有在职员工广播一条通知", &["company.message.broadcast"]),
        ("查看我的工作记忆", &["company.memory.query"]),
        ("搜索可以安装的技能", &["company.skill.search"]),
        ("查看 GitHub issue", &["company.github.query"]),
        ("打开项目目录终端", &["developer.terminal.open"]),
        ("招聘一个新员工", &["company.member.recruit"]),
        ("把任务分配给最合适的人", &["company.task.match"]),
    ];
    for (query, expected) in cases {
        let value = search(&registry, query);
        for name in *expected {
            assert!(
                loaded_contains(&value, name),
                "query {query} did not load {name}: {value}"
            );
        }
    }
}

#[test]
fn search_index_cache_reuses_catalog_and_invalidates_changes() {
    let registry = Arc::new(CompanyToolRegistry::new());
    let resolved = registry.resolve(CompanyProfile::Boss, &PermissionAccess::operator());
    let specs = resolved.specs();
    let first = cached_search_index(specs);
    let second = cached_search_index(specs);
    assert!(Arc::ptr_eq(&first, &second));

    let mut changed = specs.to_vec();
    changed.push(pg_agent_core::ToolSpec {
        name: "company.temporary.searchable".into(),
        description: "Temporary tool for cache invalidation".into(),
        parameters: json!({"type": "object"}),
        risk: pg_agent_core::ToolRisk::ReadOnly,
        meta: pg_tool_api::ToolMeta::deferred("temporary"),
        ..Default::default()
    });
    let third = cached_search_index(&changed);
    assert!(!Arc::ptr_eq(&first, &third));
    let again = cached_search_index(&changed);
    assert!(Arc::ptr_eq(&third, &again));
    assert!(Arc::ptr_eq(&cached_search_index(specs), &first));
}

const LABELED_REAL_REQUESTS: &[(&str, &str)] = &[
    ("预览员工形象", "company.avatar.preview"),
    ("把形象配方保存到档案", "company.avatar.save"),
    ("回滚到上一版形象配方", "company.avatar.rollback"),
    ("查看资产总览", "company.asset.query"),
    ("搜索 GitHub 仓库里的 issue", "company.github.query"),
    ("在 GitHub 上创建一个 issue", "company.github.write"),
    ("查询所有员工档案", "company.member.query"),
    ("招聘一个新员工", "company.member.recruit"),
    ("修改员工方向", "company.member.update"),
    ("辞退员工", "company.member.dismiss"),
    ("给同事发送消息", "company.message.send"),
    ("查看消息线程历史", "company.message.query"),
    ("重试失败的消息投递", "company.message.retry"),
    ("向部门广播通知", "company.message.broadcast"),
    ("搜索员工记忆", "company.memory.query"),
    ("提交一条待核实经验", "company.memory.propose"),
    ("核实下属记忆", "company.memory.review"),
    ("用新记忆取代旧记忆", "company.memory.supersede"),
    ("停用一条已核实记忆", "company.memory.disable"),
    ("遗忘一条员工记忆", "company.memory.forget"),
    ("归档项目记忆", "company.memory.archive"),
    ("查看部门列表", "company.department.query"),
    ("登记一个项目", "company.project.register"),
    ("修改项目优先级", "company.project.update"),
    ("归档项目", "company.project.archive"),
    ("删除项目节点", "company.project.delete"),
    ("克隆 GitHub 仓库为项目", "company.project.clone"),
    ("搜索技能市场", "company.skill.search"),
    ("安装技能", "company.skill.install"),
    ("卸载技能", "company.skill.uninstall"),
    ("启用或停用技能", "company.skill.set_enabled"),
    ("读取技能资源文件", "company.skill.read_file"),
    ("安装一个 WASM 插件", "company.plugin.install"),
    ("给任务匹配负责人", "company.task.match"),
    ("打开终端会话", "developer.terminal.open"),
    ("向终端发送命令", "developer.terminal.send"),
    ("列出终端会话", "developer.terminal.list"),
    ("关闭终端", "developer.terminal.close"),
];

#[test]
fn retrieval_metrics_on_labeled_real_requests() {
    let registry = Arc::new(CompanyToolRegistry::new());
    let cases = LABELED_REAL_REQUESTS;
    let mut top1 = 0usize;
    let mut top8 = 0usize;
    let mut misses = Vec::new();
    for (query, expected) in cases {
        let value = search(&registry, query);
        let loaded: Vec<&str> = value["loaded"]
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if loaded.first() == Some(expected) {
            top1 += 1;
        } else {
            misses.push(format!("{query} -> expected {expected}, got {loaded:?}"));
        }
        if loaded.contains(expected) {
            top8 += 1;
        }
    }
    eprintln!(
        "retrieval_metrics: queries={} top1={}/{} ({:.1}%) top8={}/{} ({:.1}%)",
        cases.len(),
        top1,
        cases.len(),
        100.0 * top1 as f64 / cases.len() as f64,
        top8,
        cases.len(),
        100.0 * top8 as f64 / cases.len() as f64,
    );
    for miss in &misses {
        eprintln!("  miss: {miss}");
    }
    assert_eq!(top8, cases.len());
    assert_eq!(top1, cases.len(), "top1 misses: {misses:?}");
}

#[test]
fn hybrid_retrieval_metrics_on_labeled_real_requests() {
    let registry = Arc::new(CompanyToolRegistry::new());
    let resolved = registry.resolve(CompanyProfile::Boss, &PermissionAccess::operator());
    let specs = resolved.specs();
    let bm25 = pg_tool_search::ToolSearchIndex::new(specs);
    let hybrid = pg_tool_search::ToolSearchIndex::new_with_embedder(
        specs,
        Arc::new(HashTextEmbedder(pg_memory::HashEmbedder::default())),
    );
    let metrics = |index: &pg_tool_search::ToolSearchIndex| {
        let mut top1 = 0usize;
        let mut top8 = 0usize;
        for (query, expected) in LABELED_REAL_REQUESTS {
            let hits = index.search(&[], query, 8);
            if hits.first().map(|hit| hit.name.as_str()) == Some(*expected) {
                top1 += 1;
            }
            if hits.iter().any(|hit| hit.name == *expected) {
                top8 += 1;
            }
        }
        (top1, top8)
    };
    let (bm25_top1, bm25_top8) = metrics(&bm25);
    let (hybrid_top1, hybrid_top8) = metrics(&hybrid);
    eprintln!(
        "hybrid_retrieval_metrics: queries={} bm25_top1={}/{} bm25_top8={}/{} hybrid_top1={}/{} hybrid_top8={}/{}",
        LABELED_REAL_REQUESTS.len(),
        bm25_top1,
        LABELED_REAL_REQUESTS.len(),
        bm25_top8,
        LABELED_REAL_REQUESTS.len(),
        hybrid_top1,
        LABELED_REAL_REQUESTS.len(),
        hybrid_top8,
        LABELED_REAL_REQUESTS.len(),
    );
    assert_eq!(bm25_top8, LABELED_REAL_REQUESTS.len());
    assert_eq!(hybrid_top8, LABELED_REAL_REQUESTS.len());
    assert_eq!(hybrid_top1, bm25_top1);
}

#[test]
fn select_query_loads_exact_deferred_batch_and_reports_loaded() {
    let registry = Arc::new(CompanyToolRegistry::new());
    let dispatcher = dispatcher(&registry);
    let output = dispatcher
        .execute(
            TOOL_SEARCH_NAME,
            &json!({
                "query": "select:company.task.match, company.project.update, company.task.match, missing.tool",
                "limit": 1
            }),
        )
        .unwrap();
    let value: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        value["loaded"],
        json!(["company.task.match", "company.project.update"])
    );
    assert_eq!(value["tools"].as_array().unwrap().len(), 2);
    assert_eq!(
        dispatcher.drain_loaded_tools(),
        vec![
            "company.task.match".to_owned(),
            "company.project.update".to_owned()
        ]
    );
    let second = dispatcher
        .execute(
            TOOL_SEARCH_NAME,
            &json!({"query": "select:company.task.match,company.project.update"}),
        )
        .unwrap();
    let second: Value = serde_json::from_str(&second).unwrap();
    assert_eq!(second["loaded"], json!([]));
    assert_eq!(
        second["already_loaded"],
        json!(["company.task.match", "company.project.update"])
    );
}
