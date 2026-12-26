//! Dockable panels other than the canvas.

// The log console is a development-only aid; release builds omit it.
#[cfg(debug_assertions)]
pub mod console;
pub mod inspector;
pub mod outline;
pub mod resources;
pub mod style_editor;

use std::collections::HashMap;

use pg_model::{Document, NodeId, PluginRegistry};

/// Depth-first (node, depth) rows for the whole forest.
pub(crate) fn flatten(document: &Document, ids: &[NodeId], depth: usize) -> Vec<(NodeId, usize)> {
    let mut rows = Vec::new();
    for id in ids {
        rows.push((*id, depth));
        if let Some(node) = document.nodes().get(*id) {
            rows.extend(flatten(document, &node.children, depth + 1));
        }
    }
    rows
}

/// Name shown for each node in the outline and inspector, numbered per kind
/// in outline order ("Rectangle 1", "Ellipse 2").
pub(crate) fn display_names(
    document: &Document,
    plugins: &PluginRegistry,
) -> HashMap<NodeId, String> {
    let mut seen_per_kind: HashMap<String, usize> = HashMap::new();
    flatten(document, document.roots(), 0)
        .into_iter()
        .filter_map(|(id, _)| {
            let node = document.nodes().get(id)?;
            let kind = node.kind;
            let name = crate::seed::kind_name_with(kind, plugins);
            let seen = seen_per_kind.entry(name.clone()).or_default();
            *seen += 1;
            let title = node
                .attributes
                .get("name")
                .and_then(pg_model::AttrValue::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{name} {seen}"));
            Some((id, title))
        })
        .collect()
}
