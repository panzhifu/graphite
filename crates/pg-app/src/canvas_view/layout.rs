use std::{collections::BTreeMap, sync::Arc};

use gpui_kit::{SharedString, TextRun, Window, px};
use pg_interaction::wires::WireLayout;
use pg_model::{Document, Fixed, NodeId, Transform2D};

use crate::app_state::AppState;

/// Text metrics used for auto-sizing nodes (matches the built-in text plugin).
const DEFAULT_TEXT_SIZE: i32 = 18;
pub(crate) const TEXT_PADDING: f64 = 10.0;
const MIN_NODE_SIZE: (f64, f64) = (40.0, 28.0);

#[derive(Default)]
pub(super) struct LayoutCache {
    text_metrics: BTreeMap<(String, i32), (f64, f64)>,
    derived: Option<DerivedLayout>,
}

struct DerivedLayout {
    layout: Arc<Document>,
    wires: Arc<WireLayout>,
    language: crate::i18n::Language,
    scale: Fixed,
    resizing: Option<NodeId>,
    preview: BTreeMap<NodeId, Transform2D>,
}

impl DerivedLayout {
    fn matches(&self, state: &AppState) -> bool {
        self.layout.id == state.document.id
            && self.layout.change_count() == state.document.change_count()
            // Undo truncates the log without decreasing the event clock.
            && self.layout.event_log().len() == state.document.event_log().len()
            && self.language==crate::i18n::current()
            && self.scale == state.camera.scale
            && self.resizing == state.resize.as_ref().map(|drag| drag.id)
            && self.preview == state.preview_transforms
    }
}

impl LayoutCache {
    pub(super) fn get(
        &mut self,
        state: &AppState,
        mut measure: impl FnMut(&str) -> (f64, f64),
    ) -> (Arc<Document>, Arc<WireLayout>) {
        if let Some(cached) = &self.derived
            && cached.matches(state)
        {
            return (Arc::clone(&cached.layout), Arc::clone(&cached.wires));
        }
        let layout = Arc::new(canvas_layout(state, |text| {
            *self
                .text_metrics
                .entry((text.to_owned(), DEFAULT_TEXT_SIZE))
                .or_insert_with(|| measure(text))
        }));
        let wires = Arc::new(WireLayout::new(&layout, state.camera.scale));
        self.derived = Some(DerivedLayout {
            layout: Arc::clone(&layout),
            wires: Arc::clone(&wires),
            language: crate::i18n::current(),
            scale: state.camera.scale,
            resizing: state.resize.as_ref().map(|drag| drag.id),
            preview: state.preview_transforms.clone(),
        });
        (layout, wires)
    }
}

pub(crate) fn measure_text(window: &Window, text: &str) -> (f64, f64) {
    let font_size = px(DEFAULT_TEXT_SIZE as f32);
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: gpui_kit::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        font_size,
        &[run],
        None,
    );
    (line.width().as_f32() as f64, font_size.as_f32() as f64)
}

pub(crate) fn auto_size(
    doc: &Document,
    id: NodeId,
    node: &pg_model::Node,
    measure: &mut impl FnMut(&str) -> (f64, f64),
) -> pg_model::Size2D {
    if let Some(spec) = crate::node_ui::panel(node.kind) {
        return node
            .port_layout_size(spec.size(node.flags.contains(pg_model::NodeFlags::COLLAPSED)));
    }
    let mut text = doc.text_of(id);
    if text.is_empty() {
        if let Some(pg_model::AttrValue::Str(label)) = node.attributes.get("label") {
            text.clone_from(label);
        } else if node.kind == pg_model::KindId::from_u128(crate::node_registry::TEXT) {
            text = crate::i18n::ui().text.into();
        }
    }
    let (w, h) = text
        .split('\n')
        .map(measure)
        .fold((0_f64, 0_f64), |(width, height), (w, h)| {
            (width.max(w), height + h)
        });
    node.port_layout_size(text_box_size(w, h))
}

pub(crate) fn text_box_size(w: f64, h: f64) -> pg_model::Size2D {
    pg_model::Size2D::from_f64(
        (w + 2. * TEXT_PADDING).max(MIN_NODE_SIZE.0),
        (h * 1.2 + 2. * TEXT_PADDING).max(MIN_NODE_SIZE.1),
    )
}

pub(crate) fn canvas_layout(
    state: &AppState,
    mut measure: impl FnMut(&str) -> (f64, f64),
) -> Document {
    let mut layout = state.document.clone();
    for (key, node) in state.document.nodes().iter() {
        let id = NodeId::from_u128(*key);
        let mut t = state
            .preview_transforms
            .get(&id)
            .copied()
            .unwrap_or(node.transform);
        if !state.preview_transforms.contains_key(&id)
            || state.resize.as_ref().is_none_or(|drag| drag.id != id)
        {
            t.size = match node.size_adjust {
                pg_model::SizeAdjust::Auto => auto_size(&state.document, id, node, &mut measure),
                pg_model::SizeAdjust::Manual => crate::node_ui::size_for(node)
                    .unwrap_or_else(|| crate::node_ui::manual_size(node, t.size)),
            };
        }
        if t != node.transform {
            layout.preview_transform(id, t);
        }
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_model::{KindId, Point2D};

    #[test]
    fn cached_layout_follows_tab_changes_zoom_previews_and_undo() {
        let mut state = crate::app_state::tests::test_state();
        let mut cache = LayoutCache::default();
        let mut layout = |state: &AppState| cache.get(state, |_| (0., 18.));
        let (first, _) = layout(&state);
        state.new_tab();
        assert_eq!(first.change_count(), state.document.change_count());
        assert_eq!(layout(&state).0.id, state.document.id);

        let id = state.create_kind_at(
            KindId::from_u128(crate::node_registry::RECT),
            Point2D::ORIGIN,
        );
        let (created, wires) = layout(&state);
        state.camera.center = Point2D::from_f64(10., 30.);
        assert!(Arc::ptr_eq(&created, &layout(&state).0));
        state.zoom(2.);
        assert!(!Arc::ptr_eq(&wires, &layout(&state).1));
        let preview = Transform2D::at(50., 70., 160., 100.);
        state.preview_transforms.insert(id, preview);
        assert_eq!(layout(&state).0.nodes().get(id).unwrap().transform, preview);
        state.cancel_drag();
        assert_ne!(layout(&state).0.nodes().get(id).unwrap().transform, preview);
        assert!(state.undo());
        assert!(!layout(&state).0.nodes().contains(id));
        assert!(state.redo());
        assert!(layout(&state).0.nodes().contains(id));
    }
}
