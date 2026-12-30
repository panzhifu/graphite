use super::*;
use pg_tool_api::{ToolMeta, ToolRisk};
use serde_json::json;

fn spec(name: &str, exposure: ToolExposure, keywords: &[&str], description: &str) -> ToolSpec {
    let meta = ToolMeta {
        exposure,
        category: "member".into(),
        keywords: keywords.iter().map(|value| (*value).to_owned()).collect(),
        ..Default::default()
    };
    ToolSpec {
        name: name.into(),
        description: description.into(),
        parameters: json!({"type": "object", "properties": {"employee_id": {"type": "string", "description": "Employee identifier"}}}),
        risk: ToolRisk::ReadOnly,
        meta,
        ..Default::default()
    }
}

#[test]
fn tokenizes_identifiers_and_cjk_bigrams() {
    assert_eq!(
        tokenize("company.member.update"),
        vec!["company", "member", "update"]
    );
    let cjk = tokenize("查询员工");
    assert!(cjk.contains(&"员工".to_owned()));
    assert!(cjk.contains(&"查询".to_owned()));
    assert!(!tokenize("搜索。").contains(&"。".to_owned()));
}

#[test]
fn tokenizes_acronyms_plurals_stop_words_and_accents() {
    assert_eq!(tokenize("HTTPServer café"), vec!["http", "server", "café"]);
    assert_eq!(
        tokenize("issues for the repository"),
        vec!["issue", "repository"]
    );
    assert_eq!(tokenize("searches queries"), vec!["search", "query"]);
    assert_eq!(tokenize("CAFÉ cafe\u{0301}"), vec!["café", "café"]);
}

#[test]
fn ranks_name_and_keyword_matches_and_supports_parameters() {
    let specs = vec![
        spec(
            "company.member.update",
            ToolExposure::Deferred,
            &["成员", "员工"],
            "Update an employee profile",
        ),
        spec(
            "company.document.read",
            ToolExposure::Deferred,
            &["文档"],
            "Read a document",
        ),
    ];
    let mut specs = specs;
    specs[1].parameters = json!({"type": "object", "properties": {"document_id": {"description": "Document identifier"}}});
    let hits = search_deferred(&specs, &[], "员工", 8);
    assert_eq!(hits[0].name, "company.member.update");
    let hits = search_deferred(&specs, &[], "employee_id", 8);
    assert_eq!(hits[0].name, "company.member.update");
}

#[test]
fn ignores_direct_tools_and_clamps_limit() {
    let mut specs = vec![spec(
        "company.member.update",
        ToolExposure::Deferred,
        &["员工"],
        "Update member",
    )];
    specs.push(spec(
        "company.direct",
        ToolExposure::Direct,
        &["员工"],
        "Direct tool",
    ));
    let hits = search_deferred(&specs, &[], "员工", 0);
    assert!(hits.iter().all(|hit| hit.name != "company.direct"));
    assert_eq!(hits.len(), 1);
}

#[test]
fn splits_identifiers_and_prefers_exact_name() {
    let tokens = tokenize("SearchDashboards__get_issue-now");
    assert!(!tokens.contains(&"searchdashboards__get_issue-now".to_owned()));
    assert!(tokens.contains(&"search".to_owned()));
    assert!(tokens.contains(&"dashboard".to_owned()));
    assert!(tokens.contains(&"get".to_owned()));
    assert!(tokens.contains(&"issue".to_owned()));
    let specs = vec![
        spec(
            "company.search_dashboards",
            ToolExposure::Deferred,
            &["dashboard"],
            "Search dashboards",
        ),
        spec(
            "company.other",
            ToolExposure::Deferred,
            &["dash"],
            "Other search",
        ),
    ];
    let hits = search_deferred(&specs, &[], "company.search_dashboards", 8);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "company.search_dashboards");
    let hits = search_deferred(&specs, &[], "SearchDashboards", 8);
    assert_eq!(
        hits.first().map(|hit| hit.name.as_str()),
        Some("company.search_dashboards")
    );
}

#[test]
fn prefers_more_covered_terms_over_single_name_match() {
    let specs = vec![
        spec(
            "company.window",
            ToolExposure::Deferred,
            &[],
            "Open window settings",
        ),
        spec(
            "company.screenshot",
            ToolExposure::Deferred,
            &[],
            "Take a screenshot of a window and app",
        ),
    ];
    let hits = search_deferred(&specs, &[], "screenshot window", 1);
    assert_eq!(hits[0].name, "company.screenshot");
}

#[test]
fn matches_mcp_wire_names_and_local_suffixes() {
    let specs = vec![
        spec(
            "mcp.github.create_issue",
            ToolExposure::Deferred,
            &["github", "issue"],
            "Create an issue",
        ),
        spec(
            "mcp.gitlab.create_issue",
            ToolExposure::Deferred,
            &["gitlab", "issue"],
            "Create an issue",
        ),
    ];
    for query in [
        "mcp.github.create_issue",
        "mcp__github__create_issue",
        "github create issue",
        "create_issue",
    ] {
        let hits = search_deferred(&specs, &[], query, 8);
        assert_eq!(
            hits.first().map(|hit| hit.name.as_str()),
            Some("mcp.github.create_issue"),
            "query {query} -> {hits:?}"
        );
    }
}

#[test]
fn indexes_recursive_schema_references_and_guidance() {
    let mut spec = spec(
        "company.report",
        ToolExposure::Deferred,
        &[],
        "Generate a report",
    );
    spec.parameters = json!({
        "type": "object",
        "properties": {
            "range": {"$ref": "#/$defs/date_range"},
            "filters": {"type": "array", "items": {"type": "string", "description": "filter values"}}
        },
        "$defs": {
            "date_range": {
                "type": "object",
                "description": "fiscal reconciliation range",
                "properties": {"mode": {"type": "string", "description": "monthly"}}
            }
        }
    });
    spec.meta.guidance = Some("用于长期后台任务和审批说明".into());
    let specs = vec![spec];
    let hits = search_deferred(&specs, &[], "fiscal reconciliation", 8);
    assert_eq!(hits[0].name, "company.report");
    let hits = search_deferred(&specs, &[], "filter", 8);
    assert_eq!(hits[0].name, "company.report");
    let hits = search_deferred(&specs, &[], "长期", 8);
    assert_eq!(hits[0].name, "company.report");
}

#[test]
fn index_supports_exact_matches_and_loaded_filtering() {
    let specs = vec![
        spec(
            "mcp.github.create_issue",
            ToolExposure::Deferred,
            &["github", "issue"],
            "Create an issue",
        ),
        spec(
            "mcp.gitlab.create_issue",
            ToolExposure::Deferred,
            &["gitlab", "issue"],
            "Create an issue",
        ),
    ];
    let index = ToolSearchIndex::new(&specs);
    assert_eq!(
        index.exact_tool_match("mcp__github__create_issue"),
        Some("mcp.github.create_issue")
    );
    assert_eq!(
        index
            .search(&[], "create_issue", 8)
            .first()
            .map(|hit| hit.name.as_str()),
        Some("mcp.github.create_issue")
    );
    let loaded = vec!["mcp.github.create_issue".to_owned()];
    let hits = index.search(&loaded, "create_issue", 8);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "mcp.gitlab.create_issue");
}

#[test]
fn select_query_loads_exact_deferred_tools_in_order() {
    let specs = vec![
        spec(
            "company.member.update",
            ToolExposure::Deferred,
            &[],
            "Update member",
        ),
        spec(
            "mcp.github.create_issue",
            ToolExposure::Deferred,
            &[],
            "Create issue",
        ),
        spec("company.direct", ToolExposure::Direct, &[], "Direct tool"),
    ];
    let index = ToolSearchIndex::new(&specs);
    let hits = index.search(
        &[],
        "select:mcp__github__create_issue, company.member.update, missing.tool, company.member.update",
        1,
    );
    assert_eq!(
        hits.iter().map(|hit| hit.name.as_str()).collect::<Vec<_>>(),
        vec!["mcp.github.create_issue", "company.member.update"]
    );
    let loaded = vec!["company.member.update".to_owned()];
    let hits = index.search(
        &loaded,
        "select:company.member.update,mcp.github.create_issue",
        8,
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "mcp.github.create_issue");
    assert!(index.search(&[], "select:", 8).is_empty());
    assert!(index.search(&[], "select:company.direct", 8).is_empty());
    assert_eq!(
        index.exact_tool_match("SELECT:company.member.update"),
        None,
        "exact fast path only matches a bare tool name"
    );
}

#[test]
fn excludes_already_loaded_tools() {
    let specs = vec![
        spec(
            "company.member.update",
            ToolExposure::Deferred,
            &["员工"],
            "Update member",
        ),
        spec(
            "company.member.recruit",
            ToolExposure::Deferred,
            &["员工", "招聘"],
            "Recruit member",
        ),
    ];
    let loaded = vec!["company.member.update".to_owned()];
    let hits = search_deferred(&specs, &loaded, "员工", 8);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "company.member.recruit");
}

struct KeywordEmbedder;

impl TextEmbedder for KeywordEmbedder {
    fn embed(&self, text: &str) -> Vec<f32> {
        if text.contains("alpha") || text.contains("zebra") {
            vec![1.0, 0.0]
        } else {
            vec![0.0, 1.0]
        }
    }
}

#[test]
fn hybrid_semantic_ranking_finds_tools_without_lexical_overlap() {
    let specs = vec![
        spec(
            "company.alpha.run",
            ToolExposure::Deferred,
            &["alpha"],
            "Runs the alpha workflow",
        ),
        spec(
            "company.beta.read",
            ToolExposure::Deferred,
            &["beta"],
            "Reads beta records",
        ),
    ];
    let bm25 = ToolSearchIndex::new(&specs);
    assert!(bm25.search(&[], "zebra", 8).is_empty());

    let hybrid = ToolSearchIndex::new_with_embedder(&specs, Arc::new(KeywordEmbedder));
    let hits = hybrid.search(&[], "zebra", 8);
    assert_eq!(
        hits.first().map(|hit| hit.name.as_str()),
        Some("company.alpha.run")
    );

    let hits = hybrid.search(&[], "beta", 8);
    assert_eq!(
        hits.first().map(|hit| hit.name.as_str()),
        Some("company.beta.read")
    );
}
