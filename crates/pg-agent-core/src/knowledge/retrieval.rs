use super::KnowledgeItem;
use std::collections::BTreeSet;

pub(super) fn score(item: &KnowledgeItem, query: &str) -> i64 {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return 0;
    }
    let title = item.metadata.title.to_lowercase();
    let tags = item.metadata.tags.join(" ").to_lowercase();
    let source = item.metadata.source.to_lowercase();
    let attributes = item
        .metadata
        .attributes
        .iter()
        .map(|(key, value)| format!("{key} {value}"))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let text = item.text.to_lowercase();
    let id = item.key.id.to_lowercase();

    let mut score = 0_i64;
    if query.chars().count() >= 2 {
        if title.contains(&query) {
            score += 24;
        }
        if tags.contains(&query) {
            score += 16;
        }
        if text.contains(&query) {
            score += 12;
        }
        if attributes.contains(&query) {
            score += 8;
        }
        if id.contains(&query) {
            score += 6;
        }
    }
    for term in tokenize(&query) {
        if title.contains(&term) {
            score += 6;
        }
        if tags.contains(&term) {
            score += 5;
        }
        if attributes.contains(&term) {
            score += 3;
        }
        if source.contains(&term) {
            score += 2;
        }
        if text.contains(&term) {
            score += 1;
        }
        if id.contains(&term) {
            score += 1;
        }
    }
    score
}

fn tokenize(query: &str) -> Vec<String> {
    let chars: Vec<char> = query.chars().collect();
    let mut terms = BTreeSet::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].is_ascii_alphanumeric() {
            let start = index;
            while index < chars.len() && chars[index].is_ascii_alphanumeric() {
                index += 1;
            }
            if index - start >= 2 {
                terms.insert(chars[start..index].iter().collect::<String>());
            }
        } else if is_cjk(chars[index]) {
            let start = index;
            while index < chars.len() && is_cjk(chars[index]) {
                index += 1;
            }
            let run = &chars[start..index];
            if run.len() == 1 {
                terms.insert(run[0].to_string());
            } else {
                for window in run.windows(2) {
                    terms.insert(window.iter().collect::<String>());
                }
            }
        } else {
            index += 1;
        }
    }
    terms.into_iter().collect()
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
    )
}
