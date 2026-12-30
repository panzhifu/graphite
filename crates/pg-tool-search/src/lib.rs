//! BM25 discovery index for deferred tool schemas.
//!
//! Tool names, categories, keywords, descriptions and parameter names/descriptions
//! are tokenized so English identifiers and CJK requests share one ranking path.

use std::collections::{HashMap, HashSet};

use pg_tool_api::{ToolExposure, ToolSpec};
use serde_json::Value;

const K1: f32 = 1.2;
const B: f32 = 0.75;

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

pub fn search(specs: &[ToolSpec], query: &str, limit: usize) -> Vec<SearchHit> {
    if limit == 0 {
        return Vec::new();
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let lower_query = trimmed.to_lowercase();
    if let Some(exact) = specs
        .iter()
        .find(|spec| spec.name.to_lowercase() == lower_query)
    {
        return vec![SearchHit {
            name: exact.name.clone(),
            score: 100.0,
        }];
    }
    let query_tokens = tokenize(query);
    if query_tokens.is_empty() {
        return Vec::new();
    }
    let docs: Vec<Document> = specs.iter().map(Document::from_spec).collect();
    if docs.is_empty() {
        return Vec::new();
    }
    let total = docs.len() as f32;
    let avg_len = docs.iter().map(|doc| doc.len).sum::<f32>() / total;
    let avg_len = avg_len.max(1.0);

    let mut doc_freq: HashMap<&str, usize> = HashMap::new();
    for token in &query_tokens {
        let count = docs
            .iter()
            .filter(|doc| doc.terms.contains_key(token.as_str()))
            .count();
        doc_freq.insert(token.as_str(), count);
    }

    let mut hits: Vec<SearchHit> = docs
        .into_iter()
        .filter_map(|doc| {
            let mut score = 0.0_f32;
            for token in &query_tokens {
                let Some(&tf) = doc.terms.get(token.as_str()) else {
                    continue;
                };
                let df = *doc_freq.get(token.as_str()).unwrap_or(&0) as f32;
                let idf = ((total - df + 0.5) / (df + 0.5) + 1.0).ln();
                let tf = tf as f32;
                let norm = K1 * (1.0 - B + B * doc.len / avg_len);
                score += idf * (tf * (K1 + 1.0)) / (tf + norm);
            }
            if doc.name.to_lowercase().contains(&lower_query) {
                score += 2.0;
            }
            (score > 0.0).then_some(SearchHit {
                name: doc.name,
                score,
            })
        })
        .collect();
    hits.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.name.cmp(&right.name))
    });
    hits.truncate(limit);
    hits
}

/// Search only deferred specs that are allowed by the caller's permission set.
pub fn search_deferred(specs: &[ToolSpec], query: &str, limit: usize) -> Vec<SearchHit> {
    let limit = limit.clamp(1, max_limit());
    let candidates: Vec<ToolSpec> = specs
        .iter()
        .filter(|spec| spec.exposure() == ToolExposure::Deferred)
        .cloned()
        .collect();
    search(&candidates, query, limit)
}

struct Document {
    name: String,
    terms: HashMap<String, u32>,
    len: f32,
}

impl Document {
    fn from_spec(spec: &ToolSpec) -> Self {
        let mut terms = HashMap::new();
        let mut len = 0.0;
        add_field(&mut terms, &mut len, &spec.name, 4);
        add_field(&mut terms, &mut len, &spec.meta.category, 2);
        for keyword in &spec.meta.keywords {
            add_field(&mut terms, &mut len, keyword, 3);
        }
        add_field(&mut terms, &mut len, &spec.description, 1);
        if let Some(properties) = spec.parameters.get("properties").and_then(Value::as_object) {
            for (name, value) in properties {
                add_field(&mut terms, &mut len, name, 2);
                if let Some(description) = value.get("description").and_then(Value::as_str) {
                    add_field(&mut terms, &mut len, description, 1);
                }
            }
        }
        Self {
            name: spec.name.clone(),
            terms,
            len: len.max(1.0),
        }
    }
}

fn add_field(terms: &mut HashMap<String, u32>, len: &mut f32, text: &str, weight: u32) {
    for token in tokenize(text) {
        let entry = terms.entry(token).or_insert(0);
        *entry = entry.saturating_add(weight);
        *len += weight as f32;
    }
}

pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for raw in split_words(text) {
        let lower = raw.to_lowercase();
        if lower.is_empty() {
            continue;
        }
        let split = split_identifier(&raw);
        if split.len() > 1 || raw.contains(['_', '-', '.']) {
            for word in split {
                let word = word.to_lowercase();
                if !word.is_empty() {
                    tokens.push(word);
                }
            }
        } else {
            tokens.push(lower);
        }
    }
    let mut seen = HashSet::new();
    tokens.retain(|token| !token.is_empty() && seen.insert(token.clone()));
    tokens
}

fn split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut cjk: Vec<char> = Vec::new();
    let flush_current = |current: &mut String, words: &mut Vec<String>| {
        if !current.is_empty() {
            words.push(std::mem::take(current));
        }
    };
    let flush_cjk = |cjk: &mut Vec<char>, words: &mut Vec<String>| {
        for (index, ch) in cjk.iter().enumerate() {
            words.push(ch.to_string());
            if let Some(next) = cjk.get(index + 1) {
                words.push(format!("{ch}{next}"));
            }
        }
        cjk.clear();
    };
    for ch in text.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            flush_cjk(&mut cjk, &mut words);
            current.push(ch);
        } else if ch.is_alphanumeric() {
            flush_current(&mut current, &mut words);
            cjk.push(ch);
        } else {
            flush_current(&mut current, &mut words);
            flush_cjk(&mut cjk, &mut words);
        }
    }
    flush_current(&mut current, &mut words);
    flush_cjk(&mut cjk, &mut words);
    words
}

fn split_identifier(raw: &str) -> Vec<String> {
    let mut words = Vec::new();
    for part in raw
        .split("__")
        .flat_map(|value| value.split('_'))
        .flat_map(|value| value.split('-'))
        .flat_map(|value| value.split('.'))
    {
        if part.is_empty() {
            continue;
        }
        let chars: Vec<char> = part.chars().collect();
        let mut start = 0;
        for index in 1..chars.len() {
            let prev = chars[index - 1];
            let current = chars[index];
            if (prev.is_ascii_lowercase() && current.is_ascii_uppercase())
                || (prev.is_ascii_digit() && current.is_ascii_alphabetic())
            {
                words.push(chars[start..index].iter().collect::<String>());
                start = index;
            }
        }
        if start < chars.len() {
            words.push(chars[start..].iter().collect::<String>());
        }
    }
    words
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
        let hits = search_deferred(&specs, "员工", 8);
        assert_eq!(hits[0].name, "company.member.update");
        let hits = search_deferred(&specs, "employee_id", 8);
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
        let hits = search_deferred(&specs, "员工", 0);
        assert!(hits.iter().all(|hit| hit.name != "company.direct"));
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn splits_identifiers_and_prefers_exact_name() {
        let tokens = tokenize("SearchDashboards__get_issue-now");
        assert!(!tokens.contains(&"searchdashboards__get_issue-now".to_owned()));
        assert!(tokens.contains(&"search".to_owned()));
        assert!(tokens.contains(&"dashboards".to_owned()));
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
        let hits = search_deferred(&specs, "company.search_dashboards", 8);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "company.search_dashboards");
        let hits = search_deferred(&specs, "SearchDashboards", 8);
        assert_eq!(
            hits.first().map(|hit| hit.name.as_str()),
            Some("company.search_dashboards")
        );
    }
}
