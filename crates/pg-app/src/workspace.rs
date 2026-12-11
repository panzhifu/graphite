use std::path::Path;

use gpui_kit::*;
use pg_geometry::Point2D;
use pg_i18n::Language;
use pg_i18n::{TextKey, text};
use pg_model::NodeId;

pub(crate) type TabId = u64;

pub(crate) struct TextEdit {
    pub(crate) node_id: NodeId,
    pub(crate) input: Entity<gpui_kit::component::input::TextareaState>,
    pub(crate) original_size: pg_geometry::Size2D,
    pub(crate) _events: Subscription,
}

#[derive(Default)]
pub(crate) struct EraseState {
    pub(crate) pressed: bool,
    pub(crate) armed: bool,
    pub(crate) last_screen: Option<Point2D>,
    pub(crate) last_world: Option<Point2D>,
}

pub(crate) struct EdgeDraft {
    pub(crate) from: NodeId,
    pub(crate) end: Point2D,
}

pub(crate) struct DocumentState {
    pub(crate) id: TabId,
    pub(crate) title: SharedString,
    pub(crate) current_path: Option<std::path::PathBuf>,
    pub(crate) selected_node: Option<NodeId>,
    pub(crate) dragging_node: Option<(NodeId, pg_geometry::Vector2D)>,
    pub(crate) pending_move: Option<(NodeId, Point2D)>,
    pub(crate) editing_node: Option<TextEdit>,
    pub(crate) eraser: EraseState,
    pub(crate) edge_draft: Option<EdgeDraft>,
    pub(crate) panning: bool,
    pub(crate) last_pointer: Option<Point2D>,
}

impl DocumentState {
    pub(crate) fn new(id: TabId, language: Language) -> Self {
        Self {
            id,
            title: text(language, TextKey::Untitled).into(),
            current_path: None,
            selected_node: None,
            dragging_node: None,
            pending_move: None,
            editing_node: None,
            eraser: EraseState::default(),
            edge_draft: None,
            panning: false,
            last_pointer: None,
        }
    }

    pub(crate) fn set_title_from_path(&mut self, path: &Path) {
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled");
        self.title = title.into();
        self.current_path = Some(path.to_path_buf());
    }
}
