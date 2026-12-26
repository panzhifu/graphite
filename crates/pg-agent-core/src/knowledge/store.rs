use super::{KnowledgeItem, KnowledgeKey, denied};
use crate::{AgentError, AgentResult, ScopeId};
use std::collections::HashSet;
use std::path::Path;

pub(super) fn load_items(path: &Path) -> AgentResult<Vec<KnowledgeItem>> {
    let items: Vec<KnowledgeItem> = serde_json::from_reader(std::fs::File::open(path)?)?;
    let mut seen: HashSet<(&ScopeId, super::KnowledgeKind, &str)> = HashSet::new();
    for item in &items {
        item.validate()?;
        if !seen.insert((&item.key.scope, item.key.kind, &item.key.id)) {
            return Err(denied());
        }
    }
    Ok(items)
}

pub(super) fn write_items(path: &Path, items: &[KnowledgeItem]) -> AgentResult<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, items)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub(super) fn replace_item(
    items: &mut Vec<KnowledgeItem>,
    expected: u64,
    item: KnowledgeItem,
) -> AgentResult<()> {
    item.validate()?;
    if expected.checked_add(1) != Some(item.key.version) {
        return Err(denied());
    }
    match items.iter_mut().find(|i| {
        i.key.scope == item.key.scope && i.key.kind == item.key.kind && i.key.id == item.key.id
    }) {
        Some(current) if current.key.version == expected => *current = item,
        None if expected == 0 => items.push(item),
        _ => {
            return Err(AgentError::InvalidEvent(
                "knowledge version conflict".into(),
            ));
        }
    }
    Ok(())
}

pub(super) fn list_keys(items: &[KnowledgeItem], scope: &ScopeId) -> Vec<KnowledgeKey> {
    items
        .iter()
        .filter(|i| i.enabled && i.key.scope == *scope)
        .map(|i| i.key.clone())
        .collect()
}
