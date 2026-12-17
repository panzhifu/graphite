use crate::{app_state::AppState, node_registry::NodeKindRegistry, panels::display_names};
use pg_model::{AttrValue, Document, NodeId, PluginRegistry, Point2D, RenderDescriptor};
use std::sync::Arc;

pub(super) struct Entry {
    pub id: NodeId,
    pub name: String,
    pub kind: String,
    center: Point2D,
    text: String,
    searchable: String,
}

impl Entry {
    pub fn preview(&self, query: &str) -> String {
        let line = self
            .text
            .lines()
            .find(|line| line.to_lowercase().contains(query))
            .or_else(|| self.text.lines().find(|line| !line.trim().is_empty()))
            .unwrap_or_default()
            .trim();
        let lower = line.to_lowercase();
        let offset = lower
            .find(query)
            .map_or(0, |i| lower[..i].chars().count().saturating_sub(10));
        let mut excerpt = if offset > 0 {
            String::from("…")
        } else {
            String::new()
        };
        excerpt.extend(line.chars().skip(offset).take(80));
        excerpt
    }

    pub fn locate(&self, state: &mut AppState) {
        if !state.document.is_node_visible(self.id) {
            return;
        }
        state.selection.select(self.id);
        state.wiring.selected = None;
        state.camera.center = self.center;
    }
}

// Reuse the same layout as painting, without viewport culling. Build the text
// index once per layout while the find field is in use.
struct Index {
    layout: Arc<Document>,
    plugins: Arc<PluginRegistry>,
    entries: Vec<Entry>,
}

impl Index {
    fn new(layout: &Arc<Document>, plugins: &Arc<PluginRegistry>) -> Self {
        let mut names = display_names(layout);
        let tree = pg_model::build_render_tree(layout, plugins);
        let entries = tree
            .visible()
            .filter(|item| !matches!(item.descriptor, RenderDescriptor::Hidden))
            .filter_map(|item| {
                let id = item.id;
                let node = layout.nodes().get(id)?;
                let name = names.remove(&id)?;
                let (kind, aliases) = match NodeKindRegistry::entry(node.kind) {
                    Some(entry) => ((entry.name)(), entry.aliases),
                    None => (
                        plugins
                            .node_type(node.kind)
                            .map_or(crate::i18n::ui().node, |desc| desc.display_name.as_str()),
                        "",
                    ),
                };
                let mut text = layout.text_of(id);
                if text.is_empty()
                    && let Some(label) = node.attributes.get("label").and_then(AttrValue::as_str)
                {
                    text.push_str(label);
                }
                if let Some(panel) = crate::node_ui::panel(node.kind) {
                    panel.visit_text(node, |value| {
                        text.push('\n');
                        text.push_str(value);
                    });
                }
                if node.kind == pg_model::COMPOSITE_KIND {
                    for key in [crate::node_ui::PARAGRAPH_KEY, crate::node_ui::FORMULA_KEY] {
                        let value = crate::node_ui::cell_text(node, key);
                        if !value.is_empty() {
                            text.push('\n');
                            text.push_str(&value);
                        }
                    }
                }
                let searchable = format!("{name}\n{kind}\n{aliases}\n{text}").to_lowercase();
                Some(Entry {
                    id,
                    name,
                    kind: kind.to_owned(),
                    text,
                    searchable,
                    center: item.world_bounds.center(),
                })
            })
            .collect();
        Self {
            layout: layout.clone(),
            plugins: plugins.clone(),
            entries,
        }
    }
}

#[derive(Default)]
pub(super) struct Results {
    index: Option<Index>,
    pub query: String,
    hits: Vec<usize>,
    pub current: usize,
}

impl Results {
    pub fn search(&mut self, text: &str, layout: &Arc<Document>, plugins: &Arc<PluginRegistry>) {
        self.query = text.trim().to_lowercase();
        self.current = 0;
        self.update_index(layout, plugins);
        self.filter();
    }

    pub fn refresh(&mut self, layout: &Arc<Document>, plugins: &Arc<PluginRegistry>) {
        let previous = self.get(self.current).map(|entry| entry.id);
        if self.update_index(layout, plugins) {
            self.filter();
            self.current = previous.and_then(|id| self.position(id)).unwrap_or(0);
        }
    }

    fn update_index(&mut self, layout: &Arc<Document>, plugins: &Arc<PluginRegistry>) -> bool {
        if self.query.is_empty()
            || self.index.as_ref().is_some_and(|index| {
                Arc::ptr_eq(&index.layout, layout) && Arc::ptr_eq(&index.plugins, plugins)
            })
        {
            return false;
        }
        self.index = Some(Index::new(layout, plugins));
        true
    }

    fn filter(&mut self) {
        self.hits.clear();
        if !self.query.is_empty()
            && let Some(index) = &self.index
        {
            self.hits.extend(
                index
                    .entries
                    .iter()
                    .enumerate()
                    .filter_map(|(i, entry)| entry.searchable.contains(&self.query).then_some(i)),
            );
        }
    }

    pub fn len(&self) -> usize {
        self.hits.len()
    }

    pub fn get(&self, i: usize) -> Option<&Entry> {
        self.index.as_ref()?.entries.get(*self.hits.get(i)?)
    }

    pub fn position(&self, id: NodeId) -> Option<usize> {
        let index = self.index.as_ref()?;
        self.hits.iter().position(|&i| index.entries[i].id == id)
    }

    pub fn step(&mut self, forward: bool) {
        let len = self.len();
        if len != 0 {
            self.current = (self.current + if forward { 1 } else { len - 1 }) % len;
        }
    }
}
