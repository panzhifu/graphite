//! BM25 discovery index for deferred tool schemas.
//!
//! Tool names, categories, keywords, descriptions, guidance and parameter
//! schemas are tokenized so English identifiers and CJK requests share one
//! ranking path. The ranker uses separate fields with coverage-first ordering
//! so a multi-word request prefers a tool matching all terms over a tool that
//! only matches one term in its name.

use std::collections::{HashMap, HashSet};

use pg_tool_api::{ToolExposure, ToolSpec};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

const K1: f32 = 1.2;
const B: f32 = 0.75;
const NAME_WEIGHT: f32 = 3.0;
const KEYWORD_WEIGHT: f32 = 2.0;
const CATEGORY_WEIGHT: f32 = 1.0;

const STOP_WORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "in", "is", "it", "of", "on",
    "or", "that", "the", "this", "to", "with",
];

#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub name: String,
    pub score: f32,
}

pub fn default_limit() -> usize {
    8
}

pub fn max_limit() -> usize {
    20
}

/// Prebuilt BM25 documents for one tool catalog snapshot.
///
/// Build once per resolved tool set, then reuse it across searches in the same
/// turn or across turns whose resolved specs still match.
pub struct ToolSearchIndex {
    documents: Vec<Document>,
}

impl ToolSearchIndex {
    pub fn new(specs: &[ToolSpec]) -> Self {
        Self {
            documents: specs.iter().map(Document::from_spec).collect(),
        }
    }

    /// Find a deferred tool whose normalized full name equals the query.
    pub fn exact_tool_match<'a>(&'a self, query: &str) -> Option<&'a str> {
        let normalized_query = normalize_tool_name(query);
        if normalized_query.is_empty() {
            return None;
        }
        self.documents
            .iter()
            .find(|doc| doc.deferred && doc.normalized_name == normalized_query)
            .map(|doc| doc.name.as_str())
    }

    /// Search deferred tools not present in `loaded`.
    pub fn search(&self, loaded: &[String], query: &str, limit: usize) -> Vec<SearchHit> {
        let limit = limit.clamp(1, max_limit());
        self.search_filtered(Some(loaded), true, query, limit)
    }

    /// Search all indexed tools, including direct tools (used by generic search callers).
    pub fn search_all(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        if limit == 0 {
            return Vec::new();
        }
        self.search_filtered(None, false, query, limit)
    }

    fn search_filtered(
        &self,
        loaded: Option<&[String]>,
        deferred_only: bool,
        query: &str,
        limit: usize,
    ) -> Vec<SearchHit> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let candidates: Vec<&Document> = self
            .documents
            .iter()
            .filter(|doc| !deferred_only || doc.deferred)
            .filter(|doc| !loaded.is_some_and(|loaded| loaded.iter().any(|name| name == &doc.name)))
            .collect();
        if candidates.is_empty() {
            return Vec::new();
        }
        let normalized_query = normalize_tool_name(trimmed);
        if !normalized_query.is_empty()
            && let Some(exact) = candidates
                .iter()
                .find(|doc| doc.normalized_name == normalized_query)
        {
            return vec![SearchHit {
                name: exact.name.clone(),
                score: 100.0,
            }];
        }
        let query_terms = unique_tokens(tokenize(query));
        if query_terms.is_empty() {
            return Vec::new();
        }
        let total = candidates.len() as f32;
        let avg_text_len =
            (candidates.iter().map(|doc| doc.text_len).sum::<f32>() / total).max(1.0);
        let doc_freq: HashMap<&str, usize> = query_terms
            .iter()
            .map(|term| {
                let count = candidates
                    .iter()
                    .filter(|doc| doc.has_term(term.as_str()))
                    .count();
                (term.as_str(), count)
            })
            .collect();
        let query_set: HashSet<&str> = query_terms.iter().map(String::as_str).collect();
        let full_name_bonus = query_terms
            .iter()
            .map(|term| {
                let df = *doc_freq.get(term.as_str()).unwrap_or(&0);
                idf(df, total)
            })
            .sum::<f32>();

        let mut ranked: Vec<(SearchHit, usize, bool)> = candidates
            .into_iter()
            .filter_map(|doc| {
                let norm = K1 * (1.0 - B + B * doc.text_len / avg_text_len);
                let mut score = 0.0_f32;
                let mut covered = 0usize;
                for term in &query_terms {
                    let df = *doc_freq.get(term.as_str()).unwrap_or(&0);
                    let term_idf = idf(df, total);
                    let mut weight = 0.0_f32;
                    if doc.name_terms.contains(term) {
                        weight += NAME_WEIGHT;
                    }
                    if doc.keyword_terms.contains(term) {
                        weight += KEYWORD_WEIGHT;
                    }
                    if doc.category_terms.contains(term) {
                        weight += CATEGORY_WEIGHT;
                    }
                    if let Some(&count) = doc.text_counts.get(term) {
                        let tf = count as f32;
                        weight += (tf * (K1 + 1.0)) / (tf + norm);
                    }
                    if weight > 0.0 {
                        covered += 1;
                        score += term_idf * weight;
                    }
                }
                if score <= 0.0 {
                    return None;
                }
                if !doc.local_name_terms.is_empty()
                    && doc
                        .local_name_terms
                        .iter()
                        .all(|term| query_set.contains(term.as_str()))
                {
                    score += full_name_bonus;
                }
                let exact = !normalized_query.is_empty()
                    && is_exact_name_query(&normalized_query, &doc.normalized_name);
                Some((
                    SearchHit {
                        name: doc.name.clone(),
                        score,
                    },
                    covered,
                    exact,
                ))
            })
            .collect();
        ranked.sort_by(
            |(left_hit, left_covered, left_exact), (right_hit, right_covered, right_exact)| {
                right_exact
                    .cmp(left_exact)
                    .then_with(|| right_covered.cmp(left_covered))
                    .then_with(|| {
                        right_hit
                            .score
                            .partial_cmp(&left_hit.score)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| left_hit.name.cmp(&right_hit.name))
            },
        );
        ranked.truncate(limit);
        ranked.into_iter().map(|(hit, _, _)| hit).collect()
    }
}

/// Search all supplied specs without filtering.
pub fn search(specs: &[ToolSpec], query: &str, limit: usize) -> Vec<SearchHit> {
    ToolSearchIndex::new(specs).search_all(query, limit)
}

/// Search only deferred specs that are allowed by the caller's permission set
/// and not already loaded in the current session.
pub fn search_deferred(
    specs: &[ToolSpec],
    loaded: &[String],
    query: &str,
    limit: usize,
) -> Vec<SearchHit> {
    ToolSearchIndex::new(specs).search(loaded, query, limit)
}

fn idf(df: usize, total: f32) -> f32 {
    let df = df as f32;
    (1.0 + (total - df + 0.5) / (df + 0.5)).ln()
}

struct Document {
    name: String,
    normalized_name: String,
    deferred: bool,
    name_terms: HashSet<String>,
    local_name_terms: Vec<String>,
    keyword_terms: HashSet<String>,
    category_terms: HashSet<String>,
    text_counts: HashMap<String, u32>,
    text_len: f32,
}

impl Document {
    fn from_spec(spec: &ToolSpec) -> Self {
        let name_terms: HashSet<String> = tokenize(&spec.name).into_iter().collect();
        let local = local_name(&spec.name);
        let local_name_terms = unique_tokens(tokenize(local));
        let mut keyword_terms = HashSet::new();
        for keyword in &spec.meta.keywords {
            keyword_terms.extend(tokenize(keyword));
        }
        let category_terms: HashSet<String> = tokenize(&spec.meta.category).into_iter().collect();
        let mut parts = Vec::new();
        if !spec.description.trim().is_empty() {
            parts.push(spec.description.clone());
        }
        if let Some(guidance) = &spec.meta.guidance
            && !guidance.trim().is_empty()
        {
            parts.push(guidance.clone());
        }
        let mut seen_refs = HashSet::new();
        collect_schema_text(
            &spec.parameters,
            &spec.parameters,
            &mut parts,
            &mut seen_refs,
        );
        let text_tokens = tokenize(&parts.join(" "));
        let mut text_counts = HashMap::new();
        for token in &text_tokens {
            *text_counts.entry(token.clone()).or_insert(0) += 1;
        }
        let text_len = (text_tokens.len() as f32).max(1.0);
        Self {
            name: spec.name.clone(),
            normalized_name: normalize_tool_name(&spec.name),
            deferred: spec.exposure() == ToolExposure::Deferred,
            name_terms,
            local_name_terms,
            keyword_terms,
            category_terms,
            text_counts,
            text_len,
        }
    }

    fn has_term(&self, term: &str) -> bool {
        self.name_terms.contains(term)
            || self.keyword_terms.contains(term)
            || self.category_terms.contains(term)
            || self.text_counts.contains_key(term)
    }
}

fn local_name(name: &str) -> &str {
    let mut local = name;
    if let Some((_, last)) = name.rsplit_once("__") {
        local = last;
    }
    if let Some((_, last)) = local.rsplit_once('.') {
        local = last;
    }
    local
}

fn normalize_tool_name(name: &str) -> String {
    let mut normalized = String::new();
    let mut separator = false;
    let lowered: String = name.trim().nfc().collect::<String>().to_lowercase();
    for ch in lowered.chars() {
        if ch.is_ascii_alphanumeric() || ch == '$' {
            normalized.push(ch);
            separator = false;
        } else if !separator && !normalized.is_empty() {
            normalized.push('_');
            separator = true;
        }
    }
    while normalized.ends_with('_') {
        normalized.pop();
    }
    normalized
}

fn is_exact_name_query(normalized_query: &str, normalized_name: &str) -> bool {
    normalized_name == normalized_query
        || normalized_name.ends_with(&format!("_{normalized_query}"))
}

fn collect_schema_text(
    schema: &Value,
    root: &Value,
    parts: &mut Vec<String>,
    seen_refs: &mut HashSet<String>,
) {
    let Some(object) = schema.as_object() else {
        return;
    };
    if let Some(reference) = object.get("$ref").and_then(Value::as_str)
        && seen_refs.insert(reference.to_owned())
        && let Some(target) = resolve_ref(reference, root)
    {
        collect_schema_text(target, root, parts, seen_refs);
    }
    if let Some(description) = object.get("description").and_then(Value::as_str) {
        parts.push(description.to_owned());
    }
    if let Some(properties) = object.get("properties").and_then(Value::as_object) {
        for (name, property) in properties {
            parts.push(name.clone());
            collect_schema_text(property, root, parts, seen_refs);
        }
    }
    if let Some(items) = object.get("items") {
        collect_schema_text(items, root, parts, seen_refs);
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(variants) = object.get(key).and_then(Value::as_array) {
            for variant in variants {
                collect_schema_text(variant, root, parts, seen_refs);
            }
        }
    }
}

fn resolve_ref<'a>(reference: &str, root: &'a Value) -> Option<&'a Value> {
    if reference == "#" {
        return Some(root);
    }
    let pointer = reference.strip_prefix("#/")?;
    let mut current = root;
    for part in pointer.split('/') {
        let part = part.replace("~1", "/").replace("~0", "~");
        current = if let Ok(index) = part.parse::<usize>() {
            current.get(index)?
        } else {
            current.get(&part)?
        };
    }
    Some(current)
}

pub fn tokenize(text: &str) -> Vec<String> {
    let normalized: String = text.nfc().collect();
    let chars: Vec<char> = normalized.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_alphanumeric() && is_cjk(ch) {
            let start = index;
            while index < chars.len() && chars[index].is_alphanumeric() && is_cjk(chars[index]) {
                index += 1;
            }
            let run = &chars[start..index];
            for (offset, current) in run.iter().enumerate() {
                push_token(&mut tokens, current.to_string());
                if let Some(next) = run.get(offset + 1) {
                    push_token(&mut tokens, format!("{current}{next}"));
                }
            }
        } else if ch.is_alphanumeric() {
            let start = index;
            while index < chars.len() && chars[index].is_alphanumeric() && !is_cjk(chars[index]) {
                index += 1;
            }
            let run: String = chars[start..index].iter().collect();
            if run.chars().all(|ch| ch.is_ascii_alphanumeric()) {
                for part in split_ascii_camel(&run) {
                    let lowered = part.to_lowercase();
                    let token = if lowered.chars().all(|ch| ch.is_ascii_alphabetic()) {
                        stem(&lowered)
                    } else {
                        lowered
                    };
                    push_token(&mut tokens, token);
                }
            } else {
                push_token(&mut tokens, run.to_lowercase());
            }
        } else {
            index += 1;
        }
    }
    tokens
}

fn push_token(tokens: &mut Vec<String>, token: String) {
    if !token.is_empty() && !is_stop_word(&token) {
        tokens.push(token);
    }
}

fn unique_tokens(tokens: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    tokens
        .into_iter()
        .filter(|token| seen.insert(token.clone()))
        .collect()
}

fn is_stop_word(token: &str) -> bool {
    STOP_WORDS.contains(&token)
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

fn split_ascii_camel(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let mut parts = Vec::new();
    let mut start = 0;
    for index in 1..chars.len() {
        let previous = chars[index - 1];
        let current = chars[index];
        let next = chars.get(index + 1).copied();
        let boundary = (previous.is_ascii_lowercase() && current.is_ascii_uppercase())
            || (previous.is_ascii_digit() && current.is_ascii_alphabetic())
            || (previous.is_ascii_uppercase()
                && current.is_ascii_uppercase()
                && next.is_some_and(|next| next.is_ascii_lowercase()));
        if boundary {
            parts.push(chars[start..index].iter().collect());
            start = index;
        }
    }
    if start < chars.len() {
        parts.push(chars[start..].iter().collect());
    }
    parts
}

fn stem(word: &str) -> String {
    let len = word.len();
    if len > 4 && word.ends_with("ies") {
        return format!("{}y", &word[..len - 3]);
    }
    if len > 4
        && (word.ends_with("ches")
            || word.ends_with("shes")
            || word.ends_with("sses")
            || word.ends_with("xes")
            || word.ends_with("zes"))
    {
        return word[..len - 2].to_owned();
    }
    if len > 3 && word.ends_with('s') && !word.ends_with("ss") {
        return word[..len - 1].to_owned();
    }
    word.to_owned()
}

#[cfg(test)]
mod tests {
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
}
